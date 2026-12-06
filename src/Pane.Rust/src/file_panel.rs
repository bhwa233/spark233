use crate::{app, files, folder_jump, platform};
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable;
use gpui_kit::base::actions::Confirm;
use gpui_kit::component::IndexPath;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::list::{List, ListDelegate, ListItem, ListState};
use gpui_kit::component::menu::DropdownMenu;
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::sync::Arc;

actions!(pane, [DialogShiftEnter]);

#[derive(Action, Clone, PartialEq, Eq)]
#[action(namespace = pane, no_json)]
struct SetFileCategory(files::Category);

#[derive(Clone)]
pub struct DialogTarget(pub Arc<folder_jump::Native>, pub folder_jump::Dialog);

#[derive(Default)]
struct Results {
    query: String,
    category: files::Category,
    modified: bool,
    offset: i32,
    total: i32,
    entries: Vec<files::Hit>,
    error: Option<String>,
    selected: Option<IndexPath>,
    dialog: Option<DialogTarget>,
}

impl ListDelegate for Results {
    type Item = ListItem;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.entries.len()
    }

    fn render_item(
        &mut self,
        index: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let hit = self.entries.get(index.row)?;
        let name = hit.name.to_string_lossy().into_owned();
        let list = cx.weak_entity();
        let icon = if hit.folder {
            IconName::FolderOpen
        } else {
            IconName::FileText
        };
        Some(
            ListItem::new(("file-hit", index.row))
                .role(Role::Group)
                .accessibility_label(name.clone())
                .on_drag(hit.path.clone(), move |file, _, window, cx| {
                    let file = file.clone();
                    let list = list.clone();
                    let handle = window.window_handle();
                    cx.spawn(async move |cx| {
                        let Ok(owner) = cx.update(|cx| {
                            handle.update(cx, |_, window, cx| {
                                cx.stop_active_drag(window);
                                platform::hwnd(window) as usize
                            })
                        }) else {
                            return;
                        };
                        // Shell pumps window messages during the drag. Release the App borrow first.
                        if let Err(error) = platform::drag_file(owner, &file) {
                            let _ = list.update(cx, |list, cx| {
                                list.delegate_mut().error = Some(error.to_string());
                                cx.notify();
                            });
                        }
                    })
                    .detach();
                    cx.new(|_| Empty)
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(gpui_kit::component::Icon::new(icon))
                        .child(div().truncate().child(name)),
                ),
        )
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> impl IntoElement {
        let status = if self.query.is_empty() {
            "Search files"
        } else {
            "No files found"
        };
        div()
            .id("file-search-empty")
            .when(self.error.is_none(), |pane| {
                pane.role(Role::Status)
                    .aria_label(status)
                    .text_sm()
                    .px_3()
                    .py_2()
                    .child(status)
            })
    }

    fn perform_search(
        &mut self,
        query: &str,
        window: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        if self.query != query {
            self.query = query.to_owned();
            self.offset = 0;
        }
        self.error = None;
        self.entries.clear();
        self.total = 0;
        cx.notify();
        if query.is_empty() {
            return Task::ready(());
        }
        let (search, cancel) = match files::Search::new() {
            Ok(handles) => handles,
            Err(error) => {
                self.error = Some(error.to_string());
                return Task::ready(());
            }
        };
        let mut query = query.to_owned();
        let (mut category, modified, offset) = (self.category, self.modified, self.offset);
        if let Some(DialogTarget(_, dialog)) = &self.dialog {
            if dialog.folders_only {
                category = files::Category::Folders;
            } else if let Some(extensions) = &dialog.extensions {
                query = format!("<{query}> <folder:|<file: ext:{}>>", extensions.join(";"));
            }
        }
        let job =
            cx.background_spawn(async move { search.page(&query, category, modified, offset) });
        cx.spawn_in(window, async move |list, cx| {
            let _cancel = cancel;
            let result = job.await;
            let _ = cx.update(|window, cx| {
                let _ = list.update(cx, |list, cx| {
                    let delegate = list.delegate_mut();
                    match result {
                        Ok(page) => {
                            delegate.total = page.total;
                            delegate.entries = page.hits;
                        }
                        Err(error) => delegate.error = Some(error.to_string()),
                    }
                    let first = (!delegate.entries.is_empty()).then_some(IndexPath::default());
                    list.set_selected_index(first, window, cx);
                    cx.notify();
                });
            });
        })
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
        self.activate(secondary, false, window, cx);
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        self.dismiss(window, cx);
    }
}

impl Results {
    fn dismiss(&self, window: &Window, cx: &mut App) {
        if let Some(DialogTarget(_, dialog)) = &self.dialog {
            platform::restore_foreground(window, dialog.window as _);
        }
        app::dismiss(window, cx, true);
    }

    fn activate(
        &mut self,
        secondary: bool,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) {
        if let Some(hit) = self.selected.and_then(|index| self.entries.get(index.row)) {
            if let Some(DialogTarget(native, dialog)) = self.dialog.clone() {
                let path = hit.path.clone();
                let folder = hit.folder;
                if dialog.save && shift && !secondary && !folder {
                    return;
                }
                let open = !secondary && app::dialog_search_opens_files(shift, cx);
                self.dismiss(window, cx);
                let job = cx.background_spawn(async move {
                    native.navigate(&dialog, &path, folder, open, secondary)
                });
                cx.spawn_in(window, async move |list, cx| {
                    if let Err(error) = job.await {
                        let _ = cx.update(|window, cx| {
                            let _ = list.update(cx, |list, cx| {
                                list.delegate_mut().error = Some(error.to_string());
                                app::show_files_error(window, cx);
                                cx.notify();
                            });
                        });
                    }
                })
                .detach();
                return;
            }
            match platform::open(window, &hit.path) {
                Ok(()) => app::dismiss(window, cx, false),
                Err(error) => {
                    self.error = Some(error.to_string());
                    cx.notify();
                }
            }
        }
    }
}

pub struct FilePanel {
    list: Entity<ListState<Results>>,
    category_focus: FocusHandle,
    _subscription: Subscription,
}

impl FilePanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let list = cx.new(|cx| ListState::new(Results::default(), window, cx).searchable(true));
        let subscription = cx.observe(&list, |_, _, cx| cx.notify());
        Self {
            list,
            category_focus: cx.focus_handle(),
            _subscription: subscription,
        }
    }

    pub fn search(
        &mut self,
        query: &str,
        dialog: Option<DialogTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.list.update(cx, |list, cx| {
            list.delegate_mut().offset = 0;
            list.delegate_mut().dialog = dialog;
            list.set_query(query, window, cx);
            list.focus(window, cx);
        });
    }
}

impl Render for FilePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let results = self.list.read(cx).delegate();
        let active = results
            .selected
            .and_then(|index| results.entries.get(index.row));
        let category = results.category;
        let offset = results.offset;
        let total = results.total;
        let sort_order = if results.modified { "Modified" } else { "Name" };
        let list = self.list.downgrade();
        let category_focus = self.category_focus.clone();
        let change_sort = list.clone();
        let error = results.error.clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .on_action(cx.listener(|view, action: &SetFileCategory, window, cx| {
                view.list.update(cx, |list, cx| {
                    let selected = list.delegate_mut();
                    selected.category = action.0;
                    selected.offset = 0;
                    let query = selected.query.clone();
                    list.set_query(&query, window, cx);
                });
            }))
            .when(results.dialog.is_some(), |panel| {
                panel.key_context("PaneDialogFiles").on_action(cx.listener(
                    |view, _: &DialogShiftEnter, window, cx| {
                        view.list.update(cx, |list, cx| {
                            let index = list.selected_index();
                            let results = list.delegate_mut();
                            results.selected = index;
                            results.activate(false, true, window, cx);
                        });
                    },
                ))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(if results.dialog.is_some() {
                        "Choose a file"
                    } else {
                        "Files"
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new("file-filter")
                                    .label(category.name())
                                    .ghost()
                                    .track_focus(&self.category_focus)
                                    .accessibility_label(format!(
                                        "File category: {}",
                                        category.name()
                                    ))
                                    .on_click(move |event, window, cx| {
                                        // The popover already toggles on pointer press.
                                        if matches!(event, ClickEvent::Keyboard(_)) {
                                            category_focus.focus(window, cx);
                                            category_focus.dispatch_action(
                                                &Confirm { secondary: false },
                                                window,
                                                cx,
                                            );
                                        }
                                    })
                                    .dropdown_menu(move |menu, _, _| {
                                        files::Category::OPTIONS.into_iter().fold(
                                            menu,
                                            |menu, option| {
                                                menu.menu_with_check(
                                                    option.name(),
                                                    option == category,
                                                    Box::new(SetFileCategory(option)),
                                                )
                                            },
                                        )
                                    }),
                            )
                            .child(
                                Button::new("file-sort")
                                    .label(sort_order)
                                    .ghost()
                                    .tooltip("Switch sort order")
                                    .accessibility_label(format!("Sort order: {sort_order}"))
                                    .on_click(move |_, window, cx| {
                                        let _ = change_sort.update(cx, |list, cx| {
                                            let selected = list.delegate_mut();
                                            selected.modified = !selected.modified;
                                            selected.offset = 0;
                                            let query = selected.query.clone();
                                            list.set_query(&query, window, cx);
                                        });
                                    }),
                            )
                            .child(
                                Button::new("close-files")
                                    .icon(IconName::X)
                                    .ghost()
                                    .tooltip("Close")
                                    .accessibility_label("Close")
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.list.update(cx, |list, cx| {
                                            list.delegate().dismiss(window, cx);
                                        });
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap_3()
                    .child(
                        div()
                            .w_1_2()
                            .min_h_0()
                            .child(List::new(&self.list).search_placeholder("Search files")),
                    )
                    .when_some(active, |main, hit| {
                        let path = hit.path.clone();
                        main.child(
                            div()
                                .id("file-search-preview")
                                .role(Role::Group)
                                .aria_label(format!("Selected path: {}", path.display()))
                                .w_1_2()
                                .min_w_0()
                                .min_h_0()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .truncate()
                                        .child(hit.name.to_string_lossy().into_owned()),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .truncate()
                                        .child(path.to_string_lossy().into_owned()),
                                )
                                .when_some(hit.bytes, |preview, bytes| {
                                    preview.child(div().text_sm().child(format!("{bytes} bytes")))
                                })
                                .when_some(hit.modified, |preview, date| {
                                    preview.child(
                                        div().text_sm().child(
                                            date.with_timezone(&chrono::Local)
                                                .format("%Y-%m-%d %H:%M")
                                                .to_string(),
                                        ),
                                    )
                                })
                                .when(
                                    path.extension().is_some_and(|ext| {
                                        ["png", "jpg", "jpeg", "bmp", "gif", "webp", "tiff"]
                                            .iter()
                                            .any(|format| ext.eq_ignore_ascii_case(format))
                                    }),
                                    |preview| {
                                        preview.child(
                                            img(path)
                                                .flex_1()
                                                .min_h_0()
                                                .w_full()
                                                .object_fit(ObjectFit::Contain),
                                        )
                                    },
                                ),
                        )
                    }),
            )
            .when(total > files::PAGE_SIZE, |panel| {
                panel.child(
                    div().flex().items_center().justify_end().gap_2().children(
                        [
                            (-files::PAGE_SIZE, "Previous", offset == 0),
                            (files::PAGE_SIZE, "Next", offset + files::PAGE_SIZE >= total),
                        ]
                        .into_iter()
                        .map(|(delta, label, disabled)| {
                            let list = list.clone();
                            Button::new(label)
                                .label(label)
                                .ghost()
                                .disabled(disabled)
                                .on_click(move |_, window, cx| {
                                    let _ = list.update(cx, |list, cx| {
                                        let selected = list.delegate_mut();
                                        selected.offset += delta;
                                        let query = selected.query.clone();
                                        list.set_query(&query, window, cx);
                                    });
                                })
                        }),
                    ),
                )
            })
            .when_some(error, |panel, error| {
                panel.child(
                    div()
                        .id("file-search-error")
                        .role(Role::Status)
                        .aria_label(error.clone())
                        .text_sm()
                        .child(error),
                )
            })
    }
}
