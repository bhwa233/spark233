use super::{Mode, WindowHost};
use crate::{
    clipboard, platform,
    super_settings::{Settings, Trigger},
};
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable;
use gpui_kit::component::{
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu, PopupMenuItem},
};
use gpui_kit::prelude::*;
use gpui_kit::*;

struct Host(AnyWindowHandle);
impl Global for Host {}

pub(super) fn open(cx: &mut App) {
    cx.defer(|cx| {
        if let Some(Host(handle)) = cx.try_global::<Host>()
            && handle
                .update(cx, |_, window, cx| WindowHost::show(window, cx))
                .is_ok()
        {
            return;
        }
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(500.), px(550.)),
                cx,
            ))),
            kind: WindowKind::PopUp,
            titlebar: None,
            show: true,
            window_background: WindowBackgroundAppearance::Blurred,
            ..Default::default()
        };
        match WindowHost::open(options, Mode::Activate, cx, |window, cx| {
            window.set_window_title("spark233 Super Panel Settings");
            cx.new(|cx| View::new(window, cx))
        }) {
            Ok((handle, _)) => cx.set_global(Host(handle)),
            Err(error) => platform::startup_error(error, cx).detach(),
        }
    });
}

struct View {
    settings: Settings,
    hold: Entity<InputState>,
    excluded: Entity<InputState>,
    app_query: Entity<InputState>,
    _query_changed: Subscription,
    job: Option<Task<()>>,
    message: Option<String>,
}

impl View {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let hold = cx.new(|cx| InputState::new(window, cx));
        let excluded = cx.new(|cx| InputState::new(window, cx));
        let app_query = cx.new(|cx| InputState::new(window, cx).placeholder("Search apps"));
        let query_changed = cx.subscribe(&app_query, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let read = cx.background_spawn(async { Settings::read(&clipboard::data_directory()?) });
        let job = cx.spawn_in(window, async move |view, cx| {
            let result = read.await;
            let _ = cx.update(|window, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.job = None;
                    match result {
                        Ok(settings) => {
                            let hold_text = settings.hold_ms.to_string();
                            let excluded_text = settings.excluded_programs.join(", ");
                            view.settings = settings;
                            view.hold
                                .update(cx, |hold, cx| hold.set_value(hold_text, window, cx));
                            view.excluded
                                .update(cx, |input, cx| input.set_value(excluded_text, window, cx));
                        }
                        Err(error) => view.message = Some(error.to_string()),
                    }
                    cx.notify();
                });
            });
        });
        Self {
            settings: Settings::default(),
            hold,
            excluded,
            app_query,
            _query_changed: query_changed,
            job: Some(job),
            message: None,
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        self.message = None;
        let Ok(hold_ms) = self.hold.read(cx).value().trim().parse::<i32>() else {
            self.message = Some("Enter the hold duration in milliseconds".to_owned());
            cx.notify();
            return;
        };
        let excluded_programs: Vec<String> = self
            .excluded
            .read(cx)
            .value()
            .split([',', ';', '\n'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let settings = Settings {
            hold_ms,
            excluded_programs,
            ..self.settings.clone()
        };
        let saved_settings = settings.clone();
        let saved =
            cx.background_spawn(async move { saved_settings.save(&clipboard::data_directory()?) });
        self.job = Some(cx.spawn(async move |view, cx| {
            let result = saved.await;
            let _ = view.update(cx, |view, cx| {
                view.job = None;
                view.message = Some(match result {
                    Ok(()) => {
                        view.settings = settings.clone();
                        super::apply_super_settings(settings, cx)
                            .map_or_else(|error| format!("Saved. {error}"), |()| "Saved".to_owned())
                    }
                    Err(error) => error.to_string(),
                });
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.job.is_some();
        let view = cx.weak_entity();
        let settings = self.settings.clone();
        let query = self.app_query.read(cx).value().trim().to_lowercase();
        let catalog = super::launcher_shortcuts(cx);
        let favorites: Vec<_> = settings
            .apps
            .iter()
            .map(|id| {
                catalog
                    .iter()
                    .find(|app| app.id() == *id)
                    .map_or_else(|| format!("Unavailable app ({id})"), |app| app.name.clone())
            })
            .collect();
        let candidates: Vec<_> = if !query.is_empty() && settings.apps.len() < Settings::MAX_APPS {
            catalog
                .iter()
                .filter(|app| app.name.to_lowercase().contains(&query))
                .filter_map(|app| {
                    let id = app.id();
                    (!settings.apps.contains(&id)).then(|| (id, app.name.clone()))
                })
                .collect()
        } else {
            Vec::new()
        };
        div()
            .id("super-settings-scroll")
            .size_full()
            .overflow_y_scroll()
            .p_3()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child("Super panel settings")
                    .child(
                        Button::new("super-settings-close")
                            .icon(IconName::X)
                            .ghost()
                            .accessibility_label("Close")
                            .on_click(|_, window, cx| WindowHost::hide(window, cx, true)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child("Mouse trigger")
                    .child(
                        Button::new("super-settings-trigger")
                            .label(settings.trigger.name())
                            .disabled(busy)
                            .dropdown_menu(move |menu, _, _| {
                                Trigger::ALL.into_iter().fold(menu, |menu, trigger| {
                                    let view = view.clone();
                                    menu.item(PopupMenuItem::new(trigger.name()).on_click(
                                        move |_, _, cx| {
                                            let _ = view.update(cx, |view, cx| {
                                                view.settings.trigger = trigger;
                                                cx.notify();
                                            });
                                        },
                                    ))
                                })
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child("Hold duration (ms)")
                    .child(
                        div().w(px(110.)).child(
                            Input::new(&self.hold)
                                .aria_label("Hold duration in milliseconds")
                                .disabled(busy),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child("Excluded programs (comma-separated, e.g. keepassxc.exe)")
                    .child(
                        Input::new(&self.excluded)
                            .aria_label("Excluded programs")
                            .disabled(busy),
                    ),
            )
            .child(
                Checkbox::new("super-settings-fullscreen")
                    .label("Pause in fullscreen")
                    .checked(settings.fullscreen)
                    .disabled(busy)
                    .on_click(cx.listener(|view, checked: &bool, _, cx| {
                        view.settings.fullscreen = *checked;
                        cx.notify();
                    })),
            )
            .child(
                Checkbox::new("super-settings-clipboard")
                    .label("Use clipboard to read unsupported selections")
                    .checked(settings.clipboard_fallback)
                    .disabled(busy)
                    .on_click(cx.listener(|view, checked: &bool, _, cx| {
                        view.settings.clipboard_fallback = *checked;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child("Favorite apps")
                    .children(favorites.into_iter().enumerate().map(|(index, name)| {
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(div().min_w_0().truncate().child(name.clone()))
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .child(
                                        Button::new(("favorite-up", index))
                                            .icon(IconName::ArrowUp)
                                            .ghost()
                                            .tooltip("Move up")
                                            .accessibility_label(format!("Move {name} up"))
                                            .disabled(busy || index == 0)
                                            .on_click(cx.listener(move |view, _, _, cx| {
                                                view.settings.apps.swap(index, index - 1);
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new(("favorite-remove", index))
                                            .icon(IconName::X)
                                            .ghost()
                                            .tooltip("Remove")
                                            .accessibility_label(format!("Remove {name}"))
                                            .disabled(busy)
                                            .on_click(cx.listener(move |view, _, _, cx| {
                                                view.settings.apps.remove(index);
                                                cx.notify();
                                            })),
                                    ),
                            )
                    }))
                    .child(
                        Input::new(&self.app_query)
                            .aria_label("Search favorite apps")
                            .disabled(busy || settings.apps.len() >= Settings::MAX_APPS),
                    )
                    .when(
                        !query.is_empty()
                            && candidates.is_empty()
                            && settings.apps.len() < Settings::MAX_APPS,
                        |view| view.child("No matching apps"),
                    )
                    .when(!candidates.is_empty(), |view| {
                        view.child(
                            div()
                                .id("favorite-results")
                                .max_h(px(130.))
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .children(candidates.into_iter().enumerate().map(
                                    |(index, (id, name))| {
                                        Button::new(("favorite-add", index))
                                            .icon(IconName::Plus)
                                            .label(name.clone())
                                            .accessibility_label(format!("Add {name}"))
                                            .disabled(busy)
                                            .on_click(cx.listener(move |view, _, _, cx| {
                                                if view.settings.apps.len() < Settings::MAX_APPS
                                                    && !view.settings.apps.contains(&id)
                                                {
                                                    view.settings.apps.push(id.clone());
                                                    cx.notify();
                                                }
                                            }))
                                    },
                                )),
                        )
                    }),
            )
            .child(
                Button::new("super-settings-save")
                    .label("Save")
                    .disabled(busy)
                    .on_click(cx.listener(|view, _, _, cx| view.save(cx))),
            )
            .when_some(self.message.clone(), |pane, message| {
                pane.child(
                    div()
                        .id("super-settings-status")
                        .role(Role::Status)
                        .aria_label(message.clone())
                        .text_sm()
                        .child(message),
                )
            })
    }
}
