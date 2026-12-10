use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme, Icon};
use gpui_kit::*;

/// NetPulse secondary-window header: 56px tall, flat bottom-bordered, draggable left region
/// with an icon + crisp title label.
pub(crate) fn secondary_header(icon: IconName, title: impl Into<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .h(px(56.))
        .flex_shrink_0()
        .bg(theme.title_bar)
        .pl(px(16.))
        .pr(px(12.))
        .border_b_1()
        .border_color(theme.border)
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .gap_2()
                .window_control_area(WindowControlArea::Drag)
                .child(Icon::new(icon).size(px(18.)).text_color(theme.primary))
                .child(
                    div()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.foreground)
                        .truncate()
                        .child(title.into()),
                ),
        )
}

/// NetPulse secondary-window footer: 38px tall, top-bordered status/kbd-hint strip.
pub(crate) fn secondary_footer(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .h(px(38.))
        .flex_shrink_0()
        .bg(theme.group_box)
        .px(px(16.))
        .border_t_1()
        .border_color(theme.border)
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .text_xs()
        .text_color(theme.muted_foreground)
}
