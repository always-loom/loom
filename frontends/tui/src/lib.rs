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

use app::{App, AppAction, PickerTrigger};
use crossterm::{
    event::{
        DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        EventStream, KeyCode, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
        PushKeyboardEnhancementFlags,
    },
    execute,
    terminal::{
        disable_raw_mode, enable_raw_mode, supports_keyboard_enhancement, EnterAlternateScreen,
        LeaveAlternateScreen,
    },
};
use futures_util::StreamExt;
use loom_core::{CoreBuilder, InputAction};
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

/// Jalankan antarmuka terminal interaktif pada runtime yang aktif.
pub async fn run() -> Result<()> {
    let core = CoreBuilder::discover()?.build()?;
    let mut session = core.new_session(None).await?;
    let mut events = session.handle().subscribe();
    let bracketed_paste = core.bracketed_paste_supported();
    let mut terminal = TerminalGuard::enter(bracketed_paste)?;
    let mut app = App::with_config(core.tui_config());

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
                Ok(event) => {
                    let refresh_commands = matches!(event, Event::McpStartFinished { .. });
                    app.apply_event(event);
                    if refresh_commands && app.command_picker_open() {
                        let query = app.command_picker_query();
                        app.set_command_results(app::command_items(core.invocables(), &query));
                    }
                }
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
                    let action = app.handle_key_with_picker_trigger(key, PickerTrigger::File);
                    dispatch_action(action, app, core, session, events).await?;
                } else if key.code == KeyCode::Char('/')
                    && core.should_open_command_picker(app.char_before_cursor())
                {
                    let action = app.handle_key_with_picker_trigger(key, PickerTrigger::Command);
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
            // Command khusus TUI menang atas builtin/tool/MCP/skill (custom
            // command tetap di atasnya), jadi diperiksa sebelum `Core`.
            if let Some(name) = app::tui_command_name(&input, &core.command_names()) {
                return run_tui_command(name, app, core, session).await;
            }
            let command = match core.resolve_input(&input) {
                Ok(command) => command,
                Err(error) => {
                    app.input_error(error.to_string());
                    return Ok(());
                }
            };
            match command {
                loom_core::InputCommand::Task(task) => {
                    let display = task.clone();
                    let task = match core.expand_skill_mentions(&task) {
                        Ok(task) => task,
                        Err(error) => {
                            app.input_error(error.to_string());
                            return Ok(());
                        }
                    };
                    let mut attachments = app.take_attachments();
                    let (mention_attachments, warnings) =
                        core.prepare_session_mentions(session, &task);
                    attachments.extend(mention_attachments);
                    for warning in warnings {
                        app.attachment_warning(warning);
                    }
                    submit_task(task, display, attachments, app, session).await?;
                }
                loom_core::InputCommand::Custom { name, args, prompt }
                | loom_core::InputCommand::Skill { name, args, prompt } => {
                    let display = if args.is_empty() {
                        format!("/{name}")
                    } else {
                        format!("/{name} {args}")
                    };
                    let prompt = match core.expand_skill_mentions(&prompt) {
                        Ok(prompt) => prompt,
                        Err(error) => {
                            app.input_error(error.to_string());
                            return Ok(());
                        }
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
                loom_core::InputCommand::Tool { name, arguments } => {
                    let display = if arguments == "{}" {
                        format!("/{name}")
                    } else {
                        format!("/{name} {arguments}")
                    };
                    app.begin_turn(display);
                    if let Err(error) = session
                        .handle()
                        .submit(Op::RunTool { name, arguments })
                        .await
                    {
                        app.submission_failed(error.to_string());
                        return Err(error);
                    }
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
                loom_core::InputCommand::Builtin(loom_core::BuiltinCommand::Undo) => {
                    match core.checkpoint_undo() {
                        Ok(info) => app.push_notice(format!(
                            "Undo complete: restored to {} ({}).",
                            info.short_id, info.message
                        )),
                        Err(error) => app.input_error(error.to_string()),
                    }
                }
                loom_core::InputCommand::Builtin(loom_core::BuiltinCommand::Rewind(target)) => {
                    match target {
                        Some(target) => match core.checkpoint_rewind(&target) {
                            Ok(info) => app.push_notice(format!(
                                "Rewind complete: restored to {} ({}).",
                                info.short_id, info.message
                            )),
                            Err(error) => app.input_error(error.to_string()),
                        },
                        None => match core.checkpoints(10) {
                            Ok(items) if items.is_empty() => {
                                app.input_error("No checkpoints yet.".into())
                            }
                            Ok(items) => {
                                let lines = items
                                    .iter()
                                    .enumerate()
                                    .map(|(index, info)| {
                                        format!(
                                            "{}. {} — {}",
                                            index + 1,
                                            info.short_id,
                                            info.message
                                        )
                                    })
                                    .collect::<Vec<_>>();
                                app.push_notice(format!(
                                    "Checkpoints (newest first):\n{}",
                                    lines.join("\n")
                                ));
                            }
                            Err(error) => app.input_error(error.to_string()),
                        },
                    }
                }
                loom_core::InputCommand::Builtin(loom_core::BuiltinCommand::Unknown(command)) => {
                    let name = command.trim_start_matches('/');
                    if let Some(tui) =
                        app::tui_command_name(&format!("/{name}"), &core.command_names())
                    {
                        return run_tui_command(tui, app, core, session).await;
                    }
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
                loom_core::InputCommand::Builtin(loom_core::BuiltinCommand::Help) => {
                    if app.apply_builtin_command(loom_core::BuiltinCommand::Help) == AppAction::Quit
                    {
                        app.set_should_quit();
                    }
                }
                loom_core::InputCommand::Builtin(loom_core::BuiltinCommand::Clear) => {
                    app.apply_builtin_command(loom_core::BuiltinCommand::Clear);
                }
                loom_core::InputCommand::Builtin(loom_core::BuiltinCommand::Exit) => {
                    if app.apply_builtin_command(loom_core::BuiltinCommand::Exit) == AppAction::Quit
                    {
                        app.set_should_quit();
                    }
                }
            }
        }
        AppAction::SearchFiles(query) => {
            match core.search_workspace_files(query.clone(), 100).await {
                Ok(files) => {
                    let skills = core.search_skills(&query, 50);
                    app.set_file_results(app::file_items(files, skills));
                }
                Err(error) => app.file_search_failed(error.to_string()),
            }
        }
        AppAction::InsertFileMention(mention) => {
            app.insert_file_mention(&mention);
        }
        AppAction::SearchCommands(query) => {
            if !app.mcp_start_requested() {
                session.handle().submit(Op::StartMcp).await?;
                app.mark_mcp_start_requested();
            }
            app.set_command_results(app::command_items(core.invocables(), &query));
        }
        AppAction::InsertCommand(insert) => {
            app.insert_command(&insert);
        }
        AppAction::Interrupt => session.handle().submit(Op::Interrupt).await?,
        AppAction::ApprovalDecision { call_id, decision } => {
            session
                .handle()
                .submit(Op::ApprovalDecision { call_id, decision })
                .await?;
        }
        AppAction::CopyText(text) => clipboard_bridge::copy(app, core, &text),
        AppAction::PasteFromClipboard => clipboard_bridge::paste(false, app, core, session),
        AppAction::PasteImage => clipboard_bridge::paste(true, app, core, session),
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

/// Jalankan command yang hanya ada di TUI. Pemanggil memastikan namanya ada di
/// `TUI_COMMANDS` dan bukan custom command.
async fn run_tui_command(
    command: &str,
    app: &mut App,
    core: &loom_core::Core,
    session: &mut loom_core::CoreSession,
) -> Result<()> {
    match command {
        "copy" => clipboard_bridge::copy_last(app, core),
        "save-copy" => clipboard_bridge::save(app, core),
        "paste-image" => clipboard_bridge::paste(true, app, core, session),
        "doctor" => app.show_doctor_report(core.tui_session_doctor_report(session)),
        "model" | "models" => app.open_model_picker(core.available_models(), session.model_id()),
        "resume" | "sessions" => match core.list_sessions().await {
            Ok(sessions) => app.open_session_picker(sessions),
            Err(error) => app.input_error(format!("Could not list sessions: {error}")),
        },
        _ => {}
    }
    Ok(())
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
    keyboard_enhancement: bool,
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
            Ok(mut terminal) => {
                let keyboard_enhancement = supports_keyboard_enhancement().unwrap_or(false)
                    && execute!(
                        terminal.backend_mut(),
                        PushKeyboardEnhancementFlags(
                            KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                        )
                    )
                    .is_ok();
                Ok(Self {
                    terminal,
                    active: true,
                    bracketed_paste,
                    keyboard_enhancement,
                })
            }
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
        let keyboard = if std::mem::take(&mut self.keyboard_enhancement) {
            execute!(self.terminal.backend_mut(), PopKeyboardEnhancementFlags)
        } else {
            Ok(())
        };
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
            .and(keyboard)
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
        let _ = self.restore();
    }
}
