use crate::{
    app,
    clipboard::{self, Details, Entry},
    platform, win_v,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable, Selectable};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::list::{List, ListDelegate, ListItem, ListState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Icon, IndexPath, Sizable};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

// Keep Pane's existing activation budget and polling interval for cross-thread focus.
const PASTE_FOCUS_BUDGET: Duration = Duration::from_millis(300);
const PASTE_FOCUS_POLL: Duration = Duration::from_millis(10);
// Follow the notes editor's autosave cadence for bursts of clipboard edits.
const DRAFT_AUTOSAVE_DELAY: Duration = Duration::from_millis(600);

pub enum Command {
    Capture(u32),
    Pin(i64, bool),
    Favorite(i64, bool),
    Remove(i64),
    SetDetails(i64, Details),
    Draft(i64, Option<String>),
    QuitDraft(
        Option<(i64, Option<String>)>,
        async_channel::Sender<clipboard::Result<()>>,
    ),
    SaveCopy(i64, String),
    Export(i64, PathBuf),
    ImportGallery(Vec<PathBuf>, String),
    Merge(Vec<i64>),
    SetExclusions(Vec<String>),
    Paste {
        window: AnyWindowHandle,
        request: u64,
        id: i64,
        plain_only: bool,
    },
}

#[derive(Clone, Default, PartialEq, Eq)]
enum CollectionFilter {
    #[default]
    History,
    Favorites,
    Text,
    Images,
    Files,
    Pinned,
    Collections,
    Group(String),
}

impl CollectionFilter {
    fn name(&self) -> &str {
        match self {
            Self::History => "History",
            Self::Favorites => "Favorites",
            Self::Text => "Text",
            Self::Images => "Images",
            Self::Files => "Files",
            Self::Pinned => "Pinned",
            Self::Collections => "All collections",
            Self::Group(name) => name,
        }
    }
}

struct Entries {
    entries: Vec<Entry>,
    sections: [Vec<Option<usize>>; 3],
    pinned_expanded: bool,
    hidden_pins: usize,
    query: String,
    collection: CollectionFilter,
    gallery_images: bool,
    merge_selection: Option<Vec<i64>>,
    selected: Option<IndexPath>,
    commands: async_channel::Sender<Command>,
    request: u64,
    pending_paste: Option<(u64, i64)>,
    paste_on_release: Option<(i64, bool)>,
    paste_error: Option<String>,
}

impl Entries {
    fn filter(&mut self) {
        let query = self.query.to_lowercase();
        self.sections.iter_mut().for_each(Vec::clear);
        let today_threshold =
            chrono::Utc::now().timestamp() - chrono::Duration::days(1).num_seconds();
        for (index, item) in self.entries.iter().enumerate() {
            let matches_collection = match &self.collection {
                CollectionFilter::History => !item.archived,
                CollectionFilter::Favorites => item.favorite,
                CollectionFilter::Text => !item.archived && !item.files && item.image.is_none(),
                CollectionFilter::Images => !item.archived && item.image.is_some(),
                CollectionFilter::Files => !item.archived && item.files,
                CollectionFilter::Pinned => !item.archived && item.pinned,
                CollectionFilter::Collections => item.favorite || !item.details.groups.is_empty(),
                CollectionFilter::Group(group) => item
                    .details
                    .groups
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(group)),
            };
            if matches_collection
                && (!self.gallery_images || item.image.is_some())
                && (item.text.to_lowercase().contains(&query)
                    || item.details.note.to_lowercase().contains(&query)
                    || item
                        .details
                        .tags
                        .iter()
                        .any(|tag| tag.to_lowercase().contains(&query))
                    || item
                        .program
                        .as_ref()
                        .is_some_and(|program| program.to_lowercase().contains(&query)))
            {
                let section = if item.pinned {
                    0
                } else if item
                    .copied_at
                    .is_some_and(|copied_at| copied_at >= today_threshold)
                {
                    1
                } else {
                    2
                };
                self.sections[section].push(Some(index));
            }
        }
        // Pane folds the pinned section after three entries while browsing without a query.
        const PIN_PEEK: usize = 3;
        let pinned = &mut self.sections[0];
        self.hidden_pins = if query.is_empty() && self.collection != CollectionFilter::Pinned {
            pinned.len().saturating_sub(PIN_PEEK)
        } else {
            0
        };
        if self.hidden_pins > 0 {
            if !self.pinned_expanded {
                pinned.truncate(PIN_PEEK);
            }
            pinned.push(None);
        }
    }

    fn entry(&self, index: IndexPath) -> Option<&Entry> {
        let entry_index = self.sections.get(index.section)?.get(index.row)?.as_ref()?;
        self.entries.get(*entry_index)
    }

    fn index_paths(&self) -> impl Iterator<Item = IndexPath> + '_ {
        self.sections
            .iter()
            .enumerate()
            .flat_map(|(section, rows)| {
                (0..rows.len()).map(move |row| IndexPath::new(row).section(section))
            })
    }

    fn number(&self, index: IndexPath) -> Option<usize> {
        let section_start = usize::from(self.collection != CollectionFilter::Pinned);
        if index.section < section_start || self.entry(index).is_none() {
            return None;
        }
        let number = index.row
            + 1
            + self.sections[section_start..index.section]
                .iter()
                .map(Vec::len)
                .sum::<usize>();
        (number <= 9).then_some(number)
    }

    fn selected_id(&self) -> Option<i64> {
        self.selected
            .and_then(|index| self.entry(index))
            .map(|entry| entry.id)
    }

    fn request_paste(&mut self, plain_only: bool, window: &Window) {
        if self.merge_selection.is_none()
            && let Some(id) = self.selected_id()
        {
            self.request = self.request.wrapping_add(1);
            self.pending_paste = Some((self.request, id));
            self.paste_error = self
                .commands
                .try_send(Command::Paste {
                    window: window.window_handle(),
                    request: self.request,
                    id,
                    plain_only,
                })
                .err()
                .map(|error| error.to_string());
        }
    }

    fn cancel_paste(&mut self) {
        self.paste_on_release = None;
        self.pending_paste = None;
    }
}

impl ListDelegate for Entries {
    type Item = ListItem;

    fn sections_count(&self, _: &App) -> usize {
        self.sections.len()
    }

    fn items_count(&self, section: usize, _: &App) -> usize {
        self.sections[section].len()
    }

    fn render_section_header(
        &mut self,
        section: usize,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<impl IntoElement> {
        let label = ["Pinned", "Today", "Earlier"][section];
        Some(
            div()
                .h(px(24.))
                .px(px(12.))
                .flex()
                .items_center()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
    }

    fn perform_search(
        &mut self,
        query: &str,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        self.query = query.to_owned();
        self.filter();
        cx.notify();
        Task::ready(())
    }

    fn render_item(
        &mut self,
        index: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<Self::Item> {
        let Some(entry) = self.entry(index) else {
            let label = if self.pinned_expanded {
                "Show fewer pinned entries".to_owned()
            } else {
                format!("Show {} more pinned entries", self.hidden_pins)
            };
            return Some(
                ListItem::new(index)
                    .accessibility_label(label.clone())
                    .child(label),
            );
        };
        let id = entry.id;
        let item = ListItem::new(index)
            .on_mouse_enter(
                cx.listener(move |list, event: &MouseMoveEvent, window, cx| {
                    if event.pressed_button.is_none() && list.selected_index() != Some(index) {
                        list.set_selected_index(Some(index), window, cx);
                        cx.notify();
                    }
                }),
            )
            .role(Role::Group)
            .accessibility_label(entry.text.clone());
        Some(
            item.child(
                div()
                    .w_full()
                    .flex()
                    .gap_2()
                    .truncate()
                    .text_sm()
                    .when_some(self.number(index), |row, number| {
                        row.child(
                            div()
                                .w(px(16.))
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(number.to_string()),
                        )
                    })
                    .when_some(self.merge_selection.as_ref(), |row, selected| {
                        row.child(
                            Checkbox::new(("merge-item", id as usize))
                                .checked(selected.contains(&id))
                                .accessibility_label(format!("Select item {}", index.row + 1))
                                .on_change(cx.listener(move |list, checked, _, cx| {
                                    if let Some(selected) = &mut list.delegate_mut().merge_selection
                                    {
                                        if *checked {
                                            if !selected.contains(&id) {
                                                selected.push(id);
                                            }
                                        } else {
                                            selected.retain(|&selected_id| selected_id != id);
                                        }
                                        cx.notify();
                                    }
                                })),
                        )
                    })
                    .when(entry.favorite, |row| {
                        row.child(Icon::new(IconName::Bookmark).size(px(14.)))
                    })
                    .when(entry.files, |row| {
                        row.child(Icon::new(IconName::Files).size(px(14.)))
                    })
                    .when_some(entry.image.clone(), |row, path| {
                        row.child(
                            img(path)
                                .w(px(36.))
                                .h(px(24.))
                                .object_fit(ObjectFit::Contain),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().truncate().child(entry.text.clone()))
                            .when(
                                !entry.details.note.is_empty() || !entry.details.tags.is_empty(),
                                |cell| {
                                    let labels = entry
                                        .details
                                        .tags
                                        .iter()
                                        .map(|tag| format!("#{tag}"))
                                        .collect::<Vec<_>>();
                                    cell.child(
                                        div().truncate().text_xs().child(
                                            [entry.details.note.as_str(), &labels.join("  ")]
                                                .join("  "),
                                        ),
                                    )
                                },
                            ),
                    )
                    .when_some(entry.program.clone(), |row, program| {
                        row.child(div().max_w(px(128.)).truncate().text_xs().child(program))
                    }),
            ),
        )
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> impl IntoElement {
        div().px_3().py_2().text_sm().child("No clipboard entries")
    }

    fn set_selected_index(
        &mut self,
        index: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        self.selected = index;
    }

    fn confirm(&mut self, secondary: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        if !secondary {
            if let Some(index) = self.selected
                && self.sections[index.section]
                    .get(index.row)
                    .is_some_and(Option::is_none)
            {
                self.pinned_expanded = !self.pinned_expanded;
                self.filter();
                let fold = self.sections[0].len() - 1;
                window.on_next_frame({
                    let list = cx.entity();
                    move |window, cx| {
                        list.update(cx, |list, cx| {
                            list.set_selected_index(Some(IndexPath::new(fold)), window, cx);
                            list.scroll_to_selected_item(window, cx);
                        })
                    }
                });
            } else {
                self.request_paste(false, window);
            }
        }
        cx.notify();
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        self.cancel_paste();
        app::dismiss(window, cx, true);
    }
}

pub struct HistoryPanel {
    entries: Entity<ListState<Entries>>,
    search: Entity<InputState>,
    actions_open: bool,
    _search_changes: Subscription,
    _history_keys: Subscription,
    commands: async_channel::Sender<Command>,
    error: Option<String>,
    exclusions: Vec<String>,
    exclusion_editor: Entity<TextareaState>,
    editing_exclusions: bool,
    saving_exclusions: bool,
    editing_details: Option<i64>,
    saving_details: bool,
    note_editor: Entity<TextareaState>,
    tag_editor: Entity<InputState>,
    group_editor: Entity<InputState>,
    text_editor: Entity<TextareaState>,
    editing_text: Option<(i64, String)>,
    saving_copy: bool,
    draft_task: Option<Task<()>>,
    exporting: bool,
    importing_gallery: bool,
    gallery_status: Option<String>,
    win_v: Option<async_channel::Sender<win_v::Action>>,
    win_v_state: win_v::State,
    win_v_registered: bool,
    changing_win_v: bool,
    win_v_error: Option<String>,
    merging: bool,
    probe: bool,
    _changes: Subscription,
    _draft_changes: Subscription,
}

impl HistoryPanel {
    pub fn new(
        window: &mut Window,
        commands: async_channel::Sender<Command>,
        win_v: Option<async_channel::Sender<win_v::Action>>,
        probe: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let entries = cx.new(|cx| {
            ListState::new(
                Entries {
                    entries: Vec::new(),
                    sections: Default::default(),
                    pinned_expanded: false,
                    hidden_pins: 0,
                    query: String::new(),
                    collection: CollectionFilter::History,
                    gallery_images: false,
                    merge_selection: None,
                    selected: None,
                    commands: commands.clone(),
                    request: 0,
                    pending_paste: None,
                    paste_on_release: None,
                    paste_error: None,
                },
                window,
                cx,
            )
        });
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search clipboard"));
        let search_changes = cx.subscribe_in(&search, window, |view, search, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                let query = search.read(cx).value().trim().to_owned();
                view.change_query(query, window, cx);
            }
        });
        let window_id = window.window_handle().window_id();
        let panel = cx.weak_entity();
        let history_keys = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle().window_id() == window_id
                && !event
                    .context_stack
                    .iter()
                    .any(|context| context.contains("PopupMenu"))
                && panel
                    .update(cx, |view, cx| {
                        view.handle_history_key(&event.keystroke, window, cx)
                    })
                    .unwrap_or(false)
            {
                window.prevent_default();
                cx.stop_propagation();
            }
        });
        let changes = cx.observe(&entries, |_, _, cx| cx.notify());
        let exclusion_editor =
            cx.new(|cx| TextareaState::new(window, cx).placeholder("One executable name per line"));
        let note_editor = cx.new(|cx| TextareaState::new(window, cx).placeholder("Remark"));
        let tag_editor = cx.new(|cx| InputState::new(window, cx).placeholder("Tags"));
        let group_editor = cx.new(|cx| InputState::new(window, cx).placeholder("Collections"));
        let text_editor = cx.new(|cx| TextareaState::new(window, cx));
        let draft_changes = cx.subscribe(&text_editor, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) && this.editing_text.is_some() {
                let delay = cx.background_executor().timer(DRAFT_AUTOSAVE_DELAY);
                this.draft_task = Some(cx.spawn(async move |view, cx| {
                    delay.await;
                    let _ = view.update(cx, |view, cx| view.flush_draft(cx));
                }));
                cx.notify();
            }
        });
        Self {
            entries,
            search,
            actions_open: false,
            _search_changes: search_changes,
            _history_keys: history_keys,
            commands,
            error: None,
            exclusions: Vec::new(),
            exclusion_editor,
            editing_exclusions: false,
            saving_exclusions: false,
            editing_details: None,
            saving_details: false,
            note_editor,
            tag_editor,
            group_editor,
            text_editor,
            editing_text: None,
            saving_copy: false,
            draft_task: None,
            exporting: false,
            importing_gallery: false,
            gallery_status: None,
            win_v,
            win_v_state: win_v::State::default(),
            win_v_registered: false,
            changing_win_v: false,
            win_v_error: None,
            merging: false,
            probe,
            _changes: changes,
            _draft_changes: draft_changes,
        }
    }

    pub fn update_exclusions(
        &mut self,
        result: clipboard::Result<Vec<String>>,
        cx: &mut Context<Self>,
    ) {
        self.saving_exclusions = false;
        match result {
            Ok(exclusions) => {
                self.exclusions = exclusions;
                self.editing_exclusions = false;
                self.error = None;
            }
            Err(error) => self.error = Some(error.to_string()),
        }
        cx.notify();
    }

    pub fn cancel_paste(&mut self, cx: &mut Context<Self>) {
        self.entries
            .update(cx, |list, _| list.delegate_mut().cancel_paste());
    }

    pub fn finish_details(&mut self, success: bool, cx: &mut Context<Self>) {
        self.saving_details = false;
        if success {
            self.editing_details = None;
        }
        cx.notify();
    }

    pub fn finish_text_copy(&mut self, success: bool, cx: &mut Context<Self>) {
        self.saving_copy = false;
        if success {
            self.editing_text = None;
            self.draft_task = None;
        }
        cx.notify();
    }

    pub fn flush_draft(&mut self, cx: &mut Context<Self>) {
        self.draft_task = None;
        if let Some((id, draft)) = self.current_draft(cx)
            && let Err(error) = self.commands.try_send(Command::Draft(id, draft))
        {
            self.error = Some(error.to_string());
            cx.notify();
        }
    }

    fn current_draft(&self, cx: &App) -> Option<(i64, Option<String>)> {
        let (id, initial) = self.editing_text.as_ref().filter(|_| !self.saving_copy)?;
        let text = self.text_editor.read(cx).value().to_string();
        Some((*id, (text != *initial).then_some(text)))
    }

    pub fn flush_for_quit(
        &mut self,
        cx: &mut Context<Self>,
    ) -> clipboard::Result<async_channel::Receiver<clipboard::Result<()>>> {
        self.cancel_paste(cx);
        self.draft_task = None;
        let (sender, result) = async_channel::bounded(1);
        self.commands
            .try_send(Command::QuitDraft(self.current_draft(cx), sender))
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        Ok(result)
    }

    pub fn quit_error(&mut self, error: String, cx: &mut Context<Self>) {
        self.error = Some(error);
        cx.notify();
    }

    pub fn finish_export(&mut self, result: clipboard::Result<()>, cx: &mut Context<Self>) {
        self.exporting = false;
        self.error = result.err().map(|error| error.to_string());
        cx.notify();
    }

    pub(crate) fn configure_win_v(&mut self, action: win_v::Action, cx: &mut Context<Self>) {
        if let Some(sender) = &self.win_v {
            match sender.try_send(action) {
                Ok(()) => {
                    self.changing_win_v = true;
                    self.win_v_error = None;
                }
                Err(error) => self.win_v_error = Some(error.to_string()),
            }
            cx.notify();
        }
    }

    pub fn finish_win_v(
        &mut self,
        state: win_v::State,
        registered: bool,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.win_v_state = state;
        self.win_v_registered = registered;
        self.changing_win_v = false;
        self.win_v_error = error;
        cx.notify();
    }

    fn choose_gallery(&mut self, cx: &mut Context<Self>) {
        self.cancel_paste(cx);
        self.importing_gallery = true;
        self.gallery_status = None;
        self.error = None;
        let group = match &self.entries.read(cx).delegate().collection {
            CollectionFilter::Group(group) => group.clone(),
            _ => "Gallery".to_owned(),
        };
        let pick = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Import PNG, JPEG or BMP images".into()),
        });
        cx.spawn(async move |view, cx| {
            let chosen = pick
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.to_string()));
            let _ = view.update(cx, |view, cx| {
                let queued = chosen.and_then(|paths| {
                    if let Some(paths) = paths
                        && !paths.is_empty()
                    {
                        view.commands
                            .try_send(Command::ImportGallery(paths, group))
                            .map_err(|error| error.to_string())?;
                        return Ok(true);
                    }
                    Ok(false)
                });
                match queued {
                    Ok(busy) => view.importing_gallery = busy,
                    Err(error) => {
                        view.importing_gallery = false;
                        view.error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn finish_gallery(
        &mut self,
        result: clipboard::Result<(clipboard::GalleryReport, Vec<Entry>)>,
        group: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.importing_gallery = false;
        match result {
            Ok((report, entries)) => {
                self.set_entries(Ok(entries), None, window, cx);
                if report.added + report.existing > 0 {
                    self.search
                        .update(cx, |search, cx| search.set_value("", window, cx));
                    self.change_query(String::new(), window, cx);
                    self.change_collection(CollectionFilter::Group(group), true, window, cx);
                }
                self.gallery_status = Some(format!(
                    "{} added, {} already present, {} failed",
                    report.added,
                    report.existing,
                    report.failures.len()
                ));
                if !report.failures.is_empty() {
                    self.error = Some(report.failures.join("\n"));
                }
            }
            Err(error) => self.error = Some(error.to_string()),
        }
        cx.notify();
    }

    pub fn finish_merge(&mut self, success: bool, cx: &mut Context<Self>) {
        self.merging = false;
        if success {
            self.entries.update(cx, |list, cx| {
                list.delegate_mut().merge_selection = None;
                cx.notify();
            });
        }
        cx.notify();
    }

    pub(crate) fn reset_on_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        self.entries
            .update(cx, |list, _| list.delegate_mut().query.clear());
        self.actions_open = false;
        self.search.read(cx).focus_handle(cx).focus(window, cx);
        self.change_collection(CollectionFilter::History, false, window, cx);
    }

    fn change_query(&mut self, query: String, window: &mut Window, cx: &mut Context<Self>) {
        self.entries.update(cx, |list, cx| {
            let entries = list.delegate_mut();
            if entries.query == query {
                return;
            }
            entries.cancel_paste();
            entries.query = query;
            entries.filter();
            let selection = entries.index_paths().next();
            list.set_selected_index(selection, window, cx);
            list.scroll_handle()
                .base_handle()
                .set_offset(point(px(0.), px(0.)));
            cx.notify();
        });
    }

    fn handle_history_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.editing_text.is_some() || self.editing_details.is_some() || self.editing_exclusions
        {
            return false;
        }
        let modifiers = keystroke.modifiers;
        let plain_key =
            !modifiers.control && !modifiers.alt && !modifiers.platform && !modifiers.shift;
        match keystroke.key.as_str() {
            "escape" if plain_key => {
                if !self.search.read(cx).value().is_empty() {
                    self.search
                        .update(cx, |search, cx| search.set_value("", window, cx));
                    self.change_query(String::new(), window, cx);
                } else if let CollectionFilter::Collections | CollectionFilter::Group(_) =
                    self.entries.read(cx).delegate().collection
                {
                    self.change_collection(CollectionFilter::History, false, window, cx);
                } else {
                    self.cancel_paste(cx);
                    if self.probe {
                        app::close_probe(window, cx);
                    } else {
                        app::dismiss(window, cx, true);
                    }
                }
                true
            }
            "p" if modifiers.control
                && !modifiers.alt
                && !modifiers.platform
                && !modifiers.shift =>
            {
                let list = self.entries.read(cx);
                if let Some(entry) = list
                    .selected_index()
                    .and_then(|index| list.delegate().entry(index))
                {
                    let _ = self
                        .commands
                        .try_send(Command::Pin(entry.id, !entry.pinned));
                }
                true
            }
            "up" | "down" if plain_key => {
                self.entries.update(cx, |list, cx| {
                    let entries = list.delegate();
                    let current = list.selected_index();
                    let selection = if keystroke.key == "down" {
                        entries.index_paths().find(|index| {
                            current.is_none_or(|current| {
                                (index.section, index.row) > (current.section, current.row)
                            })
                        })
                    } else {
                        entries
                            .index_paths()
                            .take_while(|index| {
                                current.is_some_and(|current| {
                                    (index.section, index.row) < (current.section, current.row)
                                })
                            })
                            .last()
                    };
                    if let Some(selection) = selection {
                        list.set_selected_index(Some(selection), window, cx);
                        list.scroll_to_item(selection, ScrollStrategy::Nearest, window, cx);
                        cx.notify();
                    }
                });
                true
            }
            "tab"
                if plain_key
                    && app::host_settings(cx)
                        .module_enabled(crate::settings::ModuleId::Launcher) =>
            {
                let list = self.entries.read(cx);
                let selected = list
                    .selected_index()
                    .and_then(|index| list.delegate().entry(index));
                if let Some(entry) = selected.filter(|entry| entry.image.is_none()) {
                    let mut paths = Vec::new();
                    let mut text = None;
                    if entry.files {
                        paths.extend(
                            entry
                                .text
                                .lines()
                                .map(str::trim)
                                .filter(|line| !line.is_empty())
                                .map(PathBuf::from),
                        );
                    } else {
                        text = Some(entry.text.clone());
                    }
                    self.cancel_paste(cx);
                    app::dismiss(window, cx, false);
                    if let Some(text) = text {
                        app::launcher_text(text, cx);
                    } else if !paths.is_empty() {
                        app::launcher_files(paths, cx);
                    }
                    true
                } else {
                    false
                }
            }
            "enter" if plain_key => {
                self.entries.update(cx, |list, cx| {
                    list.delegate_mut().confirm(false, window, cx);
                });
                true
            }
            key if modifiers.alt
                && !modifiers.control
                && !modifiers.platform
                && !modifiers.shift =>
            {
                let Ok(number @ 1..=9) = key.parse::<usize>() else {
                    return false;
                };
                self.entries.update(cx, |list, cx| {
                    let entries = list.delegate();
                    let selection = entries
                        .index_paths()
                        .find(|&index| entries.number(index) == Some(number));
                    if let Some(selection) = selection {
                        list.set_selected_index(Some(selection), window, cx);
                        let entries = list.delegate_mut();
                        entries.cancel_paste();
                        entries.paste_on_release = entries.selected_id().map(|id| (id, false));
                        cx.notify();
                    }
                });
                true
            }
            _ => false,
        }
    }

    fn change_collection(
        &mut self,
        collection: CollectionFilter,
        gallery_images: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.entries.update(cx, |list, cx| {
            let entries = list.delegate_mut();
            entries.cancel_paste();
            entries.collection = collection;
            entries.gallery_images = gallery_images;
            entries.pinned_expanded = false;
            entries.filter();
            let selection = entries.index_paths().next();
            list.set_selected_index(selection, window, cx);
            list.scroll_handle()
                .base_handle()
                .set_offset(point(px(0.), px(0.)));
            cx.notify();
        });
    }

    fn open_details(
        &mut self,
        id: i64,
        details: &Details,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_paste(cx);
        self.note_editor.update(cx, |editor, cx| {
            editor.set_value(details.note.clone(), window, cx);
            editor.focus(window, cx);
        });
        self.tag_editor.update(cx, |editor, cx| {
            editor.set_value(details.tags.join(", "), window, cx);
        });
        self.group_editor.update(cx, |editor, cx| {
            editor.set_value(details.groups.join(", "), window, cx);
        });
        self.editing_details = Some(id);
        self.error = None;
        cx.notify();
    }

    pub fn finish_paste(
        &mut self,
        request: u64,
        result: clipboard::Result<platform::clipboard::Paste>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.entries.update(cx, |list, cx| {
            let entries = list.delegate_mut();
            let (pending, id) = entries.pending_paste?;
            if pending != request {
                return None;
            }
            if entries.selected_id() != Some(id)
                || !platform::visible(window)
                || !platform::has_foreground(window)
            {
                entries.pending_paste = None;
                return None;
            }
            match result.and_then(|content| Ok(app::begin_clipboard_paste(window, content, cx)?)) {
                Ok(target) => Some((id, target)),
                Err(error) => {
                    entries.pending_paste = None;
                    entries.paste_error = Some(error.to_string());
                    cx.notify();
                    None
                }
            }
        });
        if let Some((id, target)) = target {
            cx.spawn_in(window, async move |view, cx| {
                let deadline = Instant::now() + PASTE_FOCUS_BUDGET;
                loop {
                    let state = cx.update(|window, cx| {
                        view.update(cx, |panel, cx| {
                            panel.entries.update(cx, |list, cx| {
                                let entries = list.delegate_mut();
                                if entries.pending_paste != Some((request, id)) {
                                    return true;
                                }
                                if entries.selected_id() != Some(id) || !platform::visible(window) {
                                    entries.pending_paste = None;
                                    return true;
                                }
                                let result = match target.ready(window) {
                                    Ok(true) => target.send(),
                                    Ok(false) if Instant::now() < deadline => return false,
                                    Ok(false) => Err(std::io::Error::other(
                                        "Windows did not activate the paste target",
                                    )),
                                    Err(error) => Err(error),
                                };
                                entries.pending_paste = None;
                                entries.paste_error = match result {
                                    Ok(()) => {
                                        app::dismiss(window, cx, false);
                                        None
                                    }
                                    Err(error) => Some(error.to_string()),
                                };
                                cx.notify();
                                true
                            })
                        })
                    });
                    if !matches!(state, Ok(Ok(false))) {
                        break;
                    }
                    cx.background_executor().timer(PASTE_FOCUS_POLL).await;
                }
            })
            .detach();
        }
    }

    pub fn update_entries(
        &mut self,
        result: clipboard::Result<Vec<Entry>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_entries(result, None, window, cx);
    }

    pub fn set_entries(
        &mut self,
        result: clipboard::Result<Vec<Entry>>,
        preferred: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.error = match result {
            Ok(entries) => {
                self.entries.update(cx, |list, cx| {
                    let selected = preferred.or_else(|| {
                        list.selected_index()
                            .and_then(|index| list.delegate().entry(index))
                            .map(|item| item.id)
                    });
                    let delegate = list.delegate_mut();
                    delegate.entries = entries;
                    delegate.filter();
                    let selected = delegate
                        .index_paths()
                        .find(|&index| {
                            delegate
                                .entry(index)
                                .is_some_and(|entry| Some(entry.id) == selected)
                        })
                        .or_else(|| delegate.index_paths().next());
                    list.set_selected_index(selected, window, cx);
                    cx.notify();
                });
                None
            }
            Err(error) => Some(error.to_string()),
        };
        cx.notify();
    }
}

impl Render for HistoryPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some((id, original)) = &self.editing_text {
            let draft = self.text_editor.read(cx).value().to_string();
            let unavailable = self.saving_copy || draft.trim().is_empty() || draft == *original;
            let id = *id;
            return crate::ui::form_with_tab_navigation()
                .id("clipboard-text-editor")
                .size_full()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .child(
                            Button::new("text-back")
                                .icon(IconName::ArrowLeft)
                                .ghost()
                                .tooltip("Back to history")
                                .accessibility_label("Back to history")
                                .disabled(self.saving_copy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.flush_draft(cx);
                                    this.editing_text = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("clipboard-text-translate")
                                .icon(IconName::Languages)
                                .ghost()
                                .tooltip("Translate")
                                .accessibility_label("Translate")
                                .disabled(draft.trim().is_empty())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let text = this.text_editor.read(cx).value().to_string();
                                    this.flush_draft(cx);
                                    app::dismiss(window, cx, true);
                                    app::open_translation(Some(text), cx);
                                })),
                        )
                        .child(
                            Button::new("clipboard-text-ai")
                                .icon(IconName::MessageSquare)
                                .ghost()
                                .tooltip("Open in AI chat")
                                .accessibility_label("Open in AI chat")
                                .disabled(draft.trim().is_empty())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let text = this.text_editor.read(cx).value().to_string();
                                    this.flush_draft(cx);
                                    app::dismiss(window, cx, true);
                                    app::open_ai(Some(text), cx);
                                })),
                        )
                        .child(
                            Button::new("clipboard-text-launcher")
                                .icon(IconName::Search)
                                .ghost()
                                .tooltip("Send to Launcher")
                                .accessibility_label("Send to Launcher")
                                .disabled(draft.trim().is_empty())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let text = this.text_editor.read(cx).value().to_string();
                                    this.flush_draft(cx);
                                    app::dismiss(window, cx, false);
                                    app::launcher_text(text, cx);
                                })),
                        )
                        .child(
                            Button::new("save-copy")
                                .label("Save as new entry")
                                .disabled(unavailable)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.flush_draft(cx);
                                    let draft = this.text_editor.read(cx).value().to_string();
                                    match this.commands.try_send(Command::SaveCopy(id, draft)) {
                                        Ok(()) => this.saving_copy = true,
                                        Err(error) => this.error = Some(error.to_string()),
                                    }
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div().flex_1().min_h_0().child(
                        Textarea::new(&self.text_editor)
                            .aria_label("Clipboard text")
                            .size_full()
                            .disabled(self.saving_copy),
                    ),
                )
                .when_some(self.error.clone(), |panel, error| {
                    panel.child(div().text_sm().child(error))
                });
        }
        if let Some(id) = self.editing_details {
            return crate::ui::form_with_tab_navigation()
                .id("clipboard-details")
                .size_full()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .child("Clipboard details")
                .child(Input::new(&self.tag_editor).disabled(self.saving_details))
                .child(Input::new(&self.group_editor).disabled(self.saving_details))
                .child(
                    div().flex_1().min_h_0().child(
                        Textarea::new(&self.note_editor)
                            .size_full()
                            .disabled(self.saving_details),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new("cancel-details")
                                .label("Cancel")
                                .disabled(self.saving_details)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.editing_details = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("save-details")
                                .label("Save details")
                                .disabled(self.saving_details)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let parse = |input: &InputState| {
                                        let mut names: Vec<String> = Vec::new();
                                        let value = input.value();
                                        for name in value
                                            .split([',', '\u{ff0c}'])
                                            .map(str::trim)
                                            .filter(|name| !name.is_empty())
                                        {
                                            if !names
                                                .iter()
                                                .any(|saved| saved.eq_ignore_ascii_case(name))
                                            {
                                                names.push(name.to_owned());
                                            }
                                        }
                                        names
                                    };
                                    let details = Details {
                                        note: this.note_editor.read(cx).value().to_string(),
                                        tags: parse(this.tag_editor.read(cx)),
                                        groups: parse(this.group_editor.read(cx)),
                                    };
                                    match this.commands.try_send(Command::SetDetails(id, details)) {
                                        Ok(()) => this.saving_details = true,
                                        Err(error) => this.error = Some(error.to_string()),
                                    }
                                    cx.notify();
                                })),
                        ),
                )
                .when_some(self.error.clone(), |panel, error| {
                    panel.child(div().text_sm().child(error))
                });
        }
        if self.editing_exclusions {
            return crate::ui::form_with_tab_navigation()
                .id("clipboard-exclusions")
                .size_full()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .child("Excluded programs")
                .child(
                    div().flex_1().min_h_0().child(
                        Textarea::new(&self.exclusion_editor)
                            .size_full()
                            .disabled(self.saving_exclusions),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new("cancel-exclusions")
                                .label("Cancel")
                                .disabled(self.saving_exclusions)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.editing_exclusions = false;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("save-exclusions")
                                .label("Save")
                                .disabled(self.saving_exclusions)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let mut programs: Vec<_> = this
                                        .exclusion_editor
                                        .read(cx)
                                        .value()
                                        .lines()
                                        .map(str::trim)
                                        .filter(|line| !line.is_empty())
                                        .map(str::to_lowercase)
                                        .collect();
                                    programs.sort_unstable();
                                    programs.dedup();
                                    match this.commands.try_send(Command::SetExclusions(programs)) {
                                        Ok(()) => this.saving_exclusions = true,
                                        Err(error) => this.error = Some(error.to_string()),
                                    }
                                    cx.notify();
                                })),
                        ),
                )
                .when_some(self.error.clone(), |panel, error| {
                    panel.child(div().text_sm().child(error))
                });
        }
        let list = self.entries.read(cx);
        let merging_selection = list.delegate().merge_selection.clone();
        let selected = list
            .selected_index()
            .and_then(|index| list.delegate().entry(index));
        let entry = selected.map(|entry| (entry.id, entry.pinned));
        let metadata = selected.map(|entry| (entry.id, entry.details.clone()));
        let image_for_ocr = selected.and_then(|entry| entry.image.clone());
        let words = selected
            .filter(|entry| !entry.files && entry.image.is_none())
            .map(|entry| entry.text.clone());
        let selected_files = selected
            .filter(|entry| entry.files)
            .map(|entry| {
                entry
                    .text
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(std::path::PathBuf::from)
                    .collect::<Vec<_>>()
            })
            .filter(|paths| !paths.is_empty());
        let text_for_ai = words.clone();
        let text_for_translate = words.clone();
        let text_for_launcher = words.clone();
        let editable = selected
            .filter(|entry| !entry.files && entry.image.is_none())
            .map(|entry| {
                (
                    entry.id,
                    clipboard::normalize_text(&entry.text),
                    entry.draft.clone(),
                )
            });
        let exportable = selected.filter(|entry| !entry.files).map(|entry| {
            (
                entry.id,
                if entry.image.is_some() {
                    "Clipboard image.png"
                } else {
                    "Clipboard text.txt"
                },
            )
        });
        let favorite = selected.map(|entry| (entry.id, entry.favorite));
        let favorite_label = if favorite.is_some_and(|(_, favorite)| favorite) {
            "Remove favorite"
        } else {
            "Add favorite"
        };
        let delete_label = if selected.is_some_and(|entry| entry.archived) {
            "Delete permanently"
        } else {
            "Remove from history"
        };
        let pin_label = if entry.is_some_and(|(_, pinned)| pinned) {
            "Unpin"
        } else {
            "Pin"
        };
        let commands = self.commands.clone();
        let remove = self.commands.clone();
        let favorite_commands = self.commands.clone();
        let probe = self.probe;
        let panel = cx.weak_entity();
        let collection = list.delegate().collection.clone();
        let show_actions = self.actions_open || merging_selection.is_some();
        let filters = [
            (CollectionFilter::History, IconName::Clipboard, "All"),
            (CollectionFilter::Favorites, IconName::Bookmark, "Favorites"),
            (CollectionFilter::Text, IconName::Type, "Text"),
            (CollectionFilter::Images, IconName::Image, "Images"),
            (CollectionFilter::Files, IconName::Folder, "Files"),
            (CollectionFilter::Pinned, IconName::Pin, "Pinned"),
        ];
        div()
            .id("clipboard-panel")
            .size_full()
            .flex()
            .flex_col()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                let modifiers = key.modifiers;
                if key.key == "enter"
                    && modifiers.shift
                    && !modifiers.control
                    && !modifiers.alt
                    && !modifiers.platform
                {
                    this.entries.update(cx, |list, cx| {
                        let entries = list.delegate_mut();
                        entries.cancel_paste();
                        if let Some(index) = entries.selected
                            && entries.sections[index.section]
                                .get(index.row)
                                .is_some_and(Option::is_none)
                        {
                            entries.confirm(false, window, cx);
                        } else {
                            entries.paste_on_release = entries.selected_id().map(|id| (id, true));
                        }
                    });
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .on_modifiers_changed(
                cx.listener(|this, event: &ModifiersChangedEvent, window, cx| {
                    if event.modifiers == Modifiers::default() {
                        this.entries.update(cx, |list, cx| {
                            let entries = list.delegate_mut();
                            if let Some((id, plain_only)) = entries.paste_on_release.take()
                                && entries.selected_id() == Some(id)
                            {
                                entries.request_paste(plain_only, window);
                                cx.notify();
                            }
                        });
                    }
                }),
            )
            .child(
                div()
                    .pt(px(16.))
                    .pb(px(8.))
                    .px(px(16.))
                    .relative()
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .cursor_move()
                            .window_control_area(WindowControlArea::Drag),
                    )
                    .child(
                        div().occlude().child(
                            Input::new(&self.search)
                                .accessibility_id("clipboard-search")
                                .h(px(32.))
                                .prefix(Icon::new(IconName::Search).size(px(15.)))
                                .cleanable(true),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(16.))
                    .pb(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .children(filters.into_iter().map(|(filter, icon, label)| {
                                let selected = filter == collection;
                                Button::new(ElementId::Name(
                                    format!("clipboard-kind-{label}").into(),
                                ))
                                .icon(icon)
                                .ghost()
                                .w(px(32.))
                                .h(px(28.))
                                .selected(selected)
                                .toggled(selected)
                                .tooltip(label)
                                .accessibility_label(label)
                                .on_click(cx.listener(
                                    move |view, _, window, cx| {
                                        view.change_collection(filter.clone(), false, window, cx);
                                    },
                                ))
                            })),
                    )
                    .child(
                        Button::new("collection-filter")
                            .icon(IconName::FolderOpen)
                            .w(px(28.))
                            .h(px(28.))
                            .ghost()
                            .selected(matches!(
                                &collection,
                                CollectionFilter::Collections | CollectionFilter::Group(_)
                            ))
                            .tooltip(
                                if matches!(&collection, CollectionFilter::Group(_)) {
                                    collection.name()
                                } else {
                                    "Collections"
                                }
                                .to_owned(),
                            )
                            .accessibility_label("Filter clipboard history")
                            .dropdown_menu(move |menu, _, cx| {
                                let Some(view) = panel.upgrade() else {
                                    return menu;
                                };
                                let view = view.read(cx);
                                let mut groups: Vec<_> = view
                                    .entries
                                    .read(cx)
                                    .delegate()
                                    .entries
                                    .iter()
                                    .flat_map(|entry| entry.details.groups.clone())
                                    .collect();
                                groups.sort_by_key(|name| name.to_lowercase());
                                groups.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
                                [CollectionFilter::History, CollectionFilter::Collections]
                                    .into_iter()
                                    .chain(groups.into_iter().map(CollectionFilter::Group))
                                    .fold(menu, |menu, choice| {
                                        let panel = panel.clone();
                                        menu.item(
                                            PopupMenuItem::new(choice.name().to_owned()).on_click(
                                                move |_, window, cx| {
                                                    let _ = panel.update(cx, |panel, cx| {
                                                        panel.change_collection(
                                                            choice.clone(),
                                                            false,
                                                            window,
                                                            cx,
                                                        );
                                                    });
                                                },
                                            ),
                                        )
                                    })
                            }),
                    ),
            )
            .when(show_actions, |panel| {
                panel.child(
                    div()
                        .flex()
                        .items_start()
                        .px(px(8.))
                        .gap_1()
                        .when_some(merging_selection.clone(), |header, selection| {
                            header.child(
                                Button::new("merge-entries")
                                    .label("Merge")
                                    .disabled(selection.len() < 2 || self.merging)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        match this
                                            .commands
                                            .try_send(Command::Merge(selection.clone()))
                                        {
                                            Ok(()) => this.merging = true,
                                            Err(error) => this.error = Some(error.to_string()),
                                        }
                                        cx.notify();
                                    })),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_wrap()
                                .justify_end()
                                .gap_1()
                                .when(
                                    self.win_v.is_some()
                                        && (self.win_v_state.restoring
                                            || app::host_settings(cx).module_enabled(
                                                crate::settings::ModuleId::Clipboard,
                                            )),
                                    |buttons| {
                                        let panel = cx.weak_entity();
                                        let state = self.win_v_state;
                                        let status = if state.restoring {
                                            "Win+V restoration pending"
                                        } else if self.win_v_registered {
                                            "Win+V opens spark233"
                                        } else if state.enabled {
                                            "Win+V registration pending"
                                        } else {
                                            "Windows Win+V"
                                        };
                                        buttons.child(
                                            Button::new("win-v-settings")
                                                .icon(IconName::Keyboard)
                                                .ghost()
                                                .tooltip(status)
                                                .accessibility_label(status)
                                                .disabled(self.changing_win_v)
                                                .dropdown_menu(move |menu, _, _| {
                                                    let actions = if state.restoring {
                                                        vec![
                                                            (
                                                                "Restart Explorer to restore Win+V",
                                                                win_v::Action::Restart,
                                                            ),
                                                            (
                                                                "Refresh Win+V status",
                                                                win_v::Action::Refresh,
                                                            ),
                                                        ]
                                                    } else if state.enabled {
                                                        let history =
                                                            if state.system_history_disabled {
                                                                "Restore Windows clipboard history"
                                                            } else {
                                                                "Disable Windows clipboard history"
                                                            };
                                                        vec![
                                                            (
                                                                "Restore Windows Win+V",
                                                                win_v::Action::Disable,
                                                            ),
                                                            (
                                                                history,
                                                                win_v::Action::SystemHistory(
                                                                    !state.system_history_disabled,
                                                                ),
                                                            ),
                                                            (
                                                                "Restart Explorer",
                                                                win_v::Action::Restart,
                                                            ),
                                                            (
                                                                "Refresh Win+V status",
                                                                win_v::Action::Refresh,
                                                            ),
                                                        ]
                                                    } else {
                                                        vec![(
                                                            "Open spark233 with Win+V",
                                                            win_v::Action::Enable,
                                                        )]
                                                    };
                                                    actions.into_iter().fold(
                                                        menu,
                                                        |menu, (label, action)| {
                                                            let panel = panel.clone();
                                                            menu.item(
                                                                PopupMenuItem::new(label).on_click(
                                                                    move |_, _, cx| {
                                                                        let _ = panel.update(
                                                                        cx,
                                                                        |panel, cx| {
                                                                            panel.configure_win_v(
                                                                                action, cx,
                                                                            )
                                                                        },
                                                                    );
                                                                    },
                                                                ),
                                                            )
                                                        },
                                                    )
                                                }),
                                        )
                                    },
                                )
                                .child(
                                    Button::new("import-gallery")
                                        .icon(IconName::Upload)
                                        .ghost()
                                        .tooltip("Import images into a collection")
                                        .accessibility_label("Import images into a collection")
                                        .disabled(self.importing_gallery || self.exporting)
                                        .on_click(
                                            cx.listener(|view, _, _, cx| view.choose_gallery(cx)),
                                        ),
                                )
                                .child(
                                    Button::new("merge-selection")
                                        .icon(IconName::ListChecks)
                                        .ghost()
                                        .tooltip(if merging_selection.is_some() {
                                            "Cancel selection"
                                        } else {
                                            "Select entries to merge"
                                        })
                                        .accessibility_label(if merging_selection.is_some() {
                                            "Cancel selection"
                                        } else {
                                            "Select entries to merge"
                                        })
                                        .disabled(self.merging)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.entries.update(cx, |list, cx| {
                                                let entries = list.delegate_mut();
                                                entries.cancel_paste();
                                                entries.merge_selection = entries
                                                    .merge_selection
                                                    .is_none()
                                                    .then(Vec::new);
                                                cx.notify();
                                            });
                                        })),
                                )
                                .child(
                                    Button::new("exclusions")
                                        .icon(IconName::Shield)
                                        .ghost()
                                        .tooltip("Excluded programs")
                                        .accessibility_label("Excluded programs")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.cancel_paste(cx);
                                            let exclusions = this.exclusions.join("\n");
                                            this.exclusion_editor.update(cx, |editor, cx| {
                                                editor.set_value(exclusions, window, cx);
                                                editor.focus(window, cx);
                                            });
                                            this.editing_exclusions = true;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("pin")
                                        .icon(IconName::Pin)
                                        .ghost()
                                        .accessibility_label(pin_label)
                                        .tooltip(pin_label)
                                        .disabled(entry.is_none())
                                        .on_click(move |_, _, _| {
                                            if let Some((id, pinned)) = entry {
                                                let _ =
                                                    commands.try_send(Command::Pin(id, !pinned));
                                            }
                                        }),
                                )
                                .child(
                                    Button::new("favorite")
                                        .icon(IconName::Bookmark)
                                        .ghost()
                                        .accessibility_label(favorite_label)
                                        .tooltip(favorite_label)
                                        .disabled(favorite.is_none())
                                        .on_click(move |_, _, _| {
                                            if let Some((id, favorite)) = favorite {
                                                let _ = favorite_commands
                                                    .try_send(Command::Favorite(id, !favorite));
                                            }
                                        }),
                                )
                                .child(
                                    Button::new("segment-words")
                                        .icon(IconName::Scissors)
                                        .ghost()
                                        .tooltip("Split into words")
                                        .accessibility_label("Split into words")
                                        .disabled(words.is_none())
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if let Some(text) = &words {
                                                this.cancel_paste(cx);
                                                app::words_from_history(text.clone(), window, cx);
                                            }
                                        })),
                                )
                                .child(
                                    Button::new("clipboard-send-ai")
                                        .icon(IconName::MessageSquare)
                                        .ghost()
                                        .tooltip("Ask AI")
                                        .accessibility_label("Ask AI")
                                        .disabled(text_for_ai.is_none())
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if let Some(text) = &text_for_ai {
                                                this.cancel_paste(cx);
                                                app::dismiss(window, cx, true);
                                                app::open_ai(Some(text.clone()), cx);
                                            }
                                        })),
                                )
                                .child(
                                    Button::new("clipboard-send-translate")
                                        .icon(IconName::Languages)
                                        .ghost()
                                        .tooltip("Translate")
                                        .accessibility_label("Translate")
                                        .disabled(text_for_translate.is_none())
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if let Some(text) = &text_for_translate {
                                                this.cancel_paste(cx);
                                                app::dismiss(window, cx, true);
                                                app::open_translation(Some(text.clone()), cx);
                                            }
                                        })),
                                )
                                .child(
                                    Button::new("clipboard-send-launcher")
                                        .icon(IconName::Search)
                                        .ghost()
                                        .tooltip("Send to Launcher")
                                        .accessibility_label("Send to Launcher")
                                        .disabled(
                                            text_for_launcher.is_none() && selected_files.is_none(),
                                        )
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.cancel_paste(cx);
                                            app::dismiss(window, cx, false);
                                            if let Some(paths) = &selected_files {
                                                app::launcher_files(paths.clone(), cx);
                                            } else if let Some(text) = &text_for_launcher {
                                                app::launcher_text(text.clone(), cx);
                                            }
                                        })),
                                )
                                .child(
                                    Button::new("ocr-image")
                                        .icon(IconName::FileText)
                                        .ghost()
                                        .tooltip("Recognize text in clipboard image")
                                        .accessibility_label("Recognize text in clipboard image")
                                        .disabled(image_for_ocr.is_none())
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if let Some(path) = &image_for_ocr {
                                                this.cancel_paste(cx);
                                                app::recognize_clipboard_image(
                                                    path.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }
                                        })),
                                )
                                .child(
                                    Button::new("edit-text")
                                        .icon(IconName::FilePen)
                                        .ghost()
                                        .tooltip("Edit text")
                                        .accessibility_label("Edit text")
                                        .disabled(editable.is_none())
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if let Some((id, original, draft)) = &editable {
                                                this.cancel_paste(cx);
                                                this.text_editor.update(cx, |editor, cx| {
                                                    editor.set_value(
                                                        draft.as_ref().unwrap_or(original).clone(),
                                                        window,
                                                        cx,
                                                    );
                                                    editor.focus(window, cx);
                                                });
                                                this.editing_text = Some((*id, original.clone()));
                                                this.error = None;
                                                cx.notify();
                                            }
                                        })),
                                )
                                .child(
                                    Button::new("export-entry")
                                        .icon(IconName::Download)
                                        .ghost()
                                        .tooltip("Export entry")
                                        .accessibility_label("Export entry")
                                        .disabled(
                                            exportable.is_none()
                                                || self.exporting
                                                || self.importing_gallery,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some((id, name)) = exportable {
                                                this.cancel_paste(cx);
                                                let pick = cx
                                                    .prompt_for_new_path(Path::new(""), Some(name));
                                                this.exporting = true;
                                                cx.spawn(async move |view, cx| {
                                                    let selection = pick
                                                        .await
                                                        .map_err(|error| error.to_string())
                                                        .and_then(|result| {
                                                            result
                                                                .map_err(|error| error.to_string())
                                                        });
                                                    let _ = view.update(cx, |view, cx| {
                                                        match selection {
                                                            Ok(Some(path)) => {
                                                                if let Err(error) =
                                                                    view.commands.try_send(
                                                                        Command::Export(id, path),
                                                                    )
                                                                {
                                                                    view.exporting = false;
                                                                    view.error =
                                                                        Some(error.to_string());
                                                                }
                                                            }
                                                            Ok(None) => view.exporting = false,
                                                            Err(error) => {
                                                                view.exporting = false;
                                                                view.error = Some(error);
                                                            }
                                                        }
                                                        cx.notify();
                                                    });
                                                })
                                                .detach();
                                                cx.notify();
                                            }
                                        })),
                                )
                                .child(
                                    Button::new("details")
                                        .icon(IconName::Pencil)
                                        .ghost()
                                        .accessibility_label("Edit details")
                                        .tooltip("Edit details")
                                        .disabled(metadata.is_none())
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if let Some((id, details)) = &metadata {
                                                this.open_details(*id, details, window, cx);
                                            }
                                        })),
                                )
                                .child(
                                    Button::new("delete")
                                        .icon(IconName::Trash)
                                        .ghost()
                                        .accessibility_label(delete_label)
                                        .tooltip(delete_label)
                                        .disabled(entry.is_none())
                                        .on_click(move |_, _, _| {
                                            if let Some((id, _)) = entry {
                                                let _ = remove.try_send(Command::Remove(id));
                                            }
                                        }),
                                ),
                        ),
                )
            })
            .child(
                div()
                    .id("history-list")
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .px(px(8.))
                    .child(List::new(&self.entries).scrollbar_visible(false)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .px(px(16.))
                    .py(px(5.))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .when(entry.is_some(), |bar| {
                                bar.child("Enter  Paste").child("Shift+Enter  Plain text")
                            })
                            .child("Esc  Back"),
                    )
                    .child(
                        Button::new("clipboard-actions")
                            .icon(IconName::Ellipsis)
                            .ghost()
                            .small()
                            .tooltip("Clipboard actions")
                            .accessibility_label("Clipboard actions")
                            .toggled(show_actions)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.actions_open = !view.actions_open;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("close")
                            .icon(IconName::X)
                            .ghost()
                            .small()
                            .tooltip("Close")
                            .accessibility_label("Close")
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.cancel_paste(cx);
                                if probe {
                                    app::close_probe(window, cx);
                                } else {
                                    app::dismiss(window, cx, true);
                                }
                            })),
                    ),
            )
            .when_some(
                self.error
                    .clone()
                    .or_else(|| list.delegate().paste_error.clone()),
                |panel, error| panel.child(div().text_sm().child(error)),
            )
            .when_some(self.gallery_status.clone(), |panel, status| {
                panel.child(div().text_sm().child(status))
            })
            .when_some(self.win_v_error.clone(), |panel, error| {
                panel.child(div().text_sm().child(error))
            })
    }
}
