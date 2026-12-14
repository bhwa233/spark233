use super::*;

pub(super) fn start_notes(
    cx: &mut App,
) -> Result<(AnyWindowHandle, WeakEntity<NotesPanel>), String> {
    let directory = clipboard::data_directory().map_err(|error| error.to_string())?;
    let (commands, incoming) = async_channel::unbounded();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(840.), px(580.)),
            cx,
        ))),
        window_min_size: Some(size(px(600.), px(360.))),
        titlebar: None,
        kind: WindowKind::Normal,
        is_resizable: true,
        is_minimizable: true,
        show: false,
        window_background: WindowBackgroundAppearance::MicaBackdrop,
        ..Default::default()
    };
    let (window, view) = WindowHost::open(options, Mode::Activate, cx, |window, cx| {
        window.set_window_title(crate::i18n::tr("便签", "Notes"));
        cx.new(|cx| NotesPanel::new(window, commands.clone(), cx))
    })?;
    commands
        .try_send(NoteCommand::List(false))
        .map_err(|error| error.to_string())?;
    let quit_view = view.downgrade();
    let close_view = view.downgrade();
    let card_commands = commands.clone();
    cx.set_global(NotesWindow(window, quit_view.clone()));
    window
        .update(cx, |_, window, cx| {
            window.on_window_should_close(cx, move |window, cx| {
                let _ = close_view.update(cx, |view, cx| view.request_close(window, cx));
                false
            });
        })
        .map_err(|error| error.to_string())?;
    let storage = cx.spawn(async move |cx| {
        let mut restored_cards = false;
        while let Ok(command) = incoming.recv().await {
            if matches!(command, NoteCommand::FinishQuit) {
                cx.update(|cx| {
                    if let Some(error) = cx.global_mut::<Quitting>().note_error.take() {
                        recover_after_failed_quit(cx);
                        platform::startup_error(error, cx).detach();
                    } else if cx.global::<Quitting>().active {
                        flush_launcher_before_quit(cx);
                    }
                });
                continue;
            }
            let directory = directory.clone();
            let (command, result) = cx
                .background_spawn(async move {
                    let result = notes::service::execute(&directory, &command);
                    (command, result)
                })
                .await;
            if window
                .update(cx, |_, window, cx| {
                    if cx.global::<Quitting>().active
                        && matches!(
                            &command,
                            NoteCommand::CardBody(..)
                                | NoteCommand::CardLayout(..)
                                | NoteCommand::UnpinCard(..)
                                | NoteCommand::CreateNote(..)
                                | NoteCommand::AddAttachment(..)
                                | NoteCommand::RemoveAttachment(..)
                        )
                        && let Err(error) = &result
                    {
                        cx.global_mut::<Quitting>()
                            .note_error
                            .get_or_insert_with(|| error.to_string());
                    }
                    view.update(cx, |view, cx| view.finished(result, &command, window, cx));
                })
                .is_err()
            {
                break;
            }
            if !restored_cards {
                restored_cards = true;
                let restored = cx
                    .background_spawn(async { notes::service::restore_cards() })
                    .await;
                cx.update(|cx| match restored {
                    Ok(cards) => {
                        for (note, bounds) in cards {
                            let body = view.read(cx).editor_for(note.id);
                            if let Err(error) = note_cards::display(
                                note,
                                body,
                                Some(bounds),
                                card_commands.clone(),
                                cx,
                            ) {
                                view.update(cx, |view, cx| view.card_error(error, cx));
                            }
                        }
                    }
                    Err(error) => {
                        view.update(cx, |view, cx| view.card_error(error.to_string(), cx))
                    }
                });
            }
        }
    });
    WindowHost::own(window, None, vec![storage], cx);
    Ok((window, quit_view))
}
