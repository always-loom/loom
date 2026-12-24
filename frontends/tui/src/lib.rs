//! Interactive terminal frontend for Nonius.

mod app;
mod clipboard_bridge;
mod dialogs;
mod diff_view;
mod directory_picker;
mod file_picker;
mod image_chip;
mod input;
mod keymap;
mod markdown_render;
mod mentions;
mod model_picker;
mod paste;
mod provider_dialog;
mod scroll;
mod selection;
mod session_picker;
mod spinner;
mod statusbar;
mod theme;
mod trust_dialog;
mod ui;

use app::{App, AppAction, DraftAttachment, PickerTrigger};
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
use nonius_core::{CoreBuilder, DiscoveredModel, InputAction};
use nonius_protocol::{
    event::Event,
    op::{Approval, Op, UserInput},
    NoniusError, Result,
};
use provider_dialog::ProviderDialogAction;
use ratatui::{backend::CrosstermBackend, Terminal};
use std::{
    io::{self, Stdout},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::{
    sync::{broadcast, mpsc},
    time::MissedTickBehavior,
};

struct ProviderTaskResult {
    request_id: u64,
    result: std::result::Result<Vec<DiscoveredModel>, String>,
}

enum FileSearchTaskResult {
    Paths {
        query: String,
        result: std::result::Result<Vec<String>, String>,
    },
    Symbols {
        session: String,
        name: String,
        result: std::result::Result<Vec<String>, String>,
    },
}

/// Run the interactive terminal interface on the active runtime.
pub async fn run() -> Result<()> {
    let config_init_notice = nonius_core::ensure_default_global_config_with_notice();
    let mut core = match CoreBuilder::discover()
        .and_then(|builder| builder.allow_unconfigured_provider().build())
    {
        Ok(core) => core,
        Err(error) => {
            if let Some(notice) = config_init_notice {
                eprintln!("{notice}");
            }
            return Err(error);
        }
    };
    core.enable_local_path_trust();
    let mut session = core.new_session(None).await?;
    let mut events = session.handle().subscribe();
    let bracketed_paste = core.bracketed_paste_supported();
    let mut terminal = TerminalGuard::enter(bracketed_paste)?;
    let mut app = App::with_config(core.tui_config());
    if let Some(notice) = config_init_notice {
        app.push_notice(notice);
    }
    if !core.has_configured_provider() {
        app.show_no_provider_popup(core.global_config_display_path());
    }
    if let Some(data_home) = core.data_home() {
        let mut keybindings_path = data_home.join("keybindings.toml");
        if !data_home.exists()
            && std::env::var_os("NONIUS_HOME")
                .filter(|v| !v.is_empty())
                .is_none()
        {
            if let Some(legacy) = data_home
                .parent()
                .map(|home| home.join(".nonius").join("keybindings.toml"))
                .filter(|path| path.is_file())
            {
                keybindings_path = legacy;
            }
        }
        let (_keybindings, keybinding_warnings) =
            ui::keybindings::load_keybindings_with_override(&keybindings_path);
        for warning in keybinding_warnings {
            app.push_notice(warning);
        }
    }
    let workspace = core.workspace_root().to_path_buf();
    let needs_trust_prompt =
        trust_dialog::should_prompt_workspace_trust(core.data_home(), &workspace);
    app.set_workspace_info(&workspace, !needs_trust_prompt);
    app.set_model_name(session.model_id());
    app.set_agent_mode(session.mode());
    app.set_mcp_count(
        core.mcp_servers()
            .into_iter()
            .filter(|(_, enabled)| *enabled)
            .count(),
    );
    if needs_trust_prompt {
        app.set_trust_prompt(trust_dialog::TrustPrompt::new(workspace));
    }

    let loop_result = run_loop(
        &mut terminal.terminal,
        &mut app,
        &mut core,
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
    core: &mut nonius_core::Core,
    session: &mut nonius_core::CoreSession,
    events: &mut broadcast::Receiver<Event>,
    bracketed_paste: bool,
) -> Result<()> {
    let mut ticker = tokio::time::interval(Duration::from_millis(80));
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut input_events = EventStream::new();
    let start_time = Instant::now();
    let mut normalizer = core.input_normalizer(bracketed_paste);
    let (provider_tx, mut provider_rx) = mpsc::unbounded_channel::<ProviderTaskResult>();
    let (file_tx, mut file_rx) = mpsc::unbounded_channel::<FileSearchTaskResult>();

    let mut context_history = 0;
    let mut context_session = String::new();
    let mut refresh_context = true;
    let mut refresh_draft = true;
    while !app.should_quit() {
        if refresh_context || context_session != session.session_id() {
            context_session = session.session_id().to_owned();
            context_history = core
                .context_history(session)
                .await
                .unwrap_or(context_history);
            if let Ok(cost) = core.session_cost(session.session_id()).await {
                app.set_session_cost(cost.estimated_usd);
            }
            refresh_context = false;
            refresh_draft = true;
        }
        if refresh_draft {
            let (images, files) = app.draft_attachments();
            let meter =
                core.context_meter(session, &app.draft_text(), images, files, context_history);
            app.set_context_meter(meter);
            refresh_draft = false;
        }
        terminal
            .draw(|frame| app.render(frame))
            .map_err(|error| NoniusError::Internal(format!("failed to draw TUI: {error}")))?;

        tokio::select! {
            result = provider_rx.recv() => {
                if let Some(result) = result {
                    app.provider_task_finished(result.request_id, result.result);
                }
            }
            result = file_rx.recv() => match result {
                Some(FileSearchTaskResult::Paths { query, result }) if app.file_picker_open() && query == app.file_picker_query() => {
                    app.set_file_search_pending(false);
                    match result {
                        Ok(files) => {
                            let skills = core.search_skills(&query, 50);
                            app.set_file_results(app::file_items(files, skills));
                        }
                        Err(error) => app.file_search_failed(error),
                    }
                }
                Some(FileSearchTaskResult::Symbols { session: requested, name, result }) if requested == session.session_id() => {
                    match result {
                        Ok(hits) if hits.is_empty() => app.push_notice(format!("No matches for {name}.")),
                        Ok(hits) => app.push_notice(format!("{name} · {} matches\n{}", hits.len(), hits.join("\n"))),
                        Err(error) => app.input_error(error),
                    }
                }
                _ => {}
            },
            event = events.recv() => match event {
                Ok(event) => {
                    let refresh_commands = matches!(event, Event::McpStartFinished { .. });
                    refresh_context |= matches!(event, Event::TurnFinished { .. } | Event::Compacted { .. });
                    app.apply_event(event);
                    if refresh_commands {
                        app.set_mcp_count(
                            core.mcp_servers()
                                .into_iter()
                                .filter(|(_, enabled)| *enabled)
                                .count(),
                        );
                    }
                    if refresh_commands && app.command_picker_open() {
                        let query = app.command_picker_query();
                        app.set_command_results(app::command_items(core.invocables(), &query));
                    }
                }
                Err(broadcast::error::RecvError::Lagged(count)) => {
                    return Err(NoniusError::Internal(format!(
                        "TUI missed {count} session events; output is incomplete"
                    )));
                }
                Err(broadcast::error::RecvError::Closed) => {
                    return Err(NoniusError::Internal(
                        "session event channel closed unexpectedly".into()
                    ));
                }
            },
            input = input_events.next() => match input {
                Some(Ok(event)) => {
                    let actions = normalizer.process(event, start_time.elapsed());
                    refresh_draft |= !actions.is_empty();
                    dispatch_input_actions(actions, app, core, session, events, &provider_tx, &file_tx).await?;
                }
                Some(Err(error)) => {
                    return Err(NoniusError::Internal(format!(
                        "failed to read terminal input: {error}"
                    )));
                }
                None => {
                    return Err(NoniusError::Internal(
                        "terminal input stream closed unexpectedly".into()
                    ));
                }
            },
            _ = ticker.tick() => {
                app.tick();
                let actions = normalizer.flush(start_time.elapsed());
                refresh_draft |= !actions.is_empty();
                dispatch_input_actions(actions, app, core, session, events, &provider_tx, &file_tx).await?;
            }
        }
    }
    Ok(())
}

async fn dispatch_input_actions(
    actions: Vec<InputAction>,
    app: &mut App,
    core: &mut nonius_core::Core,
    session: &mut nonius_core::CoreSession,
    events: &mut broadcast::Receiver<Event>,
    provider_results: &mpsc::UnboundedSender<ProviderTaskResult>,
    file_results: &mpsc::UnboundedSender<FileSearchTaskResult>,
) -> Result<()> {
    for action in actions {
        match action {
            InputAction::Key(key) => {
                if !app.trust_prompt_active()
                    && !app.provider_dialog_active()
                    && key.code == KeyCode::Char('@')
                    && core.should_open_file_picker(app.char_before_cursor())
                {
                    let action = app.handle_key_with_picker_trigger(key, PickerTrigger::File);
                    dispatch_action(
                        action,
                        app,
                        core,
                        session,
                        events,
                        provider_results,
                        file_results,
                    )
                    .await?;
                } else if !app.trust_prompt_active()
                    && !app.provider_dialog_active()
                    && key.code == KeyCode::Char('/')
                    && core.should_open_command_picker(app.char_before_cursor())
                {
                    let action = app.handle_key_with_picker_trigger(key, PickerTrigger::Command);
                    dispatch_action(
                        action,
                        app,
                        core,
                        session,
                        events,
                        provider_results,
                        file_results,
                    )
                    .await?;
                } else {
                    let action = app.handle_key(key);
                    dispatch_action(
                        action,
                        app,
                        core,
                        session,
                        events,
                        provider_results,
                        file_results,
                    )
                    .await?;
                }
            }
            InputAction::Paste(text) => {
                if app.trust_prompt_active() {
                    continue;
                } else if app.provider_dialog_active() {
                    let cleaned = text.replace(['\r', '\n'], "");
                    app.provider_dialog_insert_text(&cleaned);
                } else {
                    let text = core.resolve_pasted_paths(&text).unwrap_or(text);
                    app.insert_paste(&text);
                    app.clipboard_result("Pasted clipboard text.".into(), true);
                }
            }
            InputAction::Mouse(mouse) => {
                if !app.trust_prompt_active() && !app.provider_dialog_active() {
                    let action = app.handle_mouse(mouse);
                    dispatch_action(
                        action,
                        app,
                        core,
                        session,
                        events,
                        provider_results,
                        file_results,
                    )
                    .await?;
                }
            }
        }
    }
    Ok(())
}

async fn dispatch_action(
    action: AppAction,
    app: &mut App,
    core: &mut nonius_core::Core,
    session: &mut nonius_core::CoreSession,
    events: &mut broadcast::Receiver<Event>,
    provider_results: &mpsc::UnboundedSender<ProviderTaskResult>,
    file_results: &mpsc::UnboundedSender<FileSearchTaskResult>,
) -> Result<()> {
    match action {
        AppAction::None => {}
        AppAction::Submit(input) => {
            // TUI commands take precedence over built-ins, tools, MCP tools,
            // and skills (custom commands retain precedence), so check these before `Core`.
            if let Some(name) = app::tui_command_name(&input, &core.command_names()) {
                return run_tui_command(name, &input, app, core, session, events, file_results)
                    .await;
            }
            let command = match core.resolve_input(&input) {
                Ok(command) => command,
                Err(error) => {
                    app.input_error(error.to_string());
                    return Ok(());
                }
            };
            match command {
                nonius_core::InputCommand::Task(task) => {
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
                        core.prepare_session_mentions(session, &task, &app.take_pasted_files());
                    attachments.extend(mention_attachments);
                    for warning in warnings {
                        app.attachment_warning(warning);
                    }
                    submit_task(task, display, attachments, app, core, session).await?;
                }
                nonius_core::InputCommand::Custom { name, args, prompt }
                | nonius_core::InputCommand::Skill { name, args, prompt } => {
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
                        core.prepare_session_mentions(session, &prompt, &app.take_pasted_files());
                    attachments.extend(mention_attachments);
                    for warning in warnings {
                        app.attachment_warning(warning);
                    }
                    submit_task(prompt, display, attachments, app, core, session).await?;
                }
                nonius_core::InputCommand::Tool { name, arguments } => {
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
                nonius_core::InputCommand::ShellCommand(command) => {
                    let display = format!("!{command}");
                    app.begin_turn(display);
                    let arguments = serde_json::json!({ "command": command }).to_string();
                    if let Err(error) = session
                        .handle()
                        .submit(Op::RunTool {
                            name: "shell".into(),
                            arguments,
                        })
                        .await
                    {
                        app.submission_failed(error.to_string());
                        return Err(error);
                    }
                }
                nonius_core::InputCommand::EmptyShellCommand => {
                    app.input_error("Usage: !<shell command>".into());
                }
                nonius_core::InputCommand::Builtin(nonius_core::BuiltinCommand::Undo) => {
                    match core.checkpoints(1) {
                        Ok(items) if items.is_empty() => app.input_error("No checkpoints yet.".into()),
                        Ok(items) => app.push_notice(format!(
                            "Undo preview: restore {} ({}). This can discard newer changes. Run /undo confirm to continue.",
                            items[0].short_id, items[0].message
                        )),
                        Err(error) => app.input_error(error.to_string()),
                    }
                }
                nonius_core::InputCommand::Builtin(nonius_core::BuiltinCommand::UndoConfirm) => {
                    match core.checkpoint_undo() {
                        Ok(info) => app.push_notice(format!(
                            "Undo complete: restored to {} ({}).",
                            info.short_id, info.message
                        )),
                        Err(error) => app.input_error(error.to_string()),
                    }
                }
                nonius_core::InputCommand::Builtin(nonius_core::BuiltinCommand::Rewind(target)) => {
                    match target {
                        Some(target) => app.push_notice(format!(
                            "Rewind preview: restore checkpoint '{target}'. This can discard newer changes. Confirm with /rewind {target} --confirm."
                        )),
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
                nonius_core::InputCommand::Builtin(nonius_core::BuiltinCommand::RewindConfirm(target)) => {
                    match core.checkpoint_rewind(&target) {
                        Ok(info) => app.push_notice(format!(
                            "Rewind complete: restored to {} ({}).",
                            info.short_id, info.message
                        )),
                        Err(error) => app.input_error(error.to_string()),
                    }
                }
                nonius_core::InputCommand::Builtin(nonius_core::BuiltinCommand::Unknown(command)) => {
                    let name = command.trim_start_matches('/');
                    if let Some(tui) =
                        app::tui_command_name(&format!("/{name}"), &core.command_names())
                    {
                        return run_tui_command(
                            tui,
                            &format!("/{name}"),
                            app,
                            core,
                            session,
                            events,
                            file_results,
                        )
                        .await;
                    }
                    let custom = core.command_names();
                    if custom.is_empty() {
                        if app.apply_builtin_command(nonius_core::BuiltinCommand::Unknown(command))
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
                nonius_core::InputCommand::Builtin(nonius_core::BuiltinCommand::Help) => {
                    if app.apply_builtin_command(nonius_core::BuiltinCommand::Help) == AppAction::Quit
                    {
                        app.set_should_quit();
                    }
                }
                nonius_core::InputCommand::Builtin(nonius_core::BuiltinCommand::Clear) => {
                    app.apply_builtin_command(nonius_core::BuiltinCommand::Clear);
                }
                nonius_core::InputCommand::Builtin(nonius_core::BuiltinCommand::Exit) => {
                    if app.apply_builtin_command(nonius_core::BuiltinCommand::Exit) == AppAction::Quit
                    {
                        app.set_should_quit();
                    }
                }
            }
        }
        AppAction::SearchFiles(query) => {
            let skills = core.search_skills(&query, 50);
            app.set_file_results(app::file_items(Vec::new(), skills));
            app.set_file_search_pending(true);
            let index = core.file_index();
            let sender = file_results.clone();
            tokio::spawn(async move {
                let search_query = query.clone();
                let result = tokio::task::spawn_blocking(move || index.search(&search_query, 100))
                    .await
                    .map_err(|error| format!("workspace file search thread failed: {error}"))
                    .and_then(|res| res.map_err(|error| error.to_string()));
                let _ = sender.send(FileSearchTaskResult::Paths { query, result });
            });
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
        AppAction::QuestionResponse { call_id, answer } => {
            session
                .handle()
                .submit(Op::QuestionResponse { call_id, answer })
                .await?;
        }
        AppAction::CopyText(text) => clipboard_bridge::copy(app, core, &text),
        AppAction::PasteFromClipboard => clipboard_bridge::paste(false, app, core, session),
        AppAction::PasteImage => clipboard_bridge::paste(true, app, core, session),
        AppAction::ManageAttachments => {
            app.open_attachment_picker(core.draft_file_mentions(&app.draft_text()));
        }
        AppAction::RemoveAttachment(attachment) => {
            match attachment {
                DraftAttachment::File(path) => {
                    let text = core.remove_draft_file(&app.draft_text(), &path);
                    app.replace_draft_text(&text);
                }
                DraftAttachment::Image(index) => app.remove_draft_image(index),
            }
            app.open_attachment_picker(core.draft_file_mentions(&app.draft_text()));
        }
        AppAction::SwitchModel(model) => {
            switch_model(core, app, session, events, &model).await?;
        }
        AppAction::SetAgentMode(mode) => {
            if let Err(error) = core.set_session_mode(session, mode) {
                app.input_error(error.to_string());
            }
            app.set_agent_mode(session.mode());
        }
        AppAction::SetDecisionMode(mode) => session.set_decision_mode(mode),
        AppAction::BrowseDirectory { path, workspace } => {
            match core.browse_directories(&path, workspace) {
                Ok(listing) => app.open_directory_picker(listing, workspace),
                Err(error) => app.input_error(error.to_string()),
            }
        }
        AppAction::ChangeDirectory { path, workspace } => {
            request_directory_change(&path, workspace, app, core, session, events).await;
        }
        AppAction::DirectoryDecision { path, decision } => {
            if decision == Approval::Deny {
                app.push_notice("Workspace access denied.".into());
            } else {
                finish_directory_change(
                    path,
                    decision == Approval::TrustPath,
                    app,
                    core,
                    session,
                    events,
                )
                .await;
            }
        }
        AppAction::AddModel => app.open_add_model(core.configured_providers()),
        AppAction::AddProvider => app.open_add_provider(),
        AppAction::Provider(action) => match action {
            ProviderDialogAction::DiscoverProvider { request } => {
                let request_id = app.provider_detection_started();
                match core.provider_discovery_target_for_request(&request) {
                    Ok(target) => {
                        let sender = provider_results.clone();
                        tokio::spawn(async move {
                            let result =
                                nonius_core::provider_setup::discover_target_details(target)
                                    .await
                                    .map_err(|error| error.to_string());
                            let _ = sender.send(ProviderTaskResult { request_id, result });
                        });
                    }
                    Err(error) => {
                        app.provider_task_finished(request_id, Err(error.to_string()));
                    }
                }
            }
            ProviderDialogAction::DiscoverSaved { provider_id } => {
                match core.provider_discovery_target(&provider_id) {
                    Ok(target) => {
                        let request_id = app.provider_detection_started();
                        let sender = provider_results.clone();
                        tokio::spawn(async move {
                            let result =
                                nonius_core::provider_setup::discover_target_details(target)
                                    .await
                                    .map_err(|error| error.to_string());
                            let _ = sender.send(ProviderTaskResult { request_id, result });
                        });
                    }
                    Err(error) => {
                        let request_id = app.provider_detection_started();
                        app.provider_task_finished(request_id, Err(error.to_string()));
                    }
                }
            }
            ProviderDialogAction::SaveMany {
                provider,
                provider_id,
                models,
            } => {
                let outcome = match provider {
                    Some(request) => core
                        .add_provider_batch_with_metadata(&request, &models)
                        .map(|outcome| outcome.provider_id),
                    None => {
                        let provider_id = provider_id.unwrap_or_default();
                        core.add_models_from_provider_with_metadata(&provider_id, &models)
                            .map(|()| provider_id)
                    }
                };
                match outcome {
                    Ok(provider_id) => {
                        app.provider_saved(&format!("{} models from {provider_id}", models.len()));
                        if let Some((first, _)) = models.first() {
                            let local = core.local_model_id(&provider_id, first)?;
                            switch_model(core, app, session, events, &local).await?;
                        }
                    }
                    Err(error) => app.provider_save_failed(error.to_string()),
                }
            }
            ProviderDialogAction::SaveProvider { request, model } => {
                let metadata = app.provider_selected_metadata();
                match core.add_provider_with_metadata(&request, &model, &metadata) {
                    Ok(outcome) => {
                        app.provider_saved(&outcome.model);
                        for warning in &outcome.warnings {
                            app.push_notice(warning.clone());
                        }
                        switch_model(core, app, session, events, &outcome.model).await?;
                    }
                    Err(error) => app.provider_save_failed(error.to_string()),
                }
            }
            ProviderDialogAction::SaveModel { provider_id, model } => {
                let metadata = app.provider_selected_metadata();
                match core.add_model_from_provider_with_metadata(&provider_id, &model, &metadata) {
                    Ok(()) => {
                        let local = core.local_model_id(&provider_id, &model)?;
                        app.provider_saved(&local);
                        switch_model(core, app, session, events, &local).await?;
                    }
                    Err(error) => app.provider_save_failed(error.to_string()),
                }
            }
            ProviderDialogAction::None | ProviderDialogAction::Cancel => {}
        },
        AppAction::BoardAction(action) => {
            use crate::ui::board_view::BoardAction;
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT_TASK_SEQ: AtomicU64 = AtomicU64::new(1);
            let result = match action {
                BoardAction::Create { title, description } => {
                    let nanos = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_nanos())
                        .unwrap_or(0);
                    let seq = NEXT_TASK_SEQ.fetch_add(1, Ordering::Relaxed);
                    let id = format!("task-{nanos}-{seq}");
                    core.create_board_task(&id, &title, &description)
                        .map(|_| true)
                }
                BoardAction::Update {
                    id,
                    title,
                    description,
                } => core.update_board_task(&id, &title, &description),
                BoardAction::Move { id, status } => core.transition_board_task(&id, status),
                BoardAction::AssignAgent { id, agent } => {
                    core.assign_board_task_agent(&id, agent.as_deref())
                }
                BoardAction::Delete { id } => core.delete_board_task(&id),
                BoardAction::Close | BoardAction::None => Ok(true),
            };
            match result {
                Ok(false) => app.push_notice("Task no longer exists (refreshing board).".into()),
                Ok(true) => {}
                Err(error) => app.input_error(format!("Board action failed: {error}")),
            }
            match core.list_board_tasks() {
                Ok(tasks) => app.refresh_board_view(tasks),
                Err(error) => app.input_error(format!("Could not refresh task board: {error}")),
            }
        }
        AppAction::ResumeSession(session_id) => match core.resume_session(&session_id).await {
            Ok(resumed) => activate_session(resumed, app, session, events).await,
            Err(error) => app.input_error(format!("Could not resume session: {error}")),
        },
        AppAction::ForkSession(message_id) => {
            match core.fork_session(session.session_id(), message_id).await {
                Ok(resumed) => activate_session(resumed, app, session, events).await,
                Err(error) => app.input_error(format!("Could not fork session: {error}")),
            }
        }
        AppAction::WorkspaceTrustDecision { workspace, trusted } => {
            if trusted {
                match core.trust_and_reload_workspace(&workspace) {
                    Ok(()) => {
                        app.set_workspace_trusted(true);
                        app.push_notice("Workspace trusted & config reloaded.".into());
                    }
                    Err(error) => {
                        app.input_error(format!("Could not trust workspace: {error}"));
                    }
                }
            } else {
                app.set_workspace_trusted(false);
                app.push_notice("Workspace kept untrusted for this session.".into());
            }
        }
        AppAction::Quit => app.set_should_quit(),
    }
    Ok(())
}

async fn activate_session(
    resumed: nonius_core::ResumedCoreSession,
    app: &mut App,
    session: &mut nonius_core::CoreSession,
    events: &mut broadcast::Receiver<Event>,
) {
    let _ = session.handle().submit(Op::Shutdown).await;
    *session = resumed.session;
    *events = session.handle().subscribe();
    app.session_resumed(&resumed.model, resumed.messages);
    app.set_agent_mode(session.mode());
}

/// Run a TUI-only command. The caller ensures the name exists in
/// `TUI_COMMANDS` and is not a custom command.
async fn run_tui_command(
    command: &str,
    input: &str,
    app: &mut App,
    core: &mut nonius_core::Core,
    session: &mut nonius_core::CoreSession,
    events: &mut broadcast::Receiver<Event>,
    file_results: &mpsc::UnboundedSender<FileSearchTaskResult>,
) -> Result<()> {
    match command {
        "board" | "tasks" => match core.list_board_tasks() {
            Ok(tasks) => app.open_board_view(tasks),
            Err(error) => app.input_error(format!("Could not load task board: {error}")),
        },
        "jobs" => match core.list_background_jobs() {
            Ok(jobs) if jobs.is_empty() => {
                app.push_notice("No background jobs for this workspace.".into())
            }
            Ok(jobs) => {
                let summary = jobs
                    .iter()
                    .map(|j| format!("- {} [{}] {}", j.id, j.status.as_db(), j.command_or_prompt))
                    .collect::<Vec<_>>()
                    .join("\n");
                app.push_notice(format!("Background jobs:\n{summary}"));
            }
            Err(error) => app.input_error(format!("Could not list background jobs: {error}")),
        },
        "attachments" => app.open_attachment_picker(core.draft_file_mentions(&app.draft_text())),
        "permissions" => app.open_permissions_picker(session.decision_mode()),
        "theme" => {
            let argument = input
                .split_once(char::is_whitespace)
                .map(|(_, argument)| argument.trim())
                .unwrap_or_default();
            if argument.is_empty() {
                app.open_theme_picker();
            } else if let Err(error) = app.apply_theme_command(argument) {
                app.input_error(error);
            }
        }
        "mode" => {
            let argument = input
                .split_once(char::is_whitespace)
                .map(|(_, argument)| argument.trim())
                .unwrap_or_default();
            if argument.is_empty() {
                app.open_mode_picker();
            } else {
                match app.apply_mode_command(argument) {
                    Ok(_) => {
                        if let Err(error) = core.set_session_mode(session, app.mode()) {
                            app.input_error(error.to_string());
                        }
                        app.set_agent_mode(session.mode());
                    }
                    Err(error) => app.input_error(error),
                }
            }
        }
        "cd" | "dir" | "workspace" => {
            let argument = input
                .split_once(char::is_whitespace)
                .map(|(_, argument)| argument.trim())
                .unwrap_or_default();
            let workspace = command == "workspace";
            if argument.is_empty() {
                let root = core.workspace_root();
                let base = if workspace {
                    root.parent().unwrap_or(root)
                } else {
                    root
                };
                match core.browse_directories(base, workspace) {
                    Ok(listing) => app.open_directory_picker(listing, workspace),
                    Err(error) => app.input_error(error.to_string()),
                }
            } else {
                match core.directory_argument(argument) {
                    Ok(path) => {
                        request_directory_change(&path, workspace, app, core, session, events).await
                    }
                    Err(error) => app.input_error(error.to_string()),
                }
            }
        }
        "compact" => {
            session.handle().submit(Op::Compact).await?;
        }
        "usage" | "cost" => match core.session_cost(session.session_id()).await {
            Ok(cost) => app.push_notice(cost.format_report("Session usage")),
            Err(error) => app.input_error(format!("Could not read session usage: {error}")),
        },
        "copy" => clipboard_bridge::copy_last(app, core),
        "save-copy" => clipboard_bridge::save(app, core),
        "paste-image" => clipboard_bridge::paste(true, app, core, session),
        "status" => match ui::git_view::run_git_status(core.workspace_root()) {
            Ok(status) => app.push_notice(status),
            Err(error) => app.input_error(format!("Could not read git status: {error}")),
        },
        "diff" => match ui::git_view::run_git_diff(core.workspace_root()) {
            Ok(diff) => app.open_code_review(&diff),
            Err(error) => app.input_error(format!("Could not read git diff: {error}")),
        },
        "doctor" => app.show_doctor_report(core.tui_session_doctor_report(session)),
        "commands" => {
            let names = core.all_command_names();
            app.push_notice(if names.is_empty() {
                "No slash commands are available.".into()
            } else {
                format!(
                    "Slash commands:\n{}",
                    names
                        .iter()
                        .map(|name| format!("/{name}"))
                        .collect::<Vec<_>>()
                        .join("\n")
                )
            });
        }
        "skills" | "tools" | "mcp" => {
            let kind = match command {
                "skills" => nonius_core::InvocableKind::Skill,
                "tools" => nonius_core::InvocableKind::Tool,
                _ => nonius_core::InvocableKind::Mcp,
            };
            let mut items: Vec<_> = core
                .invocables()
                .into_iter()
                .filter(|item| item.kind == kind)
                .collect();
            items.sort_by(|left, right| left.name.cmp(&right.name));
            if command == "tools" {
                let tool_items: Vec<(String, Option<String>)> = items
                    .into_iter()
                    .map(|item| (item.name, item.argument_hint))
                    .collect();
                app.push_notice(ui::command_view::format_tools(&tool_items, 80));
                return Ok(());
            }
            if command == "skills" {
                let entries: Vec<ui::skills_view::SkillEntry> = items
                    .into_iter()
                    .map(|item| ui::skills_view::SkillEntry {
                        name: item.name,
                        scope: ui::skills_view::SkillScope::Project,
                        enabled: true,
                        description: item.description,
                    })
                    .collect();
                app.push_notice(ui::skills_view::format_skills_report(&entries));
                return Ok(());
            }
            let mut lines: Vec<String> = items
                .into_iter()
                .map(|item| {
                    format!(
                        "{}{}",
                        item.name,
                        item.argument_hint
                            .map(|hint| format!(" {hint}"))
                            .unwrap_or_default()
                    )
                })
                .collect();
            if command == "mcp" {
                lines.extend(core.mcp_servers().into_iter().map(|(name, enabled)| {
                    format!(
                        "server {name} ({})",
                        if enabled { "enabled" } else { "disabled" }
                    )
                }));
            }
            lines.sort();
            app.push_notice(if lines.is_empty() {
                format!("No {command} are available.")
            } else {
                format!("{}:\n{}", command, lines.join("\n"))
            });
        }
        "plugins" => match core.installed_plugins() {
            Ok(plugins) if plugins.is_empty() => {
                app.push_notice("No plugins are installed.".into())
            }
            Ok(plugins) => app.push_notice(format!(
                "Installed plugins:\n{}",
                plugins
                    .iter()
                    .map(|plugin| format!("{} {} ({})", plugin.name, plugin.version, plugin.source))
                    .collect::<Vec<_>>()
                    .join("\n")
            )),
            Err(error) => app.input_error(format!("Could not list plugins: {error}")),
        },
        "memory" => match core.memory_notes() {
            Ok(notes) if notes.is_empty() => {
                app.push_notice("No saved memories for this workspace.".into())
            }
            Ok(notes) => app.push_notice(format!(
                "Workspace memories:\n{}",
                notes
                    .iter()
                    .map(|note| format!("{}: {}", note.id, note.text))
                    .collect::<Vec<_>>()
                    .join("\n")
            )),
            Err(error) => app.input_error(format!("Could not list memories: {error}")),
        },
        "context" => {
            if let Some(meter) = app.context_meter() {
                app.push_notice(meter.summary());
            }
        }
        "symbols" => {
            let arguments = input
                .split_once(char::is_whitespace)
                .map_or("", |(_, arguments)| arguments.trim());
            let (name, roots) = arguments
                .split_once(char::is_whitespace)
                .unwrap_or((arguments, ""));
            if name.is_empty() {
                app.input_error("Usage: /symbols <identifier> [repository paths]".into());
            } else {
                match core.search_symbols(name, roots) {
                    Ok(task) => {
                        let sender = file_results.clone();
                        let name = name.to_owned();
                        let session = session.session_id().to_owned();
                        app.push_notice(format!("Searching for {name}…"));
                        tokio::spawn(async move {
                            let result = task
                                .await
                                .map_err(|error| format!("Symbol search failed: {error}"))
                                .and_then(|result| result.map_err(|error| error.to_string()));
                            let _ = sender.send(FileSearchTaskResult::Symbols {
                                session,
                                name,
                                result,
                            });
                        });
                    }
                    Err(error) => app.input_error(error.to_string()),
                }
            }
        }
        "fork" => match core.fork_points(session.session_id()).await {
            Ok(points) => app.open_fork_picker(points),
            Err(error) => app.input_error(format!("Could not list fork points: {error}")),
        },
        "import" => {
            let argument = input
                .trim()
                .strip_prefix("/import")
                .unwrap_or_default()
                .trim();
            if argument.is_empty() {
                app.input_error("Usage: /import <path-to-session.json>".into());
            } else {
                match core.directory_argument(argument) {
                    Ok(path) => match core.import_session(&path).await {
                        Ok(resumed) => activate_session(resumed, app, session, events).await,
                        Err(error) => app.input_error(format!("Could not import session: {error}")),
                    },
                    Err(error) => app.input_error(error.to_string()),
                }
            }
        }
        "worktrees" => app.open_worktree_modal(),
        "init" => app.open_onboarding_wizard(),
        "export" => {
            let args: Vec<&str> = input.split_whitespace().skip(1).collect();
            if args.is_empty() {
                app.open_export_picker();
                return Ok(());
            }
            let (format, custom_path) = match args.first().copied() {
                Some("md") | Some("markdown") => {
                    (ui::export::ExportFormat::Markdown, args.get(1).copied())
                }
                Some("json") => (ui::export::ExportFormat::Json, args.get(1).copied()),
                Some(p) => (ui::export::ExportFormat::Markdown, Some(p)),
                None => (ui::export::ExportFormat::Markdown, None),
            };
            let short: String = session.session_id().chars().take(8).collect();
            let ext = match format {
                ui::export::ExportFormat::Markdown => "md",
                ui::export::ExportFormat::Json => "json",
            };
            let raw_path = custom_path
                .map(str::to_owned)
                .unwrap_or_else(|| format!("nonius-export-{short}.{ext}"));
            match ui::export::write_export(
                Path::new(&raw_path),
                core.workspace_root(),
                format,
                &format!("Nonius Session {short}"),
                &[],
                &[],
            ) {
                Ok(saved) => app.push_notice(format!("Exported session to {}.", saved.display())),
                Err(error) => app.input_error(format!("Could not export session: {error}")),
            }
        }
        "model" | "models" => {
            let mut models = core.model_choices();
            models.push(model_picker::ADD_MODEL_ENTRY.into());
            models.push(model_picker::ADD_PROVIDER_ENTRY.into());
            app.open_model_picker(models, session.model_id());
        }
        "provider" => app.open_provider_list(core.configured_providers()),
        "resume" | "sessions" => match core.list_sessions().await {
            Ok(sessions) => app.open_session_picker(sessions),
            Err(error) => app.input_error(format!("Could not list sessions: {error}")),
        },
        _ => {}
    }
    Ok(())
}

async fn switch_model(
    core: &mut nonius_core::Core,
    app: &mut App,
    session: &mut nonius_core::CoreSession,
    events: &mut broadcast::Receiver<Event>,
    model: &str,
) -> Result<()> {
    let session_id = session.session_id().to_owned();
    match core.session_with_model(&session_id, model).await {
        Ok(mut new_session) => {
            new_session.set_mode(session.mode());
            new_session.set_decision_mode(session.decision_mode());
            let _ = session.handle().submit(Op::Shutdown).await;
            *session = new_session;
            *events = session.handle().subscribe();
            app.model_switched(model);
        }
        Err(error) => app.input_error(format!("Could not switch model: {error}")),
    }
    Ok(())
}

async fn request_directory_change(
    path: &Path,
    workspace: bool,
    app: &mut App,
    core: &mut nonius_core::Core,
    session: &mut nonius_core::CoreSession,
    events: &mut broadcast::Receiver<Event>,
) {
    let candidate = core.workspace_root().join(path);
    let target = match std::fs::canonicalize(&candidate) {
        Ok(target) if target.is_dir() => target,
        Ok(_) => {
            app.input_error(format!("Not a directory: {}", candidate.display()));
            return;
        }
        Err(error) => {
            app.input_error(format!(
                "Cannot open directory {}: {error}",
                candidate.display()
            ));
            return;
        }
    };
    if !workspace && !target.starts_with(core.workspace_root()) {
        app.input_error(
            "/cd and /dir must stay inside the current workspace; use /workspace to switch roots."
                .into(),
        );
        return;
    }
    if core
        .workspace_trust()
        .is_some_and(|trust| trust.contains(&target))
    {
        finish_directory_change(target, false, app, core, session, events).await;
    } else {
        app.confirm_directory(target);
    }
}

async fn finish_directory_change(
    target: PathBuf,
    remember: bool,
    app: &mut App,
    core: &mut nonius_core::Core,
    session: &mut nonius_core::CoreSession,
    events: &mut broadcast::Receiver<Event>,
) {
    if std::fs::canonicalize(&target).ok().as_deref() != Some(target.as_path()) || !target.is_dir()
    {
        app.input_error("Directory changed during approval.".into());
        return;
    }
    if remember {
        let result = core
            .workspace_trust()
            .ok_or_else(|| "Persistent workspace trust is unavailable.".to_owned())
            .and_then(|trust| {
                trust
                    .grant(&target)
                    .map_err(|error| format!("Could not save workspace trust: {error}"))
            });
        if let Err(error) = result {
            app.input_error(error);
            return;
        }
    }
    if let Err(error) = switch_workspace(&target, app, core, session, events).await {
        app.input_error(format!("Could not switch workspace: {error}"));
    }
}

async fn switch_workspace(
    target: &Path,
    app: &mut App,
    core: &mut nonius_core::Core,
    session: &mut nonius_core::CoreSession,
    events: &mut broadcast::Receiver<Event>,
) -> Result<()> {
    let model = session.model_id().to_owned();
    let mut next_core = CoreBuilder::discover_at(target)?.build()?;
    next_core.enable_local_path_trust();
    let next_session = next_core.new_session(Some(model)).await?;
    let next_events = next_session.handle().subscribe();
    session.handle().submit(Op::Shutdown).await?;
    *core = next_core;
    *session = next_session;
    *events = next_events;
    app.set_workspace_info(core.workspace_root(), true);
    app.set_model_name(session.model_id());
    app.set_agent_mode(session.mode());
    app.set_mcp_count(
        core.mcp_servers()
            .into_iter()
            .filter(|(_, enabled)| *enabled)
            .count(),
    );
    app.workspace_switched(core.workspace_root());
    Ok(())
}

async fn submit_task(
    task: String,
    display: String,
    attachments: Vec<nonius_protocol::attachment::Attachment>,
    app: &mut App,
    core: &nonius_core::Core,
    session: &nonius_core::CoreSession,
) -> Result<()> {
    app.begin_turn(display);
    let enriched =
        core.enrich_prompt_with_code_context(&task, nonius_core::DEFAULT_CODE_CONTEXT_TOKENS);
    if let Err(error) = session
        .handle()
        .submit(Op::UserInput(UserInput {
            text: enriched,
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
        enable_raw_mode().map_err(|error| {
            NoniusError::Internal(format!("failed to enable raw mode: {error}"))
        })?;
        let mut stdout = io::stdout();
        if let Err(error) = execute!(stdout, EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(NoniusError::Internal(format!(
                "failed to enter alternate screen: {error}"
            )));
        }
        if let Err(error) = execute!(stdout, EnableMouseCapture) {
            let _ = execute!(stdout, LeaveAlternateScreen);
            let _ = disable_raw_mode();
            return Err(NoniusError::Internal(format!(
                "failed to enable mouse capture: {error}"
            )));
        }
        if bracketed_paste {
            if let Err(error) = execute!(stdout, EnableBracketedPaste) {
                let _ = execute!(stdout, DisableMouseCapture);
                let _ = execute!(stdout, LeaveAlternateScreen);
                let _ = disable_raw_mode();
                return Err(NoniusError::Internal(format!(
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
                Err(NoniusError::Internal(format!(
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
            .map_err(|error| NoniusError::Internal(format!("failed to restore terminal: {error}")));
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
