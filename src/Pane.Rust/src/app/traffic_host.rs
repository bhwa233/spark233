use super::*;

pub(super) fn start_traffic(cx: &mut App) {
    let monitor = cx.new(|_| TrafficMonitor::default());
    cx.set_global(Traffic(monitor.clone()));
    cx.on_window_closed(move |cx, id| {
        monitor.update(cx, |monitor, cx| {
            let detail = monitor
                .detail
                .is_some_and(|window| window.window_id() == id);
            let card = monitor.card.is_some_and(|window| window.window_id() == id);
            if detail {
                monitor.detail = None;
            }
            if card {
                monitor.card = None;
                desktop_cards_view::remove_card("traffic", cx);
            }
            if detail || card {
                monitor.refresh(cx);
            }
        });
    })
    .detach();
}

pub(crate) fn show_traffic(cx: &mut App) {
    let monitor = cx.global::<Traffic>().0.clone();
    if let Some(handle) = monitor.read(cx).detail {
        let _ = handle.update(cx, |_, window, cx| WindowHost::show(window, cx));
        return;
    }
    if let Err(error) = open_traffic(monitor, false, cx) {
        platform::startup_error(error, cx).detach();
    }
}

pub(super) fn workspace_traffic(visible: bool, cx: &mut App) {
    let monitor = cx.global::<Traffic>().0.clone();
    monitor.update(cx, |monitor, cx| {
        if monitor.workspace != visible {
            monitor.workspace = visible;
            monitor.refresh(cx);
        }
    });
}

pub(crate) fn toggle_traffic_card(cx: &mut App) {
    let monitor = cx.global::<Traffic>().0.clone();
    if let Some(handle) = monitor.read(cx).card {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
        desktop_cards_view::remove_card("traffic", cx);
        return;
    }
    if let Err(error) = open_traffic(monitor, true, cx) {
        platform::startup_error(error, cx).detach();
    }
}

fn open_traffic(monitor: Entity<TrafficMonitor>, card: bool, cx: &mut App) -> Result<(), String> {
    let saved = if card {
        desktop_cards_view::saved_bounds(&crate::desktop_cards::CardKind::Traffic, cx)
    } else {
        None
    };
    let detail_bounds = if card {
        None
    } else {
        monitor.read(cx).detail_bounds
    };
    let display = (!card)
        .then(platform::host::cursor_monitor)
        .flatten()
        .map(|monitor| monitor.display);
    let detail_bounds =
        detail_bounds.filter(|(id, _)| cx.displays().iter().any(|display| display.id() == *id));
    let display = detail_bounds.map(|(id, _)| id).or(display);
    let mut bounds = Bounds::centered(
        display,
        if card {
            size(px(248.), px(44.))
        } else {
            size(px(780.), px(540.))
        },
        cx,
    );
    if let Some((_, saved)) = detail_bounds {
        bounds = saved;
    }
    if card && let Some(display) = cx.primary_display() {
        let work = display.visible_bounds();
        bounds.origin = point(
            work.origin.x + work.size.width - bounds.size.width - px(16.),
            work.origin.y + px(16.),
        );
    }
    let options = WindowOptions {
        display_id: display,
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: (!card).then_some(size(px(640.), px(380.))),
        titlebar: None,
        kind: if card {
            WindowKind::PopUp
        } else {
            WindowKind::Normal
        },
        show: !card,
        is_resizable: !card,
        window_background: WindowBackgroundAppearance::MicaBackdrop,
        ..Default::default()
    };
    let mode = if card { Mode::Card } else { Mode::Activate };
    let (handle, view) = WindowHost::open(options, mode, cx, |window, cx| {
        window.set_window_title(if card {
            "spark233 Traffic Card"
        } else {
            crate::i18n::tr("网络流量", "Network Traffic")
        });
        cx.new(|cx| {
            let panel = TrafficPanel::new(monitor.clone(), card, window, cx);
            if !card {
                panel.focus(window, cx);
            }
            panel
        })
    })?;
    if !card {
        let monitor = monitor.clone();
        let _ = handle.update(cx, |_, window, cx| {
            view.update(cx, |_, cx| {
                cx.observe_window_bounds(window, move |_, window, cx| {
                    if let WindowBounds::Windowed(bounds) = window.window_bounds()
                        && let Some(display) = window.display(cx)
                    {
                        monitor.update(cx, |monitor, _| {
                            monitor.detail_bounds = Some((display.id(), bounds));
                        });
                    }
                })
                .detach();
            });
        });
    }
    if card {
        let placed = handle.update(cx, |_, window, cx| {
            if let Some(bounds) = saved {
                let bounds = platform::recover_pin_bounds(bounds)?;
                platform::set_pin_bounds(
                    window,
                    bounds,
                    desktop_cards_view::cards_topmost(bounds, cx),
                )?;
                window.bounds_changed(cx);
            }
            desktop_cards_view::show_card(window, cx);
            Ok::<_, std::io::Error>(())
        });
        if let Err(error) = placed
            .map_err(|error| error.to_string())
            .and_then(|result| result.map_err(|error| error.to_string()))
        {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
            return Err(error);
        }
    }
    monitor.update(cx, |monitor, cx| {
        if card {
            monitor.card = Some(handle);
        } else {
            monitor.detail = Some(handle);
        }
        monitor.refresh(cx);
    });
    if card {
        let _ = handle.update(cx, |_, window, cx| {
            if let Ok(pin) = platform::pin_bounds(window) {
                desktop_cards_view::record_card(
                    crate::desktop_cards::CardKind::Traffic,
                    "Network Traffic".to_owned(),
                    pin,
                    window,
                    cx,
                );
            }
            view.update(cx, |_, cx| {
                cx.observe_window_bounds(window, |_, window, cx| {
                    if let Ok(pin) = platform::pin_bounds(window) {
                        desktop_cards_view::record_card(
                            crate::desktop_cards::CardKind::Traffic,
                            "Network Traffic".to_owned(),
                            pin,
                            window,
                            cx,
                        );
                    }
                })
                .detach();
            });
        });
    }
    Ok(())
}
