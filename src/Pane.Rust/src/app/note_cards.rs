use super::{Mode, WindowHost};
use crate::{
    clipboard,
    notes::Note,
    notes_panel::{CardNote, Command},
    platform,
    screenshots::PinBounds,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable;
use gpui_kit::component::{
    button::{Button, ButtonVariants},
    input::{InputEvent, Textarea, TextareaState},
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::{
    collections::HashMap,
    sync::{Arc, atomic::AtomicI64},
    time::Instant,
};

struct Entry {
    handle: AnyWindowHandle,
    view: WeakEntity<Card>,
    editor: Entity<TextareaState>,
    editing: bool,
}

struct Cards(HashMap<i64, Entry>);
impl Global for Cards {}

pub(super) fn install(cx: &mut App) {
    cx.set_global(Cards(HashMap::new()));
    cx.on_window_closed(|cx, window| {
        cx.global_mut::<Cards>()
            .0
            .retain(|_, card| card.handle.window_id() != window);
    })
    .detach();
}

pub(crate) fn editor(id: i64, cx: &App) -> Option<Entity<TextareaState>> {
    cx.global::<Cards>()
        .0
        .get(&id)
        .map(|entry| entry.editor.clone())
}

pub(crate) fn editing(id: i64, cx: &App) -> bool {
    cx.global::<Cards>()
        .0
        .get(&id)
        .is_some_and(|card| card.editing)
}

pub(crate) fn edit_in_manager(id: i64, cx: &mut App) {
    let card = cx
        .global::<Cards>()
        .0
        .get(&id)
        .map(|entry| entry.view.clone());
    if let Some(card) = card {
        let _ = card.update(cx, |card, cx| card.end_edit(cx));
    }
}

pub(crate) fn close(id: i64, cx: &mut App) {
    if let Some(entry) = cx.global_mut::<Cards>().0.remove(&id) {
        let _ = entry
            .handle
            .update(cx, |_, window, _| window.remove_window());
    }
    if id > 0 {
        super::desktop_cards_view::remove_card(
            &crate::desktop_cards::CardKind::Note { id }.key(),
            cx,
        );
    }
}

pub(super) fn unpin(id: i64, cx: &mut App) -> Result<(), String> {
    let card = cx
        .global::<Cards>()
        .0
        .get(&id)
        .ok_or("The note card is unavailable")?
        .view
        .clone();
    card.update(cx, |card, cx| card.unpin(cx))
        .map_err(|error| error.to_string())
}

pub(super) fn new_draft(
    commands: async_channel::Sender<Command>,
    cx: &mut App,
) -> Result<(), String> {
    // Negative keys identify unpersisted cards within this process.
    let id = cx
        .global::<Cards>()
        .0
        .keys()
        .copied()
        .filter(|id| *id < 0)
        .min()
        .unwrap_or(0)
        - 1;
    display(
        Note {
            id,
            draft: Default::default(),
        },
        None,
        None,
        commands,
        cx,
    )
}

pub(super) fn focus(id: i64, cx: &mut App) -> bool {
    cx.global::<Cards>()
        .0
        .get(&id)
        .map(|entry| entry.handle)
        .is_some_and(|handle| {
            handle
                .update(cx, |_, window, cx| {
                    if super::desktop_cards_view::cards_hidden(cx) {
                        cx.defer(super::desktop_cards_view::toggle_cards);
                    }
                    platform::show(window, true);
                })
                .is_ok()
        })
}

pub(crate) fn display(
    note: Note,
    shared: Option<Entity<TextareaState>>,
    bounds: Option<PinBounds>,
    commands: async_channel::Sender<Command>,
    cx: &mut App,
) -> Result<(), String> {
    if let Some(entry) = cx.global::<Cards>().0.get(&note.id) {
        return entry
            .handle
            .update(cx, |_, window, cx| {
                super::desktop_cards_view::show_card(window, cx)
            })
            .map_err(|error| error.to_string());
    }
    let id = note.id;
    let options = WindowOptions {
        kind: WindowKind::PopUp,
        titlebar: None,
        show: false,
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(315.), px(255.)),
            cx,
        ))),
        window_background: WindowBackgroundAppearance::Blurred,
        ..Default::default()
    };
    let (handle, view) = WindowHost::open(options, Mode::Card, cx, |window, cx| {
        window.set_window_title("spark233 Note Card");
        cx.new(|cx| {
            let body = shared.unwrap_or_else(|| {
                cx.new(|cx| {
                    let mut editor =
                        TextareaState::new(window, cx).placeholder(crate::i18n::tr("便签", "Note"));
                    editor.set_value(note.draft.body.clone(), window, cx);
                    editor
                })
            });
            let changed = cx.subscribe(&body, |card: &mut Card, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) && editing(card.id, cx) {
                    card.schedule(cx);
                }
            });
            let observe = cx.observe(&body, |_, _, cx| cx.notify());
            Card {
                id,
                draft_id: (id < 0).then(|| Arc::new(AtomicI64::new(0))),
                bounds: None,
                title: if id < 0 {
                    crate::i18n::tr("新建便签", "New note").into()
                } else {
                    note.draft.title
                },
                last_body: note.draft.body,
                pending_body: None,
                closing: false,
                body,
                commands,
                delay: None,
                last_checkpoint: None,
                error: None,
                _changed: changed,
                _observe: observe,
                bounds_listener: None,
            }
        })
    })?;
    let editor = view.read(cx).body.clone();
    let close_card = view.downgrade();
    let placed = handle.update(cx, |_, window, cx| {
        window.on_window_should_close(cx, move |_, cx| {
            let _ = close_card.update(cx, |card, cx| card.unpin(cx));
            false
        });
        let bounds = match bounds {
            Some(bounds) => platform::recover_pin_bounds(bounds)?,
            None => platform::pin_bounds(window)?,
        };
        platform::set_pin_bounds(
            window,
            bounds,
            super::desktop_cards_view::cards_topmost(bounds, cx),
        )?;
        view.update(cx, |card, cx| {
            card.layout(Some(bounds), window, cx);
            card.bounds_listener =
                Some(cx.observe_window_bounds(
                    window,
                    |card, window, cx| match platform::pin_bounds(window) {
                        Ok(bounds) => card.layout(Some(bounds), window, cx),
                        Err(error) => {
                            card.error = Some(error.to_string());
                            cx.notify();
                        }
                    },
                ));
        });
        super::desktop_cards_view::show_card(window, cx);
        Ok::<_, std::io::Error>(())
    });
    if let Err(error) = placed
        .map_err(|error| error.to_string())
        .and_then(|result| result.map_err(|error| error.to_string()))
    {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
        return Err(error);
    }
    cx.global_mut::<Cards>().0.insert(
        id,
        Entry {
            handle,
            view: view.downgrade(),
            editor,
            editing: id < 0,
        },
    );
    if id < 0 {
        if super::desktop_cards_view::cards_hidden(cx) {
            super::desktop_cards_view::toggle_cards(cx);
        }
        handle
            .update(cx, |_, window, cx| {
                platform::show(window, true);
                view.read(cx)
                    .body
                    .clone()
                    .update(cx, |body, cx| body.focus(window, cx));
            })
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

type SaveTask = Task<clipboard::Result<Option<i64>>>;

pub(crate) async fn flush_for_quit(cards: Vec<SaveTask>) -> clipboard::Result<()> {
    for save in cards {
        save.await?;
    }
    Ok(())
}

pub(crate) fn drafts(cx: &mut App) -> Vec<SaveTask> {
    let cards: Vec<_> = cx
        .global::<Cards>()
        .0
        .values()
        .map(|entry| (entry.editing, entry.view.clone()))
        .collect();
    cards
        .into_iter()
        .filter_map(|(editing, view)| {
            view.update(cx, |card, cx| {
                (editing || card.pending_body.is_some()).then(|| card.save(true, cx))
            })
            .ok()
            .flatten()
        })
        .collect()
}

struct Card {
    id: i64,
    draft_id: Option<Arc<AtomicI64>>,
    bounds: Option<PinBounds>,
    title: String,
    body: Entity<TextareaState>,
    last_body: String,
    pending_body: Option<String>,
    closing: bool,
    commands: async_channel::Sender<Command>,
    delay: Option<Task<()>>,
    last_checkpoint: Option<Instant>,
    error: Option<String>,
    _changed: Subscription,
    _observe: Subscription,
    bounds_listener: Option<Subscription>,
}

impl Card {
    fn schedule(&mut self, cx: &mut Context<Self>) {
        let delay = cx
            .background_executor()
            .timer(crate::notes_panel::AUTOSAVE_DELAY);
        self.delay = Some(cx.spawn(async move |view, cx| {
            delay.await;
            let _ = view.update(cx, |view, cx| view.save(false, cx).detach());
        }));
    }

    fn save(&mut self, explicit: bool, cx: &mut Context<Self>) -> SaveTask {
        self.delay = None;
        let body = self.body.read(cx).value().to_string();
        if !explicit
            && body
                == self
                    .pending_body
                    .as_ref()
                    .unwrap_or(&self.last_body)
                    .as_str()
        {
            return Task::ready(Ok((self.id > 0).then_some(self.id)));
        }
        let checkpoint = explicit
            || self
                .last_checkpoint
                .is_none_or(|at| at.elapsed() >= crate::notes_panel::HISTORY_INTERVAL);
        let Some(handle) = cx
            .global::<Cards>()
            .0
            .get(&self.id)
            .map(|entry| entry.handle)
        else {
            return Task::ready(Err(std::io::Error::other("Note card is closed").into()));
        };
        let (send, receive) = async_channel::bounded(1);
        let note = match &self.draft_id {
            Some(saved) => CardNote::Draft(
                saved.clone(),
                self.bounds.expect("card is placed before editing"),
            ),
            None => CardNote::Saved(self.id),
        };
        if let Err(error) =
            self.commands
                .try_send(Command::CardBody(note, body.clone(), checkpoint, send))
        {
            self.error = Some(error.to_string());
            cx.notify();
            return Task::ready(Err(std::io::Error::other(error.to_string()).into()));
        }
        self.pending_body = Some(body.clone());
        cx.spawn(async move |view, cx| {
            let result: clipboard::Result<Option<i64>> = receive
                .recv()
                .await
                .map_err(Into::into)
                .and_then(|reply| reply);
            let _ = handle.update(cx, |_, window, cx| {
                let _ = view.update(cx, |view, cx| {
                    if let Ok(Some(id)) = &result
                        && view.id < 0
                    {
                        let cards = &mut cx.global_mut::<Cards>().0;
                        if let Some(entry) = cards.remove(&view.id) {
                            cards.insert(*id, entry);
                        }
                        view.id = *id;
                        view.draft_id = None;
                        view.title.clear();
                        view.layout(view.bounds, window, cx);
                    }
                    if view.pending_body.as_ref() == Some(&body) {
                        view.pending_body = None;
                        view.error = match &result {
                            Ok(_) => {
                                view.last_body = body;
                                if checkpoint {
                                    view.last_checkpoint = Some(Instant::now());
                                }
                                None
                            }
                            Err(error) => Some(error.to_string()),
                        };
                    }
                    cx.notify();
                });
            });
            result
        })
    }

    fn end_edit(&mut self, cx: &mut Context<Self>) {
        if editing(self.id, cx) {
            self.save(true, cx).detach();
            if let Some(card) = cx.global_mut::<Cards>().0.get_mut(&self.id) {
                card.editing = false;
            }
            self.body.update(cx, |_, cx| cx.notify());
        }
        cx.notify();
    }

    fn layout(&mut self, bounds: Option<PinBounds>, window: &Window, cx: &mut Context<Self>) {
        self.bounds = bounds;
        if self.draft_id.is_some() || self.closing {
            return;
        }
        if let Some(bounds) = bounds {
            let title = if self.title.is_empty() {
                crate::i18n::tr_format!("便签 #{}", "Note #{}", self.id)
            } else {
                self.title.clone()
            };
            super::desktop_cards_view::record_card(
                crate::desktop_cards::CardKind::Note { id: self.id },
                title,
                bounds,
                window,
                cx,
            );
        }
        if let Err(error) = self.commands.try_send(Command::CardLayout(self.id, bounds)) {
            self.error = Some(error.to_string());
            cx.notify();
        }
    }

    fn unpin(&mut self, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        self.closing = true;
        self.delay = None;
        let commands = self.commands.clone();
        let id = self.id;
        let save = if editing(id, cx) || self.pending_body.is_some() {
            Some(self.save(true, cx))
        } else {
            None
        };
        cx.spawn(async move |view, cx| {
            let result = async {
                let saved = match save {
                    Some(save) => save.await?,
                    None => (id > 0).then_some(id),
                };
                if let Some(saved) = saved {
                    let (reply, receive) = async_channel::bounded(1);
                    commands.send(Command::UnpinCard(saved, reply)).await?;
                    receive.recv().await??;
                }
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(saved.unwrap_or(id))
            }
            .await;
            let _ = view.update(cx, |view, cx| match result {
                Ok(id) => cx.defer(move |cx| close(id, cx)),
                Err(error) => {
                    view.closing = false;
                    view.error = Some(error.to_string());
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for Card {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editing = editing(self.id, cx);
        div()
            .size_full()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.start_window_move()
                            })
                            .child(self.title.clone()),
                    )
                    .child(
                        Button::new("edit-desktop-note")
                            .icon(if editing {
                                IconName::Check
                            } else {
                                IconName::Pencil
                            })
                            .ghost()
                            .tooltip(if editing {
                                crate::i18n::tr("完成编辑", "Finish editing")
                            } else {
                                crate::i18n::tr("编辑便签", "Edit note")
                            })
                            .accessibility_label(if editing {
                                crate::i18n::tr("完成编辑", "Finish editing")
                            } else {
                                crate::i18n::tr("编辑便签", "Edit note")
                            })
                            .on_click(cx.listener(move |card, _, window, cx| {
                                if editing {
                                    card.end_edit(cx);
                                } else {
                                    if let Some(entry) =
                                        cx.global_mut::<Cards>().0.get_mut(&card.id)
                                    {
                                        entry.editing = true;
                                    }
                                    platform::show(window, true);
                                    card.body.update(cx, |body, cx| {
                                        body.focus(window, cx);
                                        cx.notify();
                                    });
                                    cx.notify();
                                }
                                card.schedule(cx);
                            })),
                    )
                    .child(
                        Button::new("fold-desktop-note")
                            .icon(IconName::ChevronRight)
                            .ghost()
                            .disabled(self.draft_id.is_some() || self.closing)
                            .tooltip(crate::i18n::tr("折叠为边缘胶囊", "Fold to edge capsule"))
                            .accessibility_label(crate::i18n::tr(
                                "折叠为边缘胶囊",
                                "Fold to edge capsule",
                            ))
                            .on_click(cx.listener(|card, _, _, cx| {
                                let id = card.id;
                                card.unpin(cx);
                                super::note_capsules::fold_note(id, cx);
                            })),
                    )
                    .child(
                        Button::new("unpin-desktop-note")
                            .icon(IconName::X)
                            .ghost()
                            .tooltip(crate::i18n::tr("取消固定便签", "Unpin note"))
                            .accessibility_label(crate::i18n::tr("取消固定便签", "Unpin note"))
                            .on_click(cx.listener(|card, _, _, cx| card.unpin(cx))),
                    ),
            )
            .child(
                div()
                    .id("desktop-note-body")
                    .flex_1()
                    .min_h_0()
                    .when(editing, |element| {
                        element.child(Textarea::new(&self.body).size_full().readonly(self.closing))
                    })
                    .when(!editing, |element| {
                        element
                            .overflow_y_scroll()
                            .child(self.body.read(cx).value())
                    }),
            )
            .when_some(self.error.clone(), |element, error| {
                element.child(div().text_sm().child(error))
            })
    }
}
