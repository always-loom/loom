//! TUI state, event handling, and screen rendering.

use crate::{
    dialogs,
    directory_picker::{DirectoryAction, DirectoryPicker},
    file_picker::{FilePickerState, PickerAction, PickerItem},
    image_chip,
    input::InputBuffer,
    keymap::{self, KeyAction},
    markdown_render::render_markdown,
    mentions,
    model_picker::{ModelPickerAction, ModelPickerState, ADD_MODEL_ENTRY, ADD_PROVIDER_ENTRY},
    paste::PasteBuffer,
    provider_dialog::{ProviderDialog, ProviderDialogAction},
    scroll::ScrollState,
    selection::{ScreenMap, Selection, TextPosition},
    session_picker::{SessionPickerAction, SessionPickerState},
    spinner::Spinner,
    statusbar::{Activity, StatusBar},
    theme::Theme,
    trust_dialog::{TrustDecision, TrustPrompt},
    ui::{
        board_view::{BoardAction, BoardView},
        choice_picker::{self, ChoiceAction, ChoiceKind, ChoicePickerState},
        command_view, compat,
        composer::{self, BorderTone},
        custom_commands, diagnostics, diff_view as ui_diff_view,
        header::{self, HeaderInfo},
        links::{self, ClickableRegion, LinkTarget},
        markdown,
        onboarding::{self, OnboardingAction, OnboardingState},
        palette::{self, CommandPaletteState, PaletteKind},
        scroll_indicator,
        search::{self, DraftStore, SearchState},
        session_modal::{self, SessionModalAction, SessionModalState},
        subagent_panel::{self, SubagentEntry, SubagentStatus},
        tool_card::{ToolCardState, ToolStatus},
        welcome,
        worktree_modal::{self, WorktreeAction, WorktreeModalState},
    },
};
use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use nonius_core::{
    BuiltinCommand, DecisionMode, DirectoryListing, DiscoveredModel, Invocable, InvocableKind,
    ModelMetadata, ProviderChoice, SubmitKey, TuiConfig,
};
use nonius_protocol::{
    attachment::Attachment,
    event::{Event, FinishReason},
    op::{Approval, EXTERNAL_FILE_APPROVAL},
    ContentBlock, Message, Role,
};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Style},
    text::{Line, Span, Text},
    widgets::{Clear, Paragraph, Wrap},
    Frame,
};
use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};

pub(crate) const WORKSPACE_APPROVAL: &str = "Workspace access";
const DECISION_OPTIONS: [(DecisionMode, &str, &str); 3] = [
    (
        DecisionMode::Ask,
        "Ask for decisions",
        "Show questions and approvals",
    ),
    (
        DecisionMode::Continue,
        "Continue without questions",
        "Keep approvals",
    ),
    (
        DecisionMode::AutoApproveEdits,
        "Auto-approve workspace edits",
        "Keep other approvals",
    ),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingApproval {
    pub call_id: String,
    pub tool: String,
    pub summary: String,
    pub diff: Option<String>,
    hunks: Option<crate::diff_view::HunkReview>,
    selected: usize,
    scroll: u16,
}

struct PendingQuestion {
    call_id: String,
    question: String,
    options: Vec<String>,
    selected: usize,
    custom: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DraftAttachment {
    File(PathBuf),
    Image(usize),
}

struct AttachmentPicker {
    items: Vec<DraftAttachment>,
    dialog: dialogs::DialogState,
}

#[derive(Debug, PartialEq, Eq)]
pub enum AppAction {
    None,
    Submit(String),
    SearchFiles(String),
    InsertFileMention(String),
    SearchCommands(String),
    InsertCommand(String),
    Interrupt,
    ApprovalDecision {
        call_id: String,
        decision: Approval,
    },
    QuestionResponse {
        call_id: String,
        answer: Option<String>,
    },
    CopyText(String),
    PasteFromClipboard,
    PasteImage,
    ManageAttachments,
    RemoveAttachment(DraftAttachment),
    SwitchModel(String),
    SetAgentMode(nonius_core::AgentMode),
    SetDecisionMode(DecisionMode),
    AddModel,
    AddProvider,
    Provider(ProviderDialogAction),
    ResumeSession(String),
    ForkSession(i64),
    DirectoryDecision {
        path: PathBuf,
        decision: Approval,
    },
    BrowseDirectory {
        path: PathBuf,
        workspace: bool,
    },
    ChangeDirectory {
        path: PathBuf,
        workspace: bool,
    },
    WorkspaceTrustDecision {
        workspace: PathBuf,
        trusted: bool,
    },
    BoardAction(BoardAction),
    Quit,
}

/// TUI-only commands that do not pass through `Core`.
pub(crate) const TUI_COMMANDS: &[(&str, &str)] = &[
    ("board", "Open persistent Kanban task board"),
    ("tasks", "Alias for /board"),
    ("jobs", "List durable background jobs"),
    ("attachments", "Review and remove draft attachments"),
    ("compact", "Summarize older conversation history"),
    ("copy", "Copy the last assistant response"),
    ("cd", "Change directory inside the current workspace"),
    ("cost", "Show session token usage and estimated cost"),
    ("init", "Run onboarding setup wizard"),
    ("diff", "Show uncommitted git changes in the workspace"),
    ("status", "Show git status summary"),
    ("doctor", "Show workspace and configuration diagnostics"),
    ("context", "Show the current context estimate"),
    (
        "symbols",
        "Find a symbol across the workspace and selected repositories",
    ),
    ("fork", "Continue from a saved message in a new session"),
    ("import", "Open a session from a Nonius JSON export"),
    ("export", "Export the current session to JSON"),
    ("mode", "Cycle or set mode (build, plan, plan-only)"),
    (
        "theme",
        "Switch theme preset (dark, light, catppuccin, gruvbox, tokyo-night)",
    ),
    ("model", "Choose the active model"),
    ("models", "List available models"),
    ("mcp", "List configured MCP servers and tools"),
    ("paste-image", "Paste an image from the clipboard"),
    ("permissions", "Choose when the agent asks or continues"),
    ("plugins", "List installed plugins"),
    (
        "provider",
        "List providers, discover models, or add a provider",
    ),
    ("resume", "Resume a saved session"),
    ("save-copy", "Copy the session transcript"),
    ("sessions", "List saved sessions"),
    ("skills", "List available skills"),
    ("tools", "List available tools"),
    ("commands", "List available slash commands"),
    ("memory", "List saved workspace memories"),
    ("usage", "Show session token usage and estimated cost"),
    (
        "dir",
        "Show or change directory inside the current workspace",
    ),
    ("workspace", "Switch to another workspace"),
    ("worktrees", "Review pending subagent worktrees"),
];

/// Return a TUI command when it takes precedence over a built-in, tool, MCP tool, or skill.
/// Custom commands have higher precedence, so return `None` for their names.
pub(crate) fn tui_command_name(input: &str, custom: &[String]) -> Option<&'static str> {
    let command = input.strip_prefix('/')?;
    let name = command.split_whitespace().next()?;
    if custom.iter().any(|existing| existing == name) {
        return None;
    }
    TUI_COMMANDS
        .iter()
        .find(|(candidate, _)| *candidate == name)
        .map(|(candidate, _)| *candidate)
}

/// Merge Core invocables with TUI commands. Custom commands take precedence;
/// TUI commands take precedence over built-ins, tools, MCP tools, and skills.
pub(crate) fn command_items(invocables: Vec<Invocable>, query: &str) -> Vec<PickerItem> {
    let mut merged: Vec<(String, String, Option<String>, bool)> = invocables
        .into_iter()
        .map(|invocable| {
            (
                invocable.name,
                invocable.description,
                invocable.argument_hint,
                invocable.kind == InvocableKind::Custom,
            )
        })
        .collect();

    for (name, description) in TUI_COMMANDS {
        match merged.iter_mut().find(|entry| entry.0 == *name) {
            Some(entry) if !entry.3 => {
                entry.1 = (*description).into();
                entry.2 = None;
            }
            Some(_) => {}
            None => merged.push(((*name).into(), (*description).into(), None, false)),
        }
    }

    let query = query.to_lowercase();
    let mut items: Vec<PickerItem> = merged
        .into_iter()
        .filter(|(name, ..)| query.is_empty() || name.to_lowercase().contains(&query))
        .map(|(name, description, hint, _)| PickerItem {
            insert: format!("/{name} "),
            label: name,
            detail: description,
            hint: hint.unwrap_or_default(),
        })
        .collect();
    items.sort_by(|left, right| {
        let left_prefix = !query.is_empty() && left.label.to_lowercase().starts_with(&query);
        let right_prefix = !query.is_empty() && right.label.to_lowercase().starts_with(&query);
        right_prefix
            .cmp(&left_prefix)
            .then_with(|| left.label.cmp(&right.label))
    });
    items
}

/// Workspace files and skills share the `@` picker.
pub(crate) fn file_items(files: Vec<String>, skills: Vec<Invocable>) -> Vec<PickerItem> {
    let mut items: Vec<PickerItem> = files
        .into_iter()
        .map(|path| PickerItem {
            insert: format!("@{path} "),
            label: path,
            detail: String::new(),
            hint: String::new(),
        })
        .collect();
    items.extend(skills.into_iter().map(|skill| PickerItem {
        label: format!("skill:{}", skill.name),
        detail: skill.description,
        hint: skill.argument_hint.unwrap_or_default(),
        insert: format!("@skill:{} ", skill.name),
    }));
    items
}

/// Which picker (if any) a key press should trigger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PickerTrigger {
    #[default]
    None,
    File,
    Command,
}

#[derive(Clone, Copy)]
enum MessageRole {
    User,
    Assistant,
    Activity,
    Notice,
    Error,
}

struct ChatMessage {
    role: MessageRole,
    content: String,
    detail: Option<String>,
    expanded: bool,
}

pub struct App {
    input: InputBuffer,
    input_history: Vec<String>,
    history_index: Option<usize>,
    history_draft: Option<String>,
    file_picker: Option<FilePickerState>,
    file_search_pending: bool,
    command_picker: Option<FilePickerState>,
    command_palette: Option<CommandPaletteState>,
    choice_picker: Option<ChoicePickerState>,
    worktree_modal: Option<WorktreeModalState>,
    board_view: Option<BoardView>,
    code_review: Option<ui_diff_view::CodeReviewState>,
    code_review_comment: Option<String>,
    no_provider_popup: Option<String>,
    session_modal: Option<SessionModalState>,
    onboarding: Option<OnboardingState>,
    diagnostics: Option<diagnostics::DiagnosticsCardState>,
    search: SearchState,
    drafts: DraftStore,
    mcp_start_requested: bool,
    model_picker: Option<ModelPickerState>,
    permissions_picker: Option<dialogs::DialogState>,
    directory_picker: Option<DirectoryPicker>,
    session_picker: Option<SessionPickerState>,
    fork_picker: Option<(Vec<nonius_core::ForkPoint>, dialogs::DialogState)>,
    provider_dialog: Option<ProviderDialog>,
    trust_prompt: Option<TrustPrompt>,
    provider_request_id: u64,
    messages: Vec<ChatMessage>,
    status: StatusBar,
    context_meter: Option<nonius_core::ContextMeter>,
    scroll: ScrollState,
    spinner: Spinner,
    pending_approval: Option<PendingApproval>,
    directory_approval: Option<(PathBuf, PendingApproval)>,
    pending_question: Option<PendingQuestion>,
    tool_calls: HashMap<String, usize>,
    subagent_rows: HashMap<String, usize>,
    paste_buffer: PasteBuffer,
    pending_attachments: Vec<Option<Attachment>>,
    pasted_files: Vec<PathBuf>,
    attachment_picker: Option<AttachmentPicker>,
    toast: Option<(String, bool, Instant)>,
    last_ctrl_c: Option<Instant>,
    copy_on_select: bool,
    submit_key: SubmitKey,
    transcript_area: Option<Rect>,
    transcript_lines: Vec<String>,
    transcript_map: Option<ScreenMap>,
    clickable_regions: Vec<ClickableRegion>,
    activity_lines: HashMap<usize, usize>,
    transcript_scroll: usize,
    selection: Option<Selection>,
    selection_anchor: Option<TextPosition>,
    last_click: Option<(Instant, TextPosition, u8)>,
    workspace_root: Option<PathBuf>,
    git_branch: Option<String>,
    model_name: Option<String>,
    workspace_trusted: bool,
    mode_label: String,
    theme: Theme,
    last_failed: bool,
    busy: bool,
    should_quit: bool,
}

impl App {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::with_config(&TuiConfig::default())
    }

    pub fn with_config(config: &TuiConfig) -> Self {
        Self {
            input: InputBuffer::new(),
            input_history: Vec::new(),
            history_index: None,
            history_draft: None,
            file_picker: None,
            file_search_pending: false,
            command_picker: None,
            command_palette: None,
            choice_picker: None,
            worktree_modal: None,
            board_view: None,
            code_review: None,
            code_review_comment: None,
            no_provider_popup: None,
            session_modal: None,
            onboarding: None,
            diagnostics: None,
            search: SearchState::default(),
            drafts: DraftStore::default(),
            mcp_start_requested: false,
            model_picker: None,
            permissions_picker: None,
            directory_picker: None,
            session_picker: None,
            fork_picker: None,
            provider_dialog: None,
            trust_prompt: None,
            provider_request_id: 0,
            messages: Vec::new(),
            status: StatusBar::default(),
            context_meter: None,
            scroll: ScrollState::new(),
            spinner: Spinner::default(),
            pending_approval: None,
            directory_approval: None,
            pending_question: None,
            tool_calls: HashMap::new(),
            subagent_rows: HashMap::new(),
            paste_buffer: PasteBuffer::default(),
            pending_attachments: Vec::new(),
            pasted_files: Vec::new(),
            attachment_picker: None,
            toast: None,
            last_ctrl_c: None,
            copy_on_select: config.copy_on_select,
            submit_key: config.submit_key,
            transcript_area: None,
            transcript_lines: Vec::new(),
            transcript_map: None,
            clickable_regions: Vec::new(),
            activity_lines: HashMap::new(),
            transcript_scroll: 0,
            selection: None,
            selection_anchor: None,
            last_click: None,
            workspace_root: None,
            git_branch: None,
            model_name: None,
            workspace_trusted: true,
            mode_label: "Build".into(),
            theme: Theme::default(),
            last_failed: false,
            busy: false,
            should_quit: false,
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> AppAction {
        self.handle_key_with_picker_trigger(key, PickerTrigger::None)
    }

    pub fn handle_key_with_picker_trigger(
        &mut self,
        key: KeyEvent,
        trigger: PickerTrigger,
    ) -> AppAction {
        if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
            return AppAction::None;
        }
        if let Some(prompt) = self.trust_prompt.as_mut().filter(|p| p.active) {
            let workspace = prompt.workspace.clone();
            return match prompt.handle_key(key) {
                Some(TrustDecision::Trust) => {
                    self.trust_prompt = None;
                    AppAction::WorkspaceTrustDecision {
                        workspace,
                        trusted: true,
                    }
                }
                Some(TrustDecision::KeepUntrusted) => {
                    self.trust_prompt = None;
                    AppAction::WorkspaceTrustDecision {
                        workspace,
                        trusted: false,
                    }
                }
                None => AppAction::None,
            };
        }
        if self.provider_dialog.is_some() {
            let Some(action) = keymap::map_key(key, SubmitKey::default()) else {
                return AppAction::None;
            };
            return self.handle_provider_dialog_key(action);
        }

        if let Some(picker) = self.choice_picker.as_mut() {
            match picker.handle_key(key.code) {
                ChoiceAction::Cancel => self.choice_picker = None,
                ChoiceAction::Select(ChoiceKind::Mode, value) => {
                    self.choice_picker = None;
                    return match self.apply_mode_command(&value) {
                        Ok(_) => AppAction::SetAgentMode(self.mode()),
                        Err(err) => {
                            self.input_error(err);
                            AppAction::None
                        }
                    };
                }
                ChoiceAction::Select(ChoiceKind::Theme, value) => {
                    self.choice_picker = None;
                    if let Err(err) = self.apply_theme_command(&value) {
                        self.input_error(err);
                    }
                }
                ChoiceAction::Select(ChoiceKind::Export, value) => {
                    self.choice_picker = None;
                    return AppAction::Submit(format!("/export {value}"));
                }
                ChoiceAction::None => {}
            }
            return AppAction::None;
        }
        if self.no_provider_popup.is_some() {
            if matches!(
                key.code,
                KeyCode::Char('x')
                    | KeyCode::Char('X')
                    | KeyCode::Esc
                    | KeyCode::Enter
                    | KeyCode::Char('q')
            ) {
                self.no_provider_popup = None;
            }
            return AppAction::None;
        }
        if let Some(board) = self.board_view.as_mut() {
            let action = board.handle_key(key);
            return match action {
                BoardAction::Close => {
                    self.board_view = None;
                    AppAction::None
                }
                BoardAction::None => AppAction::None,
                other => AppAction::BoardAction(other),
            };
        }
        if let Some(review) = self.code_review.as_mut() {
            if let Some(draft) = self.code_review_comment.as_mut() {
                match key.code {
                    KeyCode::Esc => self.code_review_comment = None,
                    KeyCode::Backspace => {
                        draft.pop();
                    }
                    KeyCode::Enter => {
                        let text = self.code_review_comment.take().unwrap_or_default();
                        let hunk = review
                            .files
                            .get(review.active_file)
                            .map_or(0, |(_, d)| d.selected);
                        if !review.add_comment(hunk, None, text) {
                            self.push_notice("Comment ignored (empty or invalid hunk).".into());
                        }
                    }
                    KeyCode::Char(c) => draft.push(c),
                    _ => {}
                }
                return AppAction::None;
            }
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {
                    self.code_review = None;
                    self.code_review_comment = None;
                }
                KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') => review.next_file(),
                KeyCode::BackTab | KeyCode::Left | KeyCode::Char('h') => review.prev_file(),
                KeyCode::Char('c') => self.code_review_comment = Some(String::new()),
                KeyCode::Char(' ')
                | KeyCode::Down
                | KeyCode::Char('j')
                | KeyCode::Up
                | KeyCode::Char('k')
                | KeyCode::Char('a')
                | KeyCode::Char('d') => {
                    if let Some(diff) = review.active_diff_mut() {
                        diff.handle_key(key.code);
                    }
                }
                KeyCode::Char('x') => {
                    let prompt = review.build_fix_request();
                    self.code_review = None;
                    self.code_review_comment = None;
                    if let Some(prompt) = prompt {
                        return AppAction::Submit(prompt);
                    }
                    self.push_notice("No rejected hunks or inline comments to send.".into());
                }
                _ => {}
            }
            return AppAction::None;
        }
        if let Some(modal) = self.worktree_modal.as_mut() {
            match modal.handle_key(key.code) {
                WorktreeAction::Close => self.worktree_modal = None,
                WorktreeAction::Apply(id) => {
                    self.worktree_modal = None;
                    self.push_notice(format!("Applied worktree {id}."));
                }
                WorktreeAction::Discard(id) => {
                    self.worktree_modal = None;
                    self.push_notice(format!("Discarded worktree {id}."));
                }
                WorktreeAction::None => {}
            }
            return AppAction::None;
        }
        if let Some(modal) = self.session_modal.as_mut() {
            match modal.handle_key(key.code) {
                SessionModalAction::Close => self.session_modal = None,
                SessionModalAction::Resume(id) => {
                    self.session_modal = None;
                    return AppAction::ResumeSession(id);
                }
                SessionModalAction::Rename(id, title) => {
                    self.session_modal = None;
                    self.push_notice(format!("Renamed session {id} to {title}."));
                }
                SessionModalAction::Delete(id) => {
                    self.session_modal = None;
                    self.push_notice(format!("Deleted session {id}."));
                }
                SessionModalAction::Fork(id) => {
                    self.session_modal = None;
                    self.push_notice(format!("Fork requested for session {id}."));
                }
                SessionModalAction::None => {}
            }
            return AppAction::None;
        }
        if let Some(wizard) = self.onboarding.as_mut() {
            match wizard.handle_key(key.code) {
                OnboardingAction::Cancel => self.onboarding = None,
                OnboardingAction::Complete {
                    provider,
                    model,
                    theme,
                } => {
                    self.onboarding = None;
                    let home = std::env::var_os("NONIUS_HOME")
                        .map(PathBuf::from)
                        .or_else(|| {
                            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".nonius"))
                        });
                    if let Some(dir) = home {
                        match onboarding::write_onboarding_config(&dir, &provider, &model, theme) {
                            Ok(()) => {
                                self.theme = Theme::from_preset(theme);
                                self.set_model_name(model.clone());
                                self.push_notice(format!(
                                    "Saved config for {provider} / {model} (theme: {}).",
                                    theme.name()
                                ));
                            }
                            Err(err) => self.input_error(format!("Could not write config: {err}")),
                        }
                    }
                }
                OnboardingAction::None => {}
            }
            return AppAction::None;
        }
        if self.command_palette.is_some() {
            return self.handle_palette_key(key);
        }
        if self.search.active {
            return self.handle_search_key(key);
        }
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('k') | KeyCode::Char('p'))
        {
            let home = std::env::var_os("HOME").map(PathBuf::from);
            let custom = custom_commands::load_custom_commands(
                self.workspace_root.as_deref(),
                home.as_deref(),
            );
            let mut items = palette::default_items(TUI_COMMANDS, &[]);
            for cmd in custom {
                items.push(palette::PaletteItem {
                    kind: PaletteKind::Command,
                    label: format!("/{}", cmd.name),
                    detail: cmd.description,
                    payload: format!("/{}", cmd.name),
                });
            }
            self.command_palette = Some(CommandPaletteState::new(items));
            return AppAction::None;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('f') {
            self.search.open();
            self.search.refresh(&self.transcript_lines);
            return AppAction::None;
        }

        let is_ctrl_c =
            key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL);
        if !is_ctrl_c {
            self.last_ctrl_c = None;
        }
        if is_ctrl_c {
            if let Some(text) = self.selected_text() {
                self.selection = None;
                self.selection_anchor = None;
                return AppAction::CopyText(text);
            }
            if self
                .last_ctrl_c
                .is_some_and(|last| last.elapsed() <= Duration::from_millis(900))
            {
                self.last_ctrl_c = None;
                return AppAction::Quit;
            }
            self.last_ctrl_c = Some(Instant::now());
            if self.attachment_picker.take().is_some() && self.pending_approval.is_none() {
                return AppAction::None;
            }
            if self.fork_picker.take().is_some() && self.pending_approval.is_none() {
                return AppAction::None;
            }
            if self.permissions_picker.take().is_some() && self.pending_approval.is_none() {
                return AppAction::None;
            }
            if self.directory_picker.take().is_some() && self.pending_approval.is_none() {
                return AppAction::None;
            }
            if self.directory_approval.take().is_some() && self.pending_approval.is_none() {
                return AppAction::None;
            }
            if self.busy {
                self.pending_approval = None;
                self.pending_question = None;
                self.status.set_activity(Activity::Running);
                return AppAction::Interrupt;
            }
            self.push_notice("Press Ctrl+C again to exit.".into());
            return AppAction::None;
        }

        if let Some(question) = self.pending_question.as_mut() {
            let mut answer = None;
            match key.code {
                KeyCode::Up => question.selected = question.selected.saturating_sub(1),
                KeyCode::Down => {
                    question.selected = (question.selected + 1).min(
                        question.options.len().saturating_sub(1)
                            + usize::from(question.custom.is_some()),
                    )
                }
                KeyCode::Enter => {
                    answer = Some(if question.selected == question.options.len() {
                        question.custom.clone().unwrap_or_default()
                    } else {
                        question
                            .options
                            .get(question.selected)
                            .cloned()
                            .unwrap_or_default()
                    });
                    if answer.as_ref().is_some_and(|value| value.trim().is_empty()) {
                        return AppAction::None;
                    }
                }
                KeyCode::Esc => {
                    let call_id = question.call_id.clone();
                    self.pending_question = None;
                    self.status.set_activity(Activity::Running);
                    return AppAction::QuestionResponse {
                        call_id,
                        answer: None,
                    };
                }
                KeyCode::Backspace if question.custom.is_some() => {
                    question.selected = question.options.len();
                    question.custom.as_mut().unwrap().pop();
                }
                KeyCode::Char(ch)
                    if question.custom.is_some()
                        && !key.modifiers.contains(KeyModifiers::CONTROL) =>
                {
                    question.selected = question.options.len();
                    question.custom.as_mut().unwrap().push(ch);
                }
                _ => {}
            }
            if let Some(answer) = answer {
                let call_id = question.call_id.clone();
                self.pending_question = None;
                self.status.set_activity(Activity::Running);
                return AppAction::QuestionResponse {
                    call_id,
                    answer: Some(answer),
                };
            }
            return AppAction::None;
        }

        if let Some(approval) = self.pending_approval.as_mut().or_else(|| {
            self.directory_approval
                .as_mut()
                .map(|(_, approval)| approval)
        }) {
            let path_approval = matches!(
                approval.tool.as_str(),
                EXTERNAL_FILE_APPROVAL | WORKSPACE_APPROVAL
            );
            let repeat = if path_approval {
                Approval::TrustPath
            } else {
                Approval::AllowForSession
            };
            let one_call_only = approval.summary.contains("one-call approval");
            let repeat = if one_call_only {
                Approval::Allow
            } else {
                repeat
            };
            if one_call_only {
                approval.selected = approval.selected.min(1);
            }
            if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT {
                let review = approval.hunks.as_mut();
                let decision = if let Some(review) = review.filter(|review| review.active) {
                    match key.code {
                        KeyCode::Up | KeyCode::Down => {
                            review.advance(key.code == KeyCode::Down);
                            approval.scroll = 0;
                            None
                        }
                        KeyCode::Char(' ') => {
                            review.toggle();
                            None
                        }
                        KeyCode::PageUp => {
                            approval.scroll = approval.scroll.saturating_sub(5);
                            None
                        }
                        KeyCode::PageDown => {
                            approval.scroll = approval.scroll.saturating_add(5);
                            None
                        }
                        KeyCode::Enter => {
                            let selected = review.selected();
                            (!selected.is_empty()).then_some(Approval::AllowHunks(selected))
                        }
                        KeyCode::Esc => {
                            review.active = false;
                            approval.scroll = 0;
                            None
                        }
                        _ => None,
                    }
                } else {
                    match key.code {
                        KeyCode::Char('h' | 'H') => {
                            if let Some(review) = approval.hunks.as_mut() {
                                review.active = true;
                                approval.scroll = 0;
                            }
                            None
                        }
                        KeyCode::Up => {
                            approval.selected = approval.selected.saturating_sub(1);
                            None
                        }
                        KeyCode::Down => {
                            approval.selected =
                                (approval.selected + 1).min(if one_call_only { 1 } else { 2 });
                            None
                        }
                        KeyCode::PageUp => {
                            approval.scroll = approval.scroll.saturating_sub(5);
                            None
                        }
                        KeyCode::PageDown => {
                            approval.scroll = approval.scroll.saturating_add(5);
                            None
                        }
                        KeyCode::Enter => Some(if one_call_only {
                            if approval.selected == 0 {
                                Approval::Allow
                            } else {
                                Approval::Deny
                            }
                        } else {
                            approval_for_choice(approval.selected, repeat)
                        }),
                        KeyCode::Esc => Some(Approval::Deny),
                        KeyCode::Char('y' | 'Y') => Some(Approval::Allow),
                        KeyCode::Char('s' | 'S') if !one_call_only => Some(repeat),
                        KeyCode::Char('n' | 'N') => Some(Approval::Deny),
                        _ => None,
                    }
                };
                if let Some(decision) = decision {
                    if let Some(approval) = self.pending_approval.take() {
                        self.status.set_activity(Activity::Running);
                        return AppAction::ApprovalDecision {
                            call_id: approval.call_id,
                            decision,
                        };
                    }
                    if let Some((path, _)) = self.directory_approval.take() {
                        return AppAction::DirectoryDecision { path, decision };
                    }
                }
            }
            return AppAction::None;
        }

        if let Some(picker) = self.attachment_picker.as_mut() {
            if let Some(action) = keymap::map_key(key, SubmitKey::default()) {
                if matches!(action, KeyAction::Delete | KeyAction::Backspace) {
                    return picker
                        .items
                        .get(picker.dialog.selected())
                        .cloned()
                        .map_or(AppAction::None, AppAction::RemoveAttachment);
                }
                if matches!(action, KeyAction::Submit | KeyAction::Newline)
                    || picker.dialog.handle_key(action) == dialogs::DialogAction::Cancel
                {
                    self.attachment_picker = None;
                }
            }
            return AppAction::None;
        }

        if let Some(picker) = self.permissions_picker.as_mut() {
            if let Some(action) = keymap::map_key(key, SubmitKey::default()) {
                match picker.handle_key(action) {
                    dialogs::DialogAction::Select => {
                        let (mode, name, _) = DECISION_OPTIONS[picker.selected()];
                        self.permissions_picker = None;
                        self.push_notice(format!("Session permissions: {name}."));
                        return AppAction::SetDecisionMode(mode);
                    }
                    dialogs::DialogAction::Cancel => self.permissions_picker = None,
                    dialogs::DialogAction::None => {}
                }
            }
            return AppAction::None;
        }

        if let Some(picker) = self.directory_picker.as_mut() {
            let Some(action) = keymap::map_key(key, SubmitKey::default()) else {
                return AppAction::None;
            };
            let workspace = picker.workspace;
            return match picker.handle_key(action) {
                DirectoryAction::Browse(path) => AppAction::BrowseDirectory { path, workspace },
                DirectoryAction::Select(path) => {
                    self.directory_picker = None;
                    AppAction::ChangeDirectory { path, workspace }
                }
                DirectoryAction::Cancel => {
                    self.directory_picker = None;
                    AppAction::None
                }
                DirectoryAction::None => AppAction::None,
            };
        }

        if let Some((points, picker)) = self.fork_picker.as_mut() {
            let Some(action) = keymap::map_key(key, SubmitKey::default()) else {
                return AppAction::None;
            };
            return match picker.handle_key(action) {
                dialogs::DialogAction::Select => {
                    let id = points[picker.selected()].message_id;
                    self.fork_picker = None;
                    AppAction::ForkSession(id)
                }
                dialogs::DialogAction::Cancel => {
                    self.fork_picker = None;
                    AppAction::None
                }
                dialogs::DialogAction::None => AppAction::None,
            };
        }

        if self.model_picker.is_some() || self.session_picker.is_some() {
            let Some(action) = keymap::map_key(key, SubmitKey::default()) else {
                return AppAction::None;
            };
            return if self.model_picker.is_some() {
                self.handle_model_picker_key(action)
            } else {
                self.handle_session_picker_key(action)
            };
        }

        if self.busy {
            return AppAction::None;
        }
        if key.code == KeyCode::Char('a') && key.modifiers == KeyModifiers::ALT {
            if let Some(picker) = self
                .file_picker
                .take()
                .or_else(|| self.command_picker.take())
            {
                self.input.insert_text(picker.query());
                self.reset_history_navigation();
            }
            return AppAction::ManageAttachments;
        }
        if key.code == KeyCode::Char('v') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return AppAction::PasteFromClipboard;
        }
        if key.code == KeyCode::Char('v') && key.modifiers.contains(KeyModifiers::ALT) {
            return AppAction::PasteImage;
        }

        let submit_key = if self.file_picker.is_some() || self.command_picker.is_some() {
            SubmitKey::default()
        } else {
            self.submit_key
        };
        let Some(action) = keymap::map_key(key, submit_key) else {
            return AppAction::None;
        };
        if self.busy {
            return self.handle_busy_key(action);
        }
        if self.file_picker.is_some() {
            return self.handle_picker_key(action);
        }
        if self.command_picker.is_some() {
            return self.handle_command_picker_key(action);
        }

        match action {
            KeyAction::Submit => self.submit_input(),
            KeyAction::Newline => {
                self.input.insert_newline();
                self.reset_history_navigation();
                AppAction::None
            }
            KeyAction::Insert('@') if trigger == PickerTrigger::File => {
                self.input.insert_char('@');
                self.file_picker = Some(FilePickerState::default());
                AppAction::SearchFiles(String::new())
            }
            KeyAction::Insert('/')
                if trigger == PickerTrigger::Command
                    && !self.input.text().trim_start().starts_with('/') =>
            {
                self.input.insert_char('/');
                self.command_picker = Some(FilePickerState::default());
                AppAction::SearchCommands(String::new())
            }
            KeyAction::Insert(character) => {
                self.input.insert_char(character);
                self.reset_history_navigation();
                AppAction::None
            }
            KeyAction::Indent => {
                self.input.insert_indent();
                self.reset_history_navigation();
                AppAction::None
            }
            KeyAction::Backspace => {
                if self.input.backspace() {
                    self.reset_history_navigation();
                }
                AppAction::None
            }
            KeyAction::Delete => {
                if self.input.delete() {
                    self.reset_history_navigation();
                }
                AppAction::None
            }
            KeyAction::Left => {
                self.input.move_left();
                AppAction::None
            }
            KeyAction::Right => {
                self.input.move_right();
                AppAction::None
            }
            KeyAction::Up => self.move_input_or_history_up(),
            KeyAction::Down => self.move_input_or_history_down(),
            KeyAction::Home => {
                self.input.move_home();
                AppAction::None
            }
            KeyAction::End => {
                self.input.move_end();
                AppAction::None
            }
            KeyAction::PageUp => {
                self.scroll.scroll_up(10);
                AppAction::None
            }
            KeyAction::PageDown => {
                self.scroll.scroll_down(10);
                AppAction::None
            }
            KeyAction::Escape if self.selection.take().is_some() => {
                self.selection_anchor = None;
                AppAction::None
            }
            KeyAction::Escape | KeyAction::ControlC => AppAction::Quit,
        }
    }

    pub fn handle_mouse(&mut self, event: MouseEvent) -> AppAction {
        if matches!(event.kind, MouseEventKind::ScrollUp) {
            self.scroll.scroll_up(3);
            return AppAction::None;
        }
        if matches!(event.kind, MouseEventKind::ScrollDown) {
            self.scroll.scroll_down(3);
            return AppAction::None;
        }
        let Some(position) = self.mouse_position(event.column, event.row) else {
            return AppAction::None;
        };
        if matches!(event.kind, MouseEventKind::Down(MouseButton::Left)) {
            if let Some(message) = self
                .activity_lines
                .get(&position.line)
                .and_then(|index| self.messages.get_mut(*index))
            {
                message.expanded = !message.expanded;
                self.selection = None;
                self.selection_anchor = None;
                self.last_click = None;
                return AppAction::None;
            }
        }
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let now = Instant::now();
                let click_count = self
                    .last_click
                    .as_ref()
                    .filter(|(at, previous, _)| {
                        *previous == position
                            && now.duration_since(*at) <= Duration::from_millis(500)
                    })
                    .map_or(1, |(_, _, count)| *count % 3 + 1);
                self.last_click = Some((now, position, click_count));
                let selection = match click_count {
                    2 => self
                        .transcript_map
                        .as_ref()
                        .and_then(|map| map.word_selection(&self.transcript_lines, position)),
                    3 => self
                        .transcript_map
                        .as_ref()
                        .and_then(|map| map.line_selection(&self.transcript_lines, position.line)),
                    _ => None,
                };
                if let Some(selection) = selection {
                    self.selection = Some(selection);
                    self.selection_anchor = None;
                } else {
                    self.selection = Some(Selection {
                        anchor: position,
                        focus: position,
                    });
                    self.selection_anchor = Some(position);
                }
                AppAction::None
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some(anchor) = self.selection_anchor {
                    self.selection = Some(Selection {
                        anchor,
                        focus: position,
                    });
                }
                AppAction::None
            }
            MouseEventKind::Up(MouseButton::Left) => {
                let single_click = self
                    .selection_anchor
                    .is_some_and(|anchor| anchor == position);
                if let Some(anchor) = self.selection_anchor.take() {
                    self.selection = Some(Selection {
                        anchor,
                        focus: position,
                    });
                }
                if single_click {
                    if let Some(target) =
                        links::hit_test(&self.clickable_regions, position).cloned()
                    {
                        self.selection = None;
                        return self.activate_link(target);
                    }
                }
                if self.copy_on_select {
                    return self
                        .selected_text()
                        .map(AppAction::CopyText)
                        .unwrap_or(AppAction::None);
                }
                AppAction::None
            }
            _ => AppAction::None,
        }
    }

    fn activate_link(&mut self, target: LinkTarget) -> AppAction {
        match target {
            LinkTarget::Url(url) => match links::open_url_safely(&url) {
                Ok(()) => self.show_toast(format!("Opened {url}"), true),
                Err(error) => self.show_toast(error, false),
            },
            LinkTarget::FilePath { raw, path, .. } => {
                let home = std::env::var_os("HOME")
                    .or_else(|| std::env::var_os("USERPROFILE"))
                    .map(PathBuf::from);
                if links::validate_safe_path(&raw, self.workspace_root.as_deref(), home.as_deref())
                    .is_some()
                {
                    self.insert_file_mention(&path);
                    self.show_toast(format!("Inserted @{path}"), true);
                } else {
                    self.show_toast(format!("Blocked path outside workspace: {path}"), false);
                }
            }
            LinkTarget::Command(cmd) => {
                return AppAction::Submit(format!("/{cmd}"));
            }
        }
        AppAction::None
    }

    fn mouse_position(&self, x: u16, y: u16) -> Option<TextPosition> {
        let area = self.transcript_area?;
        if x < area.x || y < area.y || x >= area.right() || y >= area.bottom() {
            return None;
        }
        let row = self.transcript_scroll + usize::from(y - area.y);
        let column = usize::from(x - area.x);
        self.transcript_map
            .as_ref()
            .map(|map| map.position_at(row, column))
    }

    fn selected_text(&self) -> Option<String> {
        let selection = self.selection?;
        let map = self.transcript_map.as_ref()?;
        Some(map.selected_text(&self.transcript_lines, selection)).filter(|text| !text.is_empty())
    }

    fn handle_busy_key(&mut self, action: KeyAction) -> AppAction {
        match action {
            KeyAction::Up => self.scroll.scroll_up(3),
            KeyAction::Down => self.scroll.scroll_down(3),
            KeyAction::PageUp => self.scroll.scroll_up(10),
            KeyAction::PageDown => self.scroll.scroll_down(10),
            _ => {}
        }
        AppAction::None
    }

    fn handle_picker_key(&mut self, action: KeyAction) -> AppAction {
        let Some(picker) = self.file_picker.as_mut() else {
            return AppAction::None;
        };
        let picker_action = match action {
            KeyAction::Insert(character @ ('"' | '\'' | '\\'))
                if character == '\\' || picker.query().is_empty() =>
            {
                self.input.insert_text(picker.query());
                self.input.insert_char(character);
                self.file_picker = None;
                self.reset_history_navigation();
                return AppAction::None;
            }
            _ => picker.handle_key(action),
        };
        match picker_action {
            PickerAction::None => AppAction::None,
            PickerAction::Search(query) => AppAction::SearchFiles(query),
            PickerAction::Select(insert) => {
                self.file_picker = None;
                AppAction::InsertFileMention(insert)
            }
            PickerAction::Cancel => {
                self.file_picker = None;
                AppAction::None
            }
        }
    }

    fn handle_command_picker_key(&mut self, action: KeyAction) -> AppAction {
        let Some(picker) = self.command_picker.as_mut() else {
            return AppAction::None;
        };
        if let KeyAction::Insert(separator @ (' ' | '/')) = action {
            self.input.insert_text(picker.query());
            self.input.insert_char(separator);
            self.command_picker = None;
            self.reset_history_navigation();
            return AppAction::None;
        }
        if action == KeyAction::Submit
            && matches!(
                picker.query(),
                "attachments" | "cd" | "context" | "dir" | "fork" | "permissions" | "workspace"
            )
        {
            self.input.insert_text(picker.query());
            self.command_picker = None;
            return self.submit_input();
        }
        let picker_action = picker.handle_key(action);
        match picker_action {
            PickerAction::None => AppAction::None,
            PickerAction::Search(query) => AppAction::SearchCommands(query),
            PickerAction::Select(insert) => {
                self.command_picker = None;
                AppAction::InsertCommand(insert)
            }
            PickerAction::Cancel => {
                self.command_picker = None;
                AppAction::None
            }
        }
    }

    fn handle_model_picker_key(&mut self, action: KeyAction) -> AppAction {
        let outcome = self
            .model_picker
            .as_mut()
            .map(|picker| picker.handle_key(action))
            .unwrap_or(ModelPickerAction::None);
        match outcome {
            ModelPickerAction::None => AppAction::None,
            ModelPickerAction::Select(model) => {
                self.model_picker = None;
                if model == ADD_MODEL_ENTRY {
                    AppAction::AddModel
                } else if model == ADD_PROVIDER_ENTRY {
                    AppAction::AddProvider
                } else {
                    AppAction::SwitchModel(model)
                }
            }
            ModelPickerAction::Cancel => {
                self.model_picker = None;
                AppAction::None
            }
        }
    }

    fn handle_session_picker_key(&mut self, action: KeyAction) -> AppAction {
        let outcome = self
            .session_picker
            .as_mut()
            .map(|picker| picker.handle_key(action))
            .unwrap_or(SessionPickerAction::None);
        match outcome {
            SessionPickerAction::None => AppAction::None,
            SessionPickerAction::Select(session_id) => {
                self.session_picker = None;
                AppAction::ResumeSession(session_id)
            }
            SessionPickerAction::Cancel => {
                self.session_picker = None;
                AppAction::None
            }
        }
    }

    fn submit_input(&mut self) -> AppAction {
        let text = self.input.text();
        let task = text.trim();
        if task.is_empty() {
            return AppAction::None;
        }
        let visible = task.to_owned();
        self.add_history(visible.clone());
        self.input.clear();
        self.reset_history_navigation();
        AppAction::Submit(self.paste_buffer.expand(&visible))
    }

    pub fn apply_builtin_command(&mut self, command: BuiltinCommand) -> AppAction {
        match command {
            BuiltinCommand::Help => {
                let width = self
                    .transcript_area
                    .map(|area| usize::from(area.width))
                    .unwrap_or(80);
                let text = command_view::format_help(
                    &self.submit_key.to_string(),
                    self.newline_shortcut(),
                    self.submit_key == SubmitKey::Enter,
                    width,
                );
                self.push_notice(text);
            }
            BuiltinCommand::Clear => {
                self.messages.clear();
                self.scroll = ScrollState::new();
            }
            BuiltinCommand::Exit => return AppAction::Quit,
            BuiltinCommand::Undo => self.push_notice(
                "Undo previews the newest checkpoint. Run /undo confirm to restore it.".into(),
            ),
            BuiltinCommand::UndoConfirm => self.push_notice(
                "Undo requires a checkpoint preview in the TUI.".into(),
            ),
            BuiltinCommand::Rewind(_) => self.push_notice(
                "Rewind syntax: /rewind <id, prefix, message, or index>, then /rewind <target> --confirm.".into(),
            ),
            BuiltinCommand::RewindConfirm(_) => self.push_notice(
                "Rewind requires a checkpoint preview in the TUI.".into(),
            ),
            BuiltinCommand::Unknown(command) => self.push_message(
                MessageRole::Error,
                format!("Unknown command: {command}. Use /help."),
            ),
        }
        AppAction::None
    }

    pub fn input_error(&mut self, message: String) {
        self.push_message(MessageRole::Error, message);
    }

    pub fn attachment_warning(&mut self, message: String) {
        self.push_notice(message);
    }

    pub fn open_model_picker(&mut self, models: Vec<nonius_core::ModelChoice>, current: &str) {
        if models.is_empty() {
            self.input_error("No models are configured.".into());
            return;
        }
        self.model_picker = Some(ModelPickerState::new(models, current));
    }

    pub fn open_permissions_picker(&mut self, current: DecisionMode) {
        let selected = DECISION_OPTIONS
            .iter()
            .position(|(mode, _, _)| *mode == current)
            .unwrap_or_default();
        self.permissions_picker = Some(dialogs::DialogState::new(DECISION_OPTIONS.len(), selected));
    }

    pub fn confirm_directory(&mut self, path: PathBuf) {
        let approval = PendingApproval {
            call_id: String::new(),
            tool: WORKSPACE_APPROVAL.into(),
            summary: format!("Open {path:?} as the active workspace? Nonius will load its project configuration and tools."),
            diff: None,
            hunks: None,
            selected: 2,
            scroll: 0,
        };
        self.directory_approval = Some((path, approval));
    }

    pub fn open_directory_picker(&mut self, listing: DirectoryListing, workspace: bool) {
        self.directory_picker = Some(DirectoryPicker::new(listing, workspace));
    }

    pub fn open_fork_picker(&mut self, points: Vec<nonius_core::ForkPoint>) {
        if points.is_empty() {
            self.push_notice("There are no saved messages to fork from.".into());
            return;
        }
        let picker = dialogs::DialogState::new(points.len(), 0);
        self.fork_picker = Some((points, picker));
    }

    pub fn open_session_picker(&mut self, sessions: Vec<nonius_core::SessionSummary>) {
        if sessions.is_empty() {
            self.push_notice("There are no saved sessions to resume.".into());
            return;
        }
        self.session_picker = Some(SessionPickerState::new(sessions));
    }

    fn handle_provider_dialog_key(&mut self, action: KeyAction) -> AppAction {
        let Some(dialog) = self.provider_dialog.as_mut() else {
            return AppAction::None;
        };
        let outcome = dialog.handle_key(action);
        match outcome {
            ProviderDialogAction::Cancel => {
                self.provider_dialog = None;
                AppAction::None
            }
            ProviderDialogAction::None => AppAction::None,
            other => AppAction::Provider(other),
        }
    }

    pub fn provider_dialog_active(&self) -> bool {
        self.provider_dialog.is_some()
    }

    pub fn provider_dialog_insert_text(&mut self, text: &str) {
        if let Some(dialog) = self.provider_dialog.as_mut() {
            dialog.insert_text(text);
        }
    }

    pub fn open_provider_list(&mut self, providers: Vec<ProviderChoice>) {
        self.model_picker = None;
        self.provider_dialog = Some(ProviderDialog::new_manage_providers(providers));
    }

    pub fn open_add_provider(&mut self) {
        self.model_picker = None;
        self.session_picker = None;
        self.provider_dialog = Some(ProviderDialog::new_add_provider());
    }

    pub fn open_add_model(&mut self, providers: Vec<ProviderChoice>) {
        self.model_picker = None;
        self.session_picker = None;
        self.provider_dialog = Some(ProviderDialog::new_add_model(providers));
    }

    pub fn provider_detection_started(&mut self) -> u64 {
        self.provider_request_id = self.provider_request_id.wrapping_add(1);
        self.provider_request_id
    }

    pub fn provider_task_finished(
        &mut self,
        request_id: u64,
        result: std::result::Result<Vec<DiscoveredModel>, String>,
    ) {
        if request_id != self.provider_request_id {
            return;
        }
        let Some(dialog) = self.provider_dialog.as_mut() else {
            return;
        };
        match result {
            Ok(models) => dialog.show_discovered_models(models),
            Err(message) => dialog.show_detection_error(message),
        }
    }

    pub fn provider_selected_metadata(&self) -> ModelMetadata {
        self.provider_dialog
            .as_ref()
            .map(ProviderDialog::selected_metadata)
            .unwrap_or_default()
    }

    pub fn provider_saved(&mut self, model: &str) {
        self.provider_dialog = None;
        self.push_notice(format!("Added model {model}."));
    }

    pub fn provider_save_failed(&mut self, message: String) {
        if let Some(dialog) = self.provider_dialog.as_mut() {
            dialog.save_failed(message);
        }
    }

    #[cfg(test)]
    pub fn close_provider_dialog(&mut self) {
        self.provider_dialog = None;
    }

    pub fn model_switched(&mut self, model: &str) {
        self.model_name = Some(model.to_owned());
        self.push_notice(format!("Switched to model {model}."));
    }

    fn handle_palette_key(&mut self, key: KeyEvent) -> AppAction {
        let Some(pal) = self.command_palette.as_mut() else {
            return AppAction::None;
        };
        match key.code {
            KeyCode::Esc => {
                self.command_palette = None;
            }
            KeyCode::Up => pal.move_up(),
            KeyCode::Down => pal.move_down(),
            KeyCode::Backspace => pal.backspace(),
            KeyCode::Enter => {
                let selected = pal.selected_item().cloned();
                self.command_palette = None;
                if let Some(item) = selected {
                    return match item.kind {
                        PaletteKind::Command => AppAction::Submit(item.payload),
                        PaletteKind::Session => AppAction::ResumeSession(item.payload),
                        PaletteKind::Action => match item.payload.as_str() {
                            "cycle_mode" => {
                                return match self.apply_mode_command("") {
                                    Ok(_) => AppAction::SetAgentMode(self.mode()),
                                    Err(err) => {
                                        self.input_error(err);
                                        AppAction::None
                                    }
                                };
                            }
                            "toggle_search" => {
                                self.search.open();
                                self.search.refresh(&self.transcript_lines);
                                AppAction::None
                            }
                            "clear" => {
                                self.messages.clear();
                                self.scroll = ScrollState::new();
                                AppAction::None
                            }
                            _ => AppAction::None,
                        },
                    };
                }
            }
            KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                pal.insert_char(ch);
            }
            _ => {}
        }
        AppAction::None
    }

    fn handle_search_key(&mut self, key: KeyEvent) -> AppAction {
        match key.code {
            KeyCode::Esc => self.search.close(),
            KeyCode::Enter if key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.search.prev_match();
            }
            KeyCode::Enter => {
                self.search.next_match();
            }
            KeyCode::Backspace => self.search.backspace(&self.transcript_lines),
            KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.search.insert_char(ch, &self.transcript_lines);
            }
            _ => {}
        }
        AppAction::None
    }

    pub fn session_resumed(&mut self, model: &str, messages: Vec<Message>) {
        self.model_name = Some(model.to_owned());
        self.messages.clear();
        self.tool_calls.clear();
        self.subagent_rows.clear();
        self.status.set_subagent_count(0);
        self.pending_approval = None;
        self.pending_attachments.clear();
        self.pasted_files.clear();
        self.attachment_picker = None;
        self.fork_picker = None;
        self.selection = None;
        self.selection_anchor = None;
        self.last_failed = false;
        self.busy = false;
        self.status.set_activity(Activity::Ready);
        self.load_history(messages);
        self.push_notice(format!("Resumed session using model {model}."));
    }

    pub fn workspace_switched(&mut self, path: &std::path::Path) {
        if let Some(prev) = self.workspace_root.as_ref() {
            self.drafts
                .save(prev.display().to_string(), self.input.text());
        }
        self.set_workspace_info(path, self.workspace_trusted);
        if let Some(restored) = self.drafts.take(&path.display().to_string()) {
            self.input.set_text(&restored);
        } else {
            self.input.clear();
        }
        self.messages.clear();
        self.tool_calls.clear();
        self.subagent_rows.clear();
        self.status.set_subagent_count(0);
        self.pending_approval = None;
        self.pending_question = None;
        self.pending_attachments.clear();
        self.pasted_files.clear();
        self.attachment_picker = None;
        self.selection = None;
        self.selection_anchor = None;
        self.last_failed = false;
        self.busy = false;
        self.status.set_activity(Activity::Ready);
        self.push_notice(format!("Workspace: {}", path.display()));
    }

    pub fn set_workspace_info(&mut self, root: &std::path::Path, trusted: bool) {
        self.workspace_root = Some(root.to_path_buf());
        self.git_branch = header::read_git_branch(root);
        self.workspace_trusted = trusted;
    }

    pub fn set_workspace_trusted(&mut self, trusted: bool) {
        self.workspace_trusted = trusted;
    }

    pub fn set_model_name(&mut self, model: impl Into<String>) {
        self.model_name = Some(model.into());
    }

    pub fn set_mode_label(&mut self, label: impl Into<String>) {
        self.mode_label = label.into();
    }

    pub fn set_agent_mode(&mut self, mode: nonius_core::AgentMode) {
        self.mode_label = match mode {
            nonius_core::AgentMode::Build => "Build",
            nonius_core::AgentMode::Plan => "Plan",
            nonius_core::AgentMode::PlanOnly => "Plan-only",
        }
        .to_owned();
    }

    pub fn mode(&self) -> nonius_core::AgentMode {
        if self.mode_label.eq_ignore_ascii_case("plan-only") {
            nonius_core::AgentMode::PlanOnly
        } else if self.mode_label.eq_ignore_ascii_case("plan") {
            nonius_core::AgentMode::Plan
        } else {
            nonius_core::AgentMode::Build
        }
    }

    pub fn apply_mode_command(&mut self, argument: &str) -> Result<String, String> {
        let trimmed = argument.trim();
        let next = if trimmed.is_empty() {
            if self.mode_label.eq_ignore_ascii_case("build") {
                "Plan"
            } else if self.mode_label.eq_ignore_ascii_case("plan") {
                "Plan-only"
            } else {
                "Build"
            }
        } else if trimmed.eq_ignore_ascii_case("build") {
            "Build"
        } else if trimmed.eq_ignore_ascii_case("plan") {
            "Plan"
        } else if trimmed.eq_ignore_ascii_case("plan-only") {
            "Plan-only"
        } else {
            return Err("Usage: /mode [build|plan|plan-only]".into());
        };
        let label = next.to_owned();
        self.set_mode_label(label.clone());
        self.push_notice(format!("Mode: {label}"));
        Ok(label)
    }

    pub fn apply_theme_command(&mut self, argument: &str) -> Result<String, String> {
        let trimmed = argument.trim();
        if trimmed.is_empty() {
            let names: Vec<&str> = crate::theme::ThemePreset::ALL
                .iter()
                .map(|preset| preset.name())
                .collect();
            let list = names.join(", ");
            self.push_notice(format!("Themes: {list}. Usage: /theme <name>"));
            return Ok(list);
        }
        let Some(preset) = crate::theme::ThemePreset::from_name(trimmed) else {
            return Err(
                "Unknown theme. Options: dark, light, catppuccin, gruvbox, tokyo-night".into(),
            );
        };
        self.theme = Theme::from_preset(preset);
        let name = preset.name().to_owned();
        self.push_notice(format!("Theme: {name}"));
        Ok(name)
    }

    pub fn open_mode_picker(&mut self) {
        self.choice_picker = Some(ChoicePickerState::mode_picker(&self.mode_label));
    }

    pub fn open_theme_picker(&mut self) {
        self.choice_picker = Some(ChoicePickerState::theme_picker());
    }

    pub fn open_export_picker(&mut self) {
        self.choice_picker = Some(ChoicePickerState::export_picker());
    }

    pub fn open_worktree_modal(&mut self) {
        self.worktree_modal = Some(WorktreeModalState::new(Vec::new()));
    }

    pub fn show_no_provider_popup(&mut self, config_path: impl Into<String>) {
        self.no_provider_popup = Some(config_path.into());
    }

    #[cfg(test)]
    pub fn has_no_provider_popup(&self) -> bool {
        self.no_provider_popup.is_some()
    }

    pub fn open_board_view(&mut self, tasks: Vec<nonius_core::Task>) {
        self.board_view = Some(BoardView::new(tasks));
    }

    pub fn refresh_board_view(&mut self, tasks: Vec<nonius_core::Task>) {
        if let Some(board) = self.board_view.as_mut() {
            board.set_tasks(tasks);
        }
    }

    pub fn open_code_review(&mut self, diff: &str) {
        if diff.trim().is_empty() {
            self.push_notice("No uncommitted changes to review.".into());
            return;
        }
        self.code_review = Some(ui_diff_view::CodeReviewState::parse_multi_file(diff));
    }

    pub fn open_onboarding_wizard(&mut self) {
        self.onboarding = Some(OnboardingState::new());
    }

    #[allow(dead_code)]
    pub fn open_session_modal(&mut self, entries: Vec<session_modal::SessionEntry>) {
        self.session_modal = Some(SessionModalState::new(entries));
    }

    #[allow(dead_code)]
    pub fn set_diagnostics(&mut self, card: Option<diagnostics::DiagnosticsCardState>) {
        self.diagnostics = card;
    }

    pub fn set_session_cost(&mut self, cost: Option<f64>) {
        self.status.set_cost_usd(cost);
    }

    pub fn set_mcp_count(&mut self, count: usize) {
        self.status.set_mcp_count(count);
    }

    fn load_history(&mut self, messages: Vec<Message>) {
        for message in messages {
            let content = flatten_blocks(&message.content);
            if content.trim().is_empty() {
                continue;
            }
            match message.role {
                Role::User => self.push_message(MessageRole::User, content),
                Role::Assistant => self.push_message(MessageRole::Assistant, content),
                Role::System => {
                    self.push_message(MessageRole::Notice, format!("System: {content}"))
                }
                Role::Tool => self.push_message(MessageRole::Notice, format!("Tool: {content}")),
            }
        }
    }

    pub fn char_before_cursor(&self) -> Option<char> {
        self.input.char_before_cursor()
    }

    pub fn insert_file_mention(&mut self, mention: &str) {
        if mentions::insert_file_mention(&mut self.input, mention) {
            self.reset_history_navigation();
        }
    }

    pub fn insert_command(&mut self, insert: &str) {
        if self.input.replace_previous_char_with(insert) {
            self.reset_history_navigation();
        }
    }

    pub fn insert_paste(&mut self, text: &str) {
        if let Some(picker) = self.command_picker.take() {
            self.input.insert_text(picker.query());
        }
        let text = if let Some(picker) = self.file_picker.take() {
            if picker.query().is_empty() {
                text.strip_prefix('@').unwrap_or(text)
            } else {
                self.input.insert_text(picker.query());
                text
            }
        } else {
            text
        };
        let display_text = self.paste_buffer.display_text(text);
        self.input.insert_text(&display_text);
        self.reset_history_navigation();
    }

    pub fn add_image_attachment(&mut self, data: Vec<u8>, model_supports_images: bool) {
        if !model_supports_images {
            self.push_notice(
                "The active model does not accept images; use a text description or switch models."
                    .into(),
            );
            return;
        }
        let index = self.pending_attachments.len() + 1;
        let attachment = Attachment::Image {
            mime: "image/png".into(),
            data,
        };
        let label = image_chip::label(index, &attachment);
        self.pending_attachments.push(Some(attachment));
        self.input.insert_text(&format!("{label} "));
        self.reset_history_navigation();
        self.show_toast(format!("{label} attached"), true);
    }

    pub fn add_pasted_files(&mut self, text: &str, paths: Vec<PathBuf>) {
        self.pasted_files.extend(paths);
        self.insert_paste(text);
    }

    pub fn take_pasted_files(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.pasted_files)
    }

    pub fn take_attachments(&mut self) -> Vec<Attachment> {
        std::mem::take(&mut self.pending_attachments)
            .into_iter()
            .flatten()
            .collect()
    }

    pub fn set_context_meter(&mut self, meter: nonius_core::ContextMeter) {
        self.context_meter = Some(meter);
        self.status.set_context_meter(Some(meter));
    }

    pub fn context_meter(&self) -> Option<nonius_core::ContextMeter> {
        self.context_meter
    }

    pub fn draft_attachments(&self) -> (usize, &[PathBuf]) {
        (
            self.pending_attachments.iter().flatten().count(),
            &self.pasted_files,
        )
    }

    pub fn draft_text(&self) -> String {
        self.paste_buffer.preview(&self.input.text())
    }

    pub fn replace_draft_text(&mut self, text: &str) {
        self.paste_buffer = PasteBuffer::default();
        self.input.set_text(text);
        self.reset_history_navigation();
    }

    pub fn remove_draft_image(&mut self, index: usize) {
        if let Some(attachment) = self
            .pending_attachments
            .get_mut(index)
            .and_then(Option::take)
        {
            let label = image_chip::label(index + 1, &attachment);
            let visible = self.input.text().replace(&label, "");
            self.input.set_text(&visible);
            self.reset_history_navigation();
        }
    }

    pub fn open_attachment_picker(&mut self, files: Vec<PathBuf>) {
        let selected = self
            .attachment_picker
            .as_ref()
            .map_or(0, |picker| picker.dialog.selected());
        let mut items: Vec<_> = files.into_iter().map(DraftAttachment::File).collect();
        items.extend(self.pending_attachments.iter().enumerate().filter_map(
            |(index, attachment)| attachment.as_ref().map(|_| DraftAttachment::Image(index)),
        ));
        self.attachment_picker = Some(AttachmentPicker {
            dialog: dialogs::DialogState::new(items.len(), selected),
            items,
        });
    }

    pub fn last_assistant_text(&self) -> Option<String> {
        self.messages
            .iter()
            .rev()
            .find(|message| matches!(message.role, MessageRole::Assistant))
            .map(|message| message.content.clone())
            .filter(|text| !text.trim().is_empty())
    }

    pub fn clipboard_result(&mut self, message: String, success: bool) {
        self.show_toast(message, success);
    }

    pub fn show_doctor_report(&mut self, checks: Vec<nonius_core::DoctorCheck>) {
        let entries: Vec<(String, String, String)> = checks
            .into_iter()
            .map(|check| (check.name, format!("{:?}", check.status), check.detail))
            .collect();
        self.push_notice(command_view::format_doctor_report(&entries));
    }

    fn add_history(&mut self, task: String) {
        if self.input_history.last() != Some(&task) {
            self.input_history.push(task);
            if self.input_history.len() > 100 {
                self.input_history.remove(0);
            }
        }
    }

    fn history_up(&mut self) -> bool {
        if self.input_history.is_empty() {
            return false;
        }
        let index = match self.history_index {
            Some(0) => return false,
            Some(index) => index - 1,
            None => {
                self.history_draft = Some(self.input.text());
                self.input_history.len() - 1
            }
        };
        self.history_index = Some(index);
        self.input.set_text(&self.input_history[index]);
        true
    }

    fn history_down(&mut self) -> bool {
        let Some(index) = self.history_index else {
            return false;
        };
        if index + 1 < self.input_history.len() {
            self.history_index = Some(index + 1);
            self.input.set_text(&self.input_history[index + 1]);
        } else {
            self.history_index = None;
            self.input
                .set_text(self.history_draft.take().as_deref().unwrap_or_default());
        }
        true
    }

    fn move_input_or_history_up(&mut self) -> AppAction {
        if !self.input.move_up() && !self.history_up() {
            self.scroll.scroll_up(3);
        }
        AppAction::None
    }

    fn move_input_or_history_down(&mut self) -> AppAction {
        if !self.input.move_down() && !self.history_down() {
            self.scroll.scroll_down(3);
        }
        AppAction::None
    }

    fn reset_history_navigation(&mut self) {
        self.history_index = None;
        self.history_draft = None;
    }

    pub fn set_file_results(&mut self, results: Vec<PickerItem>) {
        if let Some(picker) = self.file_picker.as_mut() {
            picker.set_results(results);
        }
    }

    pub fn set_file_search_pending(&mut self, pending: bool) {
        self.file_search_pending = pending;
    }

    pub fn set_command_results(&mut self, results: Vec<PickerItem>) {
        if let Some(picker) = self.command_picker.as_mut() {
            picker.set_results(results);
        }
    }

    pub fn file_picker_open(&self) -> bool {
        self.file_picker.is_some()
    }

    pub fn file_picker_query(&self) -> String {
        self.file_picker
            .as_ref()
            .map_or_else(String::new, |picker| picker.query().to_owned())
    }

    pub fn command_picker_open(&self) -> bool {
        self.command_picker.is_some()
    }

    pub fn command_picker_query(&self) -> String {
        self.command_picker
            .as_ref()
            .map_or_else(String::new, |picker| picker.query().to_owned())
    }

    pub fn mcp_start_requested(&self) -> bool {
        self.mcp_start_requested
    }

    pub fn mark_mcp_start_requested(&mut self) {
        self.mcp_start_requested = true;
    }

    pub fn file_search_failed(&mut self, error: String) {
        self.set_file_results(Vec::new());
        self.push_message(
            MessageRole::Error,
            format!("Could not search workspace files: {error}"),
        );
    }

    pub fn begin_turn(&mut self, task: String) {
        self.busy = true;
        self.status.set_activity(Activity::Running);
        self.messages.push(ChatMessage {
            role: MessageRole::User,
            content: task,
            detail: None,
            expanded: false,
        });
    }

    pub fn submission_failed(&mut self, error: String) {
        self.busy = false;
        self.status.set_activity(Activity::Failed);
        self.push_message(
            MessageRole::Error,
            format!("Could not submit task: {error}"),
        );
    }

    pub fn apply_event(&mut self, event: Event) {
        match event {
            Event::TurnStarted { .. } => self.status.set_activity(Activity::Running),
            Event::TextDelta { text, .. } => {
                if let Some(last) = self
                    .messages
                    .last_mut()
                    .filter(|message| matches!(message.role, MessageRole::Assistant))
                {
                    last.content.push_str(&text);
                } else {
                    self.messages.push(ChatMessage {
                        role: MessageRole::Assistant,
                        content: text,
                        detail: None,
                        expanded: false,
                    });
                }
            }
            Event::SubagentProgress {
                id,
                description,
                state,
                ..
            } => {
                let content = format!("{description} · {state}");
                if let Some(row) = self
                    .subagent_rows
                    .get(&id)
                    .and_then(|index| self.messages.get_mut(*index))
                {
                    row.content = content;
                } else {
                    self.subagent_rows.insert(id.clone(), self.messages.len());
                    self.messages.push(ChatMessage {
                        role: MessageRole::Activity,
                        content,
                        detail: None,
                        expanded: false,
                    });
                }
                use nonius_protocol::event::SubagentState;
                if matches!(
                    state,
                    SubagentState::Completed | SubagentState::Failed | SubagentState::Cancelled
                ) {
                    self.subagent_rows.remove(&id);
                }
                self.status.set_subagent_count(self.subagent_rows.len());
            }
            Event::ToolCallBegin { call_id, name, .. } => {
                let message = self.messages.len();
                self.messages.push(ChatMessage {
                    role: MessageRole::Activity,
                    content: format!("Running tool: {name}…"),
                    detail: None,
                    expanded: true,
                });
                self.tool_calls.insert(call_id, message);
            }
            Event::ToolCallEnd { call_id, ok, .. } => {
                let message_index = self.tool_calls.remove(&call_id);
                if let Some(message) = message_index.and_then(|index| self.messages.get_mut(index))
                {
                    let name = message
                        .content
                        .strip_prefix("Running tool: ")
                        .unwrap_or("tool")
                        .trim_end_matches('…')
                        .to_owned();
                    message.content =
                        format!("{name} · {}", if ok { "completed" } else { "failed" });
                }
            }
            Event::ApprovalRequested {
                call_id,
                tool,
                summary,
                diff,
            } => {
                self.pending_approval = Some(PendingApproval {
                    call_id,
                    tool: tool.clone(),
                    summary: summary.clone(),
                    hunks: diff.as_deref().and_then(crate::diff_view::HunkReview::new),
                    diff,
                    selected: 2,
                    scroll: 0,
                });
                self.status.set_activity(Activity::WaitingForApproval);
                self.push_notice(format!("Approval requested for {tool}: {summary}"));
            }
            Event::QuestionRequested {
                call_id,
                question,
                options,
                allow_custom,
            } => {
                self.pending_question = Some(PendingQuestion {
                    call_id,
                    question,
                    options,
                    selected: 0,
                    custom: allow_custom.then(String::new),
                });
                self.status.set_activity(Activity::WaitingForApproval);
            }
            Event::ToolOutput {
                call_id,
                text,
                truncated,
                ..
            } => {
                let text = if truncated {
                    format!("{text}\n[output truncated]")
                } else {
                    text
                };
                if let Some(message) = self
                    .tool_calls
                    .get(&call_id)
                    .and_then(|index| self.messages.get_mut(*index))
                {
                    message.detail = Some(if text.is_empty() {
                        "(no output)".into()
                    } else {
                        text
                    });
                } else {
                    self.push_notice(text);
                }
            }
            Event::McpStartFinished { .. } => {}
            Event::Compacted { before, after } => {
                if before == after {
                    self.push_notice(format!("History is already compact ({before} messages)."));
                } else {
                    self.push_notice(format!(
                        "Compacted history from {before} to {after} messages."
                    ));
                }
            }
            Event::Usage { usage, .. } => self.status.add_usage(&usage),
            Event::ProviderFallback {
                from_model,
                to_model,
                provider,
                ..
            } => {
                self.status.set_fallback_model(Some(to_model.clone()));
                self.push_notice(format!(
                    "Model {from_model} unavailable, using fallback {to_model} ({provider})."
                ));
            }
            Event::Error { message } => {
                self.last_failed = true;
                self.status.set_activity(Activity::Failed);
                self.push_message(MessageRole::Error, format!("Error: {message}"));
            }
            Event::TurnFinished { reason, .. } => {
                self.busy = false;
                self.pending_approval = None;
                self.pending_question = None;
                let activity = match reason {
                    FinishReason::Completed => {
                        self.last_failed = false;
                        Activity::Completed
                    }
                    FinishReason::Interrupted => {
                        self.last_failed = false;
                        Activity::Interrupted
                    }
                    FinishReason::Failed => {
                        self.last_failed = true;
                        Activity::Failed
                    }
                };
                self.status.set_activity(activity);
            }
            Event::ShutdownComplete => self.should_quit = true,
        }
    }

    pub fn tick(&mut self) {
        if self.busy {
            self.spinner.tick();
        }
        if self
            .toast
            .as_ref()
            .is_some_and(|(_, _, created)| created.elapsed() >= Duration::from_secs(3))
        {
            self.toast = None;
        }
    }

    pub fn should_quit(&self) -> bool {
        self.should_quit
    }

    pub fn set_trust_prompt(&mut self, prompt: TrustPrompt) {
        self.trust_prompt = Some(prompt);
    }

    pub fn trust_prompt_active(&self) -> bool {
        self.trust_prompt.as_ref().is_some_and(|p| p.active)
    }

    pub fn set_should_quit(&mut self) {
        self.should_quit = true;
    }

    pub fn render(&mut self, frame: &mut Frame) {
        let picker_height = self
            .file_picker
            .as_ref()
            .or(self.command_picker.as_ref())
            .map(|picker| {
                picker.results().len().clamp(1, 5) as u16
                    + 3
                    + u16::from(self.file_picker.is_some() && self.file_search_pending)
            })
            .unwrap_or(0);
        let input_height = if self.pending_approval.is_some()
            || self.directory_approval.is_some()
            || self.pending_question.is_some()
            || self.busy
        {
            3
        } else {
            self.input.line_count().min(5) as u16 + 2
        };
        let subagent_entries: Vec<SubagentEntry> = self
            .subagent_rows
            .keys()
            .map(|id| SubagentEntry {
                id: id.clone(),
                name: id.clone(),
                status: SubagentStatus::Running,
                elapsed_secs: 0,
            })
            .collect();
        let subagent_height = subagent_panel::panel_height(&subagent_entries);
        let diag_height = u16::from(self.diagnostics.is_some());
        let search_height = u16::from(self.search.active);
        let areas = Layout::default()
            .direction(Direction::Vertical)
            .constraints(vec![
                Constraint::Length(1),
                Constraint::Min(1),
                Constraint::Length(subagent_height),
                Constraint::Length(diag_height),
                Constraint::Length(search_height),
                Constraint::Length(picker_height),
                Constraint::Length(input_height),
                Constraint::Length(1),
            ])
            .split(frame.area());
        let theme = if compat::is_no_color() {
            compat::strip_theme_colors(self.theme)
        } else {
            self.theme
        };

        let header_info = HeaderInfo {
            workspace_name: self
                .workspace_root
                .as_deref()
                .map(header::workspace_display_name)
                .unwrap_or_else(|| ".".into()),
            git_branch: self.git_branch.clone(),
            mode_label: self.mode_label.clone(),
            model_name: self.model_name.clone(),
            trusted: self.workspace_trusted,
        };
        header::render_header(frame, areas[0], &header_info, &theme);

        let modal_open = self.model_picker.is_some()
            || self.directory_picker.is_some()
            || self.fork_picker.is_some()
            || self.session_picker.is_some()
            || self.attachment_picker.is_some()
            || self.permissions_picker.is_some()
            || self.provider_dialog.is_some()
            || self.trust_prompt_active();
        let approval_active = self.pending_approval.is_some() || self.directory_approval.is_some();
        let conversation_tone = if self.last_failed {
            BorderTone::Error
        } else if !self.workspace_trusted {
            BorderTone::Plan
        } else if !self.busy && !modal_open && !approval_active && !self.messages.is_empty() {
            BorderTone::Ready
        } else {
            BorderTone::Unfocused
        };
        let composer_tone = if approval_active {
            BorderTone::Error
        } else if self.trust_prompt_active() || !self.mode_label.eq_ignore_ascii_case("Build") {
            BorderTone::Plan
        } else if self.last_failed {
            BorderTone::Error
        } else if self.busy || modal_open || self.pending_question.is_some() {
            BorderTone::Unfocused
        } else {
            BorderTone::Focused
        };

        let (transcript, activity_lines) = self.transcript(&theme);
        self.activity_lines = activity_lines;
        let transcript_block = composer::conversation_block(conversation_tone, &theme);
        let transcript_inner = transcript_block.inner(areas[1]);
        if self.messages.is_empty() {
            frame.render_widget(transcript_block, areas[1]);
            welcome::render_welcome(
                frame,
                transcript_inner,
                self.workspace_root.as_deref(),
                &theme,
            );
            self.scroll.update_bounds(0, transcript_inner.height);
            self.transcript_area = Some(transcript_inner);
            self.transcript_lines = Vec::new();
            self.clickable_regions.clear();
            self.transcript_map = Some(ScreenMap::new(&[], usize::from(transcript_inner.width)));
            self.transcript_scroll = 0;
        } else {
            let transcript_lines = transcript
                .lines
                .iter()
                .map(|line| {
                    line.spans
                        .iter()
                        .map(|span| span.content.as_ref())
                        .collect::<String>()
                })
                .collect::<Vec<_>>();
            let scroll_start = usize::from(self.scroll.offset()).saturating_sub(20);
            let scroll_end =
                (usize::from(self.scroll.offset()) + usize::from(transcript_inner.height) + 20)
                    .min(transcript_lines.len());
            let mut regions = if scroll_start < scroll_end {
                links::extract_regions_from_lines(&transcript_lines[scroll_start..scroll_end])
            } else {
                Vec::new()
            };
            for region in &mut regions {
                region.line += scroll_start;
            }
            self.clickable_regions = regions;
            let transcript_map =
                ScreenMap::new(&transcript_lines, usize::from(transcript_inner.width));
            self.scroll
                .update_bounds(transcript_map.row_count(), transcript_inner.height);
            self.transcript_area = Some(transcript_inner);
            self.transcript_lines = transcript_lines;
            self.transcript_map = Some(transcript_map);
            self.transcript_scroll = usize::from(self.scroll.offset());
            let transcript = self.highlight_selection(transcript);
            let transcript = if self.search.active {
                search::highlight_matches(transcript, &self.search)
            } else {
                transcript
            };
            frame.render_widget(
                Paragraph::new(transcript)
                    .block(transcript_block)
                    .wrap(Wrap { trim: false })
                    .scroll((self.scroll.offset(), 0)),
                areas[1],
            );
            scroll_indicator::render_scrollbar_percent(
                frame,
                areas[1],
                usize::from(self.scroll.offset()),
                self.transcript_lines.len(),
                usize::from(transcript_inner.height),
                &theme,
            );
            let at_bottom = usize::from(self.scroll.offset())
                + usize::from(transcript_inner.height)
                >= self.transcript_lines.len();
            scroll_indicator::render_new_messages_pill(
                frame,
                areas[1],
                !at_bottom && self.busy,
                &theme,
            );
        }

        subagent_panel::render_subagent_panel(
            frame,
            areas[2],
            &subagent_entries,
            self.spinner.frame(),
            &theme,
        );
        if let Some(card) = &self.diagnostics {
            if let Some(first) = card.render_lines(&theme).into_iter().next() {
                frame.render_widget(first, areas[3]);
            }
        }
        if self.search.active {
            search::render_search_bar(frame, areas[4], &self.search, &theme);
        }
        if let Some(picker) = &self.file_picker {
            self.render_file_picker(frame, areas[5], picker, &theme);
        } else if let Some(picker) = &self.command_picker {
            self.render_command_picker(frame, areas[5], picker, &theme);
        }
        let input_block = composer::composer_block(composer_tone, &theme);
        let input_inner = input_block.inner(areas[6]);
        let input_scroll =
            self.input
                .cursor_row()
                .saturating_sub(input_inner.height.saturating_sub(1) as usize) as u16;
        let input_text = if self.pending_question.is_some() {
            Text::from("Use ↑↓ and Enter to answer, or Esc to cancel.")
        } else if approval_active {
            Text::from(Line::from(Span::styled(
                "↑↓ select · Enter confirm · Esc deny",
                theme.muted,
            )))
        } else if self.busy {
            Text::from(Line::from(Span::styled("Working…", theme.muted)))
        } else {
            self.render_input(&theme)
        };
        composer::render_composer_frame(
            frame,
            areas[6],
            input_text,
            input_scroll,
            composer_tone,
            &theme,
        );
        self.status
            .set_trust_modal_active(self.trust_prompt_active());
        let status = self
            .status
            .line_for_width(usize::from(areas[7].width), &theme, &self.spinner);
        frame.render_widget(status, areas[7]);

        if let Some(approval) = self.pending_approval.as_mut().or_else(|| {
            self.directory_approval
                .as_mut()
                .map(|(_, approval)| approval)
        }) {
            dialogs::render_approval(
                frame,
                frame.area(),
                &approval.tool,
                &approval.summary,
                approval.diff.as_deref(),
                approval.hunks.as_ref(),
                approval.selected,
                &mut approval.scroll,
                &theme,
            );
        }
        if let Some(question) = &self.pending_question {
            let mut items = question.options.clone();
            if let Some(custom) = &question.custom {
                items.push(format!("Other: {custom}"));
            }
            dialogs::render_list(
                frame,
                frame.area(),
                &question.question,
                "↑↓ select · type custom answer · Enter confirm · Esc cancel",
                &items,
                question.selected,
                &theme,
            );
        }
        if let Some(picker) = &self.model_picker {
            let visible = picker.visible_models();
            let hint = if picker.query().is_empty() {
                "Type to filter · ↑↓ select · Enter switch · Esc cancel".to_owned()
            } else {
                format!(
                    "Filter: {} · :image :pdf :tools :ctx>=N · ↑↓ select · Enter switch",
                    picker.query()
                )
            };
            dialogs::render_list(
                frame,
                frame.area(),
                "Model",
                &hint,
                &visible,
                picker.selected(),
                &theme,
            );
        }
        if let Some(picker) = self
            .directory_picker
            .as_ref()
            .filter(|_| self.pending_approval.is_none() && self.pending_question.is_none())
        {
            dialogs::render_list(
                frame,
                frame.area(),
                &picker.title(),
                &picker.hint(),
                &picker.labels(),
                picker.selected(),
                &theme,
            );
        }
        if let Some((points, picker)) = &self.fork_picker {
            let labels = points
                .iter()
                .map(|point| point.label.clone())
                .collect::<Vec<_>>();
            dialogs::render_list(
                frame,
                frame.area(),
                "Fork after message",
                "↑↓ choose message · Enter fork · Esc close",
                &labels,
                picker.selected(),
                &theme,
            );
        }
        if let Some(picker) = &self.session_picker {
            let labels = picker.labels();
            let hint = if picker.query().is_empty() {
                "Type to filter · ↑↓ select · Enter resume · Esc cancel".to_owned()
            } else {
                format!(
                    "Filter: {} · ↑↓ select · Enter resume · Esc cancel",
                    picker.query()
                )
            };
            dialogs::render_list(
                frame,
                frame.area(),
                "Sessions",
                &hint,
                &labels,
                picker.selected(),
                &theme,
            );
        }
        if let Some(picker) = self
            .attachment_picker
            .as_ref()
            .filter(|_| self.pending_approval.is_none() && self.pending_question.is_none())
        {
            let items: Vec<_> = picker
                .items
                .iter()
                .map(|item| match item {
                    DraftAttachment::File(path) => path.display().to_string(),
                    DraftAttachment::Image(index) => format!("[Image #{}]", index + 1),
                })
                .collect();
            dialogs::render_list(
                frame,
                frame.area(),
                "Draft attachments",
                "↑↓ select · Delete remove · Enter/Esc close",
                &items,
                picker.dialog.selected(),
                &theme,
            );
        }
        if let Some(picker) = self
            .permissions_picker
            .as_ref()
            .filter(|_| self.pending_approval.is_none() && self.pending_question.is_none())
        {
            let options = DECISION_OPTIONS.map(|(_, name, detail)| format!("{name} · {detail}"));
            dialogs::render_list(
                frame,
                frame.area(),
                "Session permissions",
                "↑↓ select · Enter apply · Esc cancel",
                &options,
                picker.selected(),
                &theme,
            );
        }
        if let Some(dialog) = &self.provider_dialog {
            dialog.render(frame, frame.area(), &theme);
        }
        if let Some(pal) = &self.command_palette {
            palette::render_palette(frame, frame.area(), pal, &theme);
        }
        if let Some(picker) = &self.choice_picker {
            choice_picker::render_choice_picker(frame, frame.area(), picker, &theme);
        }
        if let Some(modal) = &self.worktree_modal {
            worktree_modal::render_worktree_modal(frame, frame.area(), modal, &theme);
        }
        if let Some(board) = &self.board_view {
            board.render(frame, frame.area(), &theme);
        }
        if let Some(review) = &self.code_review {
            let area = frame.area();
            frame.render_widget(ratatui::widgets::Clear, area);
            let title = if let Some(draft) = &self.code_review_comment {
                format!(" Inline Comment (Enter save, Esc cancel): {draft} ")
            } else {
                format!(
                    " Uncommitted /diff [{}/{}] {} ({} notes) — Tab file, j/k hunk, Space toggle, c comment, a/d all, x fix req, Esc close ",
                    review.active_file + 1,
                    review.file_count().max(1),
                    review.active_file_name().unwrap_or("patch"),
                    review.comments.len()
                )
            };
            let block = ratatui::widgets::Block::default()
                .borders(ratatui::widgets::Borders::ALL)
                .title(title)
                .border_style(theme.border_focused);
            let (lines, scroll_y) = review
                .files
                .get(review.active_file)
                .map(|(_, d)| {
                    let lines = ui_diff_view::render_inline_diff(d, &theme);
                    let target_row: usize = d.file_headers.len()
                        + d.hunks
                            .iter()
                            .take(d.selected)
                            .map(|h| h.lines.len() + 1)
                            .sum::<usize>();
                    let view_h = area.height.saturating_sub(2) as usize;
                    let scroll = target_row.saturating_sub(view_h / 3) as u16;
                    (lines, scroll)
                })
                .unwrap_or_default();
            frame.render_widget(
                Paragraph::new(lines).block(block).scroll((scroll_y, 0)),
                area,
            );
        }
        if let Some(modal) = &self.session_modal {
            session_modal::render_session_modal(frame, frame.area(), modal, &theme);
        }
        if let Some(wizard) = &self.onboarding {
            onboarding::render_onboarding(frame, frame.area(), wizard, &theme);
        }
        if let Some(prompt) = self.trust_prompt.as_ref().filter(|p| p.active) {
            prompt.render_trust_prompt(frame);
        }
        if let Some(config_path) = &self.no_provider_popup {
            let area = frame.area();
            let popup_w = area.width.saturating_sub(8).clamp(32, 68);
            let popup_h = area.height.saturating_sub(4).clamp(7, 11);
            let popup = ratatui::layout::Rect {
                x: area.x + area.width.saturating_sub(popup_w) / 2,
                y: area.y + area.height.saturating_sub(popup_h) / 2,
                width: popup_w,
                height: popup_h,
            };
            frame.render_widget(ratatui::widgets::Clear, popup);
            let block = ratatui::widgets::Block::default()
                .borders(ratatui::widgets::Borders::ALL)
                .title(" No Provider / Model Configured ")
                .border_style(theme.border_focused);
            let body = vec![
                Line::from("No provider or model is configured yet."),
                Line::from(""),
                Line::from("Run `nonius provider add`, type `/init`,"),
                Line::from(format!("or edit {config_path}")),
                Line::from(""),
                Line::from(Span::styled("[x / Esc / Enter / q] Dismiss", theme.muted)),
            ];
            frame.render_widget(
                Paragraph::new(body)
                    .block(block)
                    .alignment(ratatui::layout::Alignment::Center),
                popup,
            );
        }
        if let Some((message, success, _)) = &self.toast {
            let area = frame.area();
            let width = (message.chars().count() as u16 + 4).min(area.width.saturating_sub(2));
            if width > 0 && area.height >= 3 {
                let toast_area = Rect {
                    x: area.x + (area.width - width) / 2,
                    y: area.y + area.height - 3,
                    width,
                    height: 1,
                };
                frame.render_widget(Clear, toast_area);
                frame.render_widget(
                    Paragraph::new(format!(" {message} ")).style(
                        Style::default().fg(Color::White).bg(if *success {
                            Color::DarkGray
                        } else {
                            Color::Red
                        }),
                    ),
                    toast_area,
                );
            }
        }
    }

    fn render_input(&self, theme: &Theme) -> Text<'static> {
        let mut lines = Vec::with_capacity(self.input.line_count());
        for row in 0..self.input.line_count() {
            let line = self.input.line(row).unwrap_or_default();
            let prefix = if row == 0 { "› " } else { "  " };
            if row == self.input.cursor_row() {
                let offset = line
                    .char_indices()
                    .nth(self.input.cursor_col())
                    .map_or(line.len(), |(offset, _)| offset);
                lines.push(Line::from(vec![
                    Span::styled(prefix, theme.title),
                    Span::styled(line[..offset].to_owned(), theme.assistant),
                    Span::styled("▌", theme.cursor),
                    Span::styled(line[offset..].to_owned(), theme.assistant),
                ]));
            } else {
                lines.push(Line::from(vec![
                    Span::styled(prefix, theme.title),
                    Span::styled(line.to_owned(), theme.assistant),
                ]));
            }
        }
        Text::from(lines)
    }

    fn highlight_selection(&self, mut text: Text<'static>) -> Text<'static> {
        let Some(selection) = self.selection else {
            return text;
        };
        let (start, end) = if (selection.anchor.line, selection.anchor.column)
            <= (selection.focus.line, selection.focus.column)
        {
            (selection.anchor, selection.focus)
        } else {
            (selection.focus, selection.anchor)
        };
        let highlight = Style::default().fg(Color::White).bg(Color::Blue);
        for (line_index, line) in text.lines.iter_mut().enumerate() {
            let (selected_start, selected_end) = if line_index < start.line || line_index > end.line
            {
                continue;
            } else if start.line == end.line {
                (start.column, end.column.saturating_add(1))
            } else if line_index == start.line {
                (start.column, usize::MAX)
            } else if line_index == end.line {
                (0, end.column.saturating_add(1))
            } else {
                (0, usize::MAX)
            };
            let mut column = 0;
            let mut spans = Vec::new();
            for span in std::mem::take(&mut line.spans) {
                let base_style = span.style;
                let mut active_style = None;
                let mut chunk = String::new();
                for character in span.content.chars() {
                    let style = if (selected_start..selected_end).contains(&column) {
                        highlight
                    } else {
                        base_style
                    };
                    if let Some(active) = active_style {
                        if active != style {
                            spans.push(Span::styled(std::mem::take(&mut chunk), active));
                        }
                    }
                    active_style = Some(style);
                    chunk.push(character);
                    column += 1;
                }
                if let Some(style) = active_style {
                    spans.push(Span::styled(chunk, style));
                }
            }
            line.spans = spans;
        }
        text
    }

    fn render_file_picker(
        &self,
        frame: &mut Frame,
        area: ratatui::layout::Rect,
        picker: &FilePickerState,
        theme: &Theme,
    ) {
        let mut items: Vec<String> = picker
            .results()
            .iter()
            .map(|item| item.label.clone())
            .collect();
        if self.file_search_pending {
            items.insert(0, "Searching workspace files…".into());
        }
        let preview = if area.width >= crate::ui::file_picker::PREVIEW_MIN_WIDTH {
            let root = self.workspace_root.as_deref();
            let selected = items.get(picker.selected());
            match (root, selected) {
                (Some(root), Some(rel)) => {
                    crate::ui::file_picker::load_safe_preview(&root.join(rel), 12)
                }
                _ => None,
            }
        } else {
            None
        };
        crate::ui::file_picker::render_file_picker_with_preview(
            frame,
            area,
            picker.query(),
            &items,
            picker.selected(),
            preview.as_deref(),
            theme,
        );
    }

    fn render_command_picker(
        &self,
        frame: &mut Frame,
        area: ratatui::layout::Rect,
        picker: &FilePickerState,
        theme: &Theme,
    ) {
        let mut lines = vec![Line::from(vec![
            Span::styled(format!("/{} ", picker.query()), theme.notice),
            Span::styled("↑↓ select · Enter insert · Esc cancel", theme.muted),
        ])];
        if picker.results().is_empty() {
            lines.push(Line::from(Span::styled(
                "No matching commands, tools, or skills.",
                theme.muted,
            )));
        } else {
            let start = picker.selected().saturating_sub(4);
            for (index, item) in picker.results().iter().enumerate().skip(start).take(5) {
                let style = if index == picker.selected() {
                    theme.user
                } else {
                    theme.assistant
                };
                let mut spans = vec![Span::styled(item.label.clone(), style)];
                if !item.detail.is_empty() {
                    spans.push(Span::styled(format!("  {}", item.detail), theme.muted));
                }
                if !item.hint.is_empty() {
                    spans.push(Span::styled(format!("  {}", item.hint), theme.muted));
                }
                lines.push(Line::from(spans));
            }
        }
        frame.render_widget(
            Paragraph::new(Text::from(lines)).block(composer::picker_block("Commands", theme)),
            area,
        );
    }

    fn transcript(&self, theme: &Theme) -> (Text<'static>, HashMap<usize, usize>) {
        let mut lines = Vec::new();
        let mut activity_lines = HashMap::new();
        for (index, message) in self.messages.iter().enumerate() {
            if matches!(message.role, MessageRole::Activity) {
                activity_lines.insert(lines.len(), index);
                let detail = message.detail.as_deref().unwrap_or("Tool is running…");
                let status = if message.content.contains("failed")
                    || message.content.contains("error")
                {
                    ToolStatus::Err
                } else if message.content.contains("running") || message.content.ends_with('…') {
                    ToolStatus::Running
                } else {
                    ToolStatus::Ok
                };
                let mut card = ToolCardState::new(&message.content, "", status, detail);
                card.expanded = message.expanded;
                if message.expanded && detail.contains("@@ -") {
                    lines.push(card.summary_line(theme));
                    let diff_state = ui_diff_view::InlineDiffState::parse(detail);
                    lines.extend(ui_diff_view::render_inline_diff(&diff_state, theme));
                } else {
                    lines.extend(card.render_lines(theme, 20));
                }
                continue;
            }
            if !lines.is_empty() {
                lines.push(Line::default());
            }
            if matches!(message.role, MessageRole::Notice) {
                activity_lines.insert(lines.len(), index);
                let marker = if message.expanded { "▾" } else { "▸" };
                let first_line = message.content.lines().next().unwrap_or_default().trim();
                let is_multiline = message.content.lines().count() > 1 || first_line.len() > 80;
                if !message.expanded && is_multiline {
                    let preview: String = first_line.chars().take(77).collect();
                    let suffix = if first_line.chars().count() > 77 {
                        "…"
                    } else {
                        " (click to expand)"
                    };
                    lines.push(Line::from(Span::styled(
                        format!("{marker} Info  {preview}{suffix}"),
                        theme.muted,
                    )));
                } else {
                    let mut body =
                        render_markdown(&message.content, theme.muted, theme).into_iter();
                    let mut head = vec![Span::styled(format!("{marker} Info  "), theme.muted)];
                    if let Some(line) = body.next() {
                        head.extend(line.spans);
                    }
                    lines.push(Line::from(head));
                    lines.extend(body);
                }
                continue;
            }
            let (label, body_style): (&str, Style) = match message.role {
                MessageRole::User => ("You", theme.assistant),
                MessageRole::Assistant => ("Nonius", theme.assistant),
                MessageRole::Notice => unreachable!("notice messages rendered above"),
                MessageRole::Activity => unreachable!("activity messages rendered above"),
                MessageRole::Error => ("Error", theme.error),
            };
            let mut body = render_markdown(&message.content, body_style, theme).into_iter();
            let mut first_line = vec![
                markdown::status_badge(label, theme),
                Span::styled("  ", theme.muted),
            ];
            if let Some(line) = body.next() {
                first_line.extend(line.spans);
            }
            lines.push(Line::from(first_line));
            lines.extend(body);
        }

        (Text::from(lines), activity_lines)
    }

    fn newline_shortcut(&self) -> &'static str {
        match self.submit_key {
            SubmitKey::Enter => "Shift+Enter",
            _ => "Enter",
        }
    }

    pub(crate) fn push_notice(&mut self, content: String) {
        self.push_message(MessageRole::Notice, content);
    }

    fn show_toast(&mut self, message: String, success: bool) {
        self.toast = Some((message, success, Instant::now()));
    }

    #[cfg(test)]
    fn transcript_contains(&self, needle: &str) -> bool {
        self.messages
            .iter()
            .any(|message| message.content.contains(needle))
    }

    fn push_message(&mut self, role: MessageRole, content: String) {
        self.messages.push(ChatMessage {
            role,
            content,
            detail: None,
            expanded: false,
        });
    }
}

fn flatten_blocks(blocks: &[ContentBlock]) -> String {
    blocks
        .iter()
        .map(|block| match block {
            ContentBlock::Text { text } => text.clone(),
            ContentBlock::Image { mime, .. } => format!("[image: {mime}]"),
            ContentBlock::Document { filename, .. } => format!("[document: {filename}]"),
            ContentBlock::ToolUse { name, .. } => format!("[tool call: {name}]"),
            ContentBlock::ToolResult {
                content, is_error, ..
            } => {
                let label = if *is_error {
                    "[tool error]"
                } else {
                    "[tool result]"
                };
                format!("{label} {content}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn approval_for_choice(choice: usize, repeat: Approval) -> Approval {
    match choice {
        0 => Approval::Allow,
        1 => repeat,
        _ => Approval::Deny,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use nonius_protocol::event::TokenUsage;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn invocable(
        name: &str,
        description: &str,
        hint: Option<&str>,
        kind: InvocableKind,
    ) -> Invocable {
        Invocable {
            name: name.into(),
            description: description.into(),
            argument_hint: hint.map(str::to_owned),
            kind,
        }
    }

    #[test]
    fn command_items_filter_and_keep_detail_and_hint() {
        let items = command_items(
            vec![invocable(
                "read",
                "Read a file",
                Some("<path>"),
                InvocableKind::Tool,
            )],
            "read",
        );
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].detail, "Read a file");
        assert_eq!(items[0].hint, "<path>");
        assert_eq!(items[0].insert, "/read ");
    }

    #[test]
    fn tui_command_beats_tool_but_custom_wins() {
        assert_eq!(tui_command_name("/model", &[]), Some("model"));
        for name in ["mcp", "plugins", "tools", "skills", "commands", "memory"] {
            assert_eq!(tui_command_name(&format!("/{name}"), &[]), Some(name));
        }
        assert_eq!(tui_command_name("/model gpt-5", &[]), Some("model"));
        assert_eq!(tui_command_name("/model gpt-5", &["model".into()]), None);
        assert_eq!(tui_command_name("/read Cargo.toml", &[]), None);
        assert_eq!(tui_command_name("model", &[]), None);
    }

    #[test]
    fn file_items_append_skills_with_skill_insert() {
        let items = file_items(
            vec!["src/main.rs".into()],
            vec![invocable("pdf", "PDFs", None, InvocableKind::Skill)],
        );
        assert_eq!(items[0].insert, "@src/main.rs ");
        assert_eq!(items[1].label, "skill:pdf");
        assert_eq!(items[1].insert, "@skill:pdf ");
    }

    #[test]
    fn file_picker_shows_search_progress_then_files() {
        let mut app = App::new();
        app.handle_key_with_picker_trigger(key(KeyCode::Char('@')), PickerTrigger::File);
        app.set_file_search_pending(true);
        app.set_file_results(file_items(
            Vec::new(),
            vec![invocable("pdf", "PDFs", None, InvocableKind::Skill)],
        ));
        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        let screen = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(screen.contains("Searching workspace files"));

        app.set_file_search_pending(false);
        app.set_file_results(file_items(vec!["Cargo.toml".into()], Vec::new()));
        terminal.draw(|frame| app.render(frame)).unwrap();
        let screen = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(screen.contains("Cargo.toml"));
        assert!(!screen.contains("Searching workspace files"));
    }

    #[test]
    fn tool_output_is_shown_as_notice() {
        let mut app = App::new();
        app.apply_event(Event::ToolOutput {
            turn_id: 1,
            call_id: "direct-1".into(),
            text: "hello".into(),
            truncated: true,
        });
        assert!(app.transcript_contains("hello"));
        assert!(app.transcript_contains("[output truncated]"));
    }

    #[test]
    fn subagent_progress_updates_each_row_in_place() {
        use nonius_protocol::event::SubagentState;
        let mut app = App::new();
        for (id, state) in [
            ("first", SubagentState::Running),
            ("second", SubagentState::Running),
            (
                "first",
                SubagentState::Tool {
                    name: "grep".into(),
                },
            ),
            ("second", SubagentState::Completed),
            ("first", SubagentState::Cancelled),
        ] {
            app.apply_event(Event::SubagentProgress {
                turn_id: 1,
                id: id.into(),
                description: id.into(),
                state,
            });
        }
        assert_eq!(app.messages.len(), 2);
        assert_eq!(app.messages[0].content, "first · cancelled");
        assert_eq!(app.messages[1].content, "second · completed");
        assert!(app.subagent_rows.is_empty());
    }

    #[test]
    fn tool_output_is_visible_and_can_be_collapsed_on_click() {
        let mut app = App::new();
        app.apply_event(Event::ToolCallBegin {
            turn_id: 1,
            call_id: "call-1".into(),
            name: "shell".into(),
        });
        app.apply_event(Event::ToolOutput {
            turn_id: 1,
            call_id: "call-1".into(),
            text: "Filesystem  Size  Used  Avail  Use%  Mounted on".into(),
            truncated: false,
        });
        app.apply_event(Event::ToolCallEnd {
            turn_id: 1,
            call_id: "call-1".into(),
            ok: true,
        });

        assert_eq!(app.messages.len(), 1);
        assert_eq!(app.messages[0].content, "shell · completed");
        assert!(app.messages[0].expanded);

        let theme = Theme::default();
        let (transcript, activity_lines) = app.transcript(&theme);
        let lines = transcript
            .lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect::<Vec<String>>();
        assert!(lines.iter().any(|line| line.contains("Filesystem")));
        app.activity_lines = activity_lines;
        app.transcript_map = Some(ScreenMap::new(&lines, 80));
        app.transcript_lines = lines;
        app.transcript_area = Some(Rect::new(0, 0, 80, 10));
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        });

        assert!(!app.messages[0].expanded);
        let (collapsed, _) = app.transcript(&theme);
        assert!(!collapsed
            .lines
            .iter()
            .flat_map(|line| &line.spans)
            .any(|span| span.content.contains("Filesystem")));
    }

    #[test]
    fn conversation_messages_keep_role_and_first_text_on_one_line() {
        let mut app = App::new();
        app.begin_turn("hai".into());
        app.apply_event(Event::TextDelta {
            turn_id: 1,
            text: "halo".into(),
        });

        let (transcript, _) = app.transcript(&Theme::default());
        let rendered = transcript
            .lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect::<Vec<String>>();

        assert_eq!(rendered, ["You  hai", "", "Nonius  halo"]);
    }

    #[test]
    fn submits_single_line_input_and_ignores_empty_input() {
        let mut app = App::new();
        assert_eq!(app.handle_key(submit_key()), AppAction::None);
        app.handle_key(key(KeyCode::Char(' ')));
        app.handle_key(key(KeyCode::Char('h')));
        app.handle_key(key(KeyCode::Char('i')));
        app.handle_key(key(KeyCode::Char(' ')));

        assert_eq!(
            app.handle_key(submit_key()),
            AppAction::Submit("hi".to_owned())
        );
    }

    fn submit_key() -> KeyEvent {
        key(KeyCode::Enter)
    }

    fn type_text(app: &mut App, text: &str) {
        for character in text.chars() {
            app.handle_key(key(KeyCode::Char(character)));
        }
    }

    #[test]
    fn configured_submit_key_replaces_the_default_in_the_editor() {
        let mut app = App::with_config(&TuiConfig {
            submit_key: SubmitKey::Alt,
            ..TuiConfig::default()
        });
        assert_eq!(app.handle_key(key(KeyCode::Char('a'))), AppAction::None);
        assert_eq!(app.handle_key(submit_key()), AppAction::None);
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT)),
            AppAction::Submit("a".into()),
        );
    }

    #[test]
    fn supports_multiline_input_and_history_draft_restoration() {
        let mut app = App::new();
        type_text(&mut app, "first");
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT)),
            AppAction::None
        );
        type_text(&mut app, "second");
        assert_eq!(
            app.handle_key(submit_key()),
            AppAction::Submit("first\nsecond".into())
        );

        type_text(&mut app, "draft");
        app.handle_key(key(KeyCode::Up));
        assert_eq!(app.input.text(), "first\nsecond");
        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.input.text(), "draft");
    }

    #[test]
    fn submits_shell_and_slash_inputs_for_core_classification() {
        let mut app = App::new();
        type_text(&mut app, "!cargo test");
        assert_eq!(
            app.handle_key(submit_key()),
            AppAction::Submit("!cargo test".into())
        );
        type_text(&mut app, "/help");
        assert_eq!(
            app.handle_key(submit_key()),
            AppAction::Submit("/help".into())
        );
        assert_eq!(
            app.apply_builtin_command(BuiltinCommand::Help),
            AppAction::None
        );
        assert!(app.messages.last().unwrap().content.contains("/clear"));
        assert_eq!(
            app.apply_builtin_command(BuiltinCommand::Unknown("/unknown".into())),
            AppAction::None
        );
        assert!(matches!(
            app.messages.last().unwrap().role,
            MessageRole::Error
        ));
        assert_eq!(
            app.apply_builtin_command(BuiltinCommand::Clear),
            AppAction::None
        );
        assert!(app.messages.is_empty());
        assert_eq!(
            app.apply_builtin_command(BuiltinCommand::Exit),
            AppAction::Quit
        );
    }

    #[test]
    fn file_picker_inserts_selected_mention_and_escape_keeps_trigger() {
        let mut app = App::new();
        assert_eq!(
            app.handle_key_with_picker_trigger(key(KeyCode::Char('@')), PickerTrigger::File),
            AppAction::SearchFiles(String::new())
        );
        app.set_file_results(vec![PickerItem {
            label: "src/main.rs".into(),
            insert: "src/main.rs".into(),
            ..PickerItem::default()
        }]);
        assert_eq!(
            app.handle_key(key(KeyCode::Enter)),
            AppAction::InsertFileMention("src/main.rs".into())
        );
        app.insert_file_mention("@src/main.rs ");
        assert_eq!(app.input.text(), "@src/main.rs ");

        app.handle_key_with_picker_trigger(key(KeyCode::Char('@')), PickerTrigger::File);
        app.handle_key(key(KeyCode::Esc));
        assert_eq!(app.input.text(), "@src/main.rs @");
    }

    #[test]
    fn handles_streamed_text_usage_and_turn_completion() {
        let mut app = App::new();
        app.begin_turn("task".into());
        app.apply_event(Event::TextDelta {
            turn_id: 1,
            text: "first ".into(),
        });
        app.apply_event(Event::TextDelta {
            turn_id: 1,
            text: "second".into(),
        });
        app.apply_event(Event::Usage {
            turn_id: 1,
            usage: TokenUsage {
                input_tokens: 10,
                output_tokens: 4,
                ..TokenUsage::default()
            },
        });
        app.apply_event(Event::TurnFinished {
            turn_id: 1,
            reason: FinishReason::Completed,
        });

        assert!(!app.busy);
        let status = app.status.line(&Theme::default(), &Spinner::default());
        let status_text = status
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>();
        assert!(status_text.contains("Completed"));
        assert!(status_text.contains("in 10 / out 4 tokens"));
        assert_eq!(app.messages[1].content, "first second");
    }

    #[test]
    fn question_selects_option_or_custom_answer() {
        let mut app = App::new();
        app.apply_event(Event::QuestionRequested {
            call_id: "q1".into(),
            question: "Which option?".into(),
            options: vec!["A".into(), "B".into()],
            allow_custom: true,
        });
        app.handle_key(key(KeyCode::Down));
        assert_eq!(
            app.handle_key(key(KeyCode::Enter)),
            AppAction::QuestionResponse {
                call_id: "q1".into(),
                answer: Some("B".into())
            }
        );
        app.apply_event(Event::QuestionRequested {
            call_id: "q2".into(),
            question: "Which option?".into(),
            options: vec!["A".into(), "B".into()],
            allow_custom: true,
        });
        app.handle_key(key(KeyCode::Char('x')));
        assert_eq!(
            app.handle_key(key(KeyCode::Enter)),
            AppAction::QuestionResponse {
                call_id: "q2".into(),
                answer: Some("x".into())
            }
        );
    }

    #[test]
    fn approval_choices_are_consumed_and_key_releases_are_ignored() {
        let mut app = App::new();
        app.begin_turn("task".into());
        app.apply_event(Event::ApprovalRequested {
            call_id: "call-1".into(),
            tool: "write".into(),
            summary: "Write a file".into(),
            diff: None,
        });

        let mut release = key(KeyCode::Char('y'));
        release.kind = KeyEventKind::Release;
        assert_eq!(app.handle_key(release), AppAction::None);
        assert_eq!(
            app.handle_key(key(KeyCode::Char('s'))),
            AppAction::ApprovalDecision {
                call_id: "call-1".into(),
                decision: Approval::AllowForSession,
            }
        );
        assert!(app.pending_approval.is_none());
    }

    #[test]
    fn approval_picker_defaults_to_deny_and_confirms_selection() {
        let mut app = App::new();
        app.begin_turn("task".into());
        app.apply_event(Event::ApprovalRequested {
            call_id: "call-2".into(),
            tool: "shell".into(),
            summary: "Run a command".into(),
            diff: None,
        });

        assert_eq!(app.pending_approval.as_ref().unwrap().selected, 2);
        assert_eq!(
            app.handle_key(key(KeyCode::Enter)),
            AppAction::ApprovalDecision {
                call_id: "call-2".into(),
                decision: Approval::Deny,
            }
        );

        app.apply_event(Event::ApprovalRequested {
            call_id: "call-3".into(),
            tool: "write".into(),
            summary: "Write a file".into(),
            diff: None,
        });
        app.handle_key(key(KeyCode::Up));
        app.handle_key(key(KeyCode::Up));
        assert_eq!(
            app.handle_key(key(KeyCode::Enter)),
            AppAction::ApprovalDecision {
                call_id: "call-3".into(),
                decision: Approval::Allow,
            }
        );
    }

    #[test]
    fn ctrl_c_interrupts_while_waiting_for_approval() {
        let mut app = App::new();
        app.begin_turn("task".into());
        app.apply_event(Event::ApprovalRequested {
            call_id: "call-1".into(),
            tool: "write".into(),
            summary: "Write a file".into(),
            diff: None,
        });
        let interrupt = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);

        assert_eq!(app.handle_key(interrupt), AppAction::Interrupt);
        assert!(app.pending_approval.is_none());
    }

    #[test]
    fn ctrl_c_requires_a_second_press_to_exit_when_idle() {
        let mut app = App::new();
        let interrupt = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(app.handle_key(interrupt), AppAction::None);
        assert_eq!(app.handle_key(interrupt), AppAction::Quit);
    }

    #[test]
    fn ctrl_c_presses_must_be_consecutive_to_exit() {
        let mut app = App::new();
        let interrupt = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(app.handle_key(interrupt), AppAction::None);
        app.handle_key(key(KeyCode::Char('x')));
        assert_eq!(app.handle_key(interrupt), AppAction::None);
    }

    #[test]
    fn ctrl_c_copies_selected_text_before_interrupt_or_exit() {
        let mut app = App::new();
        app.transcript_lines = vec!["hello world".into()];
        app.transcript_map = Some(ScreenMap::new(&app.transcript_lines, 20));
        app.selection = Some(Selection {
            anchor: TextPosition { line: 0, column: 0 },
            focus: TextPosition { line: 0, column: 4 },
        });
        let interrupt = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(
            app.handle_key(interrupt),
            AppAction::CopyText("hello".into())
        );
        assert!(app.selection.is_none());
    }

    #[test]
    fn mouse_selection_copies_by_default() {
        let mut app = App::new();
        assert!(app.copy_on_select);
        app.transcript_lines = vec!["hello world".into()];
        app.transcript_map = Some(ScreenMap::new(&app.transcript_lines, 20));
        app.transcript_area = Some(Rect::new(0, 0, 20, 1));
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        });
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: 4,
            row: 0,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(
            app.handle_mouse(MouseEvent {
                kind: MouseEventKind::Up(MouseButton::Left),
                column: 4,
                row: 0,
                modifiers: KeyModifiers::NONE,
            }),
            AppAction::CopyText("hello".into())
        );
    }

    #[test]
    fn expands_long_paste_when_submitting_and_attaches_only_supported_images() {
        let mut app = App::new();
        let original = (0..21)
            .map(|line| format!("line {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.insert_paste(&original);
        assert!(app.input.text().contains("[Pasted ~21 lines]"));
        assert_eq!(app.handle_key(submit_key()), AppAction::Submit(original));

        app.add_image_attachment(vec![1, 2, 3], false);
        assert!(app.take_attachments().is_empty());
        assert!(app.input.text().is_empty());
        app.add_image_attachment(vec![1, 2, 3], true);
        assert_eq!(app.input.text(), "[Image #1] ");
        assert!(app
            .toast
            .as_ref()
            .is_some_and(|(message, success, _)| { message == "[Image #1] attached" && *success }));
        assert_eq!(
            app.take_attachments(),
            [Attachment::Image {
                mime: "image/png".into(),
                data: vec![1, 2, 3],
            }]
        );
    }

    #[test]
    fn slash_commands_are_routed_to_copy_save_and_diagnostics_actions() {
        let mut app = App::new();
        for (command, expected_submit) in [
            ("/copy", AppAction::Submit("/copy".into())),
            ("/save-copy", AppAction::Submit("/save-copy".into())),
            ("/paste-image", AppAction::Submit("/paste-image".into())),
            ("/doctor", AppAction::Submit("/doctor".into())),
        ] {
            type_text(&mut app, command);
            assert_eq!(app.handle_key(submit_key()), expected_submit);
        }
    }

    #[test]
    fn no_provider_popup_dismisses_with_x_esc_enter_and_q() {
        for dismiss in [
            KeyCode::Char('x'),
            KeyCode::Char('X'),
            KeyCode::Esc,
            KeyCode::Enter,
            KeyCode::Char('q'),
        ] {
            let mut app = App::new();
            app.show_no_provider_popup("~/.nonius/config.toml");
            assert!(app.has_no_provider_popup());
            assert_eq!(app.handle_key(key(dismiss)), AppAction::None);
            assert!(!app.has_no_provider_popup());
        }
    }

    #[test]
    fn command_picker_opened_with_slash_and_shows_commands() {
        let mut app = App::new();
        let action =
            app.handle_key_with_picker_trigger(key(KeyCode::Char('/')), PickerTrigger::Command);
        assert!(matches!(action, AppAction::SearchCommands(_)));
        assert!(app.command_picker.is_some());
    }

    #[test]
    fn permissions_picker_applies_only_the_selected_mode() {
        let mut app = App::new();
        app.handle_key_with_picker_trigger(key(KeyCode::Char('/')), PickerTrigger::Command);
        type_text(&mut app, "permissions");
        assert_eq!(
            app.handle_key(submit_key()),
            AppAction::Submit("/permissions".into())
        );

        app.open_permissions_picker(DecisionMode::Continue);
        app.handle_key(key(KeyCode::Down));
        assert_eq!(
            app.handle_key(submit_key()),
            AppAction::SetDecisionMode(DecisionMode::AutoApproveEdits)
        );
        app.open_permissions_picker(DecisionMode::AutoApproveEdits);
        assert_eq!(app.handle_key(key(KeyCode::Esc)), AppAction::None);
        assert!(app.permissions_picker.is_none());
    }

    #[test]
    fn directory_commands_accept_typed_and_pasted_paths() {
        let mut app = App::new();
        for command in ["cd", "dir", "workspace"] {
            app.handle_key_with_picker_trigger(key(KeyCode::Char('/')), PickerTrigger::Command);
            type_text(&mut app, command);
            assert_eq!(
                app.handle_key(submit_key()),
                AppAction::Submit(format!("/{command}"))
            );

            app.handle_key_with_picker_trigger(key(KeyCode::Char('/')), PickerTrigger::Command);
            type_text(&mut app, &format!("{command} "));
            app.handle_key_with_picker_trigger(key(KeyCode::Char('/')), PickerTrigger::Command);
            type_text(&mut app, "tmp");
            assert_eq!(
                app.handle_key(submit_key()),
                AppAction::Submit(format!("/{command} /tmp"))
            );

            app.handle_key_with_picker_trigger(key(KeyCode::Char('/')), PickerTrigger::Command);
            type_text(&mut app, command);
            app.insert_paste(" /tmp");
            assert_eq!(
                app.handle_key(submit_key()),
                AppAction::Submit(format!("/{command} /tmp"))
            );
        }
    }

    #[test]
    fn command_picker_search_filters_commands() {
        let mut app = App::new();
        let action =
            app.handle_key_with_picker_trigger(key(KeyCode::Char('/')), PickerTrigger::Command);
        assert!(matches!(action, AppAction::SearchCommands(_)));
        app.set_command_results(vec![
            PickerItem {
                label: "help".into(),
                insert: "/help ".into(),
                ..PickerItem::default()
            },
            PickerItem {
                label: "undo".into(),
                insert: "/undo ".into(),
                ..PickerItem::default()
            },
            PickerItem {
                label: "model".into(),
                insert: "/model ".into(),
                ..PickerItem::default()
            },
        ]);
        let action = app.handle_key(key(KeyCode::Char('h')));
        assert!(matches!(action, AppAction::SearchCommands(_)));
        let picker = app.command_picker.as_mut().unwrap();
        assert_eq!(picker.query(), "h");
    }

    #[test]
    fn command_picker_selects_command_and_inserts_into_input() {
        let mut app = App::new();
        let action =
            app.handle_key_with_picker_trigger(key(KeyCode::Char('/')), PickerTrigger::Command);
        assert!(matches!(action, AppAction::SearchCommands(_)));
        app.set_command_results(vec![
            PickerItem {
                label: "help".into(),
                insert: "/help ".into(),
                ..PickerItem::default()
            },
            PickerItem {
                label: "undo".into(),
                insert: "/undo ".into(),
                ..PickerItem::default()
            },
        ]);
        app.handle_key(key(KeyCode::Down));
        let action_enter = app.handle_key(key(KeyCode::Enter));
        assert!(matches!(action_enter, AppAction::InsertCommand(_)));
        if let AppAction::InsertCommand(insert) = action_enter {
            app.insert_command(&insert);
        }
        assert_eq!(app.input.text(), "/undo ");
    }

    #[test]
    fn command_picker_escape_closes_and_keeps_slash_in_input() {
        let mut app = App::new();
        let action =
            app.handle_key_with_picker_trigger(key(KeyCode::Char('/')), PickerTrigger::Command);
        assert!(matches!(action, AppAction::SearchCommands(_)));
        assert!(app.command_picker.is_some());
        app.set_command_results(vec![
            PickerItem {
                label: "help".into(),
                insert: "/help ".into(),
                ..PickerItem::default()
            },
            PickerItem {
                label: "undo".into(),
                insert: "/undo ".into(),
                ..PickerItem::default()
            },
        ]);
        let action_esc = app.handle_key(key(KeyCode::Esc));
        assert!(matches!(action_esc, AppAction::None));
        assert_eq!(app.input.text(), "/");
    }

    #[test]
    fn error_events_are_rendered_as_errors() {
        let mut app = App::new();
        app.begin_turn("task".into());
        app.apply_event(Event::Error {
            message: "provider failed".into(),
        });
        app.apply_event(Event::TurnFinished {
            turn_id: 1,
            reason: FinishReason::Failed,
        });

        assert!(matches!(app.messages[1].role, MessageRole::Error));
        let status = app.status.line(&Theme::default(), &Spinner::default());
        assert!(status
            .spans
            .iter()
            .any(|span| span.content.as_ref() == "Failed"));
    }

    #[test]
    fn renders_the_initial_screen_with_a_test_backend() {
        let mut app = App::new();
        let backend = ratatui::backend::TestBackend::new(60, 12);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();

        terminal.draw(|frame| app.render(frame)).unwrap();
    }

    #[test]
    fn model_picker_selects_and_cancel_keeps_the_input_untouched() {
        let mut app = App::new();
        app.open_model_picker(vec!["alpha".into(), "beta".into()], "alpha");
        type_text(&mut app, "a");
        assert_eq!(app.input.text(), "");
        assert_eq!(app.handle_key(key(KeyCode::Down)), AppAction::None);
        assert_eq!(
            app.handle_key(key(KeyCode::Enter)),
            AppAction::SwitchModel("beta".into())
        );

        app.open_model_picker(vec!["alpha".into()], "alpha");
        assert_eq!(app.handle_key(key(KeyCode::Esc)), AppAction::None);
        app.input.clear();
        type_text(&mut app, "hello");
        assert_eq!(app.input.text(), "hello");
    }

    #[test]
    fn directory_picker_browses_filters_and_selects_without_switching_early() {
        let mut app = App::new();
        let root = PathBuf::from("/work/project");
        let nested = root.join("nested");
        let base = || DirectoryListing {
            directory: root.clone(),
            parent: Some(PathBuf::from("/work")),
            children: vec![root.join("docs"), nested.clone()],
        };
        app.open_directory_picker(base(), true);
        type_text(&mut app, "nest");
        assert_eq!(
            app.handle_key(key(KeyCode::Right)),
            AppAction::BrowseDirectory {
                path: nested.clone(),
                workspace: true
            }
        );

        app.open_directory_picker(
            DirectoryListing {
                directory: nested.clone(),
                parent: Some(root.clone()),
                children: vec![],
            },
            true,
        );
        assert_eq!(
            app.handle_key(key(KeyCode::Left)),
            AppAction::BrowseDirectory {
                path: root,
                workspace: true
            }
        );
        assert_eq!(
            app.handle_key(key(KeyCode::Enter)),
            AppAction::ChangeDirectory {
                path: nested,
                workspace: true
            }
        );
    }

    #[test]
    fn attachment_picker_removes_an_image_without_consuming_the_draft() {
        let mut app = App::new();
        app.insert_paste("Review @notes.txt ");
        app.add_image_attachment(vec![1], true);
        app.add_image_attachment(vec![2], true);
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT)),
            AppAction::ManageAttachments,
        );
        app.open_attachment_picker(vec![PathBuf::from("/tmp/notes.txt")]);
        app.handle_key(key(KeyCode::Down));
        assert_eq!(
            app.handle_key(key(KeyCode::Delete)),
            AppAction::RemoveAttachment(DraftAttachment::Image(0))
        );
        app.remove_draft_image(0);
        assert!(app.draft_text().contains("@notes.txt"));
        assert!(!app.draft_text().contains("[Image #1]"));
        assert!(app.draft_text().contains("[Image #2]"));
        assert_eq!(
            app.take_attachments(),
            [Attachment::Image {
                mime: "image/png".into(),
                data: vec![2],
            }]
        );
    }

    #[test]
    fn enter_closes_an_empty_attachment_picker() {
        let mut app = App::new();
        app.open_attachment_picker(vec![]);
        assert_eq!(app.handle_key(key(KeyCode::Enter)), AppAction::None);
        assert!(app.attachment_picker.is_none());
    }

    #[test]
    fn path_approval_defaults_to_denial_and_offers_persistent_trust() {
        let mut app = App::new();
        let path = PathBuf::from("/work/other");
        app.confirm_directory(path.clone());
        assert_eq!(
            app.handle_key(key(KeyCode::Enter)),
            AppAction::DirectoryDecision {
                path: path.clone(),
                decision: Approval::Deny,
            }
        );
        app.confirm_directory(path.clone());
        app.handle_key(key(KeyCode::Up));
        assert_eq!(
            app.handle_key(key(KeyCode::Enter)),
            AppAction::DirectoryDecision {
                path,
                decision: Approval::TrustPath,
            }
        );

        app.apply_event(Event::ApprovalRequested {
            call_id: "file-1".into(),
            tool: EXTERNAL_FILE_APPROVAL.into(),
            summary: "Allow reading this external file?".into(),
            diff: None,
        });
        assert_eq!(
            app.handle_key(key(KeyCode::Char('s'))),
            AppAction::ApprovalDecision {
                call_id: "file-1".into(),
                decision: Approval::TrustPath,
            }
        );
    }

    #[test]
    fn review_diff_submits_only_checked_hunks() {
        let mut app = App::new();
        app.apply_event(Event::ApprovalRequested {
            call_id: "write-1".into(),
            tool: "write".into(),
            summary: "Write notes.txt?".into(),
            diff: Some(
                "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n@@ -9 +9 @@\n-old\n+new\n".into(),
            ),
        });
        assert_eq!(app.handle_key(key(KeyCode::Char('h'))), AppAction::None);
        assert_eq!(app.handle_key(key(KeyCode::Char(' '))), AppAction::None);
        assert_eq!(
            app.handle_key(key(KeyCode::Enter)),
            AppAction::ApprovalDecision {
                call_id: "write-1".into(),
                decision: Approval::AllowHunks(vec![1]),
            }
        );
    }

    #[test]
    fn fork_picker_selects_a_saved_message_id() {
        let mut app = App::new();
        app.open_fork_picker(vec![
            nonius_core::ForkPoint {
                message_id: 35,
                label: "Latest answer".into(),
            },
            nonius_core::ForkPoint {
                message_id: 12,
                label: "First question".into(),
            },
        ]);
        assert_eq!(app.handle_key(key(KeyCode::Down)), AppAction::None);
        assert_eq!(
            app.handle_key(key(KeyCode::Enter)),
            AppAction::ForkSession(12)
        );
    }

    #[test]
    fn session_picker_resumes_the_highlighted_session() {
        let mut app = App::new();
        app.open_session_picker(vec![
            nonius_core::SessionSummary {
                id: "one".into(),
                title: "First".into(),
                model: Some("m1".into()),
                updated_at: 2,
            },
            nonius_core::SessionSummary {
                id: "two".into(),
                title: "Second".into(),
                model: Some("m2".into()),
                updated_at: 1,
            },
        ]);
        app.handle_key(key(KeyCode::Down));
        assert_eq!(
            app.handle_key(key(KeyCode::Enter)),
            AppAction::ResumeSession("two".into())
        );
    }

    #[test]
    fn resumed_history_replaces_the_transcript_and_flattens_blocks() {
        let mut app = App::new();
        app.begin_turn("current".into());
        app.session_resumed(
            "model-x",
            vec![
                Message::new(Role::User, "earlier question"),
                Message::with_content(
                    Role::Assistant,
                    vec![
                        ContentBlock::Text {
                            text: "earlier answer".into(),
                        },
                        ContentBlock::Document {
                            mime: "application/pdf".into(),
                            filename: "report.pdf".into(),
                            data: vec![1],
                        },
                    ],
                ),
            ],
        );

        assert_eq!(app.messages.len(), 3);
        assert!(matches!(app.messages[0].role, MessageRole::User));
        assert_eq!(app.messages[0].content, "earlier question");
        assert_eq!(
            app.messages[1].content,
            "earlier answer\n[document: report.pdf]"
        );
        assert!(app.messages[2].content.contains("model-x"));
        assert!(!app.busy);
    }

    #[test]
    fn renders_the_approval_dialog_with_a_diff_preview() {
        let mut app = App::new();
        app.begin_turn("task".into());
        app.apply_event(Event::ApprovalRequested {
            call_id: "call-1".into(),
            tool: "edit".into(),
            summary: "Replace one line".into(),
            diff: Some("--- a/file\n+++ b/file\n@@ -1 +1 @@\n-old\n+new\n".into()),
        });
        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        assert_eq!(
            app.pending_approval.as_ref().unwrap().diff.as_deref(),
            Some("--- a/file\n+++ b/file\n@@ -1 +1 @@\n-old\n+new\n")
        );
    }

    #[test]
    fn scrolls_to_the_end_of_a_long_memory_approval() {
        let mut app = App::new();
        app.begin_turn("Remember a preference.".into());
        app.apply_event(Event::ApprovalRequested {
            call_id: "memory-1".into(),
            tool: "memory".into(),
            summary: format!(
                "Save this note: {} END-OF-NOTE",
                "project preference ".repeat(22)
            ),
            diff: None,
        });
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(38, 10)).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        assert_eq!(app.pending_approval.as_ref().unwrap().scroll, 0);

        for _ in 0..24 {
            app.handle_key(key(KeyCode::PageDown));
        }
        terminal.draw(|frame| app.render(frame)).unwrap();
        let displayed: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect();
        assert!(
            displayed.contains("END-OF-NOTE"),
            "approval scroll {}: {displayed:?}",
            app.pending_approval.as_ref().unwrap().scroll
        );
        assert!(app.pending_approval.as_ref().unwrap().scroll > 0);
    }

    #[test]
    fn provider_command_opens_the_dialog() {
        let mut app = App::new();
        app.open_add_provider();
        assert!(app.provider_dialog_active());
        assert_eq!(app.handle_key(key(KeyCode::Esc)), AppAction::None);
        assert!(!app.provider_dialog_active());
    }

    #[test]
    fn model_picker_offers_add_model_and_returns_the_add_action() {
        let mut app = App::new();
        app.open_model_picker(vec!["alpha".into(), ADD_MODEL_ENTRY.into()], "alpha");
        assert_eq!(app.handle_key(key(KeyCode::Down)), AppAction::None);
        assert_eq!(app.handle_key(key(KeyCode::Enter)), AppAction::AddModel);
    }

    #[test]
    fn add_model_dialog_without_saved_provider_offers_add_provider() {
        let mut app = App::new();
        app.open_add_model(Vec::new());
        assert!(app.provider_dialog_active());
        assert_eq!(app.handle_key(key(KeyCode::Enter)), AppAction::None);
        assert!(app.provider_dialog_active());
    }

    #[test]
    fn stale_discovery_results_are_ignored() {
        let mut app = App::new();
        app.open_add_provider();
        let first = app.provider_detection_started();
        app.close_provider_dialog();
        app.open_add_provider();
        let second = app.provider_detection_started();
        assert_ne!(first, second);
        app.provider_task_finished(
            first,
            Ok(vec![DiscoveredModel {
                id: "old".into(),
                ..Default::default()
            }]),
        );
        assert_eq!(app.handle_key(key(KeyCode::Esc)), AppAction::None);
        assert!(!app.provider_dialog_active());
    }

    #[test]
    fn mode_command_cycles_sets_and_updates_header() {
        let mut app = App::new();
        assert_eq!(app.mode_label, "Build");

        // Empty argument cycles Build -> Plan -> Plan-only -> Build.
        assert_eq!(app.apply_mode_command(""), Ok("Plan".into()));
        assert_eq!(app.mode_label, "Plan");
        assert_eq!(app.apply_mode_command("   "), Ok("Plan-only".into()));
        assert_eq!(app.mode_label, "Plan-only");
        assert_eq!(app.apply_mode_command(""), Ok("Build".into()));
        assert_eq!(app.mode_label, "Build");

        // Explicit arguments (case-insensitive).
        assert_eq!(app.apply_mode_command("PLAN"), Ok("Plan".into()));
        assert_eq!(app.mode_label, "Plan");
        assert_eq!(app.apply_mode_command("Plan-only"), Ok("Plan-only".into()));
        assert_eq!(app.mode_label, "Plan-only");
        assert_eq!(app.apply_mode_command("build"), Ok("Build".into()));
        assert_eq!(app.mode_label, "Build");

        // Invalid argument returns error without changing mode.
        assert_eq!(
            app.apply_mode_command("invalid"),
            Err("Usage: /mode [build|plan|plan-only]".into())
        );
        assert_eq!(app.mode_label, "Build");

        // Rendered header reflects updated badge immediately.
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        let header_text =
            |app: &mut App, terminal: &mut ratatui::Terminal<ratatui::backend::TestBackend>| {
                terminal.draw(|frame| app.render(frame)).unwrap();
                let buf = terminal.backend().buffer();
                (0..buf.area.width)
                    .map(|x| buf[(x, 0)].symbol())
                    .collect::<String>()
            };

        assert!(header_text(&mut app, &mut terminal).contains("Build"));
        assert_eq!(app.apply_mode_command("plan"), Ok("Plan".into()));
        assert!(header_text(&mut app, &mut terminal).contains("Plan"));
        assert_eq!(app.apply_mode_command("plan-only"), Ok("Plan-only".into()));
        assert!(header_text(&mut app, &mut terminal).contains("Plan-only"));
    }

    #[test]
    fn renders_2000_line_scrollback_with_clipped_regions_without_panic() {
        let mut app = App::new();
        for i in 0..2_050 {
            app.push_notice(format!("Line {i} https://example.com/{i} src/main.rs"));
        }
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        assert!(app.clickable_regions.len() < 500);
    }

    #[test]
    fn resumes_cleanly_after_compacted_event_and_updates_context_meter() {
        let mut app = App::new();
        app.apply_event(Event::Compacted {
            before: 1200,
            after: 300,
        });
        assert!(app.transcript_contains("Compacted"));
        app.session_resumed(
            "test-model",
            vec![Message::new(Role::Assistant, "Compacted summary.")],
        );
        app.set_context_meter(nonius_core::ContextMeter {
            capacity: 4000,
            history: 300,
            ..nonius_core::ContextMeter::default()
        });
        assert_eq!(app.context_meter().unwrap().remaining(), 3700);
        assert!(app.transcript_contains("Compacted summary."));
    }

    #[test]
    fn info_row_is_muted_collapsed_and_spaced_between_turns() {
        let mut app = App::new();
        app.push_message(MessageRole::User, "hi".into());
        app.push_notice("Line one\nLine two\nLine three".into());
        app.push_message(MessageRole::Assistant, "hello".into());
        let theme = Theme::default();
        let (transcript, activity_lines) = app.transcript(&theme);
        let texts: Vec<String> = transcript.lines.iter().map(|l| l.to_string()).collect();
        // Blank spacer line exists between turns.
        assert!(texts.iter().any(|l| l.is_empty()));
        // Info row starts collapsed and is clickable in activity_lines.
        let info_idx = texts.iter().position(|l| l.contains("▸ Info")).unwrap();
        assert!(activity_lines.contains_key(&info_idx));
        assert!(!texts.iter().any(|l| l.contains("Line two")));
        assert_eq!(transcript.lines[info_idx].spans[0].style, theme.muted);
    }

    #[test]
    fn mode_picker_and_palette_emit_set_agent_mode_action() {
        let mut app = App::new();
        assert_eq!(app.mode(), nonius_core::AgentMode::Build);

        // Mode picker -> Plan-only emits AppAction::SetAgentMode(PlanOnly).
        app.open_mode_picker();
        app.handle_key(key(KeyCode::Down));
        app.handle_key(key(KeyCode::Down));
        assert_eq!(
            app.handle_key(key(KeyCode::Enter)),
            AppAction::SetAgentMode(nonius_core::AgentMode::PlanOnly)
        );
        assert_eq!(app.mode(), nonius_core::AgentMode::PlanOnly);

        // Syncing from runtime derives exact label.
        app.set_agent_mode(nonius_core::AgentMode::Plan);
        assert_eq!(app.mode_label, "Plan");
        app.set_agent_mode(nonius_core::AgentMode::Build);
        assert_eq!(app.mode_label, "Build");

        // Command palette cycle_mode emits AppAction::SetAgentMode(Plan).
        app.command_palette = Some(CommandPaletteState::new(vec![
            crate::ui::palette::PaletteItem {
                label: "Cycle Mode".into(),
                detail: String::new(),
                kind: PaletteKind::Action,
                payload: "cycle_mode".into(),
            },
        ]));
        assert_eq!(
            app.handle_key(key(KeyCode::Enter)),
            AppAction::SetAgentMode(nonius_core::AgentMode::Plan)
        );
        assert_eq!(app.mode(), nonius_core::AgentMode::Plan);
    }
}
