use crate::{
    app,
    i18n::tr,
    platform,
    power_timer::{self, ClockChange, LauncherAction, PowerAction, Schedule},
};
use chrono::{Duration, Local};
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;

pub struct TimerPanel {
    input: Entity<InputState>,
    action: PowerAction,
    current: Option<Schedule>,
    armed: Option<Task<()>>,
    reminder: Option<AnyWindowHandle>,
    execution: Option<Task<()>>,
    probe: bool,
    status: Option<TimerStatus>,
}

enum TimerStatus {
    InvalidTime,
    Missed,
    Error(String),
    Probe(PowerAction),
}

impl TimerStatus {
    fn text(&self) -> String {
        match self {
            Self::InvalidTime => tr(
                "请输入时间或 1 分钟至 24 小时的延迟",
                "請輸入時間或 1 分鐘至 24 小時的延遲",
                "Enter a time or a delay between 1 minute and 24 hours",
            )
            .to_owned(),
            Self::Missed => tr(
                "定时已过期，未执行",
                "定時已過期，未執行",
                "The scheduled time has passed",
            )
            .to_owned(),
            Self::Error(error) => error.clone(),
            Self::Probe(action) => format!("Probe reached {}", action.name()),
        }
    }
}

impl TimerPanel {
    pub fn new(window: &mut Window, probe: bool, cx: &mut Context<Self>) -> Self {
        Self {
            input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("23:30")
                    .default_value(tr("30 分钟", "30 分鐘", "30 min"))
            }),
            action: PowerAction::Shutdown,
            current: None,
            armed: None,
            reminder: None,
            execution: None,
            probe,
            status: None,
        }
    }

    pub fn command(
        &mut self,
        command: LauncherAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            LauncherAction::Open => app::show_timer_window(window, cx),
            LauncherAction::Cancel => self.cancel(cx),
            LauncherAction::Schedule(schedule) => {
                let at = schedule.at.max(Local::now() + power_timer::REMINDER);
                self.set(Schedule { at, ..schedule }, window, cx);
                app::show_timer_window(window, cx);
            }
        }
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.current = None;
        app::set_tray_timer(None, cx);
        self.armed = None;
        self.dismiss_reminder(cx);
        self.status = None;
        cx.notify();
    }

    fn dismiss_reminder(&mut self, cx: &mut Context<Self>) {
        if let Some(reminder) = self.reminder.take() {
            cx.defer(move |cx| {
                let _ = reminder.update(cx, |_, window, _| window.remove_window());
            });
        }
    }

    fn set(&mut self, schedule: Schedule, window: &mut Window, cx: &mut Context<Self>) {
        if self.current != Some(schedule) {
            self.dismiss_reminder(cx);
        }
        self.current = Some(schedule);
        app::set_tray_timer(self.current, cx);
        self.status = None;
        self.arm(schedule, window, cx);
        cx.notify();
    }

    fn arm(&mut self, schedule: Schedule, window: &mut Window, cx: &mut Context<Self>) {
        let left = schedule.at - Local::now();
        if left <= power_timer::REMINDER {
            if self.reminder.is_none() {
                match app::open_power_reminder(
                    schedule,
                    window.window_handle(),
                    cx.weak_entity(),
                    cx,
                ) {
                    Ok(reminder) => self.reminder = Some(reminder),
                    Err(error) => self.status = Some(TimerStatus::Error(error)),
                }
            }
        } else {
            self.dismiss_reminder(cx);
        }
        let next = if left <= power_timer::REMINDER {
            left
        } else {
            left - power_timer::REMINDER
        };
        let timer = cx
            .background_executor()
            .timer(next.to_std().unwrap_or_default());
        self.armed = Some(cx.spawn_in(window, async move |view, cx| {
            timer.await;
            let _ = cx.update(|window, cx| {
                let _ = view.update(cx, |view, cx| {
                    if view.current != Some(schedule) {
                        return;
                    }
                    if Local::now() < schedule.at {
                        view.arm(schedule, window, cx);
                    } else {
                        view.execute(schedule, window, cx);
                    }
                    cx.notify();
                });
            });
        }));
    }

    fn execute(&mut self, schedule: Schedule, window: &Window, cx: &mut Context<Self>) {
        self.cancel(cx);
        if self.probe {
            self.status = Some(TimerStatus::Probe(schedule.action));
            return;
        }
        let result = cx.background_spawn(async move { platform::power::execute(schedule.action) });
        self.execution = Some(cx.spawn_in(window, async move |view, cx| {
            let result = result.await;
            let _ = cx.update(|window, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.execution = None;
                    if let Err(error) = result {
                        view.status = Some(TimerStatus::Error(error.to_string()));
                        if !platform::visible(window) {
                            app::show_timer_window(window, cx);
                        }
                    }
                    cx.notify();
                });
            });
        }));
    }

    pub fn clock_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(schedule) = self.current {
            match schedule.clock_changed(Local::now()) {
                ClockChange::Missed => {
                    self.cancel(cx);
                    self.status = Some(TimerStatus::Missed);
                }
                ClockChange::Recalculate(schedule) => self.set(schedule, window, cx),
            }
            cx.notify();
        }
    }

    fn postpone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(schedule) = self.current {
            self.set(
                Schedule {
                    at: Local::now() + Duration::minutes(10),
                    ..schedule
                },
                window,
                cx,
            );
        }
    }
}

impl Render for TimerPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(tr("定时关机", "定時關機", "Power timer"))
                    .child(
                        Button::new("timer-close")
                            .icon(IconName::X)
                            .ghost()
                            .tooltip(tr("关闭", "關閉", "Close"))
                            .accessibility_label(tr("关闭定时关机", "關閉定時關機", "Close timer"))
                            .on_click(|_, window, cx| app::dismiss(window, cx, true)),
                    ),
            )
            .child(
                div().flex().gap_1().children(
                    [
                        PowerAction::Shutdown,
                        PowerAction::Restart,
                        PowerAction::Sleep,
                    ]
                    .into_iter()
                    .map(|action| {
                        Button::new(("timer-action", action as usize))
                            .label(action.name())
                            .when(self.action != action, |button| button.ghost())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.action = action;
                                cx.notify();
                            }))
                    }),
                ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.input).aria_label(tr(
                                "时间或延迟",
                                "時間或延遲",
                                "30 min or 23:30",
                            ))),
                    )
                    .child(
                        Button::new("timer-schedule")
                            .label(tr("设定", "設定", "Schedule"))
                            .disabled(self.execution.is_some())
                            .on_click(cx.listener(|this, _, window, cx| {
                                let value = this.input.read(cx).value();
                                let keyword = match this.action {
                                    PowerAction::Shutdown => "shutdown",
                                    PowerAction::Restart => "restart",
                                    PowerAction::Sleep => "sleep",
                                };
                                let value = format!("{keyword} {}", value.trim());
                                if let Some(LauncherAction::Schedule(schedule)) =
                                    power_timer::launcher_action(&value, Local::now())
                                {
                                    this.set(schedule, window, cx);
                                } else {
                                    this.status = Some(TimerStatus::InvalidTime);
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .when_some(self.current, |pane, schedule| {
                pane.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(schedule.label())
                        .child(
                            Button::new("timer-cancel")
                                .label(tr("取消定时", "取消定時", "Cancel timer"))
                                .ghost()
                                .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                        ),
                )
            })
            .when_some(
                self.status.as_ref().map(TimerStatus::text),
                |pane, status| {
                    pane.child(
                        div()
                            .id("timer-status")
                            .role(Role::Status)
                            .aria_label(status.clone())
                            .text_sm()
                            .child(status),
                    )
                },
            )
    }
}

pub struct PowerReminder {
    pub schedule: Schedule,
    pub window: AnyWindowHandle,
    pub timer: WeakEntity<TimerPanel>,
}

impl Render for PowerReminder {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (cancel_timer, postpone_timer) = (self.timer.clone(), self.timer.clone());
        let handle = self.window;
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_between()
            .p_4()
            .child(self.schedule.label())
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("reminder-cancel")
                            .label(tr("取消定时", "取消定時", "Cancel timer"))
                            .ghost()
                            .on_click(move |_, _, cx| {
                                let timer = cancel_timer.clone();
                                cx.defer(move |cx| {
                                    let _ = timer.update(cx, |timer, cx| timer.cancel(cx));
                                });
                            }),
                    )
                    .child(
                        Button::new("reminder-postpone")
                            .label(tr("推迟 10 分钟", "延後 10 分鐘", "Postpone 10 min"))
                            .on_click(move |_, _, cx| {
                                let timer = postpone_timer.clone();
                                cx.defer(move |cx| {
                                    let _ = handle.update(cx, |_, window, cx| {
                                        let _ = timer
                                            .update(cx, |timer, cx| timer.postpone(window, cx));
                                    });
                                });
                            }),
                    ),
            )
    }
}
