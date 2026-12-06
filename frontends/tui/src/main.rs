//! Interactive terminal frontend for Loom.

mod app;
mod clipboard_bridge;
mod dialogs;
mod diff_view;
mod file_picker;
mod image_chip;
mod input;
mod keymap;
mod markdown_render;
mod mentions;
mod model_picker;
mod paste;
mod scroll;
mod selection;
mod session_picker;
mod spinner;
mod statusbar;
mod theme;

use app::{App, AppAction};
use crossterm::{
    event::{
        DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        EventStream, KeyCode,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use futures_util::StreamExt;
use loom_core::{ClipboardPaste, CoreBuilder, InputAction};
use loom_protocol::{
    event::Event,
    op::{Op, UserInput},
    LoomError, Result,
};
use ratatui::{backend::CrosstermBackend, Terminal};
use std::{
    io::{self, Stdout},
    time::{Duration, Instant},
};
use tokio::{sync::broadcast, time::MissedTickBehavior};

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("loom-tui: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let core = CoreBuilder::discover()?.build()?;
    let mut session = core.new_session(None).await?;
    let mut events = session.handle().subscribe();
    let bracketed_paste = core.bracketed_paste_supported();
    let mut terminal = TerminalGuard::enter(bracketed_paste)?;
    let mut app = App::with_copy_on_select(core.tui_config().copy_on_select);

    let loop_result = run_loop(
        &mut terminal.terminal,
        &mut app,
        &core,
        &mut session,
        &mut events,
        bracketed_paste,
    )
    .await;
    let shutdown_result = if loop_result.is_ok() {
        session.handle().submit(Op::Shutdown).await
    } else {
        Ok(())
    };
    let restore_result = terminal.restore();
    loop_result.and(shutdown_result).and(restore_result)
}

async fn run_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    app: &mut App,
    core: &loom_core::Core,
    session: &mut loom_core::CoreSession,
    events: &mut broadcast::Receiver<Event>,
    bracketed_paste: bool,
) -> Result<()> {
    let mut ticker = tokio::time::interval(Duration::from_millis(80));
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut input_events = EventStream::new();
    let start_time = Instant::now();
    let mut normalizer = core.input_normalizer(bracketed_paste);

    while !app.should_quit() {
        terminal
            .draw(|frame| app.render(frame))
            .map_err(|error| LoomError::Internal(format!("failed to draw TUI: {error}")))?;

        tokio::select! {
            event = events.recv() => match event {
                Ok(event) => app.apply_event(event),
                Err(broadcast::error::RecvError::Lagged(count)) => {
                    return Err(LoomError::Internal(format!(
                        "TUI missed {count} session events; output is incomplete"
                    )));
                }
                Err(broadcast::error::RecvError::Closed) => {
                    return Err(LoomError::Internal(
                        "session event channel closed unexpectedly".into()
                    ));
                }
            },
            input = input_events.next() => match input {
                Some(Ok(event)) => {
                    let actions = normalizer.process(event, start_time.elapsed());
                    dispatch_input_actions(actions, app, core, session, events).await?;
                }
                Some(Err(error)) => {
                    return Err(LoomError::Internal(format!(
                        "failed to read terminal input: {error}"
                    )));
                }
                None => {
                    return Err(LoomError::Internal(
                        "terminal input stream closed unexpectedly".into()
                    ));
                }
            },
            _ = ticker.tick() => {
                app.tick();
                let actions = normalizer.flush(start_time.elapsed());
                dispatch_input_actions(actions, app, core, session, events).await?;
            }
        }
    }
    Ok(())
}

async fn dispatch_input_actions(
    actions: Vec<InputAction>,
    app: &mut App,
    core: &loom_core::Core,
    session: &mut loom_core::CoreSession,
    events: &mut broadcast::Receiver<Event>,
) -> Result<()> {
    for action in actions {
        match action {
            InputAction::Key(key) => {
                if key.code == KeyCode::Char('@')
                    && core.should_open_file_picker(app.char_before_cursor())
                {
                    let action = app.handle_key_with_picker_trigger(key, true);
                    dispatch_action(action, app, core, session, events).await?;
                } else {
                    let action = app.handle_key(key);
                    dispatch_action(action, app, core, session, events).await?;
                }
            }
            InputAction::Paste(text) => {
                let text = core.resolve_pasted_paths(&text).unwrap_or(text);
                app.insert_paste(&text);
            }
            InputAction::Mouse(mouse) => {
                let action = app.handle_mouse(mouse);
                dispatch_action(action, app, core, session, events).await?;
            }
        }
    }
    Ok(())
}

async fn dispatch_action(
    action: AppAction,
    app: &mut App,
    core: &loom_core::Core,
    session: &mut loom_core::CoreSession,
    events: &mut broadcast::Receiver<Event>,
) -> Result<()> {
    match action {
        AppAction::None => {}
        AppAction::Submit(input) => {
            let command = match core.resolve_input(&input) {
                Ok(command) => command,
                Err(error) => {
                    app.input_error(error.to_string());
                    return Ok(());
                }
            };
            match command {
                loom_core::InputCommand::Task(task) => {
                    let mut attachments = app.take_attachments();
                    let (mention_attachments, warnings) =
                        core.prepare_session_mentions(session, &task);
                    attachments.extend(mention_attachments);
                    for warning in warnings {
                        app.attachment_warning(warning);
                    }
                    submit_task(task.clone(), task, attachments, app, session).await?;
                }
                loom_core::InputCommand::Custom { name, args, prompt } => {
                    let display = if args.is_empty() {
                        format!("/{name}")
                    } else {
                        format!("/{name} {args}")
                    };
                    let mut attachments = app.take_attachments();
                    let (mention_attachments, warnings) =
                        core.prepare_session_mentions(session, &prompt);
                    attachments.extend(mention_attachments);
                    for warning in warnings {
                        app.attachment_warning(warning);
                    }
                    submit_task(prompt, display, attachments, app, session).await?;
                }
                loom_core::InputCommand::ShellCommand(command) => {
                    let display = format!("!{command}");
                    let task = format!(
                    "Execute this exact shell command using the shell tool. Do not alter it or perform unrelated actions:\n\n{command}"
                );
                    let attachments = app.take_attachments();
                    submit_task(task, display, attachments, app, session).await?;
                }
                loom_core::InputCommand::EmptyShellCommand => {
                    app.input_error("Usage: !<shell command>".into());
                }
                loom_core::InputCommand::Builtin(loom_core::BuiltinCommand::Unknown(command)) => {
                    let custom = core.command_names();
                    if custom.is_empty() {
                        if app.apply_builtin_command(loom_core::BuiltinCommand::Unknown(command))
                            == AppAction::Quit
                        {
                            app.set_should_quit();
                        }
                    } else {
                        app.input_error(format!(
                            "Unknown command: {command}. Custom commands: {}. Use /help.",
                            custom.join(", ")
                        ));
                    }
                }
                loom_core::InputCommand::Builtin(command) => {
                    if app.apply_builtin_command(command) == AppAction::Quit {
                        app.set_should_quit();
                    }
                }
            }
        }
        AppAction::CheckpointUndo => match core.checkpoint_undo() {
            Ok(info) => app.push_notice(format!(
                "Undo complete: restored to {} ({}).",
                info.short_id, info.message
            )),
            Err(error) => app.input_error(error.to_string()),
        },
        AppAction::CheckpointRewind(target) => match target {
            Some(target) => match core.checkpoint_rewind(&target) {
                Ok(info) => app.push_notice(format!(
                    "Rewind complete: restored to {} ({}).",
                    info.short_id, info.message
                )),
                Err(error) => app.input_error(error.to_string()),
            },
            None => match core.checkpoints(10) {
                Ok(items) if items.is_empty() => app.input_error("No checkpoints yet.".into()),
                Ok(items) => {
                    let lines = items
                        .iter()
                        .enumerate()
                        .map(|(index, info)| {
                            format!("{}. {} — {}", index + 1, info.short_id, info.message)
                        })
                        .collect::<Vec<_>>();
                    app.push_notice(format!("Checkpoints (newest first):\n{}", lines.join("\n")));
                }
                Err(error) => app.input_error(error.to_string()),
            },
        },
        AppAction::SearchFiles(query) => match core.search_workspace_files(query, 100).await {
            Ok(results) => app.set_file_results(results),
            Err(error) => app.file_search_failed(error.to_string()),
        },
        AppAction::InsertFileMention(path) => {
            let mention = core.format_file_mention(&path);
            app.insert_file_mention(&mention);
        }
        AppAction::Interrupt => session.handle().submit(Op::Interrupt).await?,
        AppAction::ApprovalDecision { call_id, decision } => {
            session
                .handle()
                .submit(Op::ApprovalDecision { call_id, decision })
                .await?;
        }
        AppAction::CopyLast => match app.last_assistant_text() {
            Some(text) => {
                let outcome = core.copy_text(&text);
                app.clipboard_result(outcome.message, outcome.method.is_some());
            }
            None => app.input_error("There is no assistant response to copy yet.".into()),
        },
        AppAction::CopyText(text) => {
            let outcome = core.copy_text(&text);
            app.clipboard_result(outcome.message, outcome.method.is_some());
        }
        AppAction::SaveCopy => match app.last_assistant_text() {
            Some(text) => match core.save_copy_to_file(&text) {
                Ok(path) => {
                    app.clipboard_result(format!("Saved response to {}.", path.display()), true)
                }
                Err(error) => app.clipboard_result(error.to_string(), false),
            },
            None => app.input_error("There is no assistant response to save yet.".into()),
        },
        AppAction::PasteFromClipboard => paste_clipboard(false, app, core, session),
        AppAction::PasteImage => paste_clipboard(true, app, core, session),
        AppAction::Doctor => app.show_doctor_report(core.tui_session_doctor_report(session)),
        AppAction::OpenModelPicker => {
            app.open_model_picker(core.available_models(), session.model_id());
        }
        AppAction::OpenSessionPicker => match core.list_sessions().await {
            Ok(sessions) => app.open_session_picker(sessions),
            Err(error) => app.input_error(format!("Could not list sessions: {error}")),
        },
        AppAction::SwitchModel(model) => {
            let session_id = session.session_id().to_owned();
            match core.session_with_model(&session_id, &model).await {
                Ok(new_session) => {
                    let _ = session.handle().submit(Op::Shutdown).await;
                    *session = new_session;
                    *events = session.handle().subscribe();
                    app.model_switched(&model);
                }
                Err(error) => app.input_error(format!("Could not switch model: {error}")),
            }
        }
        AppAction::ResumeSession(session_id) => match core.resume_session(&session_id).await {
            Ok(resumed) => {
                let _ = session.handle().submit(Op::Shutdown).await;
                *session = resumed.session;
                *events = session.handle().subscribe();
                app.session_resumed(&resumed.model, resumed.messages);
            }
            Err(error) => app.input_error(format!("Could not resume session: {error}")),
        },
        AppAction::Quit => app.set_should_quit(),
    }
    Ok(())
}

fn paste_clipboard(
    image_only: bool,
    app: &mut App,
    core: &loom_core::Core,
    session: &loom_core::CoreSession,
) {
    match core.paste_from_clipboard() {
        Ok(ClipboardPaste::Text(text)) if !image_only => {
            let text = core.resolve_pasted_paths(&text).unwrap_or(text);
            app.insert_paste(&text);
        }
        Ok(ClipboardPaste::Text(_)) => {
            app.input_error("The clipboard does not contain an image.".into())
        }
        Ok(ClipboardPaste::Image(data)) => {
            app.add_image_attachment(data, session.model_supports_images())
        }
        Err(error) => app.input_error(format!(
            "Could not read the clipboard: {error}. Use terminal paste or @path."
        )),
    }
}

async fn submit_task(
    task: String,
    display: String,
    attachments: Vec<loom_protocol::attachment::Attachment>,
    app: &mut App,
    session: &loom_core::CoreSession,
) -> Result<()> {
    app.begin_turn(display);
    if let Err(error) = session
        .handle()
        .submit(Op::UserInput(UserInput {
            text: task,
            attachments,
        }))
        .await
    {
        app.submission_failed(error.to_string());
        return Err(error);
    }
    Ok(())
}

struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
    active: bool,
    bracketed_paste: bool,
}

impl TerminalGuard {
    fn enter(bracketed_paste: bool) -> Result<Self> {
        enable_raw_mode()
            .map_err(|error| LoomError::Internal(format!("failed to enable raw mode: {error}")))?;
        let mut stdout = io::stdout();
        if let Err(error) = execute!(stdout, EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(LoomError::Internal(format!(
                "failed to enter alternate screen: {error}"
            )));
        }
        if let Err(error) = execute!(stdout, EnableMouseCapture) {
            let _ = execute!(stdout, LeaveAlternateScreen);
            let _ = disable_raw_mode();
            return Err(LoomError::Internal(format!(
                "failed to enable mouse capture: {error}"
            )));
        }
        if bracketed_paste {
            if let Err(error) = execute!(stdout, EnableBracketedPaste) {
                let _ = execute!(stdout, DisableMouseCapture);
                let _ = execute!(stdout, LeaveAlternateScreen);
                let _ = disable_raw_mode();
                return Err(LoomError::Internal(format!(
                    "failed to enable bracketed paste: {error}"
                )));
            }
        }

        let backend = CrosstermBackend::new(stdout);
        match Terminal::new(backend) {
            Ok(terminal) => Ok(Self {
                terminal,
                active: true,
                bracketed_paste,
            }),
            Err(error) => {
                if bracketed_paste {
                    let _ = execute!(io::stdout(), DisableBracketedPaste);
                }
                let _ = execute!(io::stdout(), DisableMouseCapture);
                let _ = execute!(io::stdout(), LeaveAlternateScreen);
                let _ = disable_raw_mode();
                Err(LoomError::Internal(format!(
                    "failed to initialize terminal: {error}"
                )))
            }
        }
    }

    fn restore(&mut self) -> Result<()> {
        if !self.active {
            return Ok(());
        }

        let cursor = self.terminal.show_cursor();
        let screen = if self.bracketed_paste {
            execute!(
                self.terminal.backend_mut(),
                DisableBracketedPaste,
                DisableMouseCapture,
                LeaveAlternateScreen
            )
        } else {
            execute!(
                self.terminal.backend_mut(),
                DisableMouseCapture,
                LeaveAlternateScreen
            )
        };
        let raw_mode = disable_raw_mode();
        let result = cursor
            .and(screen)
            .and(raw_mode)
            .map_err(|error| LoomError::Internal(format!("failed to restore terminal: {error}")));
        if result.is_ok() {
            self.active = false;
        }
        result
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = self.terminal.show_cursor();
            if self.bracketed_paste {
                let _ = execute!(
                    self.terminal.backend_mut(),
                    DisableBracketedPaste,
                    DisableMouseCapture
                );
            } else {
                let _ = execute!(self.terminal.backend_mut(), DisableMouseCapture);
            }
            let _ = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
            let _ = disable_raw_mode();
        }
    }
}
