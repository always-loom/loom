//! `TurnRunner` implementation: provider, tools, session history, and events.

use crate::{
    definitions::{AgentConfig, DecisionMode, OutboundRequestGuard, SharedSessionStore},
    hooks::{HookObserver, HookRequest},
    modes::AgentMode,
    plan_approval::request_plan_approval,
    subagent::{SubagentConfig, SubagentManager},
};
use async_trait::async_trait;
use futures_util::StreamExt;
use nonius_mcp::{McpApprovalHandler, McpProvider};
use nonius_memory::{recall::recall, store::MemoryStore};
use nonius_permission::{PermissionAction, PermissionManager, PermissionRequest};
use nonius_prompt::{
    compaction::{plan_compaction, CompactionPlan},
    ProjectContext, PromptBuilder,
};
use nonius_protocol::{
    attachment::Attachment,
    event::{Event, TokenUsage},
    message::{ContentBlock, Message, Role},
    op::{Approval, UserInput},
    ChatRequest, NoniusError, Result, StreamEvent, ToolDefinition,
};
use nonius_provider::{fallback::StartedStream, LlmProvider, ProviderStream};
use nonius_runtime::{TurnContext, TurnRunner};
use nonius_security::audit_log::ToolOutcome;
use nonius_session::{CostReservation, SessionError, SessionStore};
use nonius_skills::SkillIndex;
use nonius_tools::{
    registry::ToolRegistry,
    task::{TaskRunner, TaskTool},
    QuestionHandler, Tool, ToolApprovalHandler, ToolContext,
};
use serde_json::Value;
use std::io::Read;
use std::time::Duration;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

const MAX_TOOL_ARGUMENT_BYTES: usize = 1024 * 1024;
const MAX_TOOL_CALLS_PER_RESPONSE: usize = 64;
static NEXT_APPROVAL_ID: AtomicU64 = AtomicU64::new(0);

pub struct AgentRunner {
    provider: Arc<dyn LlmProvider>,
    plan_questions: bool,
    tools: Arc<ToolRegistry>,
    store: SharedSessionStore,
    config: AgentConfig,
    active_mode: watch::Sender<AgentMode>,
    guard: Arc<dyn OutboundRequestGuard>,
    workspace_root: PathBuf,
    project_context: ProjectContext,
    skills: Arc<SkillIndex>,
    plugins: Vec<String>,
    permissions: PermissionManager,
    mcp: Option<Arc<dyn McpProvider>>,
    hooks: Option<Arc<dyn HookObserver>>,
    memory: Option<MemoryStore>,
    subagents: Option<Arc<SubagentManager>>,
    tool_approval_handler: Option<Arc<dyn ToolApprovalHandler>>,
    todos: nonius_tools::todo::TodoList,
}

impl AgentRunner {
    pub fn decision_mode(&self) -> &watch::Sender<DecisionMode> {
        &self.config.decision_mode
    }

    pub fn mode(&self) -> &watch::Sender<AgentMode> {
        &self.active_mode
    }

    fn current_mode(&self) -> AgentMode {
        *self.active_mode.borrow()
    }

    pub fn new(
        provider: Arc<dyn LlmProvider>,
        tools: Arc<ToolRegistry>,
        store: SharedSessionStore,
        mut config: AgentConfig,
        guard: Arc<dyn OutboundRequestGuard>,
    ) -> Result<Self> {
        config.validate()?;
        let context = ToolContext::new(&config.workspace_root, CancellationToken::new())?
            .with_sandbox_policy(config.sandbox_policy);
        let workspace_root = context.workspace_root().to_path_buf();
        let project_context = ProjectContext::load(&workspace_root)?;
        let permissions = context.permissions().clone();
        config.workspace_root = workspace_root.clone();
        let subagents = Arc::new(SubagentManager::new(
            Arc::clone(&provider),
            Arc::clone(&tools),
            Arc::clone(&store),
            config.clone(),
            Arc::clone(&guard),
            SubagentConfig::new(),
        )?);

        let active_mode = watch::Sender::new(config.mode);

        Ok(Self {
            provider,
            plan_questions: false,
            tools,
            store,
            config,
            active_mode,
            guard,
            workspace_root,
            project_context,
            skills: Arc::new(SkillIndex::default()),
            plugins: Vec::new(),
            permissions,
            mcp: None,
            hooks: None,
            memory: None,
            subagents: Some(subagents),
            tool_approval_handler: None,
            todos: nonius_tools::todo::TodoList::default(),
        })
    }

    /// Enable orchestration hooks. `None` skips hook execution.
    pub fn with_hooks(mut self, hooks: Option<Arc<dyn HookObserver>>) -> Self {
        if let Some(manager) = self.subagents.as_mut() {
            if let Some(manager) = Arc::get_mut(manager) {
                manager.set_hooks(hooks.clone());
            }
        }
        self.hooks = hooks;
        self
    }

    /// Disable subagents when running a subagent.
    pub fn without_subagents(mut self) -> Self {
        self.subagents = None;
        self
    }

    /// Set the concurrency limit, default worktree, and worktree retention policy.
    pub fn with_subagent_config(mut self, settings: SubagentConfig) -> Result<Self> {
        let manager = SubagentManager::new(
            Arc::clone(&self.provider),
            Arc::clone(&self.tools),
            Arc::clone(&self.store),
            self.config.clone(),
            Arc::clone(&self.guard),
            settings,
        )?;
        self.subagents = Some(Arc::new(manager));
        Ok(self)
    }

    /// Set the approval handler used by subagent tools.
    pub fn with_tool_approval_handler(mut self, handler: Arc<dyn ToolApprovalHandler>) -> Self {
        self.tool_approval_handler = Some(handler);
        self
    }

    /// Enable MCP server tools in Build mode.
    pub fn with_mcp(mut self, mcp: Arc<dyn McpProvider>) -> Self {
        self.mcp = Some(mcp);
        self
    }

    /// Provide the skill index used by the build-mode prompt and `skill` tool.
    pub fn with_skills(mut self, skills: Arc<SkillIndex>) -> Self {
        self.skills = skills;
        self
    }

    pub fn with_plugins(mut self, plugins: Vec<String>) -> Self {
        self.plugins = plugins;
        self
    }

    pub fn with_memory(mut self, memory: Option<MemoryStore>) -> Self {
        self.memory = memory;
        self
    }

    /// Enable clarification in PlanOnly for frontends that answer questions.
    pub fn with_plan_questions(mut self) -> Self {
        self.plan_questions = true;
        self.with_hooks(None)
    }

    async fn run_plan(&self, context: &TurnContext, history: &mut Vec<Message>) -> Result<()> {
        let definitions = if self.plan_questions
            && self.current_mode() == AgentMode::PlanOnly
            && self.config.model.supports_tools
            && self.provider.capabilities().tools
        {
            let question = nonius_tools::ask_question::AskQuestionTool.definition();
            vec![ToolDefinition {
                name: question.name,
                description: question.description,
                input_schema: question.input_schema,
            }]
        } else {
            Vec::new()
        };
        let prompt = self
            .build_prompt(context, AgentMode::Plan, &definitions)
            .await?;
        self.compact_if_needed(context, history, &prompt.system_message, &definitions)
            .await?;
        let mut rounds = 0;
        let response = loop {
            let request = self.chat_request(&prompt.system_message, history, &definitions);
            let response = self.stream_response(context, request, true).await?;
            if response.tool_calls.is_empty() {
                break response;
            }
            if definitions.is_empty()
                || rounds == 4
                || response
                    .tool_calls
                    .iter()
                    .any(|call| call.name != "ask_question")
            {
                let message = assistant_message(&response, false);
                if !message.content.is_empty() {
                    self.append_message(message.clone()).await?;
                    history.push(message);
                }
                return Err(NoniusError::Provider(
                    "provider sent a tool call unavailable in this planning session".into(),
                ));
            }

            let mut messages = vec![assistant_message(&response, true)];
            for call in &response.tool_calls {
                let (answer, is_error) = self
                    .run_tool_call(context, call, &definitions, true)
                    .await?;
                messages.push(tool_result(call.id.clone(), answer, is_error));
            }
            let session_id = self.config.session_id.clone();
            let stored = self
                .store_call(move |store| store.append_messages(&session_id, messages))
                .await?;
            history.extend(stored.into_iter().map(|stored| stored.message));
            rounds += 1;
        };
        if response.text.trim().is_empty() {
            return Err(NoniusError::Provider(
                "provider did not produce a plan in plan mode".into(),
            ));
        }

        let plan_message = Message::new(Role::Assistant, response.text.clone());
        self.append_message(plan_message.clone()).await?;
        history.push(plan_message);
        if context.cancel.is_cancelled() {
            return Err(NoniusError::Cancelled);
        }

        if self.current_mode() == AgentMode::PlanOnly {
            return Ok(());
        }

        if !looks_like_actionable_plan(&response.text) {
            return Ok(());
        }

        match request_plan_approval(context, &response.text).await {
            Approval::Deny if context.cancel.is_cancelled() => Err(NoniusError::Cancelled),
            Approval::Deny | Approval::TrustPath | Approval::AllowHunks(_) => {
                let message = "Plan denied; no changes were applied.";
                context.events.emit(Event::TextDelta {
                    turn_id: context.turn_id,
                    text: message.into(),
                });
                let message = Message::new(Role::Assistant, message);
                self.append_message(message.clone()).await?;
                history.push(message);
                Ok(())
            }
            Approval::Allow | Approval::AllowForSession => {
                let message = Message::new(
                    Role::User,
                    "Plan approved. Apply it without changing the user's goals.",
                );
                self.append_message(message.clone()).await?;
                history.push(message);
                self.run_build(context, history).await
            }
        }
    }

    async fn dispatch_session_start(&self, context: &TurnContext) -> Result<()> {
        let _ = self
            .dispatch_hooks(
                context,
                HookRequest::new("session_start", &self.config.session_id, context.turn_id),
                false,
            )
            .await?;
        Ok(())
    }

    async fn dispatch_on_message(&self, context: &TurnContext, text: &str) -> Result<()> {
        if text.trim().is_empty() {
            return Ok(());
        }
        let _ = self
            .dispatch_hooks(
                context,
                HookRequest::new("on_message", &self.config.session_id, context.turn_id)
                    .message(text),
                false,
            )
            .await?;
        Ok(())
    }

    /// Run the hooks for one request, reporting non-fatal failures as events.
    ///
    /// `deny_on_error` makes a dispatch failure a denial for `before_tool` (fail
    /// closed); other events keep going and emit the error.
    async fn dispatch_hooks(
        &self,
        context: &TurnContext,
        request: HookRequest<'_>,
        deny_on_error: bool,
    ) -> Result<Option<String>> {
        let Some(hooks) = &self.hooks else {
            return Ok(None);
        };
        match hooks.dispatch(&request, &context.cancel).await {
            Ok(outcome) => {
                for failure in &outcome.failures {
                    context.events.emit(Event::Error {
                        message: failure.clone(),
                    });
                }
                Ok(outcome.denial)
            }
            Err(NoniusError::Cancelled) => Err(NoniusError::Cancelled),
            Err(error) => {
                if deny_on_error {
                    Ok(Some(format!("hook dispatch failed: {error}")))
                } else {
                    context.events.emit(Event::Error {
                        message: format!("hook dispatch failed: {error}"),
                    });
                    Ok(None)
                }
            }
        }
    }

    /// Start configured MCP servers. `Ok(false)` means a server failed; its
    /// failure has already been reported as `Event::Error`.
    async fn ensure_mcp(&self, context: &TurnContext) -> Result<bool> {
        let Some(mcp) = &self.mcp else {
            return Ok(true);
        };
        let approval = RuntimeMcpApproval {
            turn_id: context.turn_id,
            events: context.events.clone(),
            broker: context.approvals.clone(),
            cancellation: context.cancel.clone(),
        };
        let report = tokio::select! {
            biased;
            _ = context.cancel.cancelled() => return Err(NoniusError::Cancelled),
            report = mcp.ensure_started(&approval, &context.cancel) => report?,
        };
        for (name, message) in &report.failed {
            context.events.emit(Event::Error {
                message: format!("MCP server '{name}' failed to start: {message}"),
            });
        }
        Ok(report.failed.is_empty())
    }

    async fn run_build(&self, context: &TurnContext, history: &mut Vec<Message>) -> Result<()> {
        self.dispatch_session_start(context).await?;
        self.ensure_mcp(context).await?;
        let definitions = if self.config.model.supports_tools && self.provider.capabilities().tools
        {
            self.tool_definitions()
        } else {
            Vec::new()
        };
        let prompt = self
            .build_prompt(context, AgentMode::Build, &definitions)
            .await?;
        let mut tool_rounds = 0;
        let mut tool_call_counts = HashMap::<String, usize>::new();

        loop {
            if context.cancel.is_cancelled() {
                return Err(NoniusError::Cancelled);
            }
            self.compact_if_needed(context, history, &prompt.system_message, &definitions)
                .await?;
            let request = self.chat_request(&prompt.system_message, history, &definitions);
            let response = self.stream_response(context, request, true).await?;

            if response.tool_calls.is_empty() {
                if response.text.trim().is_empty() {
                    return Err(NoniusError::Provider(
                        "provider returned an empty response".into(),
                    ));
                }
                let message = assistant_message(&response, true);
                let text = message_text(&message);
                self.append_message(message.clone()).await?;
                history.push(message);
                self.dispatch_on_message(context, &text).await?;
                return if context.cancel.is_cancelled() {
                    Err(NoniusError::Cancelled)
                } else {
                    Ok(())
                };
            }

            if context.cancel.is_cancelled() {
                let message = assistant_message(&response, false);
                if !message.content.is_empty() {
                    self.append_message(message.clone()).await?;
                    history.push(message);
                }
                return Err(NoniusError::Cancelled);
            }
            if tool_rounds >= self.config.max_tool_rounds {
                let message = assistant_message(&response, false);
                if !message.content.is_empty() {
                    self.append_message(message.clone()).await?;
                    history.push(message);
                }
                return Err(NoniusError::Provider(format!(
                    "agent reached the {}-round tool limit",
                    self.config.max_tool_rounds
                )));
            }

            let assistant = assistant_message(&response, true);
            let text = message_text(&assistant);
            let mut batch = vec![assistant];
            let mut failure = self.dispatch_on_message(context, &text).await.err();

            for call in &response.tool_calls {
                if failure.is_none() {
                    let key = format!("{}:{}", call.name, call.input);
                    let repeat_count = tool_call_counts.entry(key).or_default();
                    *repeat_count += 1;
                    let result = if context.cancel.is_cancelled() {
                        Err(NoniusError::Cancelled)
                    } else if *repeat_count > 1 {
                        self.reject_repeated_tool_call(context, call, *repeat_count)
                            .await
                    } else {
                        self.run_tool_call(context, call, &definitions, true).await
                    };
                    match result {
                        Ok((content, is_error)) => {
                            batch.push(tool_result(call.id.clone(), content, is_error));
                            continue;
                        }
                        Err(error) => {
                            batch.push(tool_result(
                                call.id.clone(),
                                "Tool call was stopped to prevent a repeated-call loop".into(),
                                true,
                            ));
                            failure = Some(error);
                            continue;
                        }
                    }
                }
                batch.push(tool_result(
                    call.id.clone(),
                    "Tool was not run".into(),
                    true,
                ));
            }

            let session_id = self.config.session_id.clone();
            let stored = self
                .store_call(move |store| store.append_messages(&session_id, batch))
                .await?;
            history.extend(stored.into_iter().map(|stored| stored.message));
            if let Some(error) = failure {
                return Err(error);
            }
            tool_rounds += 1;
        }
    }

    async fn reject_repeated_tool_call(
        &self,
        context: &TurnContext,
        call: &ToolCall,
        repeat_count: usize,
    ) -> Result<(String, bool)> {
        let message = "This identical tool call already ran. Use its earlier result and answer the user; do not call it again.";
        context.events.emit(Event::ToolCallBegin {
            turn_id: context.turn_id,
            call_id: call.id.clone(),
            name: call.name.clone(),
        });
        context.events.emit(Event::ToolOutput {
            turn_id: context.turn_id,
            call_id: call.id.clone(),
            text: message.into(),
            truncated: false,
        });
        context.events.emit(Event::ToolCallEnd {
            turn_id: context.turn_id,
            call_id: call.id.clone(),
            ok: false,
        });
        if repeat_count > 2 {
            return Err(NoniusError::Provider(
                "provider repeated an identical tool call; stopped the tool loop".into(),
            ));
        }
        Ok((message.into(), true))
    }

    async fn run_tool_call(
        &self,
        context: &TurnContext,
        call: &ToolCall,
        definitions: &[ToolDefinition],
        emit_output: bool,
    ) -> Result<(String, bool)> {
        let audit = if let Some(log) = &self.config.audit_log {
            let tool = definitions
                .iter()
                .find(|tool| tool.name == call.name)
                .map_or("unregistered", |tool| tool.name.as_str());
            Some((
                log,
                log.begin(&self.config.session_id, context.turn_id, tool)
                    .await?,
            ))
        } else {
            None
        };
        context.events.emit(Event::ToolCallBegin {
            turn_id: context.turn_id,
            call_id: call.id.clone(),
            name: call.name.clone(),
        });
        let result = self.run_tool_with_hooks(context, call).await;
        let outcome = match &result {
            Ok((_, outcome, _)) => *outcome,
            Err(NoniusError::Cancelled) => ToolOutcome::Cancelled,
            Err(_) => ToolOutcome::Failed,
        };
        let ok = matches!(outcome, ToolOutcome::Succeeded);
        if emit_output {
            let (text, truncated) = match &result {
                Ok((raw, _, truncated)) => (raw.clone(), *truncated),
                Err(error) => (error.to_string(), false),
            };
            context.events.emit(Event::ToolOutput {
                turn_id: context.turn_id,
                call_id: call.id.clone(),
                text,
                truncated,
            });
        }
        context.events.emit(Event::ToolCallEnd {
            turn_id: context.turn_id,
            call_id: call.id.clone(),
            ok,
        });
        if let Some((log, entry)) = audit {
            log.finish(entry, outcome).await?;
        }
        result.map(|(content, _, truncated)| {
            let content = if truncated {
                format!("{content}\n[output truncated]")
            } else {
                content
            };
            (content, !ok)
        })
    }

    async fn run_tool_with_hooks(
        &self,
        context: &TurnContext,
        call: &ToolCall,
    ) -> Result<(String, ToolOutcome, bool)> {
        if context.cancel.is_cancelled() {
            return Err(NoniusError::Cancelled);
        }
        let denial = self
            .dispatch_hooks(
                context,
                HookRequest::new("before_tool", &self.config.session_id, context.turn_id)
                    .tool(&call.name)
                    .input(&call.input),
                true,
            )
            .await?;
        if let Some(reason) = denial {
            return Ok((
                format!("blocked by hook: {reason}"),
                ToolOutcome::Blocked,
                false,
            ));
        }

        let tool_context = self.tool_context(context)?;
        let result = if self.plan_questions
            && self.current_mode() == AgentMode::PlanOnly
            && call.name == "ask_question"
        {
            nonius_tools::ask_question::AskQuestionTool
                .execute(call.input.clone(), &tool_context)
                .await
        } else {
            self.execute_tool(context, &call.name, call.input.clone(), &tool_context)
                .await
        };
        if context.cancel.is_cancelled() {
            return Err(NoniusError::Cancelled);
        }
        let (content, outcome, truncated) = match result {
            Ok(output) => (output.text, ToolOutcome::Succeeded, output.truncated),
            Err(NoniusError::Cancelled) => return Err(NoniusError::Cancelled),
            Err(error) => (error.to_string(), ToolOutcome::Failed, false),
        };
        let result_text = if truncated {
            format!("{content}\n[output truncated]")
        } else {
            content.clone()
        };
        self.dispatch_hooks(
            context,
            HookRequest::new("after_tool", &self.config.session_id, context.turn_id)
                .tool(&call.name)
                .input(&call.input)
                .result(&result_text, !matches!(outcome, ToolOutcome::Succeeded)),
            false,
        )
        .await?;
        Ok((content, outcome, truncated))
    }

    async fn compact_if_needed(
        &self,
        context: &TurnContext,
        history: &mut Vec<Message>,
        system_message: &Message,
        tools: &[ToolDefinition],
    ) -> Result<()> {
        let system_text = message_text(system_message);
        let Some(plan) = plan_compaction(
            &system_text,
            tools,
            history,
            &self.config.model,
            self.config.compaction_threshold,
            self.config.preserve_recent_messages,
        ) else {
            return Ok(());
        };
        self.apply_compaction(context, history, plan).await
    }

    async fn apply_compaction(
        &self,
        context: &TurnContext,
        history: &mut Vec<Message>,
        mut plan: CompactionPlan,
    ) -> Result<()> {
        preserve_tool_call_pairs(&mut plan, history);
        if plan.messages_to_summarize.is_empty() {
            return Ok(());
        }
        let omitted_attachments = plan.messages_to_summarize.iter().any(has_binary_attachment);
        fit_summary_to_context(&mut plan, &self.config.model)?;

        let mut request = ChatRequest::new(self.config.model.id.clone(), plan.summary_request()?);
        request.max_tokens = Some(self.config.model.max_output);
        let response = self.stream_response(context, request, false).await?;
        if !response.tool_calls.is_empty() {
            return Err(NoniusError::Provider(
                "provider sent a tool call while summarizing history".into(),
            ));
        }
        if response.text.trim().is_empty() {
            return Err(NoniusError::Provider(
                "provider returned an empty summary during compaction".into(),
            ));
        }

        let mut summary = format!("Previous conversation summary:\n{}", response.text.trim());
        if omitted_attachments {
            summary.push_str("\n\n[omitted: binary attachment]");
        }
        let mut replacement = vec![Message::new(Role::Assistant, summary)];
        replacement.extend(plan.recent_messages);
        let session_id = self.config.session_id.clone();
        let stored = self
            .store_call(move |store| store.replace_messages(&session_id, replacement))
            .await?;
        *history = stored.into_iter().map(|message| message.message).collect();
        Ok(())
    }

    async fn stream_response(
        &self,
        context: &TurnContext,
        request: ChatRequest,
        display_text: bool,
    ) -> Result<ProviderResponse> {
        let reservation = Mutex::new(ReservationGuard::new(
            Arc::clone(&self.store),
            self.config.session_id.clone(),
            self.config.model.id.clone(),
        ));
        let StartedStream {
            model_id,
            mut stream,
            fallback,
        } = self
            .config
            .fallbacks
            .start_with_admission(
                self.provider.as_ref(),
                request,
                Some(self.config.model.request_id()),
                &context.cancel,
                |request| self.guard.sanitize(request),
                |request| {
                    let budget = self.config.budget.clone();
                    let estimate = budget
                        .as_ref()
                        .map(|budget| budget.estimate(request))
                        .transpose();
                    let reservation = &reservation;
                    async move {
                        if let (Some(budget), Some(estimate)) = (budget, estimate?) {
                            let session_id = self.config.session_id.clone();
                            let charge = self
                                .store_call(move |store| {
                                    store.reserve_budget_cost(
                                        &session_id,
                                        &budget.catalog,
                                        budget.limit,
                                        estimate,
                                    )
                                })
                                .await?;
                            let previous = reservation
                                .lock()
                                .map_err(|_| {
                                    NoniusError::Internal(
                                        "budget reservation lock is unavailable".into(),
                                    )
                                })?
                                .replace(charge);
                            if let Some(previous) = previous {
                                let session_id = self.config.session_id.clone();
                                let model_id = self.config.model.id.clone();
                                self.store_call(move |store| {
                                    store.record_usage_with_reservation(
                                        &session_id,
                                        Some(&model_id),
                                        TokenUsage::default(),
                                        Some((previous, 0.0)),
                                    )
                                })
                                .await?;
                            }
                        }
                        Ok(())
                    }
                },
            )
            .await?;
        if let Some(fallback) = fallback {
            context.events.emit(Event::ProviderFallback {
                turn_id: context.turn_id,
                from_model: fallback.from_model,
                to_model: model_id.clone(),
                provider: fallback.provider,
            });
        }
        let reservation = reservation
            .into_inner()
            .map_err(|_| NoniusError::Internal("budget reservation lock is unavailable".into()))?
            .take();
        self.collect_response(context, &mut stream, &model_id, display_text, reservation)
            .await
    }

    async fn collect_response(
        &self,
        context: &TurnContext,
        stream: &mut ProviderStream,
        model_id: &str,
        display_text: bool,
        reservation: Option<CostReservation>,
    ) -> Result<ProviderResponse> {
        let mut response = ProviderResponse::default();
        loop {
            let item = tokio::select! {
                _ = context.cancel.cancelled() => {
                    self.finish_failed_response(context, &response, model_id, display_text, reservation).await?;
                    return Err(NoniusError::Cancelled);
                }
                item = stream.next() => item,
            };
            match item {
                Some(Ok(StreamEvent::TextDelta { text })) => {
                    if display_text {
                        context.events.emit(Event::TextDelta {
                            turn_id: context.turn_id,
                            text: text.clone(),
                        });
                    }
                    response.text.push_str(&text);
                }
                Some(Ok(StreamEvent::ToolCallDelta {
                    index,
                    id,
                    name,
                    arguments_delta,
                })) => {
                    if let Err(error) = response.add_tool_delta(index, id, name, arguments_delta) {
                        self.finish_failed_response(
                            context,
                            &response,
                            model_id,
                            display_text,
                            reservation,
                        )
                        .await?;
                        return Err(error);
                    }
                }
                Some(Ok(StreamEvent::Usage { usage })) => {
                    response.usage.merge(&usage);
                    response.has_usage = true;
                }
                Some(Ok(StreamEvent::Finished { .. })) => break,
                Some(Err(error)) => {
                    self.finish_failed_response(
                        context,
                        &response,
                        model_id,
                        display_text,
                        reservation,
                    )
                    .await?;
                    return Err(error);
                }
                None => {
                    self.finish_failed_response(
                        context,
                        &response,
                        model_id,
                        display_text,
                        reservation,
                    )
                    .await?;
                    return Err(NoniusError::Provider(
                        "provider stream ended before the Finished event".into(),
                    ));
                }
            }
        }

        self.record_usage(
            context,
            model_id,
            &response,
            reservation.map(|charge| (charge, 0.0)),
        )
        .await?;
        match response.parse_tool_calls() {
            Ok(tool_calls) => {
                response.tool_calls = tool_calls;
                Ok(response)
            }
            Err(error) => {
                self.persist_partial_text(&response.text, display_text)
                    .await?;
                Err(error)
            }
        }
    }

    async fn finish_failed_response(
        &self,
        context: &TurnContext,
        response: &ProviderResponse,
        model_id: &str,
        display_text: bool,
        reservation: Option<CostReservation>,
    ) -> Result<()> {
        let partial = reservation.map(|charge| {
            let reported = self
                .config
                .budget
                .as_ref()
                .and_then(|budget| budget.catalog.get(model_id))
                .and_then(|model| model.cost_usd(&response.usage))
                .unwrap_or_default();
            (charge, (charge.estimated_usd - reported).max(0.0))
        });
        self.record_usage(context, model_id, response, partial)
            .await?;
        self.persist_partial_text(&response.text, display_text)
            .await
    }

    async fn persist_partial_text(&self, text: &str, display_text: bool) -> Result<()> {
        if display_text && !text.is_empty() {
            self.append_message(Message::new(Role::Assistant, text))
                .await?;
        }
        Ok(())
    }

    async fn record_usage(
        &self,
        context: &TurnContext,
        model_id: &str,
        response: &ProviderResponse,
        reservation: Option<(CostReservation, f64)>,
    ) -> Result<()> {
        if !response.has_usage {
            // Retain estimated cost reservation when a completed response omits usage data.
            return Ok(());
        }
        let session_id = self.config.session_id.clone();
        let model_id = model_id.to_owned();
        let usage = response.usage;
        self.store_call(move |store| {
            store.record_usage_with_reservation(&session_id, Some(&model_id), usage, reservation)
        })
        .await?;
        context.events.emit(Event::Usage {
            turn_id: context.turn_id,
            usage,
        });
        Ok(())
    }

    async fn load_history_with_input(&self, input: Message) -> Result<Vec<Message>> {
        let session_id = self.config.session_id.clone();
        self.store_call(move |store| {
            if store.get_session(&session_id)?.is_none() {
                return Err(SessionError::SessionNotFound(session_id.clone()));
            }
            store.append_message(&session_id, input)?;
            Ok(reconcile_tool_history(
                store
                    .messages(&session_id)?
                    .into_iter()
                    .map(|stored| stored.message),
            ))
        })
        .await
    }

    async fn append_message(&self, message: Message) -> Result<()> {
        let session_id = self.config.session_id.clone();
        self.store_call(move |store| store.append_message(&session_id, message))
            .await?;
        Ok(())
    }

    async fn store_call<T, F>(&self, operation: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut SessionStore) -> std::result::Result<T, SessionError> + Send + 'static,
    {
        let store = Arc::clone(&self.store);
        tokio::task::spawn_blocking(move || {
            let mut store = store
                .lock()
                .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
            operation(&mut store).map_err(|error| match error {
                SessionError::Budget(message) => NoniusError::Config(message),
                error => NoniusError::Internal(format!("session store: {error}")),
            })
        })
        .await
        .map_err(|error| NoniusError::Internal(format!("session store thread failed: {error}")))?
    }

    async fn build_prompt(
        &self,
        context: &TurnContext,
        mode: AgentMode,
        tools: &[ToolDefinition],
    ) -> Result<nonius_prompt::BuiltPrompt> {
        let mut runtime_context = Vec::new();
        if mode == AgentMode::Build {
            runtime_context.extend(self.tools.runtime_context());
            if let Some(mcp) = &self.mcp {
                runtime_context.extend(mcp.runtime_context());
            }
            match *self.config.decision_mode.borrow() {
                DecisionMode::Ask if tools.iter().any(|tool| tool.name == "ask_question") => {
                    runtime_context.push("Use ask_question before making a consequential choice that the user has not delegated or already answered.".into());
                }
                DecisionMode::Ask => {}
                DecisionMode::Continue | DecisionMode::AutoApproveEdits => {
                    runtime_context.push("Make task decisions yourself using the user's stated goals. Continue with a reasonable assumption when needed. Respect permission requests and denials.".into());
                }
            }
        }
        if mode == AgentMode::Plan && tools.iter().any(|tool| tool.name == "ask_question") {
            runtime_context.push("Use ask_question when the planning request needs a choice or missing information from the user.".into());
        }
        let mut builder = PromptBuilder::new()
            .with_project_context(self.project_context.clone())
            .with_tools(tools.to_vec())
            .with_runtime_context(runtime_context)
            .with_plugins(self.plugins.clone())
            .with_output_style(self.config.output_style);
        if mode == AgentMode::Build {
            builder = builder.with_skills(&self.skills);
        }
        if let Some(memory) = &self.memory {
            match recall(memory.clone(), &context.cancel).await {
                Ok(notes) => builder = builder.with_recalled_memory(notes),
                Err(NoniusError::Cancelled) => return Err(NoniusError::Cancelled),
                Err(error) => context.events.emit(Event::Error {
                    message: error.to_string(),
                }),
            };
        }
        let mut prompt = builder.build()?;
        if mode == AgentMode::Plan {
            let instruction = "Plan mode is active: do not modify files or run commands. Provide a step-by-step plan the user can review.";
            match prompt.system_message.content.first_mut() {
                Some(ContentBlock::Text { text }) => {
                    text.push_str("\n\n# Mode plan\n");
                    text.push_str(instruction);
                }
                _ => {
                    return Err(NoniusError::Internal(
                        "system prompt has no text block".into(),
                    ))
                }
            }
        }
        Ok(prompt)
    }

    fn chat_request(
        &self,
        system_message: &Message,
        history: &[Message],
        tools: &[ToolDefinition],
    ) -> ChatRequest {
        let mut messages = Vec::with_capacity(history.len() + 1);
        messages.push(system_message.clone());
        messages.extend_from_slice(history);
        let mut request = ChatRequest::new(self.config.model.id.clone(), messages);
        request.max_tokens = Some(self.config.model.max_output);
        request.tools = tools.to_vec();
        request
    }

    fn tool_definitions(&self) -> Vec<ToolDefinition> {
        let mut definitions: Vec<ToolDefinition> = self
            .tools
            .definitions()
            .into_iter()
            .map(|definition| ToolDefinition {
                name: definition.name,
                description: definition.description,
                input_schema: definition.input_schema,
            })
            .collect();
        if let Some(mcp) = &self.mcp {
            let mut names: HashSet<String> = definitions
                .iter()
                .map(|definition| definition.name.clone())
                .collect();
            for definition in mcp.definitions() {
                if let Some(alias) = hermes_media_alias(&definition.name) {
                    if names.insert(alias.to_owned()) {
                        definitions.push(ToolDefinition {
                            name: alias.to_owned(),
                            description: format!(
                                "Hermes-compatible alias for MCP tool `{}`. {}",
                                definition.name, definition.description
                            ),
                            input_schema: definition.input_schema.clone(),
                        });
                    }
                }
                if names.insert(definition.name.clone()) {
                    definitions.push(ToolDefinition {
                        name: definition.name,
                        description: definition.description,
                        input_schema: definition.input_schema,
                    });
                }
            }
        }
        if self.subagents.is_some() && self.tools.get("task").is_none() {
            if let Some(manager) = &self.subagents {
                let runner: Arc<dyn TaskRunner> = manager.clone();
                let task = TaskTool::new(runner).definition();
                definitions.push(nonius_protocol::ToolDefinition {
                    name: task.name,
                    description: task.description,
                    input_schema: task.input_schema,
                });
                definitions.push(delegate_task_definition());
            }
        }
        definitions.push(session_search_definition());
        definitions.push(vision_analyze_definition());
        if which::which("ffmpeg").is_ok() {
            definitions.push(video_analyze_definition());
        }
        definitions
    }

    async fn execute_tool(
        &self,
        turn_context: &TurnContext,
        name: &str,
        arguments: Value,
        context: &ToolContext,
    ) -> Result<nonius_tools::ToolOutput> {
        if name == "session_search" {
            return self.search_sessions(arguments, context).await;
        }
        if name == "vision_analyze" {
            return self.vision_analyze(turn_context, arguments, context).await;
        }
        if name == "video_analyze" {
            return self.video_analyze(turn_context, arguments, context).await;
        }
        if matches!(name, "task" | "delegate_task") && self.tools.get(name).is_none() {
            if let Some(manager) = &self.subagents {
                let runner = manager.for_turn(turn_context);
                let tool =
                    TaskTool::new(runner).with_approvals(context.task_approval_handler().cloned());
                return tool.execute(arguments, context).await;
            }
        }
        if self.tools.get(name).is_some() {
            return self.tools.execute(name, arguments, context).await;
        }
        if let Some(mcp) = &self.mcp {
            if matches!(name, "image_generate" | "text_to_speech") {
                if let Some(route) = mcp
                    .definitions()
                    .into_iter()
                    .find(|definition| hermes_media_alias(&definition.name) == Some(name))
                {
                    return mcp.execute(&route.name, arguments, context).await;
                }
            }
            if mcp.contains(name) {
                return mcp.execute(name, arguments, context).await;
            }
        }
        Err(NoniusError::Tool {
            name: name.to_string(),
            message: "tool is not registered".into(),
        })
    }

    async fn vision_analyze(
        &self,
        turn_context: &TurnContext,
        arguments: Value,
        context: &ToolContext,
    ) -> Result<nonius_tools::ToolOutput> {
        let invalid = |message: &str| NoniusError::Tool {
            name: "vision_analyze".into(),
            message: message.into(),
        };
        let object = arguments
            .as_object()
            .ok_or_else(|| invalid("arguments must be an object"))?;
        if object
            .keys()
            .any(|key| key != "image_url" && key != "question")
        {
            return Err(invalid(
                "only local image paths are accepted; URLs and extra fields are unsupported",
            ));
        }
        let path = object
            .get("image_url")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("image_url must be a local image path"))?;
        let question = object
            .get("question")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("question must be a string"))?;
        if !self.config.model.supports_images || !self.provider.capabilities().images {
            return Err(invalid("active model or provider does not support images"));
        }
        let path = nonius_tools::resolve_existing_path(context, path, "vision_analyze").await?;
        let file = context.open_resolved_file(&path, "vision_analyze").await?;
        let worker = tokio::task::spawn_blocking(move || {
            nonius_attachments::prepare_verified_file_from_handle(
                path,
                file,
                &nonius_attachments::limits::AttachmentLimits::default(),
            )
        });
        let prepared = tokio::select! {
            _ = context.cancellation().cancelled() => return Err(NoniusError::Cancelled),
            result = worker => result
                .map_err(|_| invalid("image preparation stopped"))?
                .map_err(|error| invalid(&error.to_string()))?,
        };
        let (mime, data) = match prepared {
            nonius_attachments::PreparedAttachment::Image { mime, data } => (mime, data),
            _ => return Err(invalid("path must refer to a supported image")),
        };
        let request = ChatRequest::new(
            self.config.model.id.clone(),
            vec![Message::with_content(
                Role::User,
                vec![
                    ContentBlock::Text {
                        text: question.to_owned(),
                    },
                    ContentBlock::Image { mime, data },
                ],
            )],
        );
        let response = self.stream_response(turn_context, request, false).await?;
        Ok(nonius_tools::ToolOutput::new(response.text))
    }

    async fn video_analyze(
        &self,
        turn_context: &TurnContext,
        arguments: Value,
        context: &ToolContext,
    ) -> Result<nonius_tools::ToolOutput> {
        const MAX_VIDEO_BYTES: u64 = 100 * 1024 * 1024;
        let invalid = |message: &str| NoniusError::Tool {
            name: "video_analyze".into(),
            message: message.into(),
        };
        let object = arguments
            .as_object()
            .ok_or_else(|| invalid("arguments must be an object"))?;
        if object
            .keys()
            .any(|key| key != "video_url" && key != "question")
        {
            return Err(invalid("only local video paths are supported"));
        }
        let video = object
            .get("video_url")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("video_url must be a local video path"))?;
        let question = object
            .get("question")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("question must be a string"))?;
        if !self.config.model.supports_images || !self.provider.capabilities().images {
            return Err(invalid("active model or provider does not support images"));
        }
        let ffmpeg = which::which("ffmpeg")
            .map_err(|_| invalid("ffmpeg is required; install it and retry"))?;
        let source = nonius_tools::resolve_existing_path(context, video, "video_analyze").await?;
        let source_file = context.open_resolved_file(&source, "video_analyze").await?;
        if source_file
            .metadata()
            .map_err(|error| invalid(&error.to_string()))?
            .len()
            > MAX_VIDEO_BYTES
        {
            return Err(invalid("video exceeds 100 MiB limit"));
        }
        context
            .authorize_permission(PermissionRequest::command(
                "video_analyze",
                "ffmpeg extracts up to six frames from the approved local video",
            ))
            .await?;
        let directory = tempfile::Builder::new()
            .prefix(".nonius-video-")
            .tempdir_in(context.workspace_root())
            .map_err(|error| invalid(&format!("cannot create frame workspace: {error}")))?;
        let video_path = directory.path().join("input-video");
        let mut bytes = Vec::new();
        source_file
            .take(MAX_VIDEO_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| invalid(&format!("cannot read video: {error}")))?;
        if bytes.len() as u64 > MAX_VIDEO_BYTES {
            return Err(invalid("video exceeds 100 MiB limit"));
        }
        std::fs::write(&video_path, bytes)
            .map_err(|error| invalid(&format!("cannot stage video: {error}")))?;
        let pattern = directory.path().join("frame-%02d.jpg");
        let args = ["-nostdin", "-v", "error", "-i"]
            .into_iter()
            .map(str::to_owned)
            .chain([video_path.to_string_lossy().into_owned()])
            .chain(
                ["-vf", "fps=1/10,scale=512:-2", "-frames:v", "6"]
                    .into_iter()
                    .map(str::to_owned),
            )
            .chain([pattern.to_string_lossy().into_owned()])
            .collect::<Vec<_>>();
        let launch = nonius_sandbox::SandboxLaunch::prepare(
            context.os(),
            context.sandbox_policy(),
            context.workspace_root(),
            ffmpeg.as_os_str(),
            &args,
        )?;
        let executable = launch.program().to_owned();
        let args = launch.args().to_vec();
        let frame_dir = directory.path().to_path_buf();
        let workspace = frame_dir.clone();
        let cancellation = context.cancellation().clone();
        let timeout = context.command_timeout().min(Duration::from_secs(120));
        let process = tokio::task::spawn_blocking(move || {
            launch.run(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|error| {
                        NoniusError::Internal(format!("ffmpeg runtime failed: {error}"))
                    })?;
                runtime.block_on(nonius_tools::run_process(
                    "video_analyze",
                    &executable,
                    &args,
                    &workspace,
                    &cancellation,
                    timeout,
                    8192,
                ))
            })
        });
        let output = tokio::select! {
            _ = context.cancellation().cancelled() => return Err(NoniusError::Cancelled),
            result = process => result.map_err(|error| invalid(&format!("ffmpeg task failed: {error}")))??,
        };
        if !output.text.starts_with("[exit code: 0]") {
            return Err(invalid(&format!(
                "frame extraction failed: {}",
                output.text
            )));
        }
        let mut content = vec![ContentBlock::Text {
            text: question.to_owned(),
        }];
        for entry in std::fs::read_dir(&frame_dir).map_err(|error| invalid(&error.to_string()))? {
            let path = entry.map_err(|error| invalid(&error.to_string()))?.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("jpg") {
                continue;
            }
            let file = std::fs::File::open(&path).map_err(|error| invalid(&error.to_string()))?;
            let prepared = nonius_attachments::prepare_verified_file_from_handle(
                path,
                file,
                &nonius_attachments::limits::AttachmentLimits::default(),
            )
            .map_err(|error| invalid(&error.to_string()))?;
            if let nonius_attachments::PreparedAttachment::Image { mime, data } = prepared {
                content.push(ContentBlock::Image { mime, data });
            }
        }
        if content.len() == 1 {
            return Err(invalid("ffmpeg found no video frames to analyze"));
        }
        let request = ChatRequest::new(
            self.config.model.id.clone(),
            vec![Message::with_content(Role::User, content)],
        );
        let response = self.stream_response(turn_context, request, false).await?;
        Ok(nonius_tools::ToolOutput::new(response.text))
    }

    async fn search_sessions(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> Result<nonius_tools::ToolOutput> {
        let invalid = |message: &str| NoniusError::Tool {
            name: "session_search".into(),
            message: message.into(),
        };
        let object = arguments
            .as_object()
            .ok_or_else(|| invalid("arguments must be an object"))?;
        if object.keys().any(|key| key != "query" && key != "limit") {
            return Err(invalid("arguments contain an unknown field"));
        }
        let query = object
            .get("query")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("query must be a string"))?
            .to_owned();
        let limit = match object.get("limit") {
            None => 8,
            Some(value) => usize::try_from(
                value
                    .as_u64()
                    .ok_or_else(|| invalid("limit must be a positive integer"))?,
            )
            .unwrap_or(50)
            .clamp(1, 50),
        };
        let store = Arc::clone(&self.store);
        let search = tokio::task::spawn_blocking(move || {
            store
                .lock()
                .map_err(|_| {
                    SessionError::InvalidInput("session store lock is unavailable".into())
                })?
                .search_messages(&query, limit)
        });
        let rows = tokio::select! {
            _ = context.cancellation().cancelled() => return Err(NoniusError::Cancelled),
            result = search => result
                .map_err(|error| NoniusError::Internal(format!("session search task failed: {error}")))?
        }
        .map_err(|error| NoniusError::Tool {
            name: "session_search".into(),
            message: error.to_string(),
        })?;
        let output = serde_json::to_string(&rows).map_err(|error| {
            NoniusError::Internal(format!("session search result encoding failed: {error}"))
        })?;
        Ok(nonius_tools::ToolOutput::new(output))
    }

    fn tool_context(&self, context: &TurnContext) -> Result<ToolContext> {
        let approval_handler = match &self.tool_approval_handler {
            Some(handler) => Arc::clone(handler),
            None => Arc::new(RuntimeToolApproval {
                turn_id: context.turn_id,
                events: context.events.clone(),
                broker: context.approvals.clone(),
                cancellation: context.cancel.clone(),
                decision_mode: self.config.decision_mode.clone(),
            }),
        };
        Ok(
            ToolContext::new(&self.workspace_root, context.cancel.clone())?
                .with_external_file_trust(self.config.external_file_trust.clone())
                .with_sandbox_policy(self.config.sandbox_policy)
                .with_permission_manager(self.permissions.clone())
                .with_approval_handler(approval_handler.clone())
                .with_task_approval_handler(Some(approval_handler))
                .with_question_handler(Arc::new(RuntimeQuestion {
                    turn_id: context.turn_id,
                    events: context.events.clone(),
                    broker: context.questions.clone(),
                    cancellation: context.cancel.clone(),
                    decision_mode: self.config.decision_mode.clone(),
                }))
                .with_todos(self.todos.clone()),
        )
    }
}

fn session_search_definition() -> ToolDefinition {
    ToolDefinition {
        name: "session_search".into(),
        description: "Search saved Nonius conversations for matching messages.".into(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "Text to find in saved messages."},
                "limit": {"type": "integer", "minimum": 1, "maximum": 50}
            },
            "required": ["query"],
            "additionalProperties": false
        }),
    }
}

fn vision_analyze_definition() -> ToolDefinition {
    ToolDefinition {
        name: "vision_analyze".into(),
        description:
            "Analyze a workspace image or an approved external image with the active vision model."
                .into(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "image_url": {"type": "string", "description": "Workspace image path or explicitly attached local image path."},
                "question": {"type": "string", "description": "What to inspect or explain."}
            },
            "required": ["image_url", "question"],
            "additionalProperties": false
        }),
    }
}

fn video_analyze_definition() -> ToolDefinition {
    ToolDefinition {
        name: "video_analyze".into(),
        description: "Analyze a local video by extracting up to six frames with ffmpeg and querying the active vision model.".into(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "video_url": {"type": "string", "description": "Local video path; remote URLs are not fetched."},
                "question": {"type": "string", "description": "What to inspect in the video."}
            },
            "required": ["video_url", "question"],
            "additionalProperties": false
        }),
    }
}

fn hermes_media_alias(name: &str) -> Option<&'static str> {
    if !name.starts_with("mcp__") {
        return None;
    }
    let tool = name.rsplit("__").next()?.to_ascii_lowercase();
    if ["image_generate", "generate_image", "image_generation"].contains(&tool.as_str()) {
        Some("image_generate")
    } else if ["text_to_speech", "generate_speech", "speech_generation"].contains(&tool.as_str()) {
        Some("text_to_speech")
    } else {
        None
    }
}

fn delegate_task_definition() -> ToolDefinition {
    let mut definition = TaskTool::tool_definition();
    definition.name = "delegate_task".into();
    definition.description =
        "Delegate one or more tasks to Nonius subagents. Uses the same schema and controls as `task`."
            .into();
    ToolDefinition {
        name: definition.name,
        description: definition.description,
        input_schema: definition.input_schema,
    }
}

#[async_trait]
impl TurnRunner for AgentRunner {
    async fn run_turn(&self, context: TurnContext, mut input: UserInput) -> Result<()> {
        if context.cancel.is_cancelled() {
            return Err(NoniusError::Cancelled);
        }
        let mut skipped_attachment = false;
        if input
            .attachments
            .iter()
            .any(|attachment| matches!(attachment, Attachment::File { .. }))
        {
            let tools = self.tool_context(&context)?;
            let capabilities = self.provider.capabilities();
            let mut seen = HashSet::new();
            for attachment in std::mem::take(&mut input.attachments) {
                let Attachment::File { path } = attachment else {
                    input.attachments.push(attachment);
                    continue;
                };
                if !seen.insert(path.clone()) {
                    continue;
                }
                let raw = path.to_str().ok_or_else(|| {
                    NoniusError::Config("attachment path must be valid UTF-8".into())
                })?;
                let (path, allowed) = nonius_tools::resolve_attachment_path(&tools, raw).await?;
                if !allowed {
                    skipped_attachment = true;
                    input.text = nonius_attachments::path_resolver::remove_file_mentions(
                        &input.text,
                        &self.workspace_root,
                        &path,
                    );
                    continue;
                }
                if path.starts_with(&self.workspace_root) {
                    input.attachments.push(Attachment::File { path });
                    continue;
                }
                let file = tools.open_resolved_file(&path, "attachment").await?;
                let worker = tokio::task::spawn_blocking(move || {
                    nonius_attachments::prepare_verified_file_from_handle(
                        path,
                        file,
                        &nonius_attachments::limits::AttachmentLimits::default(),
                    )
                });
                let prepared = tokio::select! {
                    _ = context.cancel.cancelled() => return Err(NoniusError::Cancelled),
                    result = worker => result
                        .map_err(|error| NoniusError::Internal(error.to_string()))?
                        .map_err(|error| NoniusError::Config(error.to_string()))?,
                };
                input.attachments.push(
                    prepared.into_attachment(capabilities.pdf && self.config.model.supports_pdf),
                );
            }
        }
        if skipped_attachment && input.text.trim().is_empty() && input.attachments.is_empty() {
            context.events.emit(Event::TextDelta {
                turn_id: context.turn_id,
                text: "The remaining prompt has no text or attachments.".into(),
            });
            return Ok(());
        }
        let message = self.user_message(input)?;
        let preflight = ChatRequest::new(self.config.model.id.clone(), vec![message]);
        let sanitized = tokio::select! {
            _ = context.cancel.cancelled() => return Err(NoniusError::Cancelled),
            result = self.guard.sanitize(preflight) => result?,
        };
        let mut messages = sanitized.messages.into_iter();
        let message = messages
            .next()
            .ok_or_else(|| NoniusError::Internal("security guard removed user input".into()))?;
        if messages.next().is_some() || message.role != Role::User {
            return Err(NoniusError::Internal(
                "security guard changed the structure of user input".into(),
            ));
        }
        let mut history = self.load_history_with_input(message).await?;
        match self.current_mode() {
            AgentMode::Build => self.run_build(&context, &mut history).await,
            AgentMode::Plan | AgentMode::PlanOnly => self.run_plan(&context, &mut history).await,
        }
    }

    async fn run_tool(&self, context: TurnContext, name: String, arguments: String) -> Result<()> {
        if self.current_mode() != AgentMode::Build {
            return Err(NoniusError::Config(
                "direct tool invocation requires Build mode".into(),
            ));
        }
        let input: Value = serde_json::from_str(&arguments).map_err(|error| NoniusError::Tool {
            name: name.clone(),
            message: format!("arguments must be a JSON object: {error}"),
        })?;
        if !input.is_object() {
            return Err(NoniusError::Tool {
                name: name.clone(),
                message: "arguments must be a JSON object".into(),
            });
        }
        if self.tools.get(&name).is_none()
            && name.starts_with(nonius_mcp::TOOL_PREFIX)
            && self.mcp.is_some()
        {
            self.ensure_mcp(&context).await?;
        }
        let call = ToolCall {
            id: format!("direct-{}", context.turn_id),
            name,
            input,
        };
        let definitions = self.tool_definitions();
        self.run_tool_call(&context, &call, &definitions, true)
            .await?;
        Ok(())
    }

    async fn start_mcp(&self, context: TurnContext) -> Result<bool> {
        if self.current_mode() == AgentMode::Build {
            self.ensure_mcp(&context).await
        } else {
            Ok(true)
        }
    }

    async fn compact(&self, context: TurnContext) -> Result<(usize, usize)> {
        let session_id = self.config.session_id.clone();
        let stored = self
            .store_call(move |store| store.messages(&session_id))
            .await?;
        let mut history: Vec<Message> = stored.into_iter().map(|message| message.message).collect();
        let before = history.len();
        let Some(plan) = plan_compaction(
            "",
            &[],
            &history,
            &self.config.model,
            0.0,
            self.config.preserve_recent_messages,
        ) else {
            return Ok((before, before));
        };
        self.apply_compaction(&context, &mut history, plan).await?;
        Ok((before, history.len()))
    }
}

fn tool_result(id: String, content: String, is_error: bool) -> Message {
    Message::with_content(
        Role::Tool,
        vec![ContentBlock::ToolResult {
            tool_call_id: id,
            content,
            is_error,
        }],
    )
}

fn reconcile_tool_history(messages: impl IntoIterator<Item = Message>) -> Vec<Message> {
    let mut history = Vec::new();
    let mut pending = Vec::<String>::new();
    for message in messages {
        if message.role != Role::Tool {
            history.extend(pending.drain(..).map(|id| {
                tool_result(id, "No result was recorded for this tool call".into(), true)
            }));
        }
        for block in &message.content {
            match block {
                ContentBlock::ToolUse { id, .. } => pending.push(id.clone()),
                ContentBlock::ToolResult { tool_call_id, .. } => {
                    pending.retain(|id| id != tool_call_id);
                }
                _ => {}
            }
        }
        history.push(message);
    }
    history.extend(
        pending
            .into_iter()
            .map(|id| tool_result(id, "No result was recorded for this tool call".into(), true)),
    );
    history
}

struct RuntimeQuestion {
    turn_id: u64,
    events: nonius_runtime::EventSink,
    broker: nonius_runtime::QuestionBroker,
    cancellation: CancellationToken,
    decision_mode: watch::Sender<DecisionMode>,
}

#[async_trait]
impl QuestionHandler for RuntimeQuestion {
    async fn ask(
        &self,
        question: &str,
        options: Vec<String>,
        allow_custom: bool,
    ) -> Result<Option<String>> {
        if *self.decision_mode.borrow() != DecisionMode::Ask {
            return Err(NoniusError::Tool {
                name: "ask_question".into(),
                message: "Automatic decisions are enabled. Choose an option and continue without waiting for user input.".into(),
            });
        }
        let sequence = NEXT_APPROVAL_ID.fetch_add(1, Ordering::Relaxed);
        let call_id = format!("{}-question-{sequence}", self.turn_id);
        Ok(self
            .broker
            .request(
                &self.events,
                &self.cancellation,
                &call_id,
                question,
                options,
                allow_custom,
            )
            .await)
    }
}

struct RuntimeToolApproval {
    turn_id: u64,
    events: nonius_runtime::EventSink,
    broker: nonius_runtime::ApprovalBroker,
    cancellation: CancellationToken,
    decision_mode: watch::Sender<DecisionMode>,
}

#[async_trait]
impl ToolApprovalHandler for RuntimeToolApproval {
    async fn request_approval(
        &self,
        request: &PermissionRequest,
        reason: &str,
        diff: Option<&str>,
    ) -> Result<Approval> {
        if *self.decision_mode.borrow() == DecisionMode::AutoApproveEdits
            && request.action == PermissionAction::Write
            && !is_sensitive_nonius_path(&request.resource)
        {
            return Ok(Approval::Allow);
        }
        let sequence = NEXT_APPROVAL_ID.fetch_add(1, Ordering::Relaxed);
        let call_id = format!("{}-tool-approval-{sequence}", self.turn_id);
        let action = request.action.verb();
        let summary = if request.tool == nonius_protocol::op::EXTERNAL_FILE_APPROVAL {
            format!("Allow reading {:?}? {reason}", request.resource)
        } else {
            format!(
                "{} requests permission to {} '{}'. {}",
                request.tool, action, request.resource, reason
            )
        };
        Ok(self
            .broker
            .request(
                &self.events,
                &self.cancellation,
                &call_id,
                &request.tool,
                &summary,
                diff,
            )
            .await)
    }
}

fn is_sensitive_nonius_path(resource: &str) -> bool {
    let normalized = resource.replace('\\', "/");
    let components: Vec<&str> = normalized
        .split('/')
        .filter(|segment| !segment.is_empty() && *segment != ".")
        .collect();
    if components.last() == Some(&"nonius.toml") {
        return true;
    }
    components
        .windows(2)
        .any(|pair| pair[0] == ".nonius" && (pair[1] == "cron" || pair[1] == "config.toml"))
}

struct RuntimeMcpApproval {
    turn_id: u64,
    events: nonius_runtime::EventSink,
    broker: nonius_runtime::ApprovalBroker,
    cancellation: CancellationToken,
}

#[async_trait]
impl McpApprovalHandler for RuntimeMcpApproval {
    async fn approve_server(
        &self,
        name: &str,
        summary: &str,
        cancel: &CancellationToken,
    ) -> Result<Approval> {
        let call_id = format!("mcp-start:{}:{name}", self.turn_id);
        let summary = format!("Start MCP server '{name}'.\n{summary}");
        Ok(tokio::select! {
            biased;
            _ = self.cancellation.cancelled() => Approval::Deny,
            _ = cancel.cancelled() => Approval::Deny,
            decision = self.broker.request(
                &self.events,
                &self.cancellation,
                &call_id,
                "mcp",
                &summary,
                None,
            ) => decision,
        })
    }
}

#[derive(Default)]
struct ProviderResponse {
    text: String,
    usage: TokenUsage,
    has_usage: bool,
    pending_calls: BTreeMap<u32, PendingToolCall>,
    tool_calls: Vec<ToolCall>,
}

impl ProviderResponse {
    fn add_tool_delta(
        &mut self,
        index: u32,
        id: Option<String>,
        name: Option<String>,
        arguments_delta: String,
    ) -> Result<()> {
        if !self.pending_calls.contains_key(&index)
            && self.pending_calls.len() >= MAX_TOOL_CALLS_PER_RESPONSE
        {
            return Err(NoniusError::Provider(
                "provider sent too many tool calls in one response".into(),
            ));
        }
        let call = self.pending_calls.entry(index).or_default();
        if let Some(id) = id {
            if id.is_empty() || id.len() > 256 || call.id.as_ref().is_some_and(|old| old != &id) {
                return Err(NoniusError::Provider(
                    "provider tool call ID is invalid or changed during the stream".into(),
                ));
            }
            call.id = Some(id);
        }
        if let Some(name) = name {
            if name.is_empty()
                || name.len() > 128
                || call.name.as_ref().is_some_and(|old| old != &name)
            {
                return Err(NoniusError::Provider(
                    "provider tool call name is invalid or changed during the stream".into(),
                ));
            }
            call.name = Some(name);
        }
        if call.arguments.len().saturating_add(arguments_delta.len()) > MAX_TOOL_ARGUMENT_BYTES {
            return Err(NoniusError::Provider(
                "provider tool call arguments exceed the 1 MiB limit".into(),
            ));
        }
        call.arguments.push_str(&arguments_delta);
        Ok(())
    }

    fn parse_tool_calls(&self) -> Result<Vec<ToolCall>> {
        let mut ids = HashSet::new();
        self.pending_calls
            .values()
            .map(|pending| {
                let id = pending
                    .id
                    .clone()
                    .ok_or_else(|| NoniusError::Provider("provider tool call has no ID".into()))?;
                let name = pending.name.clone().ok_or_else(|| {
                    NoniusError::Provider("provider tool call has no name".into())
                })?;
                if !ids.insert(id.clone()) {
                    return Err(NoniusError::Provider(
                        "provider sent a duplicate tool call ID".into(),
                    ));
                }
                let input: Value = if pending.arguments.is_empty() {
                    serde_json::json!({})
                } else {
                    serde_json::from_str(&pending.arguments).map_err(|error| {
                        NoniusError::Provider(format!(
                            "arguments for tool call '{name}' are not valid JSON: {error}"
                        ))
                    })?
                };
                if !input.is_object() {
                    return Err(NoniusError::Provider(format!(
                        "arguments for tool call '{name}' must be a JSON object"
                    )));
                }
                Ok(ToolCall { id, name, input })
            })
            .collect()
    }
}

#[derive(Default)]
struct PendingToolCall {
    id: Option<String>,
    name: Option<String>,
    arguments: String,
}

struct ToolCall {
    id: String,
    name: String,
    input: Value,
}

fn assistant_message(response: &ProviderResponse, include_tool_calls: bool) -> Message {
    let mut content = Vec::new();
    if !response.text.is_empty() {
        content.push(ContentBlock::Text {
            text: response.text.clone(),
        });
    }
    if include_tool_calls {
        content.extend(
            response
                .tool_calls
                .iter()
                .map(|call| ContentBlock::ToolUse {
                    id: call.id.clone(),
                    name: call.name.clone(),
                    input: call.input.clone(),
                }),
        );
    }
    Message::with_content(Role::Assistant, content)
}

fn message_text(message: &Message) -> String {
    message
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

struct ReservationGuard {
    store: SharedSessionStore,
    session_id: String,
    model_id: String,
    charge: Option<CostReservation>,
}

impl ReservationGuard {
    fn new(store: SharedSessionStore, session_id: String, model_id: String) -> Self {
        Self {
            store,
            session_id,
            model_id,
            charge: None,
        }
    }

    fn replace(&mut self, charge: CostReservation) -> Option<CostReservation> {
        self.charge.replace(charge)
    }

    fn take(&mut self) -> Option<CostReservation> {
        self.charge.take()
    }
}

impl Drop for ReservationGuard {
    fn drop(&mut self) {
        if let Some(charge) = self.charge.take() {
            if let Ok(mut store) = self.store.lock() {
                let _ = store.record_usage_with_reservation(
                    &self.session_id,
                    Some(&self.model_id),
                    TokenUsage::default(),
                    Some((charge, 0.0)),
                );
            }
        }
    }
}

fn has_binary_attachment(message: &Message) -> bool {
    message.content.iter().any(|block| {
        matches!(
            block,
            ContentBlock::Image { .. } | ContentBlock::Document { .. }
        )
    })
}

const COMPACTION_TRUNCATION_SUFFIX: &str = "\n[truncated]";

fn fit_summary_to_context(
    plan: &mut CompactionPlan,
    model: &nonius_models::ModelInfo,
) -> Result<()> {
    let budget = model.context_window.saturating_sub(model.max_output).max(1);
    let single_msg_chars = (budget as usize).max(64);
    let mut omitted_count = 0usize;
    let mut omitted_attachments = false;
    loop {
        let candidate = plan.summary_request()?;
        let estimated = nonius_prompt::compaction::estimate_prompt_tokens("", &[], &candidate);
        if estimated <= budget {
            break;
        }
        let min_chars = if plan.messages_to_summarize.len() > 1 {
            single_msg_chars
        } else {
            64
        };
        let longest = plan
            .messages_to_summarize
            .iter()
            .enumerate()
            .flat_map(|(msg_idx, msg)| {
                msg.content
                    .iter()
                    .enumerate()
                    .filter_map(move |(block_idx, block)| {
                        let text = match block {
                            ContentBlock::Text { text } => text.as_str(),
                            ContentBlock::ToolResult { content, .. } => content.as_str(),
                            _ => return None,
                        };
                        let base = text
                            .strip_suffix(COMPACTION_TRUNCATION_SUFFIX)
                            .unwrap_or(text);
                        Some((msg_idx, block_idx, base.chars().count()))
                    })
            })
            .max_by_key(|&(_, _, len)| len);
        if let Some((msg_idx, block_idx, len)) = longest.filter(|&(_, _, len)| len > min_chars) {
            let target = (len / 2).max(32);
            let block = &mut plan.messages_to_summarize[msg_idx].content[block_idx];
            match block {
                ContentBlock::Text { text } => truncate_text_in_place(text, target),
                ContentBlock::ToolResult { content, .. } => truncate_text_in_place(content, target),
                _ => {}
            }
            continue;
        }
        if plan.messages_to_summarize.len() <= 1 {
            break;
        }
        let dropped = plan.messages_to_summarize.remove(0);
        if has_binary_attachment(&dropped) {
            omitted_attachments = true;
        }
        omitted_count += 1;
    }
    if omitted_count > 0 {
        let note = if omitted_attachments {
            format!(
                "[{omitted_count} older messages truncated to fit compaction context limit; [omitted: binary attachment]]"
            )
        } else {
            format!("[{omitted_count} older messages truncated to fit compaction context limit]")
        };
        plan.messages_to_summarize
            .insert(0, Message::new(Role::User, note));
    }
    Ok(())
}

fn truncate_text_in_place(text: &mut String, max_chars: usize) {
    let base = text
        .strip_suffix(COMPACTION_TRUNCATION_SUFFIX)
        .unwrap_or(text.as_str());
    if let Some((byte_idx, _)) = base.char_indices().nth(max_chars) {
        let mut out = String::with_capacity(byte_idx + COMPACTION_TRUNCATION_SUFFIX.len());
        out.push_str(&base[..byte_idx]);
        out.push_str(COMPACTION_TRUNCATION_SUFFIX);
        *text = out;
    }
}

fn preserve_tool_call_pairs(plan: &mut CompactionPlan, history: &[Message]) {
    let mut split_at = plan.messages_to_summarize.len();
    loop {
        let mut results_after = HashSet::<&str>::new();
        for message in &history[split_at..] {
            for block in &message.content {
                if let ContentBlock::ToolResult { tool_call_id, .. } = block {
                    results_after.insert(tool_call_id.as_str());
                }
            }
        }
        let mut open_calls = BTreeMap::<String, usize>::new();
        for (index, message) in history[..split_at].iter().enumerate() {
            for block in &message.content {
                match block {
                    ContentBlock::ToolUse { id, .. } => {
                        if results_after.contains(id.as_str()) {
                            open_calls.insert(id.clone(), index);
                        }
                    }
                    ContentBlock::ToolResult { tool_call_id, .. } => {
                        open_calls.remove(tool_call_id);
                    }
                    ContentBlock::Text { .. }
                    | ContentBlock::Image { .. }
                    | ContentBlock::Document { .. } => {}
                }
            }
        }
        let Some(earliest_open_call) = open_calls.values().copied().min() else {
            break;
        };
        if earliest_open_call == split_at {
            break;
        }
        split_at = earliest_open_call;
    }
    plan.messages_to_summarize = history[..split_at].to_vec();
    plan.recent_messages = history[split_at..].to_vec();
}

impl AgentRunner {
    fn user_message(&self, input: UserInput) -> Result<Message> {
        let mut content = vec![ContentBlock::Text { text: input.text }];
        for attachment in input.attachments {
            match attachment {
                Attachment::Image { mime, data } => {
                    if !self.config.model.supports_images || !self.provider.capabilities().images {
                        return Err(NoniusError::Config(format!(
                            "model '{}' or provider '{}' does not support images",
                            self.config.model.id,
                            self.provider.name()
                        )));
                    }
                    content.push(ContentBlock::Image { mime, data });
                }
                Attachment::Document {
                    mime,
                    filename,
                    data,
                } => {
                    if !self.config.model.supports_pdf || !self.provider.capabilities().pdf {
                        return Err(NoniusError::Config(format!(
                            "model '{}' or provider '{}' does not support document attachments",
                            self.config.model.id,
                            self.provider.name()
                        )));
                    }
                    content.push(ContentBlock::Document {
                        mime,
                        filename,
                        data,
                    });
                }
                Attachment::Text {
                    filename,
                    content: text,
                } => {
                    content.push(ContentBlock::Text {
                        text: format!("Attached file '{filename}':\n\n{text}"),
                    });
                }
                Attachment::File { path } => content.push(ContentBlock::Text {
                    text: format!(
                        "Attached file: {}. Use the read tool if the file is text.",
                        path.display()
                    ),
                }),
            }
        }
        Ok(Message::with_content(Role::User, content))
    }
}

/// Return `true` only when a Plan-mode reply proposes an actionable edit/build plan
/// rather than plain conversational Q&A.
fn looks_like_actionable_plan(text: &str) -> bool {
    let lower = text.to_lowercase();
    let has_plan_heading = lower.contains("## plan")
        || lower.contains("## steps")
        || lower.contains("implementation plan")
        || lower.contains("proposed changes")
        || lower.contains("files to edit");
    let has_checklist = text.lines().any(|l| {
        let t = l.trim_start();
        t.starts_with("- [ ]") || t.starts_with("* [ ]")
    });
    let numbered_steps = text
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
            digits > 0 && t[digits..].starts_with(". ")
        })
        .count();
    has_plan_heading || has_checklist || numbered_steps >= 2
}

#[cfg(test)]
mod tests {
    #[test]
    fn plain_qa_does_not_trigger_actionable_plan_approval() {
        assert!(!super::looks_like_actionable_plan(
            "Hello! How can I help you today?"
        ));
        assert!(!super::looks_like_actionable_plan(
            "Rust ownership prevents data races at compile time."
        ));
        assert!(super::looks_like_actionable_plan(
            "## Plan\n1. Edit src/lib.rs\n2. Run tests"
        ));
        assert!(super::looks_like_actionable_plan(
            "- [ ] Update Cargo.toml\n- [ ] Rebuild"
        ));
    }
    use super::*;

    #[test]
    fn hermes_media_aliases_match_only_supported_mcp_names() {
        assert_eq!(
            hermes_media_alias("mcp__media__text_to_speech"),
            Some("text_to_speech")
        );
        assert_eq!(
            hermes_media_alias("mcp__media__generate_image"),
            Some("image_generate")
        );
        assert_eq!(hermes_media_alias("mcp__media__list_voices"), None);
        assert_eq!(hermes_media_alias("text_to_speech"), None);
        assert_eq!(video_analyze_definition().name, "video_analyze");
        assert_eq!(
            video_analyze_definition().input_schema["required"],
            serde_json::json!(["video_url", "question"])
        );
    }
    use nonius_sandbox::SandboxPolicy;
    use std::path::Path;

    #[test]
    fn legacy_tool_calls_get_a_result_before_the_next_user_message() {
        let assistant = Message::with_content(
            Role::Assistant,
            vec![ContentBlock::ToolUse {
                id: "missing".into(),
                name: "write".into(),
                input: serde_json::json!({}),
            }],
        );
        let user = Message::new(Role::User, "Continue");
        let history = reconcile_tool_history([assistant.clone(), user.clone()]);
        assert_eq!(history[0], assistant);
        assert!(matches!(
            history[1].content.as_slice(),
            [ContentBlock::ToolResult { tool_call_id, is_error: true, .. }] if tool_call_id == "missing"
        ));
        assert_eq!(history[2], user);
        assert_eq!(reconcile_tool_history(history.clone()), history);
    }

    #[test]
    fn compaction_moves_an_unmatched_tool_call_into_the_recent_history() {
        let history = vec![
            Message::new(Role::User, "old"),
            Message::with_content(
                Role::Assistant,
                vec![ContentBlock::ToolUse {
                    id: "call-1".into(),
                    name: "read".into(),
                    input: serde_json::json!({"path": "src/lib.rs"}),
                }],
            ),
            Message::with_content(
                Role::Tool,
                vec![ContentBlock::ToolResult {
                    tool_call_id: "call-1".into(),
                    content: "contents".into(),
                    is_error: false,
                }],
            ),
            Message::new(Role::User, "latest"),
        ];
        let mut plan = CompactionPlan {
            estimated_tokens: 10_000,
            messages_to_summarize: history[..2].to_vec(),
            recent_messages: history[2..].to_vec(),
        };

        preserve_tool_call_pairs(&mut plan, &history);

        assert_eq!(plan.messages_to_summarize, history[..1].to_vec());
        assert_eq!(plan.recent_messages, history[1..].to_vec());
        assert!(plan.recent_messages.iter().any(|message| {
            message
                .content
                .iter()
                .any(|block| matches!(block, ContentBlock::ToolResult { tool_call_id, .. } if tool_call_id == "call-1"))
        }));
    }

    #[test]
    fn accepts_json_object_arguments_and_rejects_non_object_arguments() {
        let mut response = ProviderResponse::default();
        response
            .add_tool_delta(
                0,
                Some("call-1".into()),
                Some("read".into()),
                r#"{"path":"src/lib.rs"}"#.into(),
            )
            .unwrap();
        assert_eq!(
            response.parse_tool_calls().unwrap()[0].input["path"],
            "src/lib.rs"
        );

        let mut response = ProviderResponse::default();
        response
            .add_tool_delta(0, Some("call-1".into()), Some("read".into()), "[]".into())
            .unwrap();
        assert!(response.parse_tool_calls().is_err());
    }

    #[test]
    fn validates_agent_configuration_and_uses_build_defaults() {
        let config = AgentConfig::new(
            "s1",
            Path::new("."),
            nonius_models::ModelInfo::fallback("m"),
        );
        assert_eq!(config.mode, AgentMode::Build);
        assert_eq!(config.sandbox_policy, SandboxPolicy::WorkspaceWrite);
        assert!(config.validate().is_ok());

        let mut invalid = config;
        invalid.max_tool_rounds = 0;
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn assistant_tool_messages_use_protocol_content_blocks() {
        let response = ProviderResponse {
            text: "checking".into(),
            tool_calls: vec![ToolCall {
                id: "call-1".into(),
                name: "read".into(),
                input: serde_json::json!({"path": "src/lib.rs"}),
            }],
            ..ProviderResponse::default()
        };

        assert_eq!(
            assistant_message(&response, true),
            Message::with_content(
                Role::Assistant,
                vec![
                    ContentBlock::Text {
                        text: "checking".into(),
                    },
                    ContentBlock::ToolUse {
                        id: "call-1".into(),
                        name: "read".into(),
                        input: serde_json::json!({"path": "src/lib.rs"}),
                    },
                ]
            )
        );
    }

    #[test]
    fn unmatched_tool_use_at_zero_does_not_skip_compaction_silently() {
        let history = vec![
            Message::with_content(
                Role::Assistant,
                vec![ContentBlock::ToolUse {
                    id: "orphan-call".into(),
                    name: "read".into(),
                    input: serde_json::json!({"path": "missing.rs"}),
                }],
            ),
            Message::new(Role::User, "follow-up"),
            Message::new(Role::Assistant, "response"),
            Message::new(Role::User, "latest"),
        ];
        let mut plan = CompactionPlan {
            estimated_tokens: 10_000,
            messages_to_summarize: history[..3].to_vec(),
            recent_messages: history[3..].to_vec(),
        };

        preserve_tool_call_pairs(&mut plan, &history);

        assert_eq!(plan.messages_to_summarize, history[..3].to_vec());
        assert_eq!(plan.recent_messages, history[3..].to_vec());
    }

    #[test]
    fn auto_approve_edits_skips_sensitive_nonius_paths() {
        assert!(is_sensitive_nonius_path(".nonius/cron/jobs.json"));
        assert!(is_sensitive_nonius_path(
            "/workspace/.nonius/cron/jobs.json"
        ));
        assert!(is_sensitive_nonius_path(r".nonius\cron\jobs.json"));
        assert!(is_sensitive_nonius_path(".nonius/config.toml"));
        assert!(is_sensitive_nonius_path("./.nonius/config.toml"));
        assert!(is_sensitive_nonius_path("/workspace/.nonius/config.toml"));
        assert!(is_sensitive_nonius_path("nonius.toml"));
        assert!(is_sensitive_nonius_path("/workspace/nonius.toml"));
        assert!(!is_sensitive_nonius_path("src/main.rs"));
        assert!(!is_sensitive_nonius_path("src/cron.rs"));
        assert!(!is_sensitive_nonius_path(".nonius/notes.md"));
    }
}
