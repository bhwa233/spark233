use super::{Mode, WindowHost};
use crate::{
    clipboard,
    gestures::{
        AppGestureRule, Direction, Gesture, GestureAction, GestureBinding, GesturePattern,
        GestureSettings, GestureTrigger, ModifierButton, WGesturesImportPreview,
        parse_key_sequence, parse_vk_chord, preview_wgestures_import,
    },
    platform,
    platform::host::{VolumeActionKind, WindowActionKind},
    screenshots::PinBounds,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable;
use gpui_kit::component::{
    ActiveTheme,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    input::{Input, InputState, Textarea, TextareaState},
    menu::{DropdownMenu, PopupMenuItem},
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

struct OverlayHost(AnyWindowHandle, WeakEntity<HintOverlay>);
impl Global for OverlayHost {}

struct EditorHost(AnyWindowHandle);
impl Global for EditorHost {}

#[derive(Default)]
struct HintOverlay {
    origin_x: i32,
    origin_y: i32,
    points: Vec<(i32, i32)>,
    arrows: String,
    action: Option<String>,
    notice: Option<Task<()>>,
    trail_color: u32,
    trail_fade: Option<(Instant, Duration, Task<()>)>,
}

fn ensure_overlay(cx: &mut App) -> Option<(AnyWindowHandle, WeakEntity<HintOverlay>)> {
    if let Some(OverlayHost(handle, view)) = cx.try_global::<OverlayHost>() {
        return Some((*handle, view.clone()));
    }
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(800.), px(600.)),
            cx,
        ))),
        kind: WindowKind::PopUp,
        titlebar: None,
        show: false,
        is_resizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let (handle, view) = WindowHost::open(options, Mode::Card, cx, |window, cx| {
        window.set_window_title("spark233 Gesture Overlay");
        let _ = platform::host::set_click_through(window, true);
        cx.new(|_| HintOverlay::default())
    })
    .ok()?;
    let weak = view.downgrade();
    cx.set_global(OverlayHost(handle, weak.clone()));
    Some((handle, weak))
}

pub(super) fn push_point(x: i32, y: i32, color: u32, cx: &mut App) {
    let Some((handle, view)) = ensure_overlay(cx) else {
        return;
    };
    let _ = handle.update(cx, |_, window, cx| {
        if !platform::visible(window) {
            if let Some(mon) = platform::host::cursor_monitor() {
                let bounds = PinBounds {
                    x: mon.work.left,
                    y: mon.work.top,
                    width: (mon.work.right - mon.work.left).max(320),
                    height: (mon.work.bottom - mon.work.top).max(240),
                };
                let _ = platform::set_pin_bounds(window, bounds, true);
                let _ = view.update(cx, |overlay, _| {
                    overlay.origin_x = bounds.x;
                    overlay.origin_y = bounds.y;
                    overlay.points.clear();
                    overlay.arrows.clear();
                    overlay.action = None;
                });
            }
            WindowHost::show(window, cx);
        }
        let _ = view.update(cx, |overlay, cx| {
            if overlay.trail_fade.take().is_some() {
                overlay.points.clear();
            }
            if overlay.notice.take().is_some() {
                overlay.action = None;
            }
            overlay.trail_color = color;
            overlay.points.push((x, y));
            cx.notify();
        });
    });
}

pub(super) fn show_hint(arrows: String, action: Option<String>, x: i32, y: i32, cx: &mut App) {
    let Some((handle, view)) = ensure_overlay(cx) else {
        return;
    };
    let _ = handle.update(cx, |_, window, cx| {
        if !platform::visible(window) {
            if let Some(mon) = platform::host::cursor_monitor() {
                let bounds = PinBounds {
                    x: mon.work.left,
                    y: mon.work.top,
                    width: (mon.work.right - mon.work.left).max(320),
                    height: (mon.work.bottom - mon.work.top).max(240),
                };
                let _ = platform::set_pin_bounds(window, bounds, true);
                let _ = view.update(cx, |overlay, _| {
                    overlay.origin_x = bounds.x;
                    overlay.origin_y = bounds.y;
                });
            }
            WindowHost::show(window, cx);
        }
        let _ = view.update(cx, |overlay, cx| {
            overlay.notice = None;
            if overlay.trail_fade.take().is_some() {
                overlay.points.clear();
            }
            if overlay.points.is_empty() && !arrows.is_empty() {
                overlay.points.push((x, y));
            }
            overlay.arrows = arrows;
            overlay.action = action;
            cx.notify();
        });
    });
}

pub(super) fn finish_hint(fade_trail: bool, cx: &mut App) {
    let duration = Duration::try_from_secs_f32(0.260 * super::host_settings(cx).motion_speed).ok();
    if fade_trail
        && let Some(duration) = duration.filter(|duration| !duration.is_zero())
        && let Some(OverlayHost(_, view)) = cx.try_global::<OverlayHost>()
    {
        let view = view.clone();
        if matches!(
            view.update(cx, |overlay, cx| {
                if overlay.points.len() < 2 || overlay.notice.is_some() {
                    return false;
                }
                overlay.arrows.clear();
                overlay.action = None;
                // Match the legacy trajectory's 260 ms fade at normal motion speed.
                let task = cx.spawn(async move |_, cx| {
                    cx.background_executor().timer(duration).await;
                    cx.update(|cx| hide_hint(cx, true));
                });
                overlay.trail_fade = Some((Instant::now(), duration, task));
                cx.notify();
                true
            }),
            Ok(true)
        ) {
            return;
        }
    }
    hide_hint(cx, true);
}

pub(super) fn show_pause_notice(paused: bool, cx: &mut App) {
    let status = if paused {
        crate::i18n::tr("鼠标手势已暂停", "滑鼠手勢已暫停", "Mouse gestures paused")
    } else {
        crate::i18n::tr("鼠标手势已恢复", "滑鼠手勢已恢復", "Mouse gestures resumed")
    };
    show_notice(status.to_owned(), cx);
}

pub(super) fn show_notice(message: String, cx: &mut App) {
    hide_hint(cx, false);
    show_hint(String::new(), Some(message), 0, 0, cx);
    let Some(OverlayHost(_, view)) = cx.try_global::<OverlayHost>() else {
        return;
    };
    let view = view.clone();
    let _ = view.update(cx, |overlay, cx| {
        // Match the notice lifetime in Pane's GestureOverlay.xaml host.
        let duration = std::time::Duration::from_millis(1200);
        overlay.notice = Some(cx.spawn(async move |_, cx| {
            cx.background_executor().timer(duration).await;
            cx.update(|cx| hide_hint(cx, false));
        }));
    });
}

pub(super) fn hide_hint(cx: &mut App, keep_pause_notice: bool) {
    let Some(OverlayHost(handle, view)) = cx.try_global::<OverlayHost>() else {
        return;
    };
    let (handle, view) = (*handle, view.clone());
    let _ = handle.update(cx, |_, window, cx| {
        let cleared = view.update(cx, |overlay, cx| {
            if keep_pause_notice && overlay.notice.is_some() {
                return false;
            }
            overlay.notice = None;
            overlay.trail_fade = None;
            overlay.points.clear();
            overlay.arrows.clear();
            overlay.action = None;
            cx.notify();
            true
        });
        if matches!(cleared, Ok(true)) && platform::visible(window) {
            WindowHost::hide(window, cx, false);
        }
    });
}

impl Render for HintOverlay {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let scale = window.scale_factor();
        let ox = self.origin_x;
        let oy = self.origin_y;
        let pts = self.points.clone();
        let mut color = Hsla::from(rgba((self.trail_color << 8) | 0xee));
        if let Some((start, duration, _)) = &self.trail_fade {
            let progress = (start.elapsed().as_secs_f32() / duration.as_secs_f32()).min(1.0);
            color = color.opacity(1.0 - progress);
            window.request_animation_frame();
        }
        let has_hint = !self.arrows.is_empty() || self.action.is_some();
        div()
            .relative()
            .size_full()
            .child(
                canvas(
                    move |_, _, _| pts.clone(),
                    move |bounds, pts, window, _| {
                        if pts.len() < 2 {
                            return;
                        }
                        let mut builder = PathBuilder::stroke(px(3.0));
                        let to_pt = |&(x, y): &(i32, i32)| {
                            point(
                                bounds.origin.x + px((x - ox) as f32 / scale),
                                bounds.origin.y + px((y - oy) as f32 / scale),
                            )
                        };
                        builder.move_to(to_pt(&pts[0]));
                        for p in &pts[1..] {
                            builder.line_to(to_pt(p));
                        }
                        if let Ok(path) = builder.build() {
                            window.paint_path(path, color);
                        }
                    },
                )
                .size_full(),
            )
            .when(has_hint, |pane| {
                pane.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .px_4()
                                .py_2()
                                .rounded_lg()
                                .bg(Hsla::from(rgba(0x1C1C20D8)))
                                .flex()
                                .flex_col()
                                .items_center()
                                .when(!self.arrows.is_empty(), |pill| {
                                    pill.child(div().text_lg().child(self.arrows.clone()))
                                })
                                .when_some(self.action.clone(), |pill, action| {
                                    pill.child(
                                        div()
                                            .id("gesture-status")
                                            .role(Role::Status)
                                            .aria_label(action.clone())
                                            .text_xs()
                                            .child(action),
                                    )
                                }),
                        ),
                )
            })
    }
}

pub(crate) fn open_editor(cx: &mut App) {
    cx.defer(|cx| {
        if let Some(EditorHost(handle)) = cx.try_global::<EditorHost>()
            && handle
                .update(cx, |_, window, cx| WindowHost::show(window, cx))
                .is_ok()
        {
            return;
        }
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(720.), px(560.)),
                cx,
            ))),
            kind: WindowKind::PopUp,
            titlebar: None,
            show: true,
            window_background: WindowBackgroundAppearance::Blurred,
            ..Default::default()
        };
        match WindowHost::open(options, Mode::Activate, cx, |window, cx| {
            window.set_window_title("spark233 Gesture Editor");
            cx.new(|cx| GestureEditor::new(window, cx))
        }) {
            Ok((handle, _)) => cx.set_global(EditorHost(handle)),
            Err(error) => platform::startup_error(error, cx).detach(),
        }
    });
}

struct GestureEditor {
    settings: GestureSettings,
    selected_app: Option<usize>,
    new_app_proc: Entity<InputState>,
    new_app_class: Entity<InputState>,
    edit: Option<RuleEdit>,
    import_preview: Option<WGesturesImportPreview>,
    message: Option<String>,
}

struct RuleEdit {
    index: Option<usize>,
    name: Entity<InputState>,
    stroke: Entity<InputState>,
    trigger: GestureTrigger,
    modifier: Option<ModifierButton>,
    execute_on_modifier: bool,
    enabled: bool,
    action: ActionEdit,
    drawn: Option<Gesture>,
    drawing: bool,
}

impl RuleEdit {
    fn draw_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<GestureEditor>,
    ) {
        if let Some(gesture) = &mut self.drawn {
            gesture.add(
                point.x.as_f32().round() as i32,
                point.y.as_f32().round() as i32,
            );
            if let Some(pattern) = gesture.current_pattern() {
                let label = pattern.label();
                if self.stroke.read(cx).value() != label {
                    self.stroke
                        .update(cx, |input, cx| input.set_value(label, window, cx));
                }
            }
            cx.notify();
        }
    }
}

struct ActionEdit {
    kind: GestureAction,
    value: Entity<InputState>,
    arguments: Entity<InputState>,
    script: Entity<TextareaState>,
}

impl ActionEdit {
    fn new(kind: GestureAction, window: &mut Window, cx: &mut Context<GestureEditor>) -> Self {
        let chord = |keys: &[u16]| {
            keys.iter()
                .map(|key| match *key {
                    0xA0 => "Shift".to_owned(),
                    0xA2 => "Ctrl".to_owned(),
                    0xA4 => "Alt".to_owned(),
                    0x5B => "Win".to_owned(),
                    0x30..=0x39 | 0x41..=0x5A => char::from(*key as u8).to_string(),
                    0x70..=0x87 => format!("F{}", key - 0x6F),
                    _ => format!("0x{key:02X}"),
                })
                .collect::<Vec<_>>()
                .join("+")
        };
        let value = match &kind {
            GestureAction::Hotkey { keys } => chord(keys),
            GestureAction::KeySequence { steps } => steps
                .iter()
                .map(|keys| chord(keys))
                .collect::<Vec<_>>()
                .join("; "),
            GestureAction::SendText { sequence } => sequence.clone(),
            GestureAction::WebSearchSelected { url_template } => url_template.clone(),
            GestureAction::RunCommand { command, .. } => command.clone(),
            GestureAction::AdjustVolume { step } | GestureAction::Volume { step, .. } => {
                step.to_string()
            }
            GestureAction::OpenTarget { target } => target.clone(),
            _ => String::new(),
        };
        let args = match &kind {
            GestureAction::RunCommand { args, .. } => args.clone().unwrap_or_default(),
            _ => String::new(),
        };
        let script = match &kind {
            GestureAction::CommandScript { code, .. } => code.clone(),
            _ => String::new(),
        };
        Self {
            kind,
            value: cx.new(|cx| InputState::new(window, cx).default_value(value)),
            arguments: cx.new(|cx| InputState::new(window, cx).default_value(args)),
            script: cx.new(|cx| TextareaState::new(window, cx).default_value(script)),
        }
    }

    fn choices() -> [GestureAction; 20] {
        use GestureAction::*;
        [
            Hotkey { keys: Vec::new() },
            KeySequence { steps: Vec::new() },
            OpenTarget {
                target: String::new(),
            },
            RunCommand {
                command: String::new(),
                args: None,
            },
            CommandScript {
                code: String::new(),
                working_directory_from_target: false,
                show_window: true,
            },
            SendText {
                sequence: String::new(),
            },
            WebSearchSelected {
                url_template: "https://www.bing.com/search?q={query}".to_owned(),
            },
            Window {
                action: WindowActionKind::MaximizeRestore,
            },
            Window {
                action: WindowActionKind::Minimize,
            },
            Window {
                action: WindowActionKind::Close,
            },
            Window {
                action: WindowActionKind::ToggleTopmost,
            },
            SnapWindow { right: false },
            SnapWindow { right: true },
            Volume {
                action: VolumeActionKind::Up,
                step: 5,
            },
            Volume {
                action: VolumeActionKind::Down,
                step: 5,
            },
            Volume {
                action: VolumeActionKind::Mute,
                step: 1,
            },
            AdjustVolume { step: 5 },
            TaskSwitch,
            PauseGestures,
            DoNothing,
        ]
    }

    fn label(action: &GestureAction) -> &'static str {
        use GestureAction::*;
        match action {
            Hotkey { .. } => "Hotkey",
            KeySequence { .. } => "Key sequence",
            OpenTarget { .. } => "Open target",
            RunCommand { .. } => "Run program",
            CommandScript { .. } => "Run command script",
            SendText { .. } => "Send keys or text",
            WebSearchSelected { .. } => "Web search",
            Window {
                action: WindowActionKind::MaximizeRestore,
            } => "Maximize or restore window",
            Window {
                action: WindowActionKind::Minimize,
            } => "Minimize window",
            Window {
                action: WindowActionKind::Close,
            } => "Close window",
            Window {
                action: WindowActionKind::ToggleTopmost,
            } => "Toggle always on top",
            SnapWindow { right: false } => "Snap window left",
            SnapWindow { right: true } => "Snap window right",
            Volume {
                action: VolumeActionKind::Up,
                ..
            } => "Increase volume",
            Volume {
                action: VolumeActionKind::Down,
                ..
            } => "Decrease volume",
            Volume {
                action: VolumeActionKind::Mute,
                ..
            } => "Toggle mute",
            AdjustVolume { .. } => "Adjust volume with wheel",
            TaskSwitch => "Switch tasks",
            PauseGestures => "Pause gestures",
            DoNothing => "Do nothing",
        }
    }

    fn argument_label(&self) -> Option<&'static str> {
        use GestureAction::*;
        match self.kind {
            Hotkey { .. } => Some("Key chord"),
            KeySequence { .. } => Some("Key sequence"),
            OpenTarget { .. } => Some("Target path or URL"),
            RunCommand { .. } => Some("Program path"),
            SendText { .. } => Some("Keys or text"),
            WebSearchSelected { .. } => Some("Search URL template"),
            AdjustVolume { .. }
            | Volume {
                action: VolumeActionKind::Up | VolumeActionKind::Down,
                ..
            } => Some("Volume step"),
            _ => None,
        }
    }

    fn read(
        &self,
        modifier: Option<ModifierButton>,
        cx: &App,
    ) -> Result<GestureAction, &'static str> {
        use GestureAction::*;
        let value = self.value.read(cx).value();
        let text = value.trim();
        // Preserve the range enforced by the legacy gesture configuration.
        let volume_step = || {
            text.parse::<i32>()
                .ok()
                .filter(|step| (1..=100).contains(step))
                .ok_or("Volume step must be between 1 and 100")
        };
        Ok(match &self.kind {
            Hotkey { .. } => Hotkey {
                keys: parse_vk_chord(text).ok_or("Enter a valid key chord")?,
            },
            KeySequence { .. } => KeySequence {
                steps: parse_key_sequence(text).ok_or("Enter a valid key sequence")?,
            },
            SendText { .. } if crate::gestures::send_keys::parse(&value).is_some() => SendText {
                sequence: value.to_string(),
            },
            SendText { .. } => return Err("Enter valid keys or text"),
            OpenTarget { .. } if !text.is_empty() => OpenTarget {
                target: text.to_owned(),
            },
            OpenTarget { .. } => return Err("Enter a target path or URL"),
            RunCommand { .. } if !text.is_empty() => {
                let args = self.arguments.read(cx).value();
                RunCommand {
                    command: text.to_owned(),
                    args: (!args.is_empty()).then(|| args.to_string()),
                }
            }
            RunCommand { .. } => return Err("Enter a program path"),
            CommandScript {
                working_directory_from_target,
                show_window,
                ..
            } => {
                let code = self.script.read(cx).value();
                if code.trim().is_empty() {
                    return Err("Enter a command script");
                }
                CommandScript {
                    code: code.to_string(),
                    working_directory_from_target: *working_directory_from_target,
                    show_window: *show_window,
                }
            }
            WebSearchSelected { .. } if text.contains("{query}") => WebSearchSelected {
                url_template: text.to_owned(),
            },
            WebSearchSelected { .. } => return Err("The search URL template must include {query}"),
            AdjustVolume { .. } => {
                if !matches!(
                    modifier,
                    Some(ModifierButton::WheelUp | ModifierButton::WheelDown)
                ) {
                    return Err("Choose a wheel modifier to adjust volume");
                }
                AdjustVolume {
                    step: volume_step()?,
                }
            }
            Volume {
                action: action @ (VolumeActionKind::Up | VolumeActionKind::Down),
                ..
            } => Volume {
                action: *action,
                step: volume_step()?,
            },
            action => action.clone(),
        })
    }
}

impl GestureEditor {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = clipboard::data_directory()
            .ok()
            .and_then(|d| GestureSettings::read(&d).ok())
            .unwrap_or_default();
        Self {
            settings,
            selected_app: None,
            new_app_proc: cx.new(|cx| {
                InputState::new(window, cx).placeholder("Process name or executable path")
            }),
            new_app_class: cx
                .new(|cx| InputState::new(window, cx).placeholder("Window class (optional)")),
            edit: None,
            import_preview: None,
            message: None,
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) -> bool {
        self.persist(self.settings.clone(), cx)
    }

    fn persist(&mut self, settings: GestureSettings, cx: &mut Context<Self>) -> bool {
        let outcome = match clipboard::data_directory()
            .map_err(Into::into)
            .and_then(|d| settings.save(&d))
        {
            Ok(()) => {
                self.settings = settings.clone();
                match super::apply_gesture_settings(settings, cx) {
                    Ok(()) => Ok(()),
                    Err(e) => Err(format!("Saved. {e}")),
                }
            }
            Err(error) => Err(error.to_string()),
        };
        let saved = outcome.is_ok();
        self.message = Some(
            outcome
                .err()
                .unwrap_or_else(|| "Gesture settings saved".to_owned()),
        );
        cx.notify();
        saved
    }

    fn begin_edit(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let new_trigger = GestureTrigger::ALL
            .into_iter()
            .find(|trigger| self.settings.enabled_buttons & (*trigger as u8) != 0)
            .unwrap_or_default();
        let binding = index.map_or_else(
            || GestureBinding {
                name: String::new(),
                trigger: new_trigger,
                pattern: GesturePattern::Stroke {
                    directions: Vec::new(),
                },
                action: GestureAction::Hotkey { keys: Vec::new() },
                execute_on_modifier: false,
                enabled: true,
            },
            |index| self.active_bindings()[index].clone(),
        );
        let (directions, modifier) = match &binding.pattern {
            GesturePattern::Stroke { directions } => (directions, None),
            GesturePattern::Modified { directions, button } => (directions, Some(*button)),
        };
        let stroke = directions
            .iter()
            .map(|dir| dir.arrow())
            .collect::<Vec<_>>()
            .join(" ");
        let name = cx.new(|cx| InputState::new(window, cx).default_value(binding.name.clone()));
        name.update(cx, |input, cx| input.focus(window, cx));
        let stroke = cx.new(|cx| InputState::new(window, cx).default_value(stroke));
        self.edit = Some(RuleEdit {
            index,
            name,
            stroke,
            trigger: binding.trigger,
            modifier,
            execute_on_modifier: binding.execute_on_modifier,
            enabled: binding.enabled,
            action: ActionEdit::new(binding.action.clone(), window, cx),
            drawn: None,
            drawing: false,
        });
        self.message = None;
        cx.notify();
    }

    fn save_edit(&mut self, cx: &mut Context<Self>) {
        let edit = self.edit.as_ref().expect("editing a gesture");
        let stroke = edit.stroke.read(cx).value();
        let directions = match GesturePattern::parse_stroke(&stroke) {
            Some(GesturePattern::Stroke { directions }) => directions,
            _ if stroke.trim().is_empty() && edit.modifier.is_some() => Vec::new(),
            _ => {
                self.message = Some("Enter directions such as L, R, U, D, D R, L U".to_owned());
                cx.notify();
                return;
            }
        };
        let pattern = match edit.modifier {
            Some(button) => GesturePattern::Modified { directions, button },
            None => GesturePattern::Stroke { directions },
        };
        let bindings = self.active_bindings();
        if edit.index.is_none_or(|index| {
            bindings[index].trigger != edit.trigger || bindings[index].pattern != pattern
        }) && let Some(duplicate) = bindings.iter().enumerate().find_map(|(index, binding)| {
            (Some(index) != edit.index
                && binding.trigger == edit.trigger
                && binding.pattern == pattern)
                .then_some(binding)
        }) {
            self.message = Some(format!(
                "This gesture is already assigned to {}",
                duplicate.name
            ));
            cx.notify();
            return;
        }
        let name = edit.name.read(cx).value();
        let action = match edit.action.read(edit.modifier, cx) {
            Ok(action) => action,
            Err(error) => {
                self.message = Some(error.to_owned());
                cx.notify();
                return;
            }
        };
        let binding = GestureBinding {
            name: if name.trim().is_empty() {
                pattern.label()
            } else {
                name.trim().to_owned()
            },
            trigger: edit.trigger,
            pattern,
            action,
            enabled: edit.enabled,
            execute_on_modifier: edit.modifier.is_some() && edit.execute_on_modifier,
        };
        let mut settings = self.settings.clone();
        let bindings = match self.selected_app {
            Some(index) => &mut settings.app_rules[index].bindings,
            None => &mut settings.bindings,
        };
        match edit.index {
            Some(index) => bindings[index] = binding,
            None => bindings.push(binding),
        }
        settings.enabled_buttons |= edit.trigger as u8;
        if self.persist(settings, cx) {
            self.edit = None;
        }
    }

    fn active_bindings_mut(&mut self) -> &mut Vec<GestureBinding> {
        if let Some(index) = self.selected_app {
            return &mut self.settings.app_rules[index].bindings;
        }
        &mut self.settings.bindings
    }

    fn active_bindings(&self) -> &[GestureBinding] {
        if let Some(index) = self.selected_app {
            &self.settings.app_rules[index].bindings
        } else {
            &self.settings.bindings
        }
    }

    fn select_or_create_app(&mut self, disabled: bool, cx: &mut Context<Self>) {
        let process = self.new_app_proc.read(cx).value();
        let process = process.trim();
        if process.is_empty() {
            self.message = Some("Enter a process name or executable path".to_owned());
            cx.notify();
            return;
        }
        let path = std::path::Path::new(process);
        let selector = if path.is_absolute() {
            process.replace('/', "\\")
        } else if path.file_name().is_some_and(|name| name == process) {
            process.to_owned()
        } else {
            self.message = Some("Use a process name or an absolute executable path".to_owned());
            cx.notify();
            return;
        };
        let class = self.new_app_class.read(cx).value();
        let class = class.trim();
        let class = (!class.is_empty()).then(|| class.to_owned());
        let mut settings = self.settings.clone();
        let index = match settings.app_rules.iter().position(|rule| {
            rule.process_name.eq_ignore_ascii_case(&selector) && rule.window_class == class
        }) {
            Some(index) if !disabled => {
                self.selected_app = Some(index);
                cx.notify();
                return;
            }
            Some(index) => {
                settings.app_rules[index].disabled = true;
                index
            }
            None => {
                let index = settings.app_rules.len();
                settings.app_rules.push(AppGestureRule {
                    process_name: selector,
                    window_class: class,
                    disabled,
                    independent: false,
                    bindings: Vec::new(),
                });
                index
            }
        };
        self.persist(settings, cx);
        if index < self.settings.app_rules.len() {
            self.selected_app = Some(index);
        }
    }

    fn browse_program(window: &Window, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            directories: false,
            files: true,
            multiple: false,
            prompt: Some("Choose an executable file".into()),
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = picker.await;
            let _ = view.update_in(cx, |editor, window, cx| {
                match result {
                    Ok(Ok(Some(paths))) => {
                        let Some(path) = paths.into_iter().next() else {
                            return;
                        };
                        if path
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                        {
                            editor.new_app_proc.update(cx, |input, cx| {
                                input.set_value(path.to_string_lossy().into_owned(), window, cx)
                            });
                            editor.message = None;
                        } else {
                            editor.message = Some("Choose an .exe file".to_owned());
                        }
                    }
                    Ok(Ok(None)) => return,
                    Ok(Err(error)) => editor.message = Some(error.to_string()),
                    Err(error) => editor.message = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn import_wgestures(&mut self, window: &Window, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            directories: false,
            files: true,
            multiple: false,
            prompt: Some("Choose a WGestures gesture file or backup".into()),
        });
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(Ok(Some(paths))) = picker.await
                && let Some(path) = paths.into_iter().next()
            {
                let result = cx
                    .background_spawn(async move { preview_wgestures_import(&path) })
                    .await;
                let _ = view.update(cx, |editor, cx| {
                    match result {
                        Ok(preview) => {
                            editor.message = Some(format!(
                                "Preview ready: {} global rules, {} app rules ({} skipped)",
                                preview.global_bindings.len(),
                                preview.app_rules.len(),
                                preview.skipped
                            ));
                            editor.import_preview = Some(preview);
                        }
                        Err(error) => {
                            editor.import_preview = None;
                            editor.message = Some(error.to_string());
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn draw_pad(edit: &RuleEdit, cx: &mut Context<Self>) -> impl IntoElement {
        let origin = Rc::new(Cell::new(Point::<Pixels>::default()));
        let prepaint_origin = origin.clone();
        let move_origin = origin.clone();
        let up_origin = origin.clone();
        let points = edit
            .drawn
            .as_ref()
            .map_or_else(Vec::new, |gesture| gesture.points().to_vec());
        let theme = cx.theme();
        let ink = theme.primary;
        div()
            .id("gesture-draw-pad")
            .role(Role::Group)
            .aria_label("Draw gesture")
            .w_full()
            .h(px(168.))
            .flex_shrink_0()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .overflow_hidden()
            .cursor_crosshair()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |editor, event: &MouseDownEvent, window, cx| {
                    if let Some(edit) = &mut editor.edit {
                        let local = event.position - origin.get();
                        // Input positions are already in DIP, so use the recognizer's 96 DPI baseline.
                        edit.drawn = Some(Gesture::new(
                            local.x.as_f32().round() as i32,
                            local.y.as_f32().round() as i32,
                            96,
                            editor.settings.allow_diagonal_multi_stroke,
                        ));
                        edit.drawing = true;
                        edit.stroke
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        editor.message = None;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(
                cx.listener(move |editor, event: &MouseMoveEvent, window, cx| {
                    if let Some(edit) = &mut editor.edit
                        && edit.drawing
                    {
                        edit.drawing = event.pressed_button == Some(MouseButton::Left);
                        if edit.drawing {
                            edit.draw_point(event.position - move_origin.get(), window, cx);
                        }
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |editor, event: &MouseUpEvent, window, cx| {
                    if let Some(edit) = &mut editor.edit
                        && edit.drawing
                    {
                        edit.draw_point(event.position - up_origin.get(), window, cx);
                        edit.drawing = false;
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|editor, _, _, _| {
                    if let Some(edit) = &mut editor.edit {
                        edit.drawing = false;
                    }
                }),
            )
            .child(
                canvas(
                    move |bounds, _, _| prepaint_origin.set(bounds.origin),
                    move |bounds, (), window, _| {
                        let Some((first, rest)) = points.split_first() else {
                            return;
                        };
                        let position = |&(x, y)| bounds.origin + point(px(x as f32), px(y as f32));
                        let mut path = PathBuilder::stroke(px(3.));
                        path.move_to(position(first));
                        for point in rest {
                            path.line_to(position(point));
                        }
                        if let Ok(path) = path.build() {
                            window.paint_path(path, ink);
                        }
                    },
                )
                .size_full(),
            )
    }

    fn render_edit(&self, edit: &RuleEdit, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        let fields = div()
            .id("gesture-rule-fields")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_3()
                    .child(div().flex_1().min_w_0().child(Self::draw_pad(edit, cx)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child("Rule name")
                            .child(Input::new(&edit.name).aria_label("Rule name"))
                            .child("Directions")
                            .child(Input::new(&edit.stroke).aria_label("Gesture directions"))
                            .child(
                                div().flex().flex_wrap().gap_1().children(
                                    [
                                        (Direction::Up, "Add up"),
                                        (Direction::UpRight, "Add up-right"),
                                        (Direction::Right, "Add right"),
                                        (Direction::DownRight, "Add down-right"),
                                        (Direction::Down, "Add down"),
                                        (Direction::DownLeft, "Add down-left"),
                                        (Direction::Left, "Add left"),
                                        (Direction::UpLeft, "Add up-left"),
                                    ]
                                    .into_iter()
                                    .enumerate()
                                    .map(
                                        |(index, (direction, label))| {
                                            Button::new(("edit-add-direction", index))
                                                .label(direction.arrow())
                                                .ghost()
                                                .tooltip(label)
                                                .accessibility_label(label)
                                                .on_click(cx.listener(
                                                    move |editor, _, window, cx| {
                                                        if let Some(edit) = &editor.edit {
                                                            let value =
                                                                edit.stroke.read(cx).value();
                                                            if value
                                                                .split_whitespace()
                                                                .last()
                                                                .and_then(Direction::parse_token)
                                                                != Some(direction)
                                                            {
                                                                let changed = format!(
                                                                    "{} {}",
                                                                    value.trim(),
                                                                    direction.arrow()
                                                                );
                                                                edit.stroke.update(
                                                                    cx,
                                                                    |input, cx| {
                                                                        input.set_value(
                                                                            changed.trim(),
                                                                            window,
                                                                            cx,
                                                                        )
                                                                    },
                                                                );
                                                            }
                                                        }
                                                    },
                                                ))
                                        },
                                    ),
                                ),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child("Trigger")
                    .children(GestureTrigger::ALL.into_iter().map(|trigger| {
                        Button::new(("edit-trigger", usize::from(trigger as u8)))
                            .label(trigger.label())
                            .when(edit.trigger != trigger, |button| button.ghost())
                            .on_click(cx.listener(move |editor, _, _, cx| {
                                if let Some(edit) = &mut editor.edit {
                                    edit.trigger = trigger;
                                    cx.notify();
                                }
                            }))
                    })),
            )
            .child(
                div().flex().items_center().gap_2().child("Modifier").child(
                    Button::new("edit-modifier")
                        .label(edit.modifier.map_or("None", ModifierButton::label))
                        .dropdown_menu(move |menu, _, _| {
                            [
                                None,
                                Some(ModifierButton::WheelUp),
                                Some(ModifierButton::WheelDown),
                                Some(ModifierButton::LeftClick),
                                Some(ModifierButton::MiddleClick),
                                Some(ModifierButton::X1Click),
                                Some(ModifierButton::X2Click),
                            ]
                            .into_iter()
                            .fold(menu, |menu, modifier| {
                                let view = view.clone();
                                menu.item(
                                    PopupMenuItem::new(
                                        modifier.map_or("None", ModifierButton::label),
                                    )
                                    .on_click(
                                        move |_, _, cx| {
                                            let _ = view.update(cx, |editor, cx| {
                                                if let Some(edit) = &mut editor.edit {
                                                    edit.modifier = modifier;
                                                    cx.notify();
                                                }
                                            });
                                        },
                                    ),
                                )
                            })
                        }),
                ),
            )
            .when(edit.modifier.is_some(), |form| {
                form.child(
                    Checkbox::new("edit-execute-on-modifier")
                        .label("Execute on modifier")
                        .checked(edit.execute_on_modifier)
                        .on_click(cx.listener(|editor, checked: &bool, _, cx| {
                            if let Some(edit) = &mut editor.edit {
                                edit.execute_on_modifier = *checked;
                                cx.notify();
                            }
                        })),
                )
            })
            .child(
                Checkbox::new("edit-enabled")
                    .label("Enable rule")
                    .checked(edit.enabled)
                    .on_click(cx.listener(|editor, checked: &bool, _, cx| {
                        if let Some(edit) = &mut editor.edit {
                            edit.enabled = *checked;
                            cx.notify();
                        }
                    })),
            )
            .child({
                let view = cx.weak_entity();
                div().flex().items_center().gap_2().child("Action").child(
                    Button::new("edit-action-kind")
                        .label(ActionEdit::label(&edit.action.kind))
                        .dropdown_menu(move |menu, _, _| {
                            ActionEdit::choices().into_iter().fold(menu, |menu, kind| {
                                let view = view.clone();
                                menu.item(PopupMenuItem::new(ActionEdit::label(&kind)).on_click(
                                    move |_, window, cx| {
                                        let _ = view.update(cx, |editor, cx| {
                                            if let Some(edit) = &mut editor.edit {
                                                if ActionEdit::label(&edit.action.kind)
                                                    != ActionEdit::label(&kind)
                                                {
                                                    edit.action =
                                                        ActionEdit::new(kind.clone(), window, cx);
                                                }
                                                editor.message = None;
                                                cx.notify();
                                            }
                                        });
                                    },
                                ))
                            })
                        }),
                )
            })
            .when_some(edit.action.argument_label(), |form, label| {
                form.child(label)
                    .child(Input::new(&edit.action.value).aria_label(label))
            })
            .when(
                matches!(edit.action.kind, GestureAction::RunCommand { .. }),
                |form| {
                    form.child("Program arguments")
                        .child(Input::new(&edit.action.arguments).aria_label("Program arguments"))
                },
            )
            .when_some(
                match &edit.action.kind {
                    GestureAction::CommandScript {
                        working_directory_from_target,
                        show_window,
                        ..
                    } => Some((*working_directory_from_target, *show_window)),
                    _ => None,
                },
                |form, (working_directory, visible)| {
                    form.child("Command script")
                        .child(
                            Textarea::new(&edit.action.script)
                                .aria_label("Command script")
                                .h(px(88.)),
                        )
                        .child(
                            Checkbox::new("edit-script-target-directory")
                                .label("Run in target folder")
                                .checked(working_directory)
                                .on_click(cx.listener(|editor, checked: &bool, _, cx| {
                                    if let Some(RuleEdit {
                                        action:
                                            ActionEdit {
                                                kind:
                                                    GestureAction::CommandScript {
                                                        working_directory_from_target,
                                                        ..
                                                    },
                                                ..
                                            },
                                        ..
                                    }) = &mut editor.edit
                                    {
                                        *working_directory_from_target = *checked;
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Checkbox::new("edit-script-visible")
                                .label("Show command window")
                                .checked(visible)
                                .on_click(
                                    cx.listener(|editor, checked: &bool, _, cx| {
                                        if let Some(RuleEdit {
                                            action:
                                                ActionEdit {
                                                    kind:
                                                        GestureAction::CommandScript {
                                                            show_window, ..
                                                        },
                                                    ..
                                                },
                                            ..
                                        }) = &mut editor.edit
                                        {
                                            *show_window = *checked;
                                            cx.notify();
                                        }
                                    }),
                                ),
                        )
                },
            );
        crate::ui::form_with_tab_navigation()
            .size_full()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .child(if edit.index.is_some() {
                "Edit gesture rule"
            } else {
                "New gesture rule"
            })
            .child(fields)
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .gap_2()
                    .child(
                        Button::new("save-gesture-edit")
                            .label("Save changes")
                            .on_click(cx.listener(|editor, _, _, cx| editor.save_edit(cx))),
                    )
                    .child(
                        Button::new("cancel-gesture-edit")
                            .label("Cancel")
                            .ghost()
                            .on_click(cx.listener(|editor, _, _, cx| {
                                editor.edit = None;
                                editor.message = None;
                                cx.notify();
                            })),
                    ),
            )
            .when_some(self.message.clone(), |form, message| {
                form.child(
                    div()
                        .id("gesture-edit-status")
                        .role(Role::Status)
                        .aria_label(message.clone())
                        .text_sm()
                        .child(message),
                )
            })
    }
}

impl Render for GestureEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(edit) = &self.edit {
            return self.render_edit(edit, cx).into_any_element();
        }
        let active_bindings: Vec<GestureBinding> = self.active_bindings().to_vec();
        let app_names: Vec<(String, bool)> = self
            .settings
            .app_rules
            .iter()
            .map(|rule| {
                let name = rule.window_class.as_ref().map_or_else(
                    || rule.process_name.clone(),
                    |class| format!("{} ({class})", rule.process_name),
                );
                (name, rule.disabled)
            })
            .collect();
        let selected = self
            .selected_app
            .map(|index| (index, &self.settings.app_rules[index]));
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
                    .child("Mouse Gesture Editor")
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(Button::new("wg-import").label("Import WGestures").on_click(
                                cx.listener(|view, _, window, cx| {
                                    view.import_wgestures(window, cx)
                                }),
                            ))
                            .child(
                                Button::new("gesture-editor-close")
                                    .icon(IconName::X)
                                    .ghost()
                                    .accessibility_label("Close gesture editor")
                                    .on_click(|_, window, cx| WindowHost::hide(window, cx, true)),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(
                        Checkbox::new("gestures-enabled")
                            .label("Enable gestures")
                            .checked(self.settings.enabled)
                            .on_click(cx.listener(|view, checked: &bool, _, cx| {
                                view.settings.enabled = *checked;
                                view.save(cx);
                            })),
                    )
                    .child(
                        Checkbox::new("gestures-trail")
                            .label("Show trail")
                            .checked(self.settings.show_trail)
                            .on_click(cx.listener(|view, checked: &bool, _, cx| {
                                view.settings.show_trail = *checked;
                                view.save(cx);
                            })),
                    )
                    .child(
                        Checkbox::new("gestures-fade")
                            .label("Fade trail")
                            .checked(self.settings.fade_trail)
                            .on_click(cx.listener(|view, checked: &bool, _, cx| {
                                view.settings.fade_trail = *checked;
                                view.save(cx);
                            })),
                    )
                    .child(
                        Checkbox::new("gestures-hint")
                            .label("Show action hint")
                            .checked(self.settings.show_hint)
                            .on_click(cx.listener(|view, checked: &bool, _, cx| {
                                view.settings.show_hint = *checked;
                                view.save(cx);
                            })),
                    )
                    .child(
                        Checkbox::new("gestures-fullscreen")
                            .label("Pause in fullscreen")
                            .checked(self.settings.pause_in_fullscreen)
                            .on_click(cx.listener(|view, checked: &bool, _, cx| {
                                view.settings.pause_in_fullscreen = *checked;
                                view.save(cx);
                            })),
                    ),
            )
            .child(
                Checkbox::new("gestures-diagonal-multiple")
                    .label("Allow diagonal segments in multi-stroke gestures")
                    .checked(self.settings.allow_diagonal_multi_stroke)
                    .on_click(cx.listener(|view, checked: &bool, _, cx| {
                        let mut settings = view.settings.clone();
                        settings.allow_diagonal_multi_stroke = *checked;
                        view.persist(settings, cx);
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        Button::new("scope-global")
                            .label("Global")
                            .when(self.selected_app.is_some(), |b| b.ghost())
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.selected_app = None;
                                cx.notify();
                            })),
                    )
                    .children(
                        app_names
                            .into_iter()
                            .enumerate()
                            .map(|(i, (name, disabled))| {
                                let is_selected = self.selected_app == Some(i);
                                let label = if disabled {
                                    format!("{name} (off)")
                                } else {
                                    name.clone()
                                };
                                Button::new(("scope-app", i))
                                    .label(label)
                                    .when(!is_selected, |b| b.ghost())
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.selected_app = Some(i);
                                        cx.notify();
                                    }))
                            }),
                    ),
            )
            .when_some(selected, |pane, (index, rule)| {
                pane.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_3()
                        .child(
                            Checkbox::new("gesture-app-enabled")
                                .label("Enable gestures for this app")
                                .checked(!rule.disabled)
                                .on_click(cx.listener(move |view, checked: &bool, _, cx| {
                                    let mut settings = view.settings.clone();
                                    settings.app_rules[index].disabled = !checked;
                                    view.persist(settings, cx);
                                })),
                        )
                        .child(
                            Checkbox::new("gesture-app-inherit")
                                .label("Inherit global rules")
                                .checked(!rule.independent)
                                .on_click(cx.listener(move |view, checked: &bool, _, cx| {
                                    let mut settings = view.settings.clone();
                                    settings.app_rules[index].independent = !checked;
                                    view.persist(settings, cx);
                                })),
                        )
                        .child(
                            Button::new("gesture-remove-app")
                                .label("Remove app rules")
                                .icon(IconName::Trash)
                                .ghost()
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    let mut settings = view.settings.clone();
                                    settings.app_rules.remove(index);
                                    let remaining = settings.app_rules.len();
                                    view.persist(settings, cx);
                                    if view.settings.app_rules.len() == remaining {
                                        view.selected_app = None;
                                    }
                                })),
                        ),
                )
            })
            .when_some(self.import_preview.clone(), |pane, preview| {
                pane.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .p_2()
                        .child(format!(
                            "WGestures preview: {} global + {} app rules{}",
                            preview.global_bindings.len(),
                            preview.app_rules.len(),
                            if preview.options.has_settings() {
                                " + settings"
                            } else {
                                ""
                            },
                        ))
                        .child(
                            Button::new("apply-wg-import")
                                .label("Replace with imported rules")
                                .disabled(
                                    preview.global_bindings.is_empty()
                                        && preview.app_rules.is_empty()
                                        && !preview.options.has_settings(),
                                )
                                .on_click(cx.listener(|view, _, _, cx| {
                                    if let Some(preview) = view.import_preview.take() {
                                        if !preview.global_bindings.is_empty() {
                                            view.settings.bindings = preview.global_bindings;
                                        }
                                        view.settings.app_rules = preview.app_rules;
                                        let pause_hotkey = preview.options.pause_hotkey;
                                        preview.options.apply(&mut view.settings);
                                        view.selected_app = None;
                                        if view.save(cx)
                                            && let Some(hotkey) = pause_hotkey
                                            && let Err(error) =
                                                super::apply_gesture_pause_hotkey(hotkey, cx)
                                        {
                                            view.message =
                                                Some(format!("Rules saved. Pause hotkey: {error}"));
                                        }
                                    }
                                })),
                        ),
                )
            })
            .child(
                div()
                    .id("gesture-bindings-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(active_bindings.into_iter().enumerate().map(|(i, b)| {
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px_2()
                            .py_1()
                            .child(format!(
                                "{}: {}  [{}]  →  {}",
                                b.trigger.label(),
                                b.pattern.label(),
                                b.name,
                                b.action.summary()
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .child(
                                        Button::new(("edit-gesture", i))
                                            .icon(IconName::Pencil)
                                            .ghost()
                                            .tooltip("Edit rule")
                                            .accessibility_label(format!("Edit {}", b.name))
                                            .on_click(cx.listener(move |view, _, window, cx| {
                                                view.begin_edit(Some(i), window, cx)
                                            })),
                                    )
                                    .child(
                                        Button::new(("del-gesture", i))
                                            .icon(IconName::Close)
                                            .ghost()
                                            .tooltip("Remove rule")
                                            .accessibility_label(format!("Remove {}", b.name))
                                            .on_click(cx.listener(move |view, _, _, cx| {
                                                let list = view.active_bindings_mut();
                                                if i < list.len() {
                                                    list.remove(i);
                                                    view.save(cx);
                                                }
                                            })),
                                    ),
                            )
                    })),
            )
            .child(
                Button::new("new-gesture").label("New rule").on_click(
                    cx.listener(|editor, _, window, cx| editor.begin_edit(None, window, cx)),
                ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().min_w_0().child(
                        Input::new(&self.new_app_proc).aria_label("Application process name"),
                    ))
                    .child(
                        Button::new("browse-app-executable")
                            .icon(IconName::FolderOpen)
                            .ghost()
                            .accessibility_label("Choose executable")
                            .tooltip("Choose executable")
                            .on_click(
                                cx.listener(|_, _, window, cx| Self::browse_program(window, cx)),
                            ),
                    )
                    .child(div().w(px(150.)).child(
                        Input::new(&self.new_app_class).aria_label("Application window class"),
                    ))
                    .child(
                        Button::new("add-app-custom")
                            .label("+ Custom Rules")
                            .on_click(
                                cx.listener(|view, _, _, cx| view.select_or_create_app(false, cx)),
                            ),
                    )
                    .child(
                        Button::new("add-app-disable")
                            .label("+ Disable in App")
                            .ghost()
                            .on_click(
                                cx.listener(|view, _, _, cx| view.select_or_create_app(true, cx)),
                            ),
                    ),
            )
            .when_some(self.message.clone(), |pane, msg| {
                pane.child(
                    div()
                        .id("gesture-editor-status")
                        .role(Role::Status)
                        .aria_label(msg.clone())
                        .text_sm()
                        .child(msg),
                )
            })
            .into_any_element()
    }
}
