use crate::{
    app, clipboard, ocr, ocr_history, ocr_preview::OcrPreview, platform, screenshots, storage,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

enum HistoryAction {
    List,
    Archive(Arc<ocr::Recognition>),
    Open(i64),
    Revise(i64, String, String),
    Delete(i64),
}

enum HistoryUpdate {
    List(Vec<ocr_history::Entry>),
    Saved(ocr_history::Saved),
}

pub struct ScreenshotPanel {
    history: Vec<screenshots::Image>,
    capture: Option<Task<()>>,
    cancel_capture: Option<Arc<AtomicBool>>,
    pin_watcher: Option<Task<()>>,
    load: Option<Task<()>>,
    operation: Option<Task<()>>,
    selected: usize,
    error: Option<String>,
    recognition: Option<Arc<ocr::Recognition>>,
    recognizing: Option<Task<()>>,
    recognized_text: Entity<TextareaState>,
    ocr_preview: OcrPreview,
    ocr_history: Option<Vec<ocr_history::Entry>>,
    archived: Option<(i64, Vec<String>)>,
    correcting: bool,
}

impl ScreenshotPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            history: Vec::new(),
            capture: None,
            cancel_capture: None,
            pin_watcher: None,
            load: None,
            operation: None,
            selected: 0,
            error: None,
            recognition: None,
            recognizing: None,
            recognized_text: cx.new(|cx| TextareaState::new(window, cx)),
            ocr_preview: OcrPreview::default(),
            ocr_history: None,
            archived: None,
            correcting: false,
        }
    }

    pub fn recognize(&mut self, path: PathBuf, window: &Window, cx: &mut Context<Self>) {
        if self.operation.is_some() || self.capture.is_some() {
            return;
        }
        self.recognition = None;
        self.archived = None;
        self.ocr_history = None;
        self.correcting = false;
        self.ocr_preview = OcrPreview::default();
        self.error = None;
        let job = cx.background_spawn(async move { ocr::from_path(&path).await });
        self.recognizing = Some(cx.spawn_in(window, async move |view, cx| {
            let result = job.await;
            let _ = cx.update(|window, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.recognizing = None;
                    match result {
                        Ok(recognition) => {
                            view.recognized_text.update(cx, |text, cx| {
                                text.set_value(recognition.text(), window, cx);
                            });
                            view.recognition = Some(Arc::new(recognition));
                        }
                        Err(error) => view.error = Some(error.to_string()),
                    }
                    cx.notify();
                });
            });
        }));
        cx.notify();
    }

    fn history_action(&mut self, action: HistoryAction, window: &Window, cx: &mut Context<Self>) {
        self.error = None;
        let job = cx.background_spawn(async move {
            let data = clipboard::data_directory()?;
            match action {
                HistoryAction::List => Ok(HistoryUpdate::List(ocr_history::list(&data)?)),
                HistoryAction::Archive(original) => {
                    let id = ocr_history::archive(&data, &original)?;
                    Ok(HistoryUpdate::Saved(ocr_history::load(&data, id)?))
                }
                HistoryAction::Open(id) => Ok(HistoryUpdate::Saved(ocr_history::load(&data, id)?)),
                HistoryAction::Revise(id, text, original) => {
                    ocr_history::revise(&data, id, &text, &original)?;
                    Ok(HistoryUpdate::Saved(ocr_history::load(&data, id)?))
                }
                HistoryAction::Delete(id) => {
                    ocr_history::remove(&data, id)?;
                    Ok(HistoryUpdate::List(ocr_history::list(&data)?))
                }
            }
        });
        self.operation = Some(cx.spawn_in(window, async move |view, cx| {
            let update: clipboard::Result<HistoryUpdate> = job.await;
            let _ = cx.update(|window, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.operation = None;
                    match update {
                        Ok(HistoryUpdate::List(entries)) => {
                            view.recognition = None;
                            view.archived = None;
                            view.ocr_history = Some(entries);
                        }
                        Ok(HistoryUpdate::Saved(saved)) => {
                            let text = saved
                                .revisions
                                .first()
                                .cloned()
                                .unwrap_or_else(|| saved.original.text());
                            view.recognized_text
                                .update(cx, |editor, cx| editor.set_value(text, window, cx));
                            if view.archived.as_ref().map(|(id, _)| *id) != Some(saved.id) {
                                view.ocr_preview = OcrPreview::default();
                            }
                            view.recognition = Some(Arc::new(saved.original));
                            view.archived = Some((saved.id, saved.revisions));
                            view.correcting = false;
                        }
                        Err(error) => view.error = Some(error.to_string()),
                    }
                    cx.notify();
                });
            });
        }));
        cx.notify();
    }

    fn choose_ocr_file(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.error = None;
        let pick = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open an image for OCR".into()),
        });
        self.operation = Some(cx.spawn_in(window, async move |view, cx| {
            let selection = pick
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| {
                    result
                        .map(|paths| paths.and_then(|paths| paths.into_iter().next()))
                        .map_err(|error| error.to_string())
                });
            let _ = cx.update(|window, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.operation = None;
                    match selection {
                        Ok(Some(path)) => view.recognize(path, window, cx),
                        Ok(None) => {}
                        Err(error) => view.error = Some(error),
                    }
                    cx.notify();
                });
            });
        }));
        cx.notify();
    }

    fn transfer_ocr_backup(&mut self, restore: bool, cx: &mut Context<Self>) {
        self.error = None;
        let open = restore.then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Restore OCR history from a backup".into()),
            })
        });
        let save = (!restore)
            .then(|| cx.prompt_for_new_path(Path::new(""), Some("Pane OCR History.sqlite3")));
        self.operation = Some(cx.spawn(async move |view, cx| {
            let transfer = async {
                let target = if let Some(open) = open {
                    open.await??.and_then(|paths| paths.into_iter().next())
                } else if let Some(save) = save {
                    save.await??
                } else {
                    None
                };
                let Some(target) = target else {
                    return Ok(None);
                };
                cx.background_spawn(async move {
                    let data = clipboard::data_directory()?;
                    if restore {
                        ocr_history::restore(&data, &target)?;
                        Ok(Some(ocr_history::list(&data)?))
                    } else {
                        ocr_history::backup(&data, &target)?;
                        Ok(None)
                    }
                })
                .await
            };
            let result: clipboard::Result<Option<Vec<ocr_history::Entry>>> = transfer.await;
            let _ = view.update(cx, |view, cx| {
                view.operation = None;
                match result {
                    Ok(Some(entries)) => view.ocr_history = Some(entries),
                    Ok(None) => {}
                    Err(error) => view.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn copy(&mut self, path: std::path::PathBuf, window: &Window, cx: &mut Context<Self>) {
        self.error = None;
        let job = cx.background_spawn(async move {
            platform::clipboard::prepare(clipboard::Content::Image(std::fs::read(path)?))
        });
        self.operation = Some(cx.spawn_in(window, async move |view, cx| {
            let result = job.await;
            let _ = cx.update(|window, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.error = result
                        .and_then(|image| platform::clipboard::write(window, image))
                        .err()
                        .map(|error| error.to_string());
                    view.operation = None;
                    cx.notify();
                });
            });
        }));
        cx.notify();
    }

    fn save(&mut self, source: std::path::PathBuf, cx: &mut Context<Self>) {
        self.error = None;
        let pick = cx.prompt_for_new_path(Path::new(""), Some("Screenshot.png"));
        self.operation = Some(cx.spawn(async move |view, cx| {
            let result = async {
                if let Some(target) = pick
                    .await
                    .map_err(|error| error.to_string())?
                    .map_err(|error| error.to_string())?
                {
                    if !target
                        .extension()
                        .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
                    {
                        return Err("Use a .png file name".to_owned());
                    }
                    cx.background_spawn(async move {
                        storage::write_atomic(&target, &std::fs::read(source)?)
                    })
                    .await
                    .map_err(|error| error.to_string())?;
                }
                Ok::<_, String>(())
            }
            .await;
            let _ = view.update(cx, |view, cx| {
                view.error = result.err();
                view.operation = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn remove(&mut self, id: String, cx: &mut Context<Self>) {
        self.error = None;
        let removed = id.clone();
        let job = cx.background_spawn(async move {
            screenshots::remove(&clipboard::data_directory()?, &removed)
        });
        self.operation = Some(cx.spawn(async move |view, cx| {
            let result = job.await;
            let _ = view.update(cx, |view, cx| {
                match result {
                    Ok(()) => app::screenshot_cards::close(&id, cx),
                    Err(error) => view.error = Some(error.to_string()),
                }
                view.operation = None;
                view.reload(cx);
            });
        }));
        cx.notify();
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let job =
            cx.background_spawn(async { screenshots::history(&clipboard::data_directory()?) });
        self.load = Some(cx.spawn(async move |view, cx| {
            let result = job.await;
            let _ = view.update(cx, |view, cx| {
                match result {
                    Ok(history) => {
                        view.history = history;
                        view.selected = 0;
                    }
                    Err(error) => view.error = Some(error.to_string()),
                }
                view.load = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn capture(&mut self, editing: Option<String>, window: &Window, cx: &mut Context<Self>) {
        if self.capture.is_some() || self.recognizing.is_some() || self.operation.is_some() {
            return;
        }
        let (offers, requests) = async_channel::bounded(1);
        let timer = cx.background_executor().clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel_capture = Some(cancel.clone());
        let job = cx.background_spawn(async move {
            screenshots::Session::start(clipboard::data_directory()?, editing)?
                .finish(timer, offers, cancel)
                .await
        });
        self.error = None;
        self.pin_watcher = Some(cx.spawn(async move |view, cx| {
            while let Ok(request) = requests.recv().await {
                let _ = view.update(cx, |view, cx| match request {
                    screenshots::PinOffer::Show(image, bounds, response) => {
                        let result = app::screenshot_cards::show(image, bounds, cx);
                        let _ = response.try_send(result);
                    }
                    screenshots::PinOffer::Close(id) => app::screenshot_cards::close(&id, cx),
                    screenshots::PinOffer::Rejected(error) => {
                        view.error = Some(error);
                        cx.notify();
                    }
                });
            }
        }));
        self.capture = Some(cx.spawn_in(window, async move |view, cx| {
            let result = job.await;
            let _ = cx.update(|window, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.capture = None;
                    view.cancel_capture = None;
                    view.pin_watcher = None;
                    match result {
                        Ok(Some(capture)) => {
                            let image = capture.image;
                            if let Some(index) =
                                view.history.iter().position(|entry| entry.id == image.id)
                            {
                                view.history[index] = image.clone();
                                view.selected = index;
                            } else {
                                view.history.insert(0, image.clone());
                                view.selected = 0;
                            }
                            if image.editable {
                                app::screenshot_cards::update(&image, cx);
                            } else {
                                app::show_screenshot_window(window, cx);
                            }
                            if capture.recognize {
                                view.recognize(image.path, window, cx);
                            }
                            let cleanup = cx.background_spawn(async {
                                screenshots::trim_unpinned(&clipboard::data_directory()?)
                            });
                            cx.spawn(async move |view, cx| {
                                let result = cleanup.await;
                                let _ = view.update(cx, |view, cx| {
                                    if let Err(error) = result {
                                        view.error = Some(error.to_string());
                                    }
                                    view.reload(cx);
                                });
                            })
                            .detach();
                            cx.notify();
                            return;
                        }
                        Ok(None) => {}
                        Err(error) => view.error = Some(error.to_string()),
                    }
                    app::show_screenshot_window(window, cx);
                    cx.notify();
                });
            });
        }));
        app::dismiss(window, cx, true);
        cx.notify();
    }
}

impl Render for ScreenshotPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.operation.is_some() || self.capture.is_some();
        if self.recognizing.is_some() || self.recognition.is_some() {
            let archived = self.archived.as_ref().map(|(id, _)| *id);
            return crate::ui::form_with_tab_navigation()
                .size_full()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            Button::new("back-to-screenshots")
                                .icon(IconName::ArrowLeft)
                                .ghost()
                                .tooltip("Back")
                                .accessibility_label("Back")
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.recognizing = None;
                                    this.recognition = None;
                                    this.archived = None;
                                    this.correcting = false;
                                    this.error = None;
                                    if this.ocr_history.is_some() {
                                        this.history_action(HistoryAction::List, window, cx);
                                    } else {
                                        this.reload(cx);
                                    }
                                })),
                        )
                        .child(if self.recognizing.is_some() { "Recognizing text" } else { "OCR" })
                        .child(
                            div()
                                .flex()
                                .gap_1()
                                .when(self.recognition.is_some() && archived.is_none(), |buttons| {
                                    buttons.child(Button::new("archive-ocr")
                                        .icon(IconName::Bookmark).ghost()
                                        .tooltip("Archive OCR result").accessibility_label("Archive OCR result")
                                        .disabled(busy)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            if let Some(result) = &this.recognition {
                                                this.history_action(HistoryAction::Archive(result.clone()), window, cx);
                                            }
                                        })))
                                })
                                .when_some(archived, |buttons, id| {
                                    buttons.child(Button::new("revise-ocr")
                                        .icon(if self.correcting { IconName::Check } else { IconName::Pencil }).ghost()
                                        .tooltip(if self.correcting { "Save revision" } else { "Revise text" })
                                        .accessibility_label(if self.correcting { "Save revision" } else { "Revise text" })
                                        .disabled(busy)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if this.correcting {
                                                if let Some(result) = &this.recognition {
                                                    let text = this.recognized_text.read(cx).value().to_string();
                                                    this.history_action(HistoryAction::Revise(id, text, result.text()), window, cx);
                                                }
                                            } else {
                                                this.correcting = true;
                                                this.recognized_text.update(cx, |editor, cx| editor.focus(window, cx));
                                                cx.notify();
                                            }
                                        })))
                                        .when_some(self.archived.as_ref(), |buttons, (_, versions)| {
                                            let versions = versions.clone();
                                            let panel = cx.weak_entity();
                                            let original = self.recognition.as_ref().map(|result| result.text()).unwrap_or_default();
                                            buttons.child(Button::new("ocr-versions")
                                                .icon(IconName::List).ghost()
                                                .tooltip("Restore a version").accessibility_label("Restore a version")
                                                .disabled(busy || self.correcting || versions.is_empty())
                                                .dropdown_menu(move |menu, _, _| {
                                                    let choices = versions.iter().enumerate().skip(1)
                                                        .map(|(i, text)| (format!("Revision {}", versions.len() - i), text.clone()))
                                                        .chain(std::iter::once(("Original recognition".to_string(), original.clone())));
                                                    choices.fold(menu, |menu, (label, text)| {
                                                        let panel = panel.clone();
                                                        let original = original.clone();
                                                        menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                                            let _ = panel.update(cx, |panel, cx| {
                                                                panel.history_action(HistoryAction::Revise(id, text.clone(), original.clone()), window, cx);
                                                            });
                                                        }))
                                                    })
                                                }))
                                        })
                                        .when(self.ocr_history.is_some() && !self.correcting, |buttons| {
                                            buttons.child(Button::new("delete-ocr")
                                                .icon(IconName::Trash).ghost()
                                                .tooltip("Delete OCR result").accessibility_label("Delete OCR result")
                                                .disabled(busy)
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.history_action(HistoryAction::Delete(id), window, cx);
                                                })))
                                        })
                                })
                                .child(
                                    Button::new("ocr-zoom-out")
                                        .icon(IconName::Minus)
                                        .ghost()
                                        .tooltip("Zoom out")
                                        .accessibility_label("Zoom out")
                                        .disabled(self.recognition.is_none())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.ocr_preview.zoom_out();
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("ocr-fit")
                                        .icon(IconName::Maximize)
                                        .ghost()
                                        .tooltip("Fit image")
                                        .accessibility_label("Fit image")
                                        .disabled(self.recognition.is_none())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.ocr_preview.fit();
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("ocr-zoom-in")
                                        .icon(IconName::Plus)
                                        .ghost()
                                        .tooltip("Zoom in")
                                        .accessibility_label("Zoom in")
                                        .disabled(self.recognition.is_none())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.ocr_preview.zoom_in();
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("copy-ocr-selection")
                                        .icon(IconName::Clipboard)
                                        .ghost()
                                        .tooltip("Copy selected image text")
                                        .accessibility_label("Copy selected image text")
                                        .disabled(self.ocr_preview.selection().is_none())
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            if let (Some(result), Some(range)) =
                                                (&this.recognition, this.ocr_preview.selection())
                                            {
                                                this.error = platform::clipboard::write_text(
                                                    window,
                                                    result.selected_text(range),
                                                )
                                                .err()
                                                .map(|error| error.to_string());
                                                cx.notify();
                                            }
                                        })),
                                )
                                .child(
                                    Button::new("copy-ocr-text")
                                        .icon(IconName::Copy)
                                        .ghost()
                                        .tooltip("Copy all recognized text")
                                        .accessibility_label("Copy all recognized text")
                                        .disabled(
                                            self.recognized_text.read(cx).value().is_empty(),
                                        )
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            let text = this.recognized_text.read(cx).value().to_string();
                                            this.error = platform::clipboard::write_text(window, text)
                                                .err()
                                                .map(|error| error.to_string());
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
                .when_some(self.recognition.as_ref(), |panel, result| {
                    panel.child(div().text_sm().child(result.backend.clone())).child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .gap_2()
                            .child(
                                div()
                                    .id("ocr-image-preview")
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                                            if let Some(result) = &this.recognition {
                                                this.ocr_preview.select(
                                                    result,
                                                    event.position,
                                                    event.modifiers.shift,
                                                );
                                                cx.notify();
                                            }
                                        }),
                                    )
                                    .on_mouse_down(
                                        MouseButton::Middle,
                                        cx.listener(|this, event: &MouseDownEvent, _, _| {
                                            this.ocr_preview.press_pan(event.position);
                                        }),
                                    )
                                    .on_mouse_move(cx.listener(
                                        |this, event: &MouseMoveEvent, _, cx| {
                                            if let Some(result) = &this.recognition
                                                && this.ocr_preview.drag(result, event)
                                            {
                                                cx.notify();
                                            }
                                        },
                                    ))
                                    .child(self.ocr_preview.surface(result, window, cx)),
                            )
                            .child(
                                div().w_1_2().min_h_0().child(
                                    Textarea::new(&self.recognized_text)
                                        .size_full()
                                        .readonly(!self.correcting || busy),
                                ),
                            ),
                    )
                })
                .when_some(self.error.clone(), |pane, error| {
                    pane.child(div().text_sm().child(error))
                });
        }
        if let Some(entries) = &self.ocr_history {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new("back-to-screenshot-history")
                                .icon(IconName::ArrowLeft)
                                .ghost()
                                .tooltip("Back to screenshots")
                                .accessibility_label("Back to screenshots")
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.ocr_history = None;
                                    this.error = None;
                                    this.reload(cx);
                                })),
                        )
                        .child(div().flex_1().child("OCR history"))
                        .child(
                            Button::new("backup-ocr")
                                .icon(IconName::Download)
                                .ghost()
                                .tooltip("Back up OCR history")
                                .accessibility_label("Back up OCR history")
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.transfer_ocr_backup(false, cx)
                                })),
                        )
                        .child(
                            Button::new("restore-ocr")
                                .icon(IconName::Upload)
                                .ghost()
                                .tooltip("Replace OCR history from backup")
                                .accessibility_label("Replace OCR history from backup")
                                .disabled(busy)
                                .on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.transfer_ocr_backup(true, cx)
                                    }),
                                ),
                        ),
                )
                .child(
                    div()
                        .id("ocr-archive-list")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .items_start()
                        .children(entries.iter().map(|entry| {
                            let id = entry.id;
                            Button::new(("archived-ocr-result", id as usize))
                                .label(entry.label.clone())
                                .ghost()
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.history_action(HistoryAction::Open(id), window, cx);
                                }))
                        }))
                        .when(entries.is_empty(), |pane| {
                            pane.child(
                                div()
                                    .id("ocr-history-empty")
                                    .role(Role::Status)
                                    .aria_label("No archived results")
                                    .child("No archived results"),
                            )
                        }),
                )
                .when_some(self.error.clone(), |pane, error| {
                    pane.child(div().text_sm().child(error))
                });
        }
        let selected = self.history.get(self.selected);
        let copy = selected.map(|image| image.path.clone());
        let save = copy.clone();
        let recognize = copy.clone();
        let remove = selected.map(|image| image.id.clone());
        let edit = selected
            .filter(|image| image.editable)
            .map(|image| image.id.clone());
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child("Screenshots")
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(
                                Button::new("ocr-history")
                                    .icon(IconName::Archive)
                                    .ghost()
                                    .tooltip("OCR history")
                                    .accessibility_label("OCR history")
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.history_action(HistoryAction::List, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("ocr-file")
                                    .icon(IconName::FolderOpen)
                                    .ghost()
                                    .tooltip("Recognize text in an image file")
                                    .accessibility_label("Recognize text in an image file")
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.choose_ocr_file(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("ocr-screenshot")
                                    .icon(IconName::FileText)
                                    .ghost()
                                    .tooltip("Recognize text in screenshot")
                                    .accessibility_label("Recognize text in screenshot")
                                    .disabled(recognize.is_none() || busy)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if let Some(path) = &recognize {
                                            this.recognize(path.clone(), window, cx);
                                        }
                                    })),
                            )
                            .child(
                                Button::new("capture")
                                    .icon(IconName::Camera)
                                    .ghost()
                                    .tooltip(if self.capture.is_some() {
                                        "Cancel capture"
                                    } else {
                                        "New screenshot"
                                    })
                                    .accessibility_label(if self.capture.is_some() {
                                        "Cancel capture"
                                    } else {
                                        "New screenshot"
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if this.capture.is_some() {
                                            if let Some(cancel) = &this.cancel_capture {
                                                cancel.store(true, Ordering::Release);
                                            }
                                            cx.notify();
                                        } else {
                                            this.capture(None, window, cx);
                                        }
                                    })),
                            )
                            .child(
                                Button::new("edit-screenshot")
                                    .icon(IconName::Pencil)
                                    .ghost()
                                    .tooltip("Edit screenshot annotation")
                                    .accessibility_label("Edit screenshot annotation")
                                    .disabled(edit.is_none() || busy)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if let Some(id) = &edit {
                                            this.capture(Some(id.clone()), window, cx);
                                        }
                                    })),
                            )
                            .child(
                                Button::new("copy-screenshot")
                                    .icon(IconName::Copy)
                                    .ghost()
                                    .tooltip("Copy screenshot")
                                    .accessibility_label("Copy screenshot")
                                    .disabled(copy.is_none() || busy)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if let Some(path) = &copy {
                                            this.copy(path.clone(), window, cx);
                                        }
                                    })),
                            )
                            .child(
                                Button::new("save-screenshot")
                                    .icon(IconName::Download)
                                    .ghost()
                                    .tooltip("Save screenshot")
                                    .accessibility_label("Save screenshot")
                                    .disabled(save.is_none() || busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(path) = &save {
                                            this.save(path.clone(), cx);
                                        }
                                    })),
                            )
                            .child(
                                Button::new("delete-screenshot")
                                    .icon(IconName::Trash)
                                    .ghost()
                                    .tooltip("Delete screenshot")
                                    .accessibility_label("Delete screenshot")
                                    .disabled(remove.is_none() || busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(id) = &remove {
                                            this.remove(id.clone(), cx);
                                        }
                                    })),
                            )
                            .child(
                                Button::new("close")
                                    .icon(IconName::X)
                                    .ghost()
                                    .tooltip("Close")
                                    .accessibility_label("Close screenshots")
                                    .on_click(|_, window, cx| app::dismiss(window, cx, true)),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .id("screenshot-history")
                            .w(px(125.))
                            .flex()
                            .flex_col()
                            .overflow_y_scroll()
                            .children(self.history.iter().enumerate().map(|(index, image)| {
                                Button::new(("screenshot", index))
                                    .label(format!("{} × {}", image.width, image.height))
                                    .when(self.selected != index, |button| button.ghost())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.selected = index;
                                        cx.notify();
                                    }))
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .when_some(self.history.get(self.selected), |pane, image| {
                                pane.child(
                                    img(image.path.clone())
                                        .size_full()
                                        .object_fit(ObjectFit::Contain),
                                )
                            })
                            .when(self.history.is_empty(), |pane| {
                                pane.child(if self.load.is_some() {
                                    "Loading"
                                } else {
                                    "No screenshots"
                                })
                            }),
                    ),
            )
            .when_some(self.error.clone(), |pane, error| {
                pane.child(div().text_sm().child(error))
            })
    }
}
