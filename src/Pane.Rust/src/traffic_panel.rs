use crate::{
    app,
    traffic::{self, Rate, Sampler},
    traffic_service::{
        self, Connections, Control, HistoryPage, HistoryQuery, RankingMode, Snapshot, Transport,
    },
};
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::chart::LineChart;
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::time::Instant;

#[derive(Default)]
pub struct Monitor {
    pub detail: Option<AnyWindowHandle>,
    pub card: Option<AnyWindowHandle>,
    pub workspace: bool,
    state: Sampler,
    sampling: Option<Task<()>>,
    paused: bool,
}

impl Monitor {
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.paused || (self.detail.is_none() && self.card.is_none() && !self.workspace) {
            self.sampling = None;
            self.state = Sampler::default();
        } else if self.sampling.is_none() {
            self.sampling = Some(cx.spawn(async move |view, cx| {
                loop {
                    let (at, counters) = cx
                        .background_spawn(async { (Instant::now(), traffic::physical_adapters()) })
                        .await;
                    if view
                        .update(cx, |view, cx| {
                            view.state.update(counters, at);
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                    cx.background_executor().timer(traffic::INTERVAL).await;
                }
            }));
        }
        cx.notify();
    }
}

pub struct TrafficPanel {
    monitor: Entity<Monitor>,
    compact: bool,
    embedded: bool,
    _updates: Subscription,
    service_status: Option<String>,
    service_missing: bool,
    service_task: Option<Task<()>>,
    process_stop: Option<std::sync::mpsc::Sender<Control>>,
    process_task: Option<Task<()>>,
    process_snapshot: Option<Snapshot>,
    ranking: RankingMode,
    inspection: Option<Inspection>,
    inspector_task: Option<Task<()>>,
    inspection_error: Option<String>,
}

enum Inspection {
    History {
        query: HistoryQuery,
        page: Option<HistoryPage>,
    },
    Connections {
        instance: String,
        name: String,
        pid: u64,
        protocol: Transport,
        page: Option<Connections>,
    },
}

impl TrafficPanel {
    pub fn new(monitor: Entity<Monitor>, compact: bool, cx: &mut Context<Self>) -> Self {
        let update = cx.observe(&monitor, |_, _, cx| cx.notify());
        let mut panel = Self {
            monitor,
            compact,
            embedded: false,
            _updates: update,
            service_status: None,
            service_missing: false,
            service_task: None,
            process_stop: None,
            process_task: None,
            process_snapshot: None,
            ranking: RankingMode::Rate,
            inspection: None,
            inspector_task: None,
            inspection_error: None,
        };
        if !compact {
            panel.check_service(cx);
        }
        panel
    }

    pub(crate) fn embedded(monitor: Entity<Monitor>, cx: &mut Context<Self>) -> Self {
        let mut panel = Self::new(monitor, false, cx);
        panel.embedded = true;
        panel
    }

    fn show_history(
        &mut self,
        instance: Option<String>,
        grouped: bool,
        hours: i64,
        cx: &mut Context<Self>,
    ) {
        let to = chrono::Utc::now();
        let from = to - chrono::Duration::hours(hours);
        let resolution = if hours > 48 { 3600 } else { 60 };
        let from = chrono::DateTime::from_timestamp(
            from.timestamp().div_euclid(i64::from(resolution)) * i64::from(resolution),
            0,
        )
        .expect("current traffic history interval");
        let query = HistoryQuery {
            from,
            to,
            resolution,
            instance,
            by_application: grouped,
        };
        self.load_history(query, None, cx);
    }

    fn load_history(&mut self, query: HistoryQuery, next: Option<String>, cx: &mut Context<Self>) {
        self.inspection = Some(Inspection::History {
            query: query.clone(),
            page: None,
        });
        self.inspection_error = None;
        let read =
            cx.background_spawn(async move { traffic_service::history(&query, next.as_deref()) });
        self.inspector_task = Some(cx.spawn(async move |view, cx| {
            let result = read.await;
            let _ = view.update(cx, |view, cx| {
                if let Some(Inspection::History { page, .. }) = &mut view.inspection {
                    match result {
                        Ok(result) => *page = Some(result),
                        Err(error) => view.inspection_error = Some(error.to_string()),
                    }
                }
                view.inspector_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn load_connections(
        &mut self,
        instance: String,
        name: String,
        pid: u64,
        protocol: Transport,
        cx: &mut Context<Self>,
    ) {
        self.inspection = Some(Inspection::Connections {
            instance: instance.clone(),
            name,
            pid,
            protocol,
            page: None,
        });
        self.inspection_error = None;
        let read =
            cx.background_spawn(
                async move { traffic_service::connections(&instance, pid, protocol) },
            );
        self.inspector_task = Some(cx.spawn(async move |view, cx| {
            let result = read.await;
            let _ = view.update(cx, |view, cx| {
                if let Some(Inspection::Connections { page, .. }) = &mut view.inspection {
                    match result {
                        Ok(result) => *page = Some(result),
                        Err(error) => view.inspection_error = Some(error.to_string()),
                    }
                }
                view.inspector_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn toggle_processes(&mut self, cx: &mut Context<Self>) {
        if let Some(stop) = self.process_stop.take() {
            let _ = stop.send(Control::Stop);
            self.process_task = None;
            self.process_snapshot = None;
            self.service_status = None;
            cx.notify();
            return;
        }
        match traffic_service::monitor(self.ranking) {
            Ok((stop, updates)) => {
                self.process_stop = Some(stop);
                self.service_status = Some("Starting process sampling".to_owned());
                self.process_task = Some(cx.spawn(async move |view, cx| {
                    while let Ok(sample) = updates.recv().await {
                        if view
                            .update(cx, |view, cx| {
                                match sample {
                                    Ok(sample) => {
                                        if sample.mode != view.ranking {
                                            return;
                                        }
                                        view.service_status =
                                            Some(format!("Collector quality: {}", sample.quality));
                                        view.service_missing = false;
                                        view.process_snapshot = Some(sample);
                                    }
                                    Err(error) => {
                                        view.service_missing = traffic_service::is_missing(&error);
                                        view.service_status = Some(error.to_string());
                                        view.process_snapshot = None;
                                    }
                                }
                                cx.notify();
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    let _ = view.update(cx, |view, cx| {
                        view.process_stop = None;
                        view.process_task = None;
                        cx.notify();
                    });
                }));
            }
            Err(error) => self.service_status = Some(error.to_string()),
        }
        cx.notify();
    }

    fn check_service(&mut self, cx: &mut Context<Self>) {
        self.service_status = Some("Checking process service".into());
        let check = cx.background_spawn(async { traffic_service::status() });
        self.service_task = Some(cx.spawn(async move |view, cx| {
            let result = check.await;
            let _ = view.update(cx, |view, cx| {
                view.service_missing = result.as_ref().is_err_and(traffic_service::is_missing);
                view.service_status = Some(match result {
                    Ok(true) => "Process collection enabled".to_owned(),
                    Ok(false) => "Process collection disabled".to_owned(),
                    Err(_) if view.service_missing => "Process service is not installed".to_owned(),
                    Err(error) => error.to_string(),
                });
                view.service_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn install_service(&mut self, cx: &mut Context<Self>) {
        self.service_status = Some("Installing process service".into());
        let install = cx.background_spawn(async { traffic_service::install() });
        self.service_task = Some(cx.spawn(async move |view, cx| {
            let result = install.await;
            let _ = view.update(cx, |view, cx| {
                view.service_task = None;
                match result {
                    Ok(()) => view.check_service(cx),
                    Err(error) => view.service_status = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

fn speed(rate: f64) -> String {
    if rate >= 1024. * 1024. {
        format!("{:.1} MiB/s", rate / (1024. * 1024.))
    } else if rate >= 1024. {
        format!("{:.1} KiB/s", rate / 1024.)
    } else {
        format!("{:.0} B/s", rate)
    }
}

fn total(bytes: u64) -> String {
    speed(bytes as f64).trim_end_matches("/s").to_owned()
}

impl Render for TrafficPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(inspection) = &self.inspection {
            let back = Button::new("traffic-back")
                .icon(IconName::ArrowLeft)
                .ghost()
                .tooltip("Back to live")
                .accessibility_label("Back to live")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.inspection = None;
                    this.inspector_task = None;
                    cx.notify();
                }));
            let root = div().size_full().flex().flex_col().gap_2().p_3();
            let pane = match inspection {
                Inspection::History { query, page } => {
                    let instance = query.instance.clone();
                    let grouped = query.by_application;
                    let ranges = [(1, "Last hour"), (24, "Last day"), (168, "Last week")];
                    let active = query.to.signed_duration_since(query.from).num_hours();
                    root.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(back)
                            .child("Recorded traffic"),
                    )
                    .child(div().flex().gap_1().children(ranges.into_iter().map(
                        |(hours, label)| {
                            let instance = instance.clone();
                            Button::new(label)
                                .label(label)
                                .when(active != hours, |button| button.ghost())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.show_history(instance.clone(), grouped, hours, cx)
                                }))
                        },
                    )))
                    .when_some(page.as_ref(), |pane, page| {
                        let summary = page.totals.map_or_else(
                            || format!("Coverage: {}", page.coverage),
                            |(received, sent)| {
                                format!(
                                    "Recorded ↓ {}  ↑ {} · {}",
                                    total(received),
                                    total(sent),
                                    page.coverage
                                )
                            },
                        );
                        let summary = div()
                            .id("traffic-history-summary")
                            .role(Role::Status)
                            .aria_label(summary.clone())
                            .text_sm()
                            .child(summary);
                        pane.child(summary)
                            .child(
                                div()
                                    .id("traffic-history-rows")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .children(page.rows.iter().map(|row| {
                                        div()
                                            .flex()
                                            .gap_2()
                                            .text_sm()
                                            .when_some(row.timestamp.clone(), |row, time| {
                                                row.child(div().w(px(100.)).child(time))
                                            })
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .child(row.name.clone()),
                                            )
                                            .child(div().w(px(84.)).child(total(row.received)))
                                            .child(div().w(px(84.)).child(total(row.sent)))
                                    })),
                            )
                            .when_some(page.next.clone(), |pane, next| {
                                let query = query.clone();
                                pane.child(
                                    Button::new("traffic-next-page")
                                        .label("Next page")
                                        .ghost()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.load_history(query.clone(), Some(next.clone()), cx)
                                        })),
                                )
                            })
                    })
                }
                Inspection::Connections {
                    instance,
                    name,
                    pid,
                    protocol,
                    page,
                } => {
                    let pid = *pid;
                    root.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(back)
                            .child(name.clone()),
                    )
                    .child(
                        div().flex().gap_1().children(
                            [(Transport::Tcp, "TCP"), (Transport::Udp, "UDP")]
                                .into_iter()
                                .map(|(kind, label)| {
                                    let (instance, name) = (instance.clone(), name.clone());
                                    Button::new(label)
                                        .label(label)
                                        .when(*protocol != kind, |button| button.ghost())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.load_connections(
                                                instance.clone(),
                                                name.clone(),
                                                pid,
                                                kind,
                                                cx,
                                            );
                                        }))
                                }),
                        ),
                    )
                    .when_some(page.as_ref(), |pane, page| {
                        pane.child(
                            div()
                                .id("traffic-endpoints")
                                .role(Role::List)
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .children(page.rows.iter().enumerate().map(|(index, endpoint)| {
                                    let local = endpoint.local.to_string();
                                    let remote = endpoint.remote.map(|address| address.to_string());
                                    let label = [
                                        Some(local.as_str()),
                                        remote.as_deref(),
                                        endpoint.state.as_deref(),
                                    ]
                                    .into_iter()
                                    .flatten()
                                    .collect::<Vec<_>>()
                                    .join(", ");
                                    div()
                                        .id(("traffic-endpoint", index))
                                        .role(Role::ListItem)
                                        .aria_label(label)
                                        .flex()
                                        .gap_2()
                                        .text_sm()
                                        .child(div().flex_1().child(local))
                                        .child(div().flex_1().child(remote.unwrap_or_default()))
                                        .when_some(endpoint.state.clone(), |row, state| {
                                            row.child(div().w(px(90.)).child(state))
                                        })
                                })),
                        )
                        .when(page.rows.is_empty(), |pane| pane.child("No connections"))
                        .when(page.truncated, |pane| {
                            pane.child("Additional endpoints omitted by the service")
                        })
                    })
                }
            };
            let status = self
                .inspection_error
                .as_deref()
                .or_else(|| self.inspector_task.is_some().then_some("Loading"));
            return pane.when_some(status, |pane, status| {
                pane.child(
                    div()
                        .id("traffic-inspection-status")
                        .role(Role::Status)
                        .aria_label(status.to_owned())
                        .text_sm()
                        .child(status.to_owned()),
                )
            });
        }
        let monitor = self.monitor.read(cx);
        let state = &monitor.state;
        let trend: Vec<_> = state
            .trend
            .front()
            .map(|(start, _)| {
                state
                    .trend
                    .iter()
                    .map(|(at, rate)| (at.duration_since(*start).as_secs_f64(), *rate))
                    .collect()
            })
            .unwrap_or_default();
        let rate = state.rate;
        let status = if monitor.paused {
            Some("Paused".to_owned())
        } else if let Some(error) = &state.error {
            Some(error.clone())
        } else if state.adapters.is_empty() {
            Some("No active physical adapters".to_owned())
        } else if rate.is_none() {
            Some("Sampling".to_owned())
        } else {
            None
        };
        let paused = monitor.paused;
        let pinned = monitor.card.is_some();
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
                    .child("Network traffic")
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .when(!self.compact, |tools| {
                                tools
                                    .child(
                                        Button::new("traffic-pause")
                                            .icon(if paused {
                                                IconName::Play
                                            } else {
                                                IconName::Pause
                                            })
                                            .ghost()
                                            .tooltip(if paused {
                                                "Resume sampling"
                                            } else {
                                                "Pause sampling"
                                            })
                                            .accessibility_label(if paused {
                                                "Resume sampling"
                                            } else {
                                                "Pause sampling"
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.monitor.update(cx, |monitor, cx| {
                                                    monitor.paused = !monitor.paused;
                                                    monitor.refresh(cx);
                                                })
                                            })),
                                    )
                                    .child(
                                        Button::new("traffic-pin")
                                            .icon(IconName::Pin)
                                            .ghost()
                                            .tooltip(if pinned {
                                                "Remove desktop card"
                                            } else {
                                                "Pin to desktop"
                                            })
                                            .accessibility_label(if pinned {
                                                "Remove desktop card"
                                            } else {
                                                "Pin to desktop"
                                            })
                                            .on_click(|_, _, cx| {
                                                cx.defer(app::toggle_traffic_card)
                                            }),
                                    )
                            })
                            .when(self.compact, |tools| {
                                tools.child(
                                    Button::new("traffic-detail")
                                        .icon(IconName::Maximize)
                                        .ghost()
                                        .tooltip("Open traffic details")
                                        .accessibility_label("Open traffic details")
                                        .on_click(|_, _, cx| cx.defer(app::show_traffic)),
                                )
                            })
                            .when(!self.embedded, |tools| {
                                tools.child(
                                    Button::new("traffic-close")
                                        .icon(IconName::X)
                                        .ghost()
                                        .tooltip("Close")
                                        .accessibility_label("Close traffic")
                                        .on_click(|_, window, _| window.remove_window()),
                                )
                            }),
                    ),
            )
            .when_some(rate, |pane, rate| {
                pane.child(
                    div()
                        .flex()
                        .justify_between()
                        .gap_2()
                        .child(format!("Download {}", speed(rate.download)))
                        .child(format!("Upload {}", speed(rate.upload))),
                )
            })
            .when(!self.compact && !state.adapters.is_empty(), |pane| {
                pane.child(div().truncate().text_sm().child(state.adapters.join(" · ")))
            })
            .when(trend.len() >= 2, |pane| {
                pane.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .gap_2()
                        .child(
                            div().flex_1().min_w_0().child(
                                LineChart::new(trend.clone())
                                    .x(|point: &(f64, Rate)| point.0.to_string())
                                    .y(|point| point.1.download)
                                    .x_axis(false)
                                    .y_axis(false)
                                    .linear()
                                    .stroke(rgb(0x3b82f6)),
                            ),
                        )
                        .child(
                            div().flex_1().min_w_0().child(
                                LineChart::new(trend)
                                    .x(|point: &(f64, Rate)| point.0.to_string())
                                    .y(|point| point.1.upload)
                                    .x_axis(false)
                                    .y_axis(false)
                                    .linear()
                                    .stroke(rgb(0x16a085)),
                            ),
                        ),
                )
            })
            .when_some(status, |pane, status| {
                pane.child(div().text_sm().child(status))
            })
            .when(!self.compact, |pane| {
                pane.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new("traffic-processes")
                                .label(if self.process_stop.is_some() {
                                    "Stop process monitor"
                                } else {
                                    "Monitor processes"
                                })
                                .ghost()
                                .disabled(self.service_task.is_some())
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_processes(cx))),
                        )
                        .child(
                            Button::new("traffic-history")
                                .label("History")
                                .ghost()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_history(None, true, 24, cx)
                                })),
                        )
                        .child(
                            Button::new("traffic-service-check")
                                .label("Check process service")
                                .ghost()
                                .disabled(
                                    self.service_task.is_some() || self.process_stop.is_some(),
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.check_service(cx))),
                        ),
                )
                .when_some(self.service_status.clone(), |pane, status| {
                    pane.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .id("traffic-service-status")
                                    .role(Role::Status)
                                    .aria_label(status.clone())
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .child(status),
                            )
                            .when(self.service_missing, |row| {
                                row.child(
                                    Button::new("install-process-service")
                                        .label("Install process service")
                                        .disabled(
                                            self.service_task.is_some()
                                                || self.process_stop.is_some(),
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.install_service(cx)),
                                        ),
                                )
                            }),
                    )
                })
            })
            .when_some(self.process_snapshot.as_ref(), |pane, snapshot| {
                let rate =
                    |value: Option<f64>| value.map(speed).unwrap_or_else(|| String::from("-"));
                pane.child(
                    div()
                        .id("traffic-process-list")
                        .role(Role::List)
                        .max_h(px(120.))
                        .overflow_y_scroll()
                        .children(snapshot.rows.iter().map(|row| {
                            let cumulative = snapshot.mode == RankingMode::AppRun;
                            let display = if cumulative {
                                row.app_run.as_ref().map_or(
                                    (String::from("-"), String::from("-")),
                                    |run| {
                                        let total = |bytes| {
                                            speed(bytes as f64).trim_end_matches("/s").to_owned()
                                        };
                                        (total(run.received), total(run.sent))
                                    },
                                )
                            } else {
                                (rate(row.download), rate(row.upload))
                            };
                            let label = if cumulative {
                                row.app_run.as_ref().map_or_else(
                                    || row.name.clone(),
                                    |run| {
                                        format!(
                                            "{} · {} process(es){}",
                                            row.name,
                                            run.members,
                                            if run.partial { " · partial" } else { "" }
                                        )
                                    },
                                )
                            } else {
                                format!("{} ({})", row.name, row.pid)
                            };
                            let (instance, process, pid) =
                                (row.instance_id.clone(), row.name.clone(), row.pid);
                            let history = instance.clone();
                            div()
                                .id(SharedString::from(row.id.clone()))
                                .role(Role::ListItem)
                                .aria_label(format!(
                                    "{label}, received {}, sent {}",
                                    display.0, display.1
                                ))
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_sm()
                                .child(div().flex_1().min_w_0().truncate().child(label))
                                .child(div().w(px(100.)).child(display.0))
                                .child(div().w(px(100.)).child(display.1))
                                .when(!cumulative, |row| {
                                    row.child(
                                        Button::new(("traffic-history-for", pid))
                                            .icon(IconName::Clock)
                                            .ghost()
                                            .tooltip("Process history")
                                            .accessibility_label("Process history")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.show_history(
                                                    Some(history.clone()),
                                                    false,
                                                    24,
                                                    cx,
                                                )
                                            })),
                                    )
                                    .child(
                                        Button::new(("traffic-connections-for", pid))
                                            .icon(IconName::Network)
                                            .ghost()
                                            .tooltip("Connections")
                                            .accessibility_label("Connections")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.load_connections(
                                                    instance.clone(),
                                                    process.clone(),
                                                    pid,
                                                    Transport::Tcp,
                                                    cx,
                                                )
                                            })),
                                    )
                                    .child(
                                        Button::new(("traffic-folder-for", pid))
                                            .icon(IconName::FolderOpen)
                                            .ghost()
                                            .tooltip("Open process file location")
                                            .accessibility_label("Open process file location")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(path) =
                                                    crate::platform::host::process_path_for_pid(
                                                        pid as u32,
                                                    )
                                                    && let Err(error) =
                                                        crate::platform::host::reveal_in_explorer(
                                                            &path,
                                                        )
                                                {
                                                    this.inspection_error = Some(error.to_string());
                                                    cx.notify();
                                                }
                                            })),
                                    )
                                    .child(
                                        Button::new(("traffic-props-for", pid))
                                            .icon(IconName::FileText)
                                            .ghost()
                                            .tooltip("Process file properties")
                                            .accessibility_label("Process file properties")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(path) =
                                                    crate::platform::host::process_path_for_pid(
                                                        pid as u32,
                                                    )
                                                    && let Err(error) =
                                                        crate::platform::host::show_file_properties(
                                                            &path,
                                                        )
                                                {
                                                    this.inspection_error = Some(error.to_string());
                                                    cx.notify();
                                                }
                                            })),
                                    )
                                })
                        })),
                )
            })
            .when(self.process_stop.is_some(), |pane| {
                pane.child(
                    div().flex().gap_1().children(
                        [
                            (RankingMode::Rate, "Live rate"),
                            (RankingMode::AppRun, "Application totals"),
                        ]
                        .into_iter()
                        .map(|(mode, label)| {
                            Button::new(label)
                                .label(label)
                                .when(self.ranking != mode, |button| button.ghost())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.ranking != mode
                                        && let Some(control) = &this.process_stop
                                        && control.send(Control::Ranking(mode)).is_ok()
                                    {
                                        this.ranking = mode;
                                        this.process_snapshot = None;
                                        this.service_status = Some("Loading ranking".to_owned());
                                        cx.notify();
                                    }
                                }))
                        }),
                    ),
                )
            })
    }
}
