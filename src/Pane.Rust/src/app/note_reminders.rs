use super::{Mode, WindowHost};
use crate::{
    clipboard,
    notes::{self, Reminder},
};
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Icon};
use gpui_kit::prelude::*;
use gpui_kit::*;

#[derive(Default)]
struct Scheduler {
    wait: Option<Task<()>>,
    popup: Option<(i64, i64, AnyWindowHandle)>,
}

impl Global for Scheduler {}

pub(super) fn install(notes: AnyWindowHandle, cx: &mut App) -> Result<(), String> {
    cx.set_global(Scheduler::default());
    let events = notes
        .update(cx, |_, window, _| crate::platform::power::listen(window))
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    let listener = cx.spawn(async move |cx| {
        while events.recv().await.is_ok() {
            cx.update(reschedule);
        }
    });
    WindowHost::hold(notes, listener, cx);
    reschedule(cx);
    Ok(())
}

pub(crate) fn reschedule(cx: &mut App) {
    if cx.global::<Scheduler>().popup.is_some() {
        return;
    }
    let read = cx.background_spawn(async {
        let directory = clipboard::data_directory()?;
        std::fs::create_dir_all(&directory)?;
        let db = notes::open(&directory.join("notes.sqlite3"))?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(notes::next_reminder(&db)?)
    });
    let task = cx.spawn(async move |cx| {
        match read.await {
            Ok(Some(reminder)) => {
                let now = chrono::Utc::now().timestamp();
                let wait = reminder.due.saturating_sub(now);
                if wait > 0 {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(wait as u64))
                        .await;
                    // Re-read the persisted record after waiting so edited or recycled notes cannot fire.
                    cx.update(reschedule);
                } else {
                    cx.update(|cx| {
                        if let Err(error) = show(reminder, cx) {
                            super::report_note_error(error, cx);
                        }
                    });
                }
            }
            Ok(None) => {}
            Err(error) => cx.update(|cx| super::report_note_error(error.to_string(), cx)),
        }
    });
    cx.global_mut::<Scheduler>().wait = Some(task);
}

pub(crate) fn changed(note: i64, next: Option<i64>, cx: &mut App) {
    if let Some((shown, due, handle)) = cx.global::<Scheduler>().popup
        && shown == note
        && Some(due) != next
    {
        cx.global_mut::<Scheduler>().popup = None;
        super::note_capsules::highlight(None, cx);
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
    reschedule(cx);
}

pub(crate) fn next_local_preset(evening: bool) -> Option<i64> {
    let now = chrono::Local::now();
    let hour = if evening { 18 } else { 9 };
    let today = now.date_naive().and_hms_opt(hour, 0, 0)?;
    let next = if evening && now.naive_local() < today {
        today
    } else {
        today.checked_add_days(chrono::Days::new(1))?
    };
    next.and_local_timezone(chrono::Local)
        .earliest()
        .map(|due| due.timestamp())
}

fn show(reminder: Reminder, cx: &mut App) -> Result<(), String> {
    let note = reminder.note;
    super::note_capsules::highlight(Some(note), cx);
    let due = reminder.due;
    let mut bounds = Bounds::centered(None, size(px(325.), px(135.)), cx);
    if let Some(display) = cx.primary_display() {
        let work = display.visible_bounds();
        bounds.origin = point(
            work.origin.x + work.size.width - bounds.size.width - px(16.),
            work.origin.y + work.size.height - bounds.size.height - px(16.),
        );
    }
    let options = WindowOptions {
        kind: WindowKind::PopUp,
        titlebar: None,
        show: false,
        is_resizable: false,
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_background: WindowBackgroundAppearance::Blurred,
        ..Default::default()
    };
    let (handle, view) = WindowHost::open(options, Mode::Passive, cx, |window, cx| {
        window.set_window_title("spark233 Note Reminder");
        cx.new(|_| Popup {
            reminder,
            busy: false,
            error: None,
        })
    })?;
    let view = view.downgrade();
    handle
        .update(cx, |_, window, cx| {
            window.on_window_should_close(cx, move |window, cx| {
                let _ = view.update(cx, |view, cx| view.finish(false, window, cx));
                false
            });
            WindowHost::show(window, cx);
        })
        .map_err(|error| error.to_string())?;
    cx.global_mut::<Scheduler>().popup = Some((note, due, handle));
    Ok(())
}

struct Popup {
    reminder: Reminder,
    busy: bool,
    error: Option<String>,
}

impl Popup {
    fn finish(&mut self, open: bool, window: &Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let reminder = self.reminder.clone();
        self.busy = true;
        let save = cx.background_spawn(async move {
            let db = notes::open(&clipboard::data_directory()?.join("notes.sqlite3"))?;
            notes::acknowledge_reminder(&db, reminder.note, reminder.due)?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(reminder.note)
        });
        cx.spawn_in(window, async move |owner, cx| {
            let result = save.await;
            let _ = cx.update(|window, cx| {
                let _ = owner.update(cx, |owner, cx| match result {
                    Ok(note) => {
                        window.remove_window();
                        cx.global_mut::<Scheduler>().popup = None;
                        super::note_capsules::highlight(None, cx);
                        if open {
                            cx.defer(move |cx| super::open_note(note, cx));
                        }
                        reschedule(cx);
                    }
                    Err(error) => {
                        owner.busy = false;
                        owner.error = Some(error.to_string());
                        cx.notify();
                    }
                });
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for Popup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = if self.reminder.title.trim().is_empty() {
            crate::i18n::tr("无标题便签", "Untitled note")
        } else {
            &self.reminder.title
        };
        div()
            .size_full()
            .p_4()
            .flex()
            .flex_col()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .window_control_area(WindowControlArea::Drag)
                    .child(Icon::new(IconName::Timer).size(px(14.)))
                    .child(crate::i18n::tr("便签提醒", "Note reminder")),
            )
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_clamp(2)
                    .child(title.to_owned()),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("dismiss-note-reminder")
                            .label(crate::i18n::tr("关闭提示", "Dismiss"))
                            .ghost()
                            .disabled(self.busy)
                            .on_click(
                                cx.listener(|view, _, window, cx| view.finish(false, window, cx)),
                            ),
                    )
                    .child(
                        Button::new("open-reminder-note")
                            .primary()
                            .label(crate::i18n::tr("打开便签", "Open note"))
                            .disabled(self.busy)
                            .on_click(
                                cx.listener(|view, _, window, cx| view.finish(true, window, cx)),
                            ),
                    ),
            )
            .when_some(self.error.clone(), |pane, error| {
                pane.child(Alert::error("note-reminder-error", error))
            })
    }
}
