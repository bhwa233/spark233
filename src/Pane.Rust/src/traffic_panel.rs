use crate::{
    app,
    traffic::{self, Rate, Sampler},
    traffic_service::{
        self, ApplicationSort, Control, HistoryPage, HistoryQuery, RankingMode, Snapshot,
    },
};
use chrono::{Datelike, Days, Local, LocalResult, NaiveDate, TimeZone, Utc};
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::date_picker::{DatePicker, DatePickerEvent, DatePickerState};
use gpui_kit::component::empty::{Empty, EmptyDescription, EmptyHeader};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, chart::LineChart};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;

#[derive(Default)]
pub struct Monitor {
    pub detail: Option<AnyWindowHandle>,
    pub detail_bounds: Option<(DisplayId, Bounds<Pixels>)>,
    pub card: Option<AnyWindowHandle>,
    pub workspace: bool,
    state: Sampler,
    resources: traffic::ResourceUsage,
    sampling: Option<Task<()>>,
    paused: bool,
}

impl Monitor {
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.paused || (self.detail.is_none() && self.card.is_none() && !self.workspace) {
            self.sampling = None;
            self.state = Sampler::default();
            self.resources = traffic::ResourceUsage::default();
        } else if self.sampling.is_none() {
            let sampler =
                std::sync::Arc::new(std::sync::Mutex::new(traffic::ResourceUsageSampler::new()));
            self.sampling = Some(cx.spawn(async move |view, cx| {
                loop {
                    let res_sampler = sampler.clone();
                    let (at, counters, resources) = cx
                        .background_spawn(async move {
                            let counters = traffic::physical_adapters();
                            let resources =
                                res_sampler.lock().map(|s| s.sample()).unwrap_or_default();
                            (Instant::now(), counters, resources)
                        })
                        .await;
                    if view
                        .update(cx, |view, cx| {
                            view.state.update(counters, at);
                            view.resources = resources;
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
    focus: FocusHandle,
    history: Option<History>,
    history_visible: bool,
    history_keyword: Entity<InputState>,
    history_sort: ApplicationSort,
    _history_input: Subscription,
    history_dates: [Entity<DatePickerState>; 2],
    _history_date_changes: [Subscription; 2],
    history_confirm_clear: bool,
    history_notice: Option<&'static str>,
    inspector_task: Option<Task<()>>,
    inspection_error: Option<String>,
    process_filter: Entity<InputState>,
    _process_filter: Subscription,
    active_only: bool,
    process_sort: Option<(ProcessSortColumn, bool)>,
    process_icons: HashMap<String, Option<PathBuf>>,
    icon_loading: HashSet<String>,
    pending_end: Option<EndTarget>,
    ending_task: Option<Task<()>>,
}

#[derive(Clone)]
struct EndTarget {
    name: String,
    pid: u32,
    instances: Vec<(u32, u64)>,
    members: u64,
    whole_app: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProcessSortColumn {
    Name,
    Download,
    Upload,
    RunDownload,
    RunUpload,
}

struct History {
    query: Option<HistoryQuery>,
    page: Option<HistoryPage>,
    number: usize,
    range: HistoryRange,
    process: Option<(String, String)>,
    partial_buckets: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HistoryRange {
    Recent(i64),
    Today,
    Yesterday,
    Month,
    Custom,
}

fn local_day_start(day: NaiveDate) -> Option<chrono::DateTime<Utc>> {
    let mut wall_time = day.and_hms_opt(0, 0, 0)?;
    loop {
        match Local.from_local_datetime(&wall_time) {
            LocalResult::Single(time) => return Some(time.to_utc()),
            LocalResult::Ambiguous(first, second) => return Some(first.min(second).to_utc()),
            LocalResult::None => wall_time += chrono::Duration::minutes(1),
        }
    }
}

impl TrafficPanel {
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    fn render_history_section(&self, cx: &Context<Self>) -> Div {
        let stroke = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let success = cx.theme().success;
        let warning = cx.theme().warning;
        let card_bg = cx.theme().secondary;
        let row_hover = cx.theme().list_hover;
        let fg = cx.theme().foreground;
        let mono = cx.theme().mono_font_family.clone();
        let Some(History {
            query,
            page,
            number,
            range,
            process,
            partial_buckets,
        }) = &self.history
        else {
            return div().flex_1().min_h_0();
        };
        let grouped = process.is_none();
        let process = process.clone();
        let process_name = process.as_ref().map(|(_, name)| name.clone());
        let ranges = [
            (HistoryRange::Recent(15), crate::i18n::tr("15 分钟", "15m")),
            (HistoryRange::Recent(60), crate::i18n::tr("1 小时", "1h")),
            (HistoryRange::Recent(1440), crate::i18n::tr("1 天", "1d")),
            (HistoryRange::Recent(10080), crate::i18n::tr("1 周", "1w")),
            (HistoryRange::Today, crate::i18n::tr("今天", "Today")),
            (
                HistoryRange::Yesterday,
                crate::i18n::tr("昨天", "Yesterday"),
            ),
            (HistoryRange::Month, crate::i18n::tr("本月", "Month")),
            (HistoryRange::Custom, crate::i18n::tr("自定义", "Custom")),
        ];
        let (active, number) = (*range, *number);
        let filtered = query
            .as_ref()
            .is_some_and(|query| !query.application_keyword.is_empty());
        let busy = self.inspector_task.is_some();
        let refresh_process = process.clone();
        let entity = cx.weak_entity();
        let sorts = [
            (
                ApplicationSort::Total,
                crate::i18n::tr("总流量", "Total traffic"),
            ),
            (
                ApplicationSort::Download,
                crate::i18n::tr("下载", "Download"),
            ),
            (ApplicationSort::Upload, crate::i18n::tr("上传", "Upload")),
            (
                ApplicationSort::Name,
                crate::i18n::tr("应用名称", "Application name"),
            ),
        ];
        let status = self.inspection_error.as_deref().or_else(|| {
            self.inspector_task
                .is_some()
                .then_some(crate::i18n::tr("加载中", "Loading"))
        });

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().flex().flex_wrap().items_center().gap_1().children(
                        ranges.into_iter().map(|(range, label)| {
                            let process = process.clone();
                            Button::new(label)
                                .xsmall()
                                .label(label)
                                .disabled(busy)
                                .when(active == range, |button| button.primary())
                                .when(active != range, |button| button.ghost())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.show_history(process.clone(), range, cx)
                                }))
                        }),
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .flex_shrink_0()
                            .child(
                                Button::new("traffic-refresh-history")
                                    .icon(IconName::RefreshCw)
                                    .ghost()
                                    .xsmall()
                                    .tooltip(crate::i18n::tr("刷新历史", "Refresh history"))
                                    .accessibility_label(crate::i18n::tr(
                                        "刷新历史",
                                        "Refresh history",
                                    ))
                                    .disabled(busy)
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.show_history(refresh_process.clone(), active, cx)
                                    })),
                            )
                            .when(process.is_none(), |row| {
                                row.child(
                                    Button::new("traffic-arm-history-clear")
                                        .label(crate::i18n::tr("清空", "Clear"))
                                        .ghost()
                                        .xsmall()
                                        .disabled(busy || page.is_none())
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            view.history_confirm_clear = true;
                                            cx.notify();
                                        })),
                                )
                            }),
                    ),
            )
            .when(active == HistoryRange::Custom, |pane| {
                let process = process.clone();
                pane.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div().flex_1().child(
                                DatePicker::new(&self.history_dates[0])
                                    .small()
                                    .disabled(busy),
                            ),
                        )
                        .child(
                            div().flex_1().child(
                                DatePicker::new(&self.history_dates[1])
                                    .small()
                                    .disabled(busy),
                            ),
                        )
                        .child(
                            Button::new("traffic-apply-dates")
                                .small()
                                .primary()
                                .label(crate::i18n::tr("应用日期", "Apply dates"))
                                .disabled(busy)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.show_history(process.clone(), active, cx)
                                })),
                        ),
                )
            })
            .when(process.is_some() || page.is_some(), |pane| {
                pane.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .when_some(process_name.clone(), |row, name| {
                            row.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_xs()
                                            .text_color(fg)
                                            .child(name),
                                    )
                                    .child(
                                        Button::new("traffic-remove-process-filter")
                                            .label(crate::i18n::tr("清除筛选", "Clear filter"))
                                            .ghost()
                                            .xsmall()
                                            .disabled(busy)
                                            .on_click(cx.listener(move |view, _, _, cx| {
                                                view.show_history(None, active, cx)
                                            })),
                                    ),
                            )
                        })
                        .when_some(page.as_ref(), |row, page| {
                            let summary = page.totals.map_or_else(
                                || {
                                    crate::i18n::tr_format!(
                                        "覆盖范围：{}",
                                        "Coverage: {}",
                                        quality_label(&page.coverage)
                                    )
                                },
                                |(received, sent)| {
                                    let title = if filtered {
                                        crate::i18n::tr("全部应用", "All apps")
                                    } else {
                                        crate::i18n::tr("已记录", "Recorded")
                                    };
                                    format!(
                                        "{title} ↓ {}  ↑ {} · {}",
                                        total(received),
                                        total(sent),
                                        quality_label(&page.coverage)
                                    )
                                },
                            );
                            row.child(
                                div()
                                    .id("traffic-history-summary")
                                    .role(Role::Status)
                                    .aria_label(summary.clone())
                                    .text_xs()
                                    .font_family(mono.clone())
                                    .text_color(muted)
                                    .truncate()
                                    .child(summary),
                            )
                        }),
                )
            })
            .when(self.history_confirm_clear, |pane| {
                pane.child(
                    div()
                        .px_3()
                        .py(px(6.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(stroke)
                        .bg(card_bg)
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().text_xs().child(crate::i18n::tr(
                            "清空此 Windows 账户的全部流量记录？",
                            "Clear all recorded traffic history for this Windows account?",
                        )))
                        .child(
                            Button::new("traffic-cancel-history-clear")
                                .xsmall()
                                .ghost()
                                .label(crate::i18n::tr("取消", "Cancel"))
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.history_confirm_clear = false;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("traffic-confirm-history-clear")
                                .xsmall()
                                .label(crate::i18n::tr("确认清空", "Confirm clear"))
                                .danger()
                                .on_click(cx.listener(|view, _, _, cx| view.clear_history(cx))),
                        ),
                )
            })
            .when_some(self.history_notice, |pane, notice| {
                pane.child(
                    div()
                        .id("traffic-history-notice")
                        .role(Role::Status)
                        .aria_label(notice)
                        .text_xs()
                        .text_color(muted)
                        .child(notice),
                )
            })
            .when(
                *partial_buckets && page.as_ref().is_some_and(|page| !page.rows.is_empty()),
                |pane| {
                    pane.child(div().text_xs().text_color(muted).child(crate::i18n::tr(
                        "合计可能包含所选日期范围外的部分时间段",
                        "Totals may include part of a time bucket outside the selected dates",
                    )))
                },
            )
            .when(grouped, |pane| {
                let selected = sorts
                    .iter()
                    .find(|(sort, _)| *sort == self.history_sort)
                    .expect("history sort option")
                    .1;
                pane.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&self.history_keyword).small().disabled(busy)),
                        )
                        .child(
                            Button::new("traffic-history-sort")
                                .small()
                                .label(selected)
                                .ghost()
                                .disabled(busy)
                                .dropdown_menu(move |menu, _, _| {
                                    sorts.into_iter().fold(menu, |menu, (sort, label)| {
                                        let entity = entity.clone();
                                        menu.item(PopupMenuItem::new(label).on_click(
                                            move |_, _, cx| {
                                                let _ = entity.update(cx, |view, cx| {
                                                    if view.history_sort != sort {
                                                        view.history_sort = sort;
                                                        view.history_options_changed(cx);
                                                    }
                                                });
                                            },
                                        ))
                                    })
                                }),
                        )
                        .child(
                            Button::new("traffic-apply-history-options")
                                .small()
                                .primary()
                                .label(crate::i18n::tr("应用", "Apply"))
                                .disabled(busy)
                                .on_click(
                                    cx.listener(|view, _, _, cx| view.apply_history_options(cx)),
                                ),
                        ),
                )
            })
            .when_some(page.as_ref(), |pane, page| {
                pane.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(stroke)
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .px_3()
                                .py(px(7.))
                                .bg(card_bg)
                                .border_b_1()
                                .border_color(stroke)
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_size(px(13.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_color(muted)
                                        .child(crate::i18n::tr("进程", "Process")),
                                )
                                .child(
                                    div()
                                        .w(px(96.))
                                        .text_right()
                                        .text_color(success)
                                        .child(crate::i18n::tr("累计下载", "Total Down")),
                                )
                                .child(
                                    div()
                                        .w(px(96.))
                                        .text_right()
                                        .text_color(warning)
                                        .child(crate::i18n::tr("累计上传", "Total Up")),
                                )
                                .child(
                                    div()
                                        .w(px(64.))
                                        .text_right()
                                        .text_color(muted)
                                        .child(crate::i18n::tr("操作", "Actions")),
                                ),
                        )
                        .child(
                            div()
                                .id("traffic-history-rows")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .role(Role::List)
                                .when(page.rows.is_empty(), |list| {
                                    list.child(Empty::new().header(EmptyHeader::new().description(
                                        EmptyDescription::new().child(if !filtered {
                                            crate::i18n::tr(
                                                "该时段没有流量记录",
                                                "No traffic records in this range",
                                            )
                                        } else {
                                            crate::i18n::tr(
                                                "没有匹配应用",
                                                "No matching applications",
                                            )
                                        }),
                                    )))
                                })
                                .children(page.rows.iter().enumerate().map(|(index, row)| {
                                    let received = total(row.received);
                                    let sent = total(row.sent);
                                    let icon_path = row
                                        .image_path
                                        .as_ref()
                                        .and_then(|key| self.process_icons.get(key))
                                        .and_then(|p| p.clone());
                                    let target_path = row.image_path.clone();
                                    let target_path_props = row.image_path.clone();
                                    let has_path = row.image_path.is_some();
                                    div()
                                        .id(("traffic-history-row", index))
                                        .role(Role::ListItem)
                                        .aria_label(crate::i18n::tr_format!(
                                            "{}，累计下载 {received}，累计上传 {sent}",
                                            "{}, total down {received}, total up {sent}",
                                            row.name
                                        ))
                                        .px_3()
                                        .py(px(7.))
                                        .border_b_1()
                                        .border_color(stroke.opacity(0.5))
                                        .hover(|s| s.bg(row_hover))
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .text_sm()
                                        .child(render_process_cell(
                                            icon_path,
                                            row.name.clone(),
                                            row.timestamp.clone(),
                                            false,
                                            &mono,
                                            fg,
                                            muted,
                                            card_bg,
                                        ))
                                        .child(
                                            div()
                                                .w(px(96.))
                                                .text_right()
                                                .font_family(mono.clone())
                                                .text_color(success)
                                                .child(received),
                                        )
                                        .child(
                                            div()
                                                .w(px(96.))
                                                .text_right()
                                                .font_family(mono.clone())
                                                .text_color(warning)
                                                .child(sent),
                                        )
                                        .child(
                                            div()
                                                .w(px(64.))
                                                .flex()
                                                .items_center()
                                                .justify_end()
                                                .gap_1()
                                                .child(
                                                    Button::new(("traffic-hist-folder", index))
                                                        .icon(IconName::FolderOpen)
                                                        .ghost()
                                                        .xsmall()
                                                        .disabled(!has_path)
                                                        .tooltip(crate::i18n::tr(
                                                            "打开目录",
                                                            "Open folder",
                                                        ))
                                                        .accessibility_label(crate::i18n::tr(
                                                            "打开目录",
                                                            "Open folder",
                                                        ))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.reveal_path(
                                                                    target_path.clone(),
                                                                    None,
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                )
                                                .child(
                                                    Button::new(("traffic-hist-props", index))
                                                        .icon(IconName::FileText)
                                                        .ghost()
                                                        .xsmall()
                                                        .disabled(!has_path)
                                                        .tooltip(crate::i18n::tr(
                                                            "文件属性",
                                                            "File properties",
                                                        ))
                                                        .accessibility_label(crate::i18n::tr(
                                                            "文件属性",
                                                            "File properties",
                                                        ))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.show_properties(
                                                                    target_path_props.clone(),
                                                                    None,
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                ),
                                        )
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .id("traffic-history-page")
                                .role(Role::Status)
                                .aria_label(crate::i18n::tr_format!(
                                    "第 {number} 页",
                                    "Page {number}"
                                ))
                                .text_xs()
                                .text_color(muted)
                                .child(crate::i18n::tr_format!("第 {number} 页", "Page {number}")),
                        )
                        .child(
                            Button::new("traffic-next-page")
                                .xsmall()
                                .label(crate::i18n::tr("下一页", "Next page"))
                                .ghost()
                                .disabled(busy || page.next.is_none())
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    if let Some(cursor) = view
                                        .history
                                        .as_ref()
                                        .and_then(|history| history.page.as_ref())
                                        .and_then(|page| page.next.clone())
                                    {
                                        view.load_history(Some(cursor), cx);
                                    }
                                })),
                        ),
                )
            })
            .when_some(status, |pane, status| {
                pane.child(
                    div()
                        .id("traffic-inspection-status")
                        .role(Role::Status)
                        .aria_label(status.to_owned())
                        .text_xs()
                        .text_color(muted)
                        .child(status.to_owned()),
                )
            })
    }

    fn toggle_sort(&mut self, column: ProcessSortColumn, cx: &mut Context<Self>) {
        let ascending = match self.process_sort {
            Some((current, asc)) if current == column => !asc,
            _ => column == ProcessSortColumn::Name,
        };
        self.process_sort = Some((column, ascending));
        cx.notify();
    }

    fn ensure_process_icons(
        &mut self,
        rows: &[traffic_service::ProcessRate],
        cx: &mut Context<Self>,
    ) {
        let mut pending = Vec::new();
        for row in rows {
            let key = process_icon_key(row);
            if !self.process_icons.contains_key(&key) && self.icon_loading.insert(key.clone()) {
                pending.push((key, row.pid, row.image_path.clone()));
            }
        }
        if pending.is_empty() {
            return;
        }
        let load = cx.background_spawn(async move {
            let data_dir = crate::storage::data_directory().ok();
            pending
                .into_iter()
                .map(|(key, pid, image_path)| {
                    let png = data_dir.as_ref().and_then(|dir| {
                        let exe = image_path
                            .map(PathBuf::from)
                            .or_else(|| crate::platform::host::process_path_for_pid(pid as u32))?;
                        crate::launcher::icons::cached_icon_png(dir, &exe)
                            .ok()
                            .flatten()
                    });
                    (key, png)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |view, cx| {
            let results = load.await;
            let _ = view.update(cx, |view, cx| {
                for (key, png) in results {
                    view.icon_loading.remove(&key);
                    view.process_icons.insert(key, png);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ensure_history_icons(
        &mut self,
        rows: &[traffic_service::HistoryRow],
        cx: &mut Context<Self>,
    ) {
        let mut pending = Vec::new();
        for row in rows {
            let Some(path) = &row.image_path else {
                continue;
            };
            if !self.process_icons.contains_key(path) && self.icon_loading.insert(path.clone()) {
                pending.push(path.clone());
            }
        }
        if pending.is_empty() {
            return;
        }
        let load = cx.background_spawn(async move {
            let data_dir = crate::storage::data_directory().ok();
            pending
                .into_iter()
                .map(|path| {
                    let png = data_dir.as_ref().and_then(|dir| {
                        crate::launcher::icons::cached_icon_png(dir, std::path::Path::new(&path))
                            .ok()
                            .flatten()
                    });
                    (path, png)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |view, cx| {
            let results = load.await;
            let _ = view.update(cx, |view, cx| {
                for (key, png) in results {
                    view.icon_loading.remove(&key);
                    view.process_icons.insert(key, png);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn reveal_path(
        &mut self,
        image_path: Option<String>,
        pid: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let path = image_path
            .map(PathBuf::from)
            .or_else(|| pid.and_then(crate::platform::host::process_path_for_pid));
        match path {
            Some(path) => {
                if let Err(error) = crate::platform::host::reveal_in_explorer(&path) {
                    self.inspection_error = Some(error.to_string());
                    cx.notify();
                }
            }
            None => {
                self.inspection_error = Some(
                    crate::i18n::tr("无法定位进程文件路径", "Could not locate process file path")
                        .to_owned(),
                );
                cx.notify();
            }
        }
    }

    fn show_properties(
        &mut self,
        image_path: Option<String>,
        pid: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let path = image_path
            .map(PathBuf::from)
            .or_else(|| pid.and_then(crate::platform::host::process_path_for_pid));
        match path {
            Some(path) => {
                if let Err(error) = crate::platform::host::show_file_properties(&path) {
                    self.inspection_error = Some(error.to_string());
                    cx.notify();
                }
            }
            None => {
                self.inspection_error = Some(
                    crate::i18n::tr("无法定位进程文件路径", "Could not locate process file path")
                        .to_owned(),
                );
                cx.notify();
            }
        }
    }

    fn confirm_end_process(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.pending_end.take() else {
            return;
        };
        if self.ending_task.is_some() {
            return;
        }
        self.inspection_error = None;
        let run = cx.background_spawn(async move {
            crate::platform::host::terminate_processes(&target.instances)
        });
        self.ending_task = Some(cx.spawn(async move |view, cx| {
            let result = run.await;
            let _ = view.update(cx, |view, cx| {
                view.ending_task = None;
                if let Err(error) = result {
                    view.inspection_error = Some(error.to_string());
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn new(
        monitor: Entity<Monitor>,
        compact: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let update = cx.observe(&monitor, |_, _, cx| cx.notify());
        let history_keyword = cx.new(|cx| {
            InputState::new(window, cx).placeholder(crate::i18n::tr(
                "应用名称或路径",
                "Application name or path",
            ))
        });
        let history_input = cx.subscribe(&history_keyword, |view, _, event, cx| match event {
            InputEvent::Change => view.history_options_changed(cx),
            InputEvent::PressEnter { .. } => view.apply_history_options(cx),
            _ => {}
        });
        let process_filter = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(crate::i18n::tr("筛选进程…", "Filter processes…"))
        });
        let process_filter_sub = cx.subscribe(&process_filter, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let today = Local::now().date_naive().to_string();
        let history_dates = std::array::from_fn(|_| {
            cx.new(|cx| {
                let mut picker = DatePickerState::new(window, cx);
                picker.set_date(
                    gpui_kit::component::calendar::Date::Single(today.parse().ok()),
                    window,
                    cx,
                );
                picker
            })
        });
        let history_date_changes = history_dates.each_ref().map(|picker| {
            cx.subscribe(picker, |view, _, _: &DatePickerEvent, cx| {
                if let Some(history) = &mut view.history
                    && history.range == HistoryRange::Custom
                {
                    history.page = None;
                    view.history_confirm_clear = false;
                    view.inspection_error = Some(
                        crate::i18n::tr("应用日期以刷新结果", "Apply the dates to refresh results")
                            .to_owned(),
                    );
                    cx.notify();
                }
            })
        });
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
            focus: cx.focus_handle(),
            history: None,
            history_visible: false,
            history_keyword,
            history_sort: ApplicationSort::Total,
            _history_input: history_input,
            history_dates,
            _history_date_changes: history_date_changes,
            history_confirm_clear: false,
            history_notice: None,
            inspector_task: None,
            inspection_error: None,
            process_filter,
            _process_filter: process_filter_sub,
            active_only: false,
            process_sort: None,
            process_icons: HashMap::new(),
            icon_loading: HashSet::new(),
            pending_end: None,
            ending_task: None,
        };
        if !compact {
            panel.check_service(cx);
        }
        panel
    }

    pub(crate) fn embedded(
        monitor: Entity<Monitor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut panel = Self::new(monitor, false, window, cx);
        panel.embedded = true;
        panel
    }

    fn calendar_dates(
        &self,
        range: HistoryRange,
        today: NaiveDate,
        cx: &App,
    ) -> Option<(NaiveDate, NaiveDate)> {
        match range {
            HistoryRange::Today => Some((today, today)),
            HistoryRange::Yesterday => today.pred_opt().map(|date| (date, date)),
            HistoryRange::Month => Some((today.with_day(1)?, today)),
            HistoryRange::Custom => {
                let [first, last] = self.history_dates.each_ref().map(|picker| {
                    let date = picker.read(cx).date_time().start()?.date();
                    NaiveDate::from_ymd_opt(
                        i32::from(date.year()),
                        date.month() as u32,
                        date.day() as u32,
                    )
                });
                Some((first?, last?))
            }
            HistoryRange::Recent(_) => None,
        }
    }

    fn show_history(
        &mut self,
        process: Option<(String, String)>,
        range: HistoryRange,
        cx: &mut Context<Self>,
    ) {
        let now = Utc::now();
        let today = now.with_timezone(&Local).date_naive();
        let interval = match range {
            HistoryRange::Recent(minutes) => Some((
                now - chrono::Duration::minutes(minutes),
                now,
                if minutes >= 1440 { 3600 } else { 60 },
            )),
            _ => self
                .calendar_dates(range, today, cx)
                .and_then(|(first, last)| {
                    // Align the selectable history range with Pane and the service retention period.
                    if first > last
                        || last > today
                        || today.signed_duration_since(first).num_days() > 729
                    {
                        return None;
                    }
                    let from = local_day_start(first)?;
                    let to = if last == today {
                        now
                    } else {
                        local_day_start(last.checked_add_days(Days::new(1))?)?
                    };
                    let age = now - from;
                    let resolution = if age > chrono::Duration::days(90) {
                        86400
                    } else if age > chrono::Duration::hours(48) {
                        3600
                    } else {
                        60
                    };
                    (from < to).then_some((from, to, resolution))
                }),
        };
        let grouped = process.is_none();
        let mut partial_buckets = false;
        let query = interval.map(|(from, to, resolution)| {
            let bucket = i64::from(resolution);
            let aligned =
                chrono::DateTime::from_timestamp(from.timestamp().div_euclid(bucket) * bucket, 0)
                    .expect("valid history bucket timestamp");
            partial_buckets = !matches!(range, HistoryRange::Recent(_))
                && resolution > 60
                && (from != aligned || to != now && to.timestamp().rem_euclid(bucket) != 0);
            HistoryQuery {
                from: aligned,
                to,
                resolution,
                instance: process.as_ref().map(|(instance, _)| instance.clone()),
                by_application: grouped,
                application_keyword: if grouped {
                    self.history_keyword.read(cx).value().trim().to_owned()
                } else {
                    String::new()
                },
                application_sort: if grouped {
                    self.history_sort
                } else {
                    ApplicationSort::Total
                },
            }
        });
        self.history_visible = true;
        self.history_confirm_clear = false;
        self.history_notice = None;
        self.inspector_task = None;
        if query.is_none() {
            self.inspection_error = Some(
                crate::i18n::tr(
                    "选择有效的日期范围，结束日期不得晚于今天",
                    "Choose a valid date range ending today or earlier",
                )
                .to_owned(),
            );
        }
        self.history = Some(History {
            query,
            page: None,
            number: 0,
            range,
            process,
            partial_buckets,
        });
        self.load_history(None, cx);
        cx.notify();
    }

    fn history_options_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(history) = &mut self.history
            && history.process.is_none()
        {
            history.page = None;
            self.history_confirm_clear = false;
            self.inspection_error = Some(
                crate::i18n::tr(
                    "应用筛选条件以刷新结果",
                    "Apply the application filters to refresh results",
                )
                .to_owned(),
            );
            cx.notify();
        }
    }

    fn apply_history_options(&mut self, cx: &mut Context<Self>) {
        if let Some(history) = &self.history
            && history.process.is_none()
            && self.inspector_task.is_none()
        {
            self.show_history(None, history.range, cx);
        }
    }

    fn load_history(&mut self, next: Option<String>, cx: &mut Context<Self>) {
        let Some(history) = &mut self.history else {
            return;
        };
        let Some(query) = history.query.clone() else {
            return;
        };
        // The traffic service and Pane's application keyword field both use this UTF-16 limit.
        if query.application_keyword.encode_utf16().count() > 160 {
            self.inspection_error = Some(
                crate::i18n::tr(
                    "应用关键词最多输入 160 个字符",
                    "Enter up to 160 characters for the application keyword",
                )
                .to_owned(),
            );
            self.inspector_task = None;
            cx.notify();
            return;
        }
        if next.is_some()
            && let Some(page) = &mut history.page
        {
            page.next = None;
        }
        self.inspection_error = None;
        let read =
            cx.background_spawn(async move { traffic_service::history(&query, next.as_deref()) });
        self.inspector_task = Some(cx.spawn(async move |view, cx| {
            let result = read.await;
            let _ = view.update(cx, |view, cx| {
                if let Some(history) = &mut view.history {
                    match result {
                        Ok(result) => {
                            let rows_to_icon: Vec<_> = result
                                .rows
                                .iter()
                                .map(|r| traffic_service::HistoryRow {
                                    timestamp: None,
                                    name: String::new(),
                                    image_path: r.image_path.clone(),
                                    received: 0,
                                    sent: 0,
                                })
                                .collect();
                            history.number += 1;
                            history.page = Some(result);
                            view.ensure_history_icons(&rows_to_icon, cx);
                        }
                        Err(error) => view.inspection_error = Some(error.to_string()),
                    }
                }
                view.inspector_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn clear_history(&mut self, cx: &mut Context<Self>) {
        if !self.history_confirm_clear || self.inspector_task.is_some() {
            return;
        }
        let Some(history) = &self.history else { return };
        if history.process.is_some() || history.page.is_none() {
            return;
        }
        let range = history.range;
        self.history_confirm_clear = false;
        self.history_notice = None;
        self.inspection_error = None;
        let task = cx.background_spawn(async { traffic_service::clear_history() });
        self.inspector_task = Some(cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |view, cx| {
                view.inspector_task = None;
                match result {
                    Ok(()) => {
                        let was_visible = view.history_visible;
                        view.show_history(None, range, cx);
                        view.history_visible = was_visible;
                        view.history_notice =
                            Some(crate::i18n::tr("流量历史已清空", "Traffic history cleared"));
                    }
                    Err(error) => view.inspection_error = Some(error.to_string()),
                }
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
                self.service_status = Some(
                    crate::i18n::tr("正在启动进程采样", "Starting process sampling").to_owned(),
                );
                self.process_task = Some(cx.spawn(async move |view, cx| {
                    while let Ok(sample) = updates.recv().await {
                        if view
                            .update(cx, |view, cx| {
                                match sample {
                                    Ok(sample) => {
                                        if sample.mode != view.ranking {
                                            return;
                                        }
                                        view.service_status = Some(crate::i18n::tr_format!(
                                            "采集质量：{}",
                                            "Collector quality: {}",
                                            quality_label(&sample.quality)
                                        ));
                                        view.service_missing = false;
                                        view.ensure_process_icons(&sample.rows, cx);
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
        self.service_status =
            Some(crate::i18n::tr("正在检查进程服务", "Checking process service").into());
        let check = cx.background_spawn(async { traffic_service::status() });
        self.service_task = Some(cx.spawn(async move |view, cx| {
            let result = check.await;
            let _ = view.update(cx, |view, cx| {
                let auto_start = matches!(result, Ok(true)) && view.process_stop.is_none();
                view.service_missing = result.as_ref().is_err_and(traffic_service::is_missing);
                view.service_status = Some(match result {
                    Ok(true) => {
                        crate::i18n::tr("进程采集已启用", "Process collection enabled").to_owned()
                    }
                    Ok(false) => {
                        crate::i18n::tr("进程采集已停用", "Process collection disabled").to_owned()
                    }
                    Err(_) if view.service_missing => {
                        crate::i18n::tr("尚未安装进程流量服务", "Process service is not installed")
                            .to_owned()
                    }
                    Err(error) => error.to_string(),
                });
                view.service_task = None;
                if auto_start {
                    view.toggle_processes(cx);
                } else {
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn install_service(&mut self, cx: &mut Context<Self>) {
        self.service_status =
            Some(crate::i18n::tr("正在安装进程服务", "Installing process service").into());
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

fn quality_label(state: &str) -> &str {
    match state {
        "good" => crate::i18n::tr("良好", "good"),
        "partial" => crate::i18n::tr("部分采集", "partial"),
        "unavailable" => crate::i18n::tr("不可用", "unavailable"),
        "complete" => crate::i18n::tr("完整", "complete"),
        "gap" => crate::i18n::tr("存在缺口", "gap"),
        _ => state,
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

fn process_icon_key(row: &traffic_service::ProcessRate) -> String {
    row.image_path
        .clone()
        .unwrap_or_else(|| format!("pid:{}", row.pid))
}

#[allow(clippy::too_many_arguments)]
fn render_process_cell(
    icon_path: Option<PathBuf>,
    name: String,
    badge: Option<String>,
    pill_badge: bool,
    mono: &SharedString,
    fg: Hsla,
    muted: Hsla,
    badge_bg: Hsla,
) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .size(px(22.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .child(match icon_path {
                    Some(path) => img(path).size(px(22.)).rounded(px(4.)).into_any_element(),
                    None => Icon::new(IconName::AppWindow)
                        .size(px(18.))
                        .text_color(muted)
                        .into_any_element(),
                }),
        )
        .child(div().min_w_0().truncate().text_color(fg).child(name))
        .when_some(badge, |cell, text| {
            cell.child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .font_family(mono.clone())
                    .text_color(muted)
                    .when(pill_badge, |b| {
                        b.px(px(5.)).py(px(1.)).rounded(px(4.)).bg(badge_bg)
                    })
                    .child(text),
            )
        })
}

fn format_run_bytes(run: Option<&traffic_service::AppRun>, download: bool) -> String {
    match run {
        Some(run) => {
            let bytes = if download { run.received } else { run.sent };
            let formatted = total(bytes);
            if run.partial {
                format!("≥ {formatted}")
            } else {
                formatted
            }
        }
        None => String::from("—"),
    }
}

fn sort_process_rows(
    rows: &mut [&traffic_service::ProcessRate],
    sort: Option<(ProcessSortColumn, bool)>,
) {
    let Some((column, ascending)) = sort else {
        return;
    };
    rows.sort_by(|a, b| {
        let ord = match column {
            ProcessSortColumn::Name => {
                let cmp = a.name.to_lowercase().cmp(&b.name.to_lowercase());
                if ascending { cmp } else { cmp.reverse() }
            }
            ProcessSortColumn::Download => compare_opt_f64(a.download, b.download, ascending),
            ProcessSortColumn::Upload => compare_opt_f64(a.upload, b.upload, ascending),
            ProcessSortColumn::RunDownload => compare_opt_u64(
                a.app_run.as_ref().map(|r| r.received),
                b.app_run.as_ref().map(|r| r.received),
                ascending,
            ),
            ProcessSortColumn::RunUpload => compare_opt_u64(
                a.app_run.as_ref().map(|r| r.sent),
                b.app_run.as_ref().map(|r| r.sent),
                ascending,
            ),
        };
        ord.then_with(|| a.pid.cmp(&b.pid))
    });
}

fn compare_opt_f64(a: Option<f64>, b: Option<f64>, ascending: bool) -> std::cmp::Ordering {
    match (a, b) {
        (Some(x), Some(y)) => {
            let cmp = x.total_cmp(&y);
            if ascending { cmp } else { cmp.reverse() }
        }
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

fn compare_opt_u64(a: Option<u64>, b: Option<u64>, ascending: bool) -> std::cmp::Ordering {
    match (a, b) {
        (Some(x), Some(y)) => {
            let cmp = x.cmp(&y);
            if ascending { cmp } else { cmp.reverse() }
        }
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

fn close_window(window: &mut Window, cx: &mut App) {
    app::dismiss(window, cx, true);
    window.remove_window();
}

fn close_shortcut(event: &KeyDownEvent, window: &mut Window, cx: &mut App) {
    let key = &event.keystroke;
    if key.key == "w"
        && key.modifiers.control
        && !key.modifiers.alt
        && !key.modifiers.shift
        && !key.modifiers.platform
    {
        window.prevent_default();
        cx.stop_propagation();
        close_window(window, cx);
    }
}

impl Render for TrafficPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::i18n::refresh_placeholder!(
            self.history_keyword,
            crate::i18n::tr("应用名称或路径", "Application name or path",),
            window,
            cx
        );
        crate::i18n::refresh_placeholder!(
            self.process_filter,
            crate::i18n::tr("筛选进程…", "Filter processes…"),
            window,
            cx
        );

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
            Some(crate::i18n::tr("已暂停", "Paused").to_owned())
        } else if let Some(error) = &state.error {
            Some(error.clone())
        } else if state.adapters.is_empty() {
            Some(crate::i18n::tr("没有活跃的物理网卡", "No active physical adapters").to_owned())
        } else if rate.is_none() {
            Some(crate::i18n::tr("采样中", "Sampling").to_owned())
        } else {
            None
        };
        let paused = monitor.paused;
        let pinned = monitor.card.is_some();
        let stroke = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let success = cx.theme().success;
        let warning = cx.theme().warning;
        if self.compact {
            use crate::i18n::tr;
            let up = rate.map_or_else(|| "—".to_owned(), |r| speed(r.upload));
            let down = rate.map_or_else(|| "—".to_owned(), |r| speed(r.download));
            let res = monitor.resources;
            let pct = |value: Option<f64>| {
                value.map_or_else(
                    || "—".to_owned(),
                    |n| format!("{}%", n.clamp(0., 100.).round() as u32),
                )
            };
            let bg = Hsla::from(rgba(if cx.theme().is_dark() {
                0x1c1c20ff
            } else {
                0xf6f6f8ff
            }));
            let fg = cx.theme().foreground;
            return div()
                .id("traffic-hud")
                .size_full()
                .rounded(px(8.))
                .border_1()
                .border_color(stroke)
                .bg(bg)
                .px(px(6.))
                .py(px(2.))
                .window_control_area(WindowControlArea::Drag)
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(13.))
                .line_height(px(18.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .justify_center()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(2.))
                                .text_color(warning)
                                .child("↑")
                                .child(div().truncate().child(up)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(2.))
                                .text_color(success)
                                .child("↓")
                                .child(div().truncate().child(down)),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .justify_center()
                        .text_color(fg)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .child(div().w(px(28.)).child("CPU"))
                                .child(div().w(px(34.)).text_right().child(pct(res.cpu)))
                                .child(div().w(px(6.)))
                                .child(div().child(tr("内存", "Mem")))
                                .child(div().w(px(34.)).text_right().child(pct(res.memory))),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .child(div().w(px(28.)).child("GPU"))
                                .child(div().w(px(34.)).text_right().child(pct(res.gpu)))
                                .child(div().w(px(6.)))
                                .child(div().child(tr("磁盘", "Disk")))
                                .child(div().w(px(34.)).text_right().child(pct(res.disk))),
                        ),
                )
                .context_menu(|menu, _, _| {
                    menu.item(
                        PopupMenuItem::new(crate::i18n::tr("打开流量详情", "Open traffic details"))
                            .on_click(|_, _, cx| cx.defer(app::show_traffic)),
                    )
                    .item(
                        PopupMenuItem::new(crate::i18n::tr("关闭浮动监控", "Close floating HUD"))
                            .on_click(|_, _, cx| cx.defer(app::toggle_traffic_card)),
                    )
                })
                .into_any_element();
        }
        let filter_query = self.process_filter.read(cx).value().trim().to_lowercase();
        let active_only = self.active_only;
        let mono = cx.theme().mono_font_family.clone();
        let fg = cx.theme().foreground;
        let card_bg = cx.theme().group_box;
        let header_bg = cx.theme().secondary;
        let row_hover = cx.theme().list_hover;
        let header_title = if state.adapters.is_empty() {
            crate::i18n::tr("网络流量", "Network traffic").to_owned()
        } else {
            format!(
                "{} · {}",
                crate::i18n::tr("网络流量", "Network traffic"),
                state.adapters.join(" · ")
            )
        };
        let sort_state = self.process_sort;
        let sort_label = |col: ProcessSortColumn, text: &'static str| -> String {
            match sort_state {
                Some((current, true)) if current == col => format!("{text} ↑"),
                Some((current, false)) if current == col => format!("{text} ↓"),
                _ => text.to_owned(),
            }
        };
        crate::ui::form_with_tab_navigation()
            .size_full()
            .bg(cx.theme().background)
            .track_focus(&self.focus)
            .when(!self.embedded, |pane| pane.capture_key_down(close_shortcut))
            .flex()
            .flex_col()
            .child(
                app::chrome::secondary_header(IconName::Globe, header_title, cx).child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new("traffic-pause")
                                    .icon(if paused {
                                        IconName::Play
                                    } else {
                                        IconName::Pause
                                    })
                                    .ghost()
                                    .small()
                                    .tooltip(if paused {
                                        crate::i18n::tr("恢复监控", "Resume monitoring")
                                    } else {
                                        crate::i18n::tr("暂停监控", "Pause monitoring")
                                    })
                                    .accessibility_label(if paused {
                                        crate::i18n::tr("恢复监控", "Resume monitoring")
                                    } else {
                                        crate::i18n::tr("暂停监控", "Pause monitoring")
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
                                    .small()
                                    .when(pinned, |b| b.primary())
                                    .when(!pinned, |b| b.ghost())
                                    .tooltip(if pinned {
                                        crate::i18n::tr("移除桌面监控", "Remove desktop HUD")
                                    } else {
                                        crate::i18n::tr("固定桌面监控", "Pin desktop HUD")
                                    })
                                    .accessibility_label(if pinned {
                                        crate::i18n::tr("移除桌面监控", "Remove desktop HUD")
                                    } else {
                                        crate::i18n::tr("固定桌面监控", "Pin desktop HUD")
                                    })
                                    .on_click(|_, _, cx| cx.defer(app::toggle_traffic_card)),
                            )
                            .when(!self.embedded, |tools| {
                                tools
                                    .child(app::chrome::window_caption_controls(
                                        "traffic-win",
                                        window,
                                        true,
                                    ))
                                    .child(
                                        Button::new("traffic-close")
                                            .icon(IconName::X)
                                            .ghost()
                                            .small()
                                            .tooltip(crate::i18n::tr("关闭", "Close"))
                                            .accessibility_label(crate::i18n::tr(
                                                "关闭流量监控",
                                                "Close traffic",
                                            ))
                                            .on_click(|_, window, cx| close_window(window, cx)),
                                    )
                            }),
                    ),
            )
            .child(
                div()
                    .px(px(16.))
                    .py(px(12.))
                    .border_b_1()
                    .border_color(stroke)
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when_some(status, |section, status| {
                        section.child(div().text_xs().text_color(muted).child(status))
                    })
                    .child(
                        div()
                            .flex()
                            .items_stretch()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(stroke)
                                    .bg(card_bg)
                                    .px(px(16.))
                                    .py(px(12.))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(4.))
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child(
                                                        Icon::new(IconName::ArrowDown)
                                                            .size(px(14.))
                                                            .text_color(success),
                                                    )
                                                    .child(crate::i18n::tr("下载", "Download")),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(22.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .font_family(mono.clone())
                                                    .text_color(success)
                                                    .truncate()
                                                    .child(rate.map_or_else(
                                                        || "—".to_owned(),
                                                        |r| speed(r.download),
                                                    )),
                                            ),
                                    )
                                    .when(trend.len() >= 2, |card| {
                                        card.child(
                                            div().w(px(140.)).h(px(36.)).flex_shrink_0().child(
                                                LineChart::new(trend.clone())
                                                    .id("traffic-download-trend")
                                                    .x(|point: &(f64, Rate)| point.0.to_string())
                                                    .y(|point| point.1.download)
                                                    .x_axis(false)
                                                    .y_axis(false)
                                                    .grid(false)
                                                    .interactive(false)
                                                    .appear(false)
                                                    .linear()
                                                    .stroke(success),
                                            ),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(stroke)
                                    .bg(card_bg)
                                    .px(px(16.))
                                    .py(px(12.))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(4.))
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child(
                                                        Icon::new(IconName::ArrowUp)
                                                            .size(px(14.))
                                                            .text_color(warning),
                                                    )
                                                    .child(crate::i18n::tr("上传", "Upload")),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(22.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .font_family(mono.clone())
                                                    .text_color(warning)
                                                    .truncate()
                                                    .child(rate.map_or_else(
                                                        || "—".to_owned(),
                                                        |r| speed(r.upload),
                                                    )),
                                            ),
                                    )
                                    .when(trend.len() >= 2, |card| {
                                        card.child(
                                            div().w(px(140.)).h(px(36.)).flex_shrink_0().child(
                                                LineChart::new(trend)
                                                    .id("traffic-upload-trend")
                                                    .x(|point: &(f64, Rate)| point.0.to_string())
                                                    .y(|point| point.1.upload)
                                                    .x_axis(false)
                                                    .y_axis(false)
                                                    .grid(false)
                                                    .interactive(false)
                                                    .appear(false)
                                                    .linear()
                                                    .stroke(warning),
                                            ),
                                        )
                                    }),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px(px(16.))
                    .py(px(10.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .flex_shrink_0()
                                            .child(crate::i18n::tr("进程流量", "Process traffic")),
                                    )
                                    .when_some(self.service_status.clone(), |left, status| {
                                        left.child(
                                            div()
                                                .id("traffic-service-status")
                                                .role(Role::Status)
                                                .aria_label(status.clone())
                                                .min_w_0()
                                                .truncate()
                                                .px(px(6.))
                                                .py(px(1.))
                                                .rounded(px(4.))
                                                .bg(card_bg)
                                                .text_xs()
                                                .text_color(muted)
                                                .child(status),
                                        )
                                    })
                                    .when(self.service_missing, |left| {
                                        left.child(
                                            Button::new("install-process-service")
                                                .primary()
                                                .xsmall()
                                                .label(crate::i18n::tr(
                                                    "安装进程流量服务",
                                                    "Install process service",
                                                ))
                                                .disabled(
                                                    self.service_task.is_some()
                                                        || self.process_stop.is_some(),
                                                )
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.install_service(cx)
                                                })),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .flex_shrink_0()
                                    .child(
                                        TabBar::new("traffic-process-tabs")
                                            .segmented()
                                            .small()
                                            .selected_index(if self.history_visible {
                                                2
                                            } else if self.ranking == RankingMode::AppRun {
                                                1
                                            } else {
                                                0
                                            })
                                            .child(Tab::new().label(crate::i18n::tr(
                                                "实时速率",
                                                "Live rate",
                                            )))
                                            .child(Tab::new().label(crate::i18n::tr(
                                                "应用累计",
                                                "App totals",
                                            )))
                                            .child(Tab::new().label(crate::i18n::tr(
                                                "历史记录",
                                                "History",
                                            )))
                                            .on_click(cx.listener(
                                                |this, index: &usize, _, cx| match *index {
                                                    2 => {
                                                        if this.history.is_some() {
                                                            this.history_visible = true;
                                                            cx.notify();
                                                        } else {
                                                            this.show_history(
                                                                None,
                                                                HistoryRange::Recent(60),
                                                                cx,
                                                            );
                                                        }
                                                    }
                                                    idx => {
                                                        this.history_visible = false;
                                                        let mode = if idx == 0 {
                                                            RankingMode::Rate
                                                        } else {
                                                            RankingMode::AppRun
                                                        };
                                                        if this.ranking != mode {
                                                            this.ranking = mode;
                                                            if let Some(control) =
                                                                &this.process_stop
                                                                && control
                                                                    .send(Control::Ranking(mode))
                                                                    .is_ok()
                                                            {
                                                                this.process_snapshot = None;
                                                                this.service_status = Some(
                                                                    crate::i18n::tr(
                                                                        "正在加载排行",
                                                                        "Loading ranking",
                                                                    )
                                                                    .to_owned(),
                                                                );
                                                            }
                                                        }
                                                        cx.notify();
                                                    }
                                                },
                                            )),
                                    )
                                    .child(
                                        Switch::new("traffic-processes")
                                            .small()
                                            .checked(self.process_stop.is_some())
                                            .disabled(self.service_task.is_some())
                                            .accessibility_label(crate::i18n::tr(
                                                "进程流量采集",
                                                "Process traffic collection",
                                            ))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_processes(cx)
                                            })),
                                    )
                                    .child(
                                        Button::new("traffic-service-check")
                                            .icon(IconName::RefreshCw)
                                            .ghost()
                                            .small()
                                            .tooltip(crate::i18n::tr(
                                                "检查进程服务",
                                                "Check process service",
                                            ))
                                            .accessibility_label(crate::i18n::tr(
                                                "检查进程服务",
                                                "Check process service",
                                            ))
                                            .disabled(
                                                self.service_task.is_some()
                                                    || self.process_stop.is_some(),
                                            )
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.check_service(cx)
                                            })),
                                    ),
                            ),
                    )
                    .when(self.history_visible, |pane| {
                        pane.child(self.render_history_section(cx))
                    })
                    .when(!self.history_visible && self.process_snapshot.is_some(), |pane| {
                        pane.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(Input::new(&self.process_filter).small()),
                                )
                                .child(
                                    Checkbox::new("traffic-active-only")
                                        .small()
                                        .flex_shrink_0()
                                        .checked(active_only)
                                        .label(crate::i18n::tr("仅活跃", "Active only"))
                                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                            this.active_only = *checked;
                                            cx.notify();
                                        })),
                                ),
                        )
                    })
                    .when_some(
                        (!self.history_visible)
                            .then_some(self.pending_end.as_ref())
                            .flatten(),
                        |pane, target| {
                            let label = if target.whole_app && target.members > 1 {
                                crate::i18n::tr_format!(
                                    "确认结束 {}（共 {} 个进程）？",
                                    "End {} ({} processes)?",
                                    target.name,
                                    target.members
                                )
                            } else {
                                crate::i18n::tr_format!(
                                    "确认结束 {}（PID {}）？",
                                    "End {} (PID {})?",
                                    target.name,
                                    target.pid
                                )
                            };
                            pane.child(
                                div()
                                    .px_3()
                                    .py(px(6.))
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(stroke)
                                    .bg(card_bg)
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().flex_1().min_w_0().truncate().text_sm().child(label))
                                    .child(
                                        Button::new("traffic-cancel-end")
                                            .xsmall()
                                            .ghost()
                                            .label(crate::i18n::tr("取消", "Cancel"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pending_end = None;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("traffic-confirm-end")
                                            .xsmall()
                                            .danger()
                                            .disabled(self.ending_task.is_some())
                                            .label(crate::i18n::tr("确认结束", "End now"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.confirm_end_process(cx)
                                            })),
                                    ),
                            )
                        },
                    )
                    .when_some(
                        (!self.history_visible)
                            .then_some(self.inspection_error.as_ref())
                            .flatten(),
                        |pane, error| {
                            pane.child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().danger)
                                    .child(error.clone()),
                            )
                        },
                    )
                    .when_some(
                        (!self.history_visible)
                            .then_some(self.process_snapshot.as_ref())
                            .flatten(),
                        |pane, snapshot| {
                        let danger = cx.theme().danger;
                        let rate = |value: Option<f64>| {
                            value.map(speed).unwrap_or_else(|| String::from("—"))
                        };
                        let cumulative = snapshot.mode == RankingMode::AppRun;
                        let mut rows: Vec<_> = snapshot
                            .rows
                            .iter()
                            .filter(|row| {
                                if !filter_query.is_empty()
                                    && !row.name.to_lowercase().contains(&filter_query)
                                    && !row.pid.to_string().contains(&filter_query)
                                    && !row.image_path.as_ref().is_some_and(|path|path.to_lowercase().contains(&filter_query))
                                    && !row.instances.iter().any(|(pid,_)|pid.to_string().contains(&filter_query))
                                {
                                    return false;
                                }
                                if active_only {
                                    let down = row.download.unwrap_or(0.);
                                    let up = row.upload.unwrap_or(0.);
                                    if down <= 0. && up <= 0. {
                                        return false;
                                    }
                                }
                                true
                            })
                            .collect();
                        sort_process_rows(&mut rows, sort_state);
                        let sort_header =
                            |id: &'static str,
                             col: ProcessSortColumn,
                             text: &'static str,
                             color: Hsla| {
                                div()
                                    .id(id)
                                    .cursor_pointer()
                                    .text_color(color)
                                    .hover(|s| s.text_color(fg))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_sort(col, cx)
                                    }))
                                    .child(sort_label(col, text))
                            };
                        let actions_width = if cumulative { px(92.) } else { px(112.) };
                        pane.child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(stroke)
                                .overflow_hidden()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .px_3()
                                        .py(px(7.))
                                        .bg(header_bg)
                                        .border_b_1()
                                        .border_color(stroke)
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .text_size(px(13.))
                                        .child(
                                            sort_header(
                                                "traffic-sort-name",
                                                ProcessSortColumn::Name,
                                                crate::i18n::tr("进程", "Process"),
                                                muted,
                                            )
                                            .flex_1()
                                            .min_w_0(),
                                        )
                                        .when(!cumulative, |hdr| {
                                            hdr.child(
                                                sort_header(
                                                    "traffic-sort-download",
                                                    ProcessSortColumn::Download,
                                                    crate::i18n::tr("下载", "Download"),
                                                    success,
                                                )
                                                .w(px(84.))
                                                .text_right(),
                                            )
                                            .child(
                                                sort_header(
                                                    "traffic-sort-upload",
                                                    ProcessSortColumn::Upload,
                                                    crate::i18n::tr("上传", "Upload"),
                                                    warning,
                                                )
                                                .w(px(84.))
                                                .text_right(),
                                            )
                                        })
                                        .child(
                                            sort_header(
                                                "traffic-sort-run-download",
                                                ProcessSortColumn::RunDownload,
                                                crate::i18n::tr("累计下载", "Total Down"),
                                                success,
                                            )
                                            .w(if cumulative { px(96.) } else { px(90.) })
                                            .text_right(),
                                        )
                                        .child(
                                            sort_header(
                                                "traffic-sort-run-upload",
                                                ProcessSortColumn::RunUpload,
                                                crate::i18n::tr("累计上传", "Total Up"),
                                                warning,
                                            )
                                            .w(if cumulative { px(96.) } else { px(90.) })
                                            .text_right(),
                                        )
                                        .child(
                                            div()
                                                .w(actions_width)
                                                .text_right()
                                                .text_color(muted)
                                                .child(crate::i18n::tr("操作", "Actions")),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("traffic-process-list")
                                        .role(Role::List)
                                        .flex_1()
                                        .min_h_0()
                                        .overflow_y_scroll()
                                        .when(rows.is_empty(), |list| {
                                            list.child(Empty::new().header(
                                                EmptyHeader::new().description(
                                                    EmptyDescription::new().child(crate::i18n::tr(
                                                        "没有匹配的进程",
                                                        "No matching processes",
                                                    )),
                                                ),
                                            ))
                                        })
                                        .children(rows.into_iter().map(|row| {
                                            let down_text = rate(row.download);
                                            let up_text = rate(row.upload);
                                            let run_down_text =
                                                format_run_bytes(row.app_run.as_ref(), true);
                                            let run_up_text =
                                                format_run_bytes(row.app_run.as_ref(), false);
                                            let members =
                                                row.app_run.as_ref().map_or(1, |run| run.members);
                                            let sub_label = if cumulative {
                                                (members > 1).then(|| format!("×{members}"))
                                            } else {
                                                Some(format!("PID {}", row.pid))
                                            };
                                            let aria_name = match &sub_label {
                                                Some(sub) => format!("{} {sub}", row.name),
                                                None => row.name.clone(),
                                            };
                                            let icon_path = self
                                                .process_icons
                                                .get(&process_icon_key(row))
                                                .and_then(|p| p.clone());
                                            let (instance, process, pid) = (
                                                row.instance_id.clone(),
                                                row.name.clone(),
                                                row.pid,
                                            );
                                            let folder_image = row.image_path.clone();
                                            let props_image = row.image_path.clone();
                                            let end_target = EndTarget {
                                                name: row.name.clone(),
                                                pid: pid as u32,
                                                instances: row.instances.clone(),
                                                members,
                                                whole_app: cumulative,
                                            };
                                            let complete = row.instances.len() as u64 == if cumulative {members} else {1}
                                                && !row.instances.is_empty();
                                            let can_end = complete && row.instances.iter().all(|(pid,_)|
                                                crate::platform::host::can_terminate_pid(*pid));
                                            let history = (
                                                instance.clone(),
                                                format!("{} (PID {pid})", process),
                                            );
                                            div()
                                                .id(SharedString::from(row.id.clone()))
                                                .role(Role::ListItem)
                                                .aria_label(if cumulative {
                                                    crate::i18n::tr_format!(
                                                        "{aria_name}，累计下载 {run_down_text}，累计上传 {run_up_text}",
                                                        "{aria_name}, total down {run_down_text}, total up {run_up_text}"
                                                    )
                                                } else {
                                                    crate::i18n::tr_format!(
                                                        "{aria_name}，下载 {down_text}，上传 {up_text}，累计下载 {run_down_text}，累计上传 {run_up_text}",
                                                        "{aria_name}, down {down_text}, up {up_text}, total down {run_down_text}, total up {run_up_text}"
                                                    )
                                                })
                                                .px_3()
                                                .py(px(7.))
                                                .border_b_1()
                                                .border_color(stroke.opacity(0.5))
                                                .hover(|s| s.bg(row_hover))
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .text_sm()
                                                .child(render_process_cell(
                                                    icon_path,
                                                    row.name.clone(),
                                                    sub_label,
                                                    cumulative,
                                                    &mono,
                                                    fg,
                                                    muted,
                                                    card_bg,
                                                ))
                                                .when(!cumulative, |r| {
                                                    r.child(
                                                        div()
                                                            .w(px(84.))
                                                            .text_right()
                                                            .font_family(mono.clone())
                                                            .text_color(success)
                                                            .child(down_text),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(px(84.))
                                                            .text_right()
                                                            .font_family(mono.clone())
                                                            .text_color(warning)
                                                            .child(up_text),
                                                    )
                                                })
                                                .child(
                                                    div()
                                                        .w(if cumulative {
                                                            px(96.)
                                                        } else {
                                                            px(90.)
                                                        })
                                                        .text_right()
                                                        .font_family(mono.clone())
                                                        .text_color(success)
                                                        .child(run_down_text),
                                                )
                                                .child(
                                                    div()
                                                        .w(if cumulative {
                                                            px(96.)
                                                        } else {
                                                            px(90.)
                                                        })
                                                        .text_right()
                                                        .font_family(mono.clone())
                                                        .text_color(warning)
                                                        .child(run_up_text),
                                                )
                                                .child(
                                                    div()
                                                        .w(actions_width)
                                                        .flex()
                                                        .items_center()
                                                        .justify_end()
                                                        .gap_1()
                                                        .child(
                                                            Button::new((
                                                                "traffic-folder-for",
                                                                pid,
                                                            ))
                                                            .icon(IconName::FolderOpen)
                                                            .ghost()
                                                            .xsmall()
                                                            .tooltip(crate::i18n::tr(
                                                                "打开目录",
                                                                "Open folder",
                                                            ))
                                                            .accessibility_label(crate::i18n::tr(
                                                                "打开目录",
                                                                "Open folder",
                                                            ))
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.reveal_path(
                                                                        folder_image.clone(),
                                                                        Some(pid as u32),
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                        )
                                                        .when(!cumulative, |bar| {
                                                            bar.child(
                                                                Button::new((
                                                                    "traffic-history-for",
                                                                    pid,
                                                                ))
                                                                .icon(IconName::Clock)
                                                                .ghost()
                                                                .xsmall()
                                                                .disabled(
                                                                    self.inspector_task.is_some(),
                                                                )
                                                                .tooltip(crate::i18n::tr(
                                                                    "进程历史",
                                                                    "Process history",
                                                                ))
                                                                .accessibility_label(
                                                                    crate::i18n::tr(
                                                                        "进程历史",
                                                                        "Process history",
                                                                    ),
                                                                )
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.show_history(
                                                                            Some(history.clone()),
                                                                            HistoryRange::Recent(
                                                                                60,
                                                                            ),
                                                                            cx,
                                                                        )
                                                                    },
                                                                )),
                                                            )
                                                        })
                                                        .child(
                                                            Button::new(("traffic-props-for", pid))
                                                                .icon(IconName::FileText)
                                                                .ghost()
                                                                .xsmall()
                                                                .tooltip(crate::i18n::tr(
                                                                    "文件属性",
                                                                    "File properties",
                                                                ))
                                                                .accessibility_label(
                                                                    crate::i18n::tr(
                                                                        "文件属性",
                                                                        "File properties",
                                                                    ),
                                                                )
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.show_properties(
                                                                            props_image.clone(),
                                                                            Some(pid as u32),
                                                                            cx,
                                                                        );
                                                                    },
                                                                )),
                                                        )
                                                        .child(
                                                            Button::new(("traffic-end-for", pid))
                                                                .icon(IconName::X)
                                                                .ghost()
                                                                .xsmall()
                                                                .text_color(danger)
                                                                .disabled(
                                                                    !can_end
                                                                        || self
                                                                            .ending_task
                                                                            .is_some(),
                                                                )
                                                                .tooltip(if !complete {
                                                                    crate::i18n::tr("进程身份不完整，请按 PID 查找单个进程", "Incomplete process identities. Search by PID.")
                                                                } else if cumulative {
                                                                    crate::i18n::tr(
                                                                        "结束应用",
                                                                        "End application",
                                                                    )
                                                                } else {
                                                                    crate::i18n::tr(
                                                                        "结束进程",
                                                                        "End process",
                                                                    )
                                                                })
                                                                .accessibility_label(if cumulative {
                                                                    crate::i18n::tr(
                                                                        "结束应用",
                                                                        "End application",
                                                                    )
                                                                } else {
                                                                    crate::i18n::tr(
                                                                        "结束进程",
                                                                        "End process",
                                                                    )
                                                                })
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.pending_end =
                                                                            Some(end_target.clone());
                                                                        this.inspection_error =
                                                                            None;
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                        ),
                                                )
                                        })),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }
}
