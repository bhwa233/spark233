use super::*;
use gpui_kit::component::{Icon, Sizable};

const SEARCH_HEIGHT: f32 = 60.;
const FOOT_HEIGHT: f32 = 34.;
const TILE_WIDTH: f32 = 82.;
const TILE_HEIGHT: f32 = 92.;
const ROW_HEIGHT: f32 = 48.;

pub(super) struct Band {
    label: Option<&'static str>,
    rows: Vec<usize>,
    tiles: bool,
}

impl Band {
    fn height(&self) -> f32 {
        self.label
            .map_or(if self.tiles { TILE_HEIGHT } else { ROW_HEIGHT }, |_| 22.)
    }
}

pub(super) fn bands(model: &Apps) -> Vec<Band> {
    use crate::i18n::tr;
    let columns = ((model.state.width.clamp(420., 960.) - 16.) / TILE_WIDTH).floor() as usize;
    let mut groups = Vec::new();
    let empty = model.query.trim().is_empty();
    let mut sections: Vec<(&'static str, bool, Vec<usize>)> = vec![
        ("", false, Vec::new()),
        (tr("已固定", "已釘選", "Pinned"), true, Vec::new()),
        (tr("最近使用", "最近使用", "Recent"), true, Vec::new()),
        (tr("应用", "應用程式", "Apps"), true, Vec::new()),
        (tr("动作", "動作", "Actions"), true, Vec::new()),
        (tr("便签", "便箋", "Notes"), false, Vec::new()),
        (tr("插件", "外掛", "Plugins"), false, Vec::new()),
        (tr("文件", "檔案", "Files"), false, Vec::new()),
        (
            tr("搜索历史", "搜尋歷史", "Search history"),
            false,
            Vec::new(),
        ),
    ];
    for (index, row) in model.rows.iter().enumerate() {
        let group = match row {
            Row::Calculator(_) => 0,
            Row::App(index) if empty => {
                let id = model.shortcuts[*index].id();
                if model.state.is_pinned(&id) {
                    1
                } else if model.state.usage.contains_key(&id) {
                    2
                } else {
                    3
                }
            }
            Row::App(_) => 3,
            Row::Note { .. } => 5,
            Row::Plugin(..) => 6,
            Row::File(_) | Row::MoreFiles(_) => 7,
            Row::WebSuggestion { .. } => 8,
            _ => 4,
        };
        sections[group].2.push(index);
    }
    if empty {
        // Pane defaults to two rows on the home screen, reserving one for recent apps.
        let pinned = sections[1].2.len().div_ceil(columns);
        let pinned_rows = pinned.min(if sections[2].2.is_empty() { 2 } else { 1 });
        sections[1].2.truncate(pinned_rows * columns);
        sections[2].2.truncate((2 - pinned_rows) * columns);
    }
    for (label, tiles, rows) in sections {
        if rows.is_empty() {
            continue;
        }
        if !label.is_empty() {
            groups.push(Band {
                label: Some(label),
                rows: Vec::new(),
                tiles,
            });
        }
        for chunk in rows.chunks(if tiles { columns } else { 1 }) {
            groups.push(Band {
                label: None,
                rows: chunk.to_vec(),
                tiles,
            });
        }
    }
    groups
}

#[derive(Clone, Copy)]
pub(super) struct Palette {
    text: Hsla,
    secondary: Hsla,
    muted: Hsla,
    stroke: Hsla,
    hover: Hsla,
    selected: Hsla,
    control: Hsla,
}

impl Palette {
    pub(super) fn new(cx: &App) -> Self {
        let [text, secondary, muted, stroke, hover, selected, control] = if Theme::global(cx)
            .is_dark()
        {
            [
                0xfffffff0, 0xffffffa3, 0xffffff66, 0xffffff14, 0xffffff0f, 0xffffff1f, 0xffffff12,
            ]
        } else {
            [
                0x141418eb, 0x1414189e, 0x1414186b, 0x00000014, 0x0000000b, 0xffffff9e, 0xffffff80,
            ]
        }
        .map(|color| Hsla::from(rgba(color)));
        Self {
            text,
            secondary,
            muted,
            stroke,
            hover,
            selected,
            control,
        }
    }
}

pub(super) fn search_placeholder() -> &'static str {
    crate::i18n::tr(
        "搜索应用、文件，或输入任何文字",
        "搜尋應用程式、檔案，或輸入任何文字",
        "Search apps, files, or type anything",
    )
}

pub(super) struct Dimensions {
    width: f32,
    pub results: f32,
    height: f32,
}

pub(super) struct QuickLinkForm {
    hit: QuickLinkHit,
    secondary: bool,
    inputs: Vec<Entity<InputState>>,
    error: Option<String>,
}

impl Launcher {
    pub(super) fn launcher_font(&self, display: bool, cx: &App) -> Font {
        let settings = app::host_settings(cx);
        let family = if display {
            "Segoe UI Variable Display"
        } else {
            "Segoe UI Variable Text"
        };
        let candidates = ["MiSans VF", "Microsoft YaHei UI", family];
        let configured = settings.font_family.as_str();
        let first = if !matches!(configured, "" | "MiSans" | "MiSans VF") {
            configured
        } else {
            candidates
                .iter()
                .copied()
                .find(|candidate| {
                    self.installed_fonts
                        .iter()
                        .any(|installed| installed.eq_ignore_ascii_case(candidate))
                })
                .unwrap_or(family)
        };
        let mut selected = font(first);
        selected.fallbacks = Some(FontFallbacks::from_fonts(
            candidates
                .iter()
                .filter(|name| **name != first)
                .map(|name| (*name).to_owned())
                .collect(),
        ));
        selected
    }

    pub(super) fn on_query_input(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                let value = input.read(cx).value();
                self.result_scroll.set_offset(point(px(0.), px(0.)));
                self.apps.update(cx, |model, cx| {
                    model.search = model.perform_search(&value, window, cx);
                });
            }
            InputEvent::PressEnter { secondary, .. } if self.quick_link_form.is_none() => {
                self.confirm_row(None, *secondary, window, cx);
            }
            _ => {}
        }
    }

    fn confirm_row(
        &mut self,
        row: Option<usize>,
        secondary: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt = self.apps.update(cx, |model, cx| {
            if let Some(row) = row {
                model.selected = Some(row);
            }
            model.confirm(secondary, window, cx);
            cx.notify();
            model.prompt.take()
        });
        if let Some((hit, secondary)) = prompt {
            let prompt = hit.prompt.as_ref().expect("confirmed prompt");
            let inputs: Vec<_> = prompt
                .fields
                .iter()
                .map(|(_, value)| {
                    cx.new(|cx| {
                        let mut state = InputState::new(window, cx);
                        state.set_value(value.clone(), window, cx);
                        state
                    })
                })
                .collect();
            let first_missing = prompt
                .fields
                .iter()
                .position(|(_, value)| value.is_empty())
                .unwrap_or(0);
            inputs[first_missing]
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
            self.quick_link_form = Some(QuickLinkForm {
                hit,
                secondary,
                inputs,
                error: None,
            });
            cx.notify();
        }
    }

    pub(super) fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.quick_link_form.is_some() {
            self.cancel_quick_link(window, cx);
        } else if self.editing_app.take().is_some() {
            self.focus(window, cx);
            cx.notify();
        } else if !self.query_input.read(cx).value().is_empty() {
            let input = self.query_input.clone();
            input.update(cx, |input, cx| input.set_value("", window, cx));
            self.on_query_input(&input, &InputEvent::Change, window, cx);
            self.focus(window, cx);
        } else if self.attached_text.take().is_some() || !self.files.is_empty() {
            self.files.clear();
            self.focus(window, cx);
            cx.notify();
        } else {
            app::dismiss(window, cx, true);
        }
    }

    pub(super) fn handle_launcher_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &event.keystroke;
        if self.quick_link_form.is_some()
            || !self
                .query_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
            || key.modifiers.control
            || key.modifiers.alt
            || key.modifiers.shift
            || key.modifiers.platform
        {
            return false;
        }
        if key.key == "backspace"
            && self.query_input.read(cx).value().is_empty()
            && (self.attached_text.is_some() || !self.files.is_empty())
        {
            self.attached_text = None;
            self.files.clear();
            cx.notify();
        } else if !matches!(key.key.as_str(), "up" | "down" | "left" | "right")
            || !self.move_selection(key.key.as_str(), cx)
        {
            return false;
        }
        window.prevent_default();
        cx.stop_propagation();
        true
    }

    fn move_selection(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let selected = self.apps.read(cx).selected;
        let rows: Vec<_> = self
            .result_bands
            .iter()
            .enumerate()
            .filter(|(_, band)| !band.rows.is_empty())
            .collect();
        if rows.is_empty() {
            return false;
        }
        let current = rows.iter().enumerate().find_map(|(row, (_, band))| {
            band.rows
                .iter()
                .position(|index| Some(*index) == selected)
                .map(|column| (row, column))
        });
        let (row, column) = match (current, key) {
            (Some((row, column)), "right" | "left") if rows[row].1.tiles => {
                let count = rows[row].1.rows.len();
                let column = if key == "right" {
                    (column + 1) % count
                } else {
                    (column + count - 1) % count
                };
                (row, column)
            }
            (Some((row, column)), "up" | "down") => {
                let next = if key == "down" {
                    (row + 1).min(rows.len() - 1)
                } else {
                    row.saturating_sub(1)
                };
                if next == row {
                    return true;
                }
                // List rows span the window, so use their center when entering a tile row.
                let column = if rows[row].1.tiles {
                    column
                } else {
                    let width = self.apps.read(cx).state.width.clamp(420., 960.) - 16.;
                    (width / (2. * TILE_WIDTH)).ceil() as usize - 1
                };
                (next, column)
            }
            _ => return false,
        };
        let (band_index, band) = rows[row];
        self.result_scroll.scroll_to_item(band_index);
        self.apps.update(cx, |model, cx| {
            model.selected = Some(band.rows[column.min(band.rows.len() - 1)]);
            cx.notify();
        });
        true
    }

    pub(super) fn dimensions(&self, window: &Window, cx: &App) -> Dimensions {
        let model = self.apps.read(cx);
        let width = model.state.width.clamp(420., 960.);
        let work_height = platform::work_area(platform::hwnd(window) as usize)
            .map(|work| (work.bottom - work.top) as f32 / window.scale_factor())
            .unwrap_or(f32::from(window.viewport_size().height));
        // Pane's results viewport uses 70% of the monitor work area, with a 300 DIP minimum.
        let available = ((work_height * 0.7).floor() - SEARCH_HEIGHT - FOOT_HEIGHT - 1.).max(300.);
        let result_height = self.result_bands.iter().map(Band::height).sum::<f32>();
        let results = if result_height > 0. {
            (result_height + 12.).min(available)
        } else if model.query.is_empty() {
            0.
        } else {
            ROW_HEIGHT
        };
        let height = if let Some(form) = &self.quick_link_form {
            // The original form caps the scrolling field area at 220 DIP.
            SEARCH_HEIGHT
                + 98.
                + (58. * form.inputs.len() as f32).min(220.)
                + if form.error.is_some() { 24. } else { 0. }
        } else {
            let tools = if self.attached_text.is_some() {
                32.
            } else {
                0.
            } + if !self.files.is_empty() { 32. } else { 0. }
                + if self.editing_app.is_some() { 36. } else { 0. };
            let status = if model.error.is_some() || !model.catalog_errors.is_empty() {
                24.
            } else {
                0.
            } + if model.plugin_error.is_some() {
                24.
            } else {
                0.
            };
            let preview = model
                .selected
                .and_then(|index| model.rows.get(index))
                .is_some_and(|row| matches!(row, Row::Plugin(_, hit) if hit.preview.is_some()));
            SEARCH_HEIGHT
                + results
                + if results > 0. { FOOT_HEIGHT + 1. } else { 0. }
                + tools
                + status
                + if preview { 72. } else { 0. }
        };
        Dimensions {
            width,
            results,
            height,
        }
    }

    pub(super) fn fit_window(
        &mut self,
        dimensions: Dimensions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let size = (dimensions.width, dimensions.height);
        if self.window_size != Some(size) {
            self.window_size = Some(size);
            window.defer(cx, move |window, cx| {
                if platform::resize_window(window, size.0, size.1).is_ok() {
                    window.bounds_changed(cx);
                }
            });
        }
    }

    pub(super) fn search_row(
        &self,
        engine: Option<String>,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        use crate::i18n::tr;
        let attach = self.attached_text.clone().or_else(|| {
            self.files.first().map(|first| {
                if self.files.len() == 1 {
                    first
                        .file_name()
                        .unwrap_or(first.as_os_str())
                        .to_string_lossy()
                        .into_owned()
                } else {
                    format!("{} {}", self.files.len(), tr("个文件", "個檔案", "files"))
                }
            })
        });
        let setting = tr("打开设置", "開啟設定", "Settings Center");
        div()
            .relative()
            .h(px(SEARCH_HEIGHT))
            .flex_shrink_0()
            .px(px(20.))
            .flex()
            .gap(px(12.))
            .items_center()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .cursor_move()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                div()
                    .id("launcher-search-icon")
                    .size(px(22.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .map(|icon| {
                        if let Some(engine) = engine {
                            icon.child(
                                div()
                                    .w(px(28.))
                                    .h(px(28.))
                                    .flex_shrink_0()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(palette.stroke)
                                    .bg(palette.control)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(
                                        engine
                                            .chars()
                                            .next()
                                            .map(|c| c.to_string())
                                            .unwrap_or_default(),
                                    ),
                            )
                        } else {
                            icon.child(
                                Icon::new(IconName::Search)
                                    .size(px(22.))
                                    .text_color(palette.secondary),
                            )
                        }
                    }),
            )
            .when_some(attach, |bar, text| {
                bar.child(
                    div()
                        .occlude()
                        .max_w(px(220.))
                        .h(px(30.))
                        .pl(px(9.))
                        .pr(px(4.))
                        .gap(px(6.))
                        .rounded(px(15.))
                        .bg(palette.selected)
                        .border_1()
                        .border_color(palette.stroke)
                        .flex()
                        .items_center()
                        .child(
                            Icon::new(gpui_kit::assets::IconName::Paperclip)
                                .size(px(15.))
                                .text_color(palette.secondary),
                        )
                        .child(div().min_w_0().truncate().text_size(px(12.)).child(text))
                        .child(
                            Button::new("remove-launcher-attachment")
                                .icon(IconName::Close)
                                .ghost()
                                .xsmall()
                                .accessibility_label(tr("移除附件", "移除附件", "Clear attachment"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.files.clear();
                                    this.attached_text = None;
                                    this.focus(window, cx);
                                    cx.notify();
                                })),
                        ),
                )
            })
            .child(
                div().occlude().flex_1().min_w_0().child(
                    Input::new(&self.query_input)
                        .accessibility_id("launcher-query")
                        .aria_label(search_placeholder())
                        .readonly(self.quick_link_form.is_some())
                        .appearance(false)
                        .bordered(false)
                        .focus_bordered(false)
                        .p_0()
                        .h(px(40.))
                        .text_size(px(20.))
                        .line_height(px(28.)),
                ),
            )
            .child(
                div().occlude().child(
                    Button::new("launcher-settings")
                        .label("Pane")
                        .ghost()
                        .compact()
                        .px(px(9.))
                        .h(px(22.))
                        .rounded(px(11.))
                        .text_size(px(11.))
                        .text_color(palette.secondary)
                        .tooltip(setting)
                        .accessibility_label(setting)
                        .on_click(|_, window, cx| {
                            app::dismiss(window, cx, false);
                            app::open_settings(cx);
                        }),
                ),
            )
    }

    pub(super) fn render_results(
        &self,
        height: f32,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if height == 0. {
            return None;
        }
        let launcher = cx.weak_entity();
        let model = self.apps.read(cx);
        let bands = self
            .result_bands
            .iter()
            .enumerate()
            .map(|(band_index, band)| {
                if let Some(label) = band.label {
                    return div()
                        .id(("launcher-band", band_index))
                        .h(px(22.))
                        .flex_shrink_0()
                        .px(px(12.))
                        .flex()
                        .items_center()
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.muted)
                        .child(label);
                }
                div()
                    .id(("launcher-band", band_index))
                    .flex()
                    .flex_shrink_0()
                    .h(px(band.height()))
                    .children(band.rows.iter().filter_map(|&index| {
                        result_button(model, index, band.tiles, palette, &launcher)
                    }))
            })
            .collect::<Vec<_>>();
        Some(
            div()
                .id("launcher-results")
                .role(Role::List)
                .h(px(height))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .px(px(8.))
                .pt(px(4.))
                .pb(px(8.))
                .track_scroll(&self.result_scroll)
                .overflow_y_scroll()
                .children(bands)
                .when(self.result_bands.is_empty(), |area| {
                    let message =
                        crate::i18n::tr("没有匹配项", "沒有符合項目", "No matching items");
                    area.child(
                        div()
                            .id("launcher-no-results")
                            .role(Role::Status)
                            .aria_label(message)
                            .px(px(12.))
                            .py(px(8.))
                            .text_size(px(12.))
                            .text_color(palette.muted)
                            .child(message),
                    )
                }),
        )
    }

    pub(super) fn footer(&self, palette: Palette, cx: &App) -> Div {
        use crate::i18n::tr;
        let model = self.apps.read(cx);
        let row = model.selected.and_then(|index| model.rows.get(index));
        let selected = row
            .and_then(|row| row_text(model, row))
            .map(|(title, _, _)| title);
        let enter = match row {
            Some(Row::Calculator(_)) => tr("复制结果", "複製結果", "Copy result"),
            Some(Row::Terminal(_)) => tr("运行", "執行", "Run"),
            _ => tr("打开", "開啟", "Open"),
        };
        div()
            .h(px(FOOT_HEIGHT))
            .flex_shrink_0()
            .border_t_1()
            .border_color(palette.stroke)
            .px(px(20.))
            .flex()
            .items_center()
            .gap(px(12.))
            .text_size(px(11.))
            .text_color(palette.secondary)
            .child(div().flex_1().min_w_0().truncate().children(selected))
            .when(row.is_some(), |bar| {
                bar.child(key_hint("Enter", enter, palette))
            })
            .child(key_hint("Tab", tr("文件", "檔案", "Files"), palette))
    }

    fn cancel_quick_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.quick_link_form = None;
        self.focus(window, cx);
        cx.notify();
    }

    fn submit_quick_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.quick_link_form else {
            return;
        };
        let values: Vec<_> = form
            .inputs
            .iter()
            .map(|input| input.read(cx).value())
            .collect();
        if let Some(index) = values.iter().position(|value| value.trim().is_empty()) {
            form.error = Some(
                crate::i18n::tr(
                    "请填写所有参数",
                    "請填寫所有參數",
                    "Fill in every parameter",
                )
                .to_owned(),
            );
            form.inputs[index]
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
            cx.notify();
            return;
        }
        let values: Vec<_> = values.iter().map(|value| value.as_ref()).collect();
        let hit = form
            .hit
            .clone()
            .expand(form.hit.prompt.as_ref().expect("open prompt"), &values);
        let secondary = form.secondary;
        let error = self.apps.update(cx, |model, cx| {
            if model.execute_quick_link(hit, secondary, window, cx) {
                None
            } else {
                model.error.take()
            }
        });
        if let Some(error) = error {
            form.error = Some(error);
        } else {
            self.cancel_quick_link(window, cx);
        }
        cx.notify();
    }

    pub(super) fn render_quick_link(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        use crate::i18n::tr;
        let form = self.quick_link_form.as_ref().expect("visible prompt");
        let prompt = form.hit.prompt.as_ref().expect("visible prompt fields");
        let cancel_view = cx.weak_entity();
        let open_view = cx.weak_entity();
        let accent = Theme::global(cx).primary;
        form_with_tab_navigation()
            .border_t_1()
            .border_color(palette.stroke)
            .px(px(20.))
            .py(px(12.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().text_size(px(14.)).child(form.hit.name.clone()))
            .child(
                div()
                    .id("quick-link-fields")
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .children(
                        prompt
                            .fields
                            .iter()
                            .zip(&form.inputs)
                            .map(|((name, _), input)| {
                                let label = if name == "query" {
                                    tr("查询内容", "查詢內容", "Query").to_owned()
                                } else {
                                    name.clone()
                                };
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .text_size(px(12.))
                                    .child(label.clone())
                                    .child(Input::new(input).aria_label(label))
                            }),
                    ),
            )
            .when_some(form.error.clone(), |panel, message| {
                panel.child(
                    div()
                        .id("quick-link-error")
                        .role(Role::Status)
                        .aria_label(message.clone())
                        .text_size(px(12.))
                        .child(message),
                )
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("quick-link-cancel")
                            .role(Role::Button)
                            .aria_label(tr("取消", "取消", "Cancel"))
                            .focusable()
                            .tab_stop(true)
                            .h(px(32.))
                            .px(px(12.))
                            .rounded(px(10.))
                            .flex()
                            .items_center()
                            .hover(|button| button.bg(palette.hover))
                            .focus(|button| button.border_1().border_color(accent))
                            .child(tr("取消", "取消", "Cancel"))
                            .on_click(
                                cx.listener(|view, _, window, cx| {
                                    view.cancel_quick_link(window, cx)
                                }),
                            )
                            .on_a11y_action(AccessibleAction::Click, move |_, window, cx| {
                                let _ = cancel_view
                                    .update(cx, |view, cx| view.cancel_quick_link(window, cx));
                            }),
                    )
                    .child(
                        div()
                            .id("quick-link-open")
                            .role(Role::Button)
                            .aria_label(tr("打开", "開啟", "Open"))
                            .focusable()
                            .tab_stop(true)
                            .h(px(32.))
                            .px(px(12.))
                            .rounded(px(10.))
                            .flex()
                            .items_center()
                            .bg(accent)
                            .text_color(Theme::global(cx).primary_foreground)
                            .focus(|button| button.border_1().border_color(palette.text))
                            .child(tr("打开", "開啟", "Open"))
                            .on_click(
                                cx.listener(|view, _, window, cx| {
                                    view.submit_quick_link(window, cx)
                                }),
                            )
                            .on_a11y_action(AccessibleAction::Click, move |_, window, cx| {
                                let _ = open_view
                                    .update(cx, |view, cx| view.submit_quick_link(window, cx));
                            }),
                    ),
            )
    }
}

fn key_hint(key: &'static str, label: &'static str, palette: Palette) -> Div {
    div()
        .flex()
        .gap(px(4.))
        .items_center()
        .text_color(palette.muted)
        .child(
            div()
                .px(px(5.))
                .rounded(px(4.))
                .border_1()
                .border_color(palette.stroke)
                .bg(palette.control)
                .child(key),
        )
        .child(label)
}

fn row_text(model: &Apps, row: &Row) -> Option<(String, Option<String>, IconName)> {
    Some(match row {
        Row::Power(power) => (power.name(), None, IconName::Calendar),
        Row::Calculator(value) => (value.clone(), None, IconName::Copy),
        Row::Terminal(cmd) => (format!("> {cmd}"), None, IconName::FileText),
        Row::QuickLink(hit) => (hit.name.clone(), Some(hit.detail.clone()), IconName::Globe),
        Row::WebSearch(hit) => (hit.query.clone(), Some(hit.engine.clone()), IconName::Globe),
        Row::WebSuggestion { engine, query, .. } => {
            (query.clone(), Some(engine.clone()), IconName::Search)
        }
        Row::System(cmd) => (
            cmd.name.to_owned(),
            Some(cmd.detail.to_owned()),
            IconName::Settings,
        ),
        Row::Note { title, preview, .. } => {
            (title.clone(), Some(preview.clone()), IconName::FileText)
        }
        Row::File(hit) => (
            hit.name.to_string_lossy().into_owned(),
            Some(hit.path.display().to_string()),
            if hit.folder {
                IconName::FolderOpen
            } else {
                IconName::FileText
            },
        ),
        Row::MoreFiles(total) => (
            format!(
                "{} {total}",
                crate::i18n::tr("查看全部文件", "查看全部檔案", "View all files")
            ),
            None,
            IconName::Search,
        ),
        Row::App(index) => (
            model.shortcuts.get(*index)?.name.clone(),
            None,
            IconName::LayoutDashboard,
        ),
        Row::Plugin(_, hit) => (
            hit.title.clone(),
            hit.detail.clone(),
            IconName::LayoutDashboard,
        ),
    })
}

fn result_button(
    model: &Apps,
    index: usize,
    tile: bool,
    palette: Palette,
    launcher: &WeakEntity<Launcher>,
) -> Option<Stateful<Div>> {
    let row = model.rows.get(index)?;
    let (title, detail, icon) = row_text(model, row)?;
    let label = match row {
        Row::Calculator(value) => format!("Copy result {value}"),
        Row::QuickLink(hit) => format!("Quick link {}", hit.name),
        Row::WebSearch(hit) => format!("Search {} for {}", hit.engine, hit.query),
        Row::Plugin(plugin, hit) => format!("{}: {}", plugin.manifest.name, hit.title),
        _ => title.clone(),
    };
    let automation_id = match row {
        Row::System(command) => format!("launcher-command-{}", command.id),
        _ => format!("launcher-result-{index}"),
    };
    let side = if tile { 40. } else { 32. };
    let picture = match row {
        Row::App(index) => model.icons.get(&model.shortcuts[*index].id()).cloned(),
        Row::Plugin(_, hit) => hit.icon.clone(),
        _ => None,
    };
    let graphic = div()
        .size(px(side))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(if tile { 10. } else { 8. }))
        .when_some(picture.clone(), |shell, path| {
            shell.child(
                img(path)
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .when(model.state.icon_style == IconStyle::Rounded, |image| {
                        image.rounded_sm()
                    }),
            )
        })
        .when(picture.is_none(), |shell| {
            shell
                .bg(palette.control)
                .border_1()
                .border_color(palette.stroke)
                .child(
                    Icon::new(icon)
                        .size(px(if tile { 22. } else { 17. }))
                        .text_color(palette.secondary),
                )
        });
    let selected = model.selected == Some(index);
    let mouse_launcher = launcher.clone();
    let a11y_launcher = launcher.clone();
    Some(
        div()
            .id(("launcher-result", index))
            .accessibility_id(automation_id)
            .role(Role::Button)
            .aria_label(label)
            .h_full()
            .cursor_pointer()
            .rounded(px(12.))
            .text_color(palette.text)
            .hover(|item| item.bg(palette.hover))
            .when(selected, |item| item.bg(palette.selected))
            .map(|item| {
                if matches!(row, Row::Calculator(_)) {
                    item.w_full()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .px(px(12.))
                        .child(
                            div()
                                .text_size(px(28.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(palette.muted)
                                .child(crate::i18n::tr("复制结果", "複製結果", "Copy result")),
                        )
                } else if tile {
                    item.w(px(TILE_WIDTH))
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .pt(px(10.))
                        .px(px(4.))
                        .gap(px(6.))
                        .when(
                            !matches!(row, Row::App(_))
                                || model.state.icon_style != IconStyle::Hidden,
                            |item| item.child(graphic),
                        )
                        .child(
                            div()
                                .w_full()
                                .text_center()
                                .text_size(px(12.))
                                .line_height(px(15.6))
                                .line_clamp(2)
                                .child(title),
                        )
                } else {
                    item.w_full()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(12.))
                        .child(graphic)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(1.))
                                .child(div().truncate().child(title))
                                .when_some(detail, |body, detail| {
                                    body.child(
                                        div()
                                            .truncate()
                                            .text_size(px(11.))
                                            .text_color(palette.muted)
                                            .child(detail),
                                    )
                                }),
                        )
                }
            })
            .on_click(move |_, window, cx| {
                let _ = mouse_launcher.update(cx, |view, cx| {
                    view.confirm_row(Some(index), false, window, cx)
                });
            })
            .on_a11y_action(AccessibleAction::Click, move |_, window, cx| {
                let _ = a11y_launcher.update(cx, |view, cx| {
                    view.confirm_row(Some(index), false, window, cx)
                });
            }),
    )
}
