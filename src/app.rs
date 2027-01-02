use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::time::Instant;
use tokio::sync::{mpsc, oneshot};

use crate::agent::{
    AgentConfig, AgentUpdate, TokenUsage, list_ollama_models, run_agent_task, run_compact_task,
    run_watch_subagent_and_report,
};
use crate::commands::matching_commands;
use crate::config::{ALL_PRESETS, ProviderPreset, SavedConfig, save_config};
use crate::sessions::{SessionData, list_sessions, new_session_id, now_epoch_secs, save_session};
use crate::tools::{
    ContainerSummary, K8sProfileSummary, WatchSnapshot, check_docker_daemon, execute_tool,
    fetch_container_logs, inspect_container_quick, k8s_cluster_action_quick,
    list_containers_snapshot, list_k8s_profiles_snapshot, probe_container_watch,
    stop_container_quick,
};

pub const SPINNER_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionMode {
    Auto,
    Ask,
    Plan,
}

impl PermissionMode {
    pub fn next(self) -> Self {
        match self {
            PermissionMode::Auto => PermissionMode::Ask,
            PermissionMode::Ask => PermissionMode::Plan,
            PermissionMode::Plan => PermissionMode::Auto,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PermissionMode::Auto => "Auto",
            PermissionMode::Ask => "Ask",
            PermissionMode::Plan => "Plan (Read-Only)",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum StepStatus {
    Running,
    Success,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolStep {
    pub name: String,
    pub status: StepStatus,
    pub detail: String,
    #[serde(default)]
    pub duration_secs: Option<f64>,
    #[serde(default)]
    pub output: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum FeedKind {
    UserPrompt,
    Info,
    StepTree,
    Success,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedEntry {
    pub kind: FeedKind,
    pub title: String,
    pub detail: Option<String>,
    #[serde(default)]
    pub steps: Vec<ToolStep>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupStep {
    PickProvider,
    EnterKey,
    EnterModel,
    EnterBaseUrl,
}

#[derive(Debug, Clone)]
pub struct SetupWizardState {
    pub step: SetupStep,
    pub preset_idx: usize,
    pub api_key: String,
    pub model: String,
    pub base_url: String,
}

impl SetupWizardState {
    pub fn new() -> Self {
        Self {
            step: SetupStep::PickProvider,
            preset_idx: 0,
            api_key: String::new(),
            model: ALL_PRESETS[0].default_model().to_string(),
            base_url: ALL_PRESETS[0].default_base_url().to_string(),
        }
    }

    pub fn preset(&self) -> ProviderPreset {
        ALL_PRESETS[self.preset_idx.min(ALL_PRESETS.len() - 1)]
    }
}

pub struct ToastState {
    pub message: String,
    pub is_error: bool,
    pub expires_at: Instant,
}

#[derive(Debug, Clone)]
pub struct ContainersModalState {
    pub items: Vec<ContainerSummary>,
    pub selected: usize,
    pub loading: bool,
    pub error: Option<String>,
    pub last_refreshed: Option<Instant>,
    pub peek_title: Option<String>,
    pub peek_body: Option<String>,
    pub peek_scroll: u16,
}

impl ContainersModalState {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            selected: 0,
            loading: true,
            error: None,
            last_refreshed: None,
            peek_title: None,
            peek_body: None,
            peek_scroll: 0,
        }
    }

    pub fn selected_item(&self) -> Option<&ContainerSummary> {
        if self.items.is_empty() {
            None
        } else {
            self.items.get(self.selected.min(self.items.len() - 1))
        }
    }
}

#[derive(Debug, Clone)]
pub struct K8sModalState {
    pub items: Vec<K8sProfileSummary>,
    pub selected: usize,
    pub loading: bool,
    pub busy_profile: Option<String>,
    pub error: Option<String>,
    pub last_refreshed: Option<Instant>,
}

impl K8sModalState {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            selected: 0,
            loading: true,
            busy_profile: None,
            error: None,
            last_refreshed: None,
        }
    }

    pub fn selected_item(&self) -> Option<&K8sProfileSummary> {
        if self.items.is_empty() {
            None
        } else {
            self.items.get(self.selected.min(self.items.len() - 1))
        }
    }
}

pub struct WatchState {
    pub container: String,
    pub snapshot: Option<WatchSnapshot>,
    pub cpu_history: Vec<f64>,
    pub cancel_tx: Option<oneshot::Sender<()>>,
}

pub struct ConfirmPrompt {
    pub title: String,
    pub detail: String,
    pub selected_yes: bool,
    pub reply: oneshot::Sender<bool>,
}

#[derive(Debug, Clone)]
pub struct ResumePickerState {
    pub query: String,
    pub selected: usize,
    pub sessions: Vec<SessionData>,
}

impl ResumePickerState {
    pub fn filtered(&self) -> Vec<&SessionData> {
        let q = self.query.trim().to_lowercase();
        if q.is_empty() {
            return self.sessions.iter().collect();
        }
        self.sessions
            .iter()
            .filter(|s| {
                s.title.to_lowercase().contains(&q)
                    || s.id.to_lowercase().contains(&q)
                    || s.workspace.display().to_string().to_lowercase().contains(&q)
            })
            .collect()
    }
}

#[derive(Default)]
pub struct FeedRenderCache {
    pub rendered_entries: usize,
    pub width: u16,
    pub show_step_logs: bool,
    pub lines: Vec<ratatui::text::Line<'static>>,
}

impl FeedRenderCache {
    pub fn invalidate(&mut self) {
        self.rendered_entries = 0;
        self.lines.clear();
    }
}

pub struct App {
    pub input: String,
    pub cursor: usize,
    pub input_history: Vec<String>,
    pub history_idx: Option<usize>,

    pub feed: Vec<FeedEntry>,
    pub feed_cache: FeedRenderCache,
    pub scroll_from_bottom: u16,

    pub workspace: PathBuf,
    pub docker_ok: bool,
    pub k8s_status: Option<String>,
    pub agent_config: AgentConfig,
    pub permission_mode: PermissionMode,

    pub session_id: String,
    pub session_title: String,
    pub chat_history: Vec<Value>,
    pub last_usage: Option<TokenUsage>,
    pub total_usage: TokenUsage,
    pub cached_context_stats: ContextStats,
    pub cached_files: Vec<String>,
    pub cached_files_at: Option<Instant>,
    pub resume_picker: Option<ResumePickerState>,
    pub pending_confirm: Option<ConfirmPrompt>,
    pub show_context_modal: bool,
    pub show_step_logs: bool,
    pub setup_wizard: Option<SetupWizardState>,
    pub containers_modal: Option<ContainersModalState>,
    pub k8s_modal: Option<K8sModalState>,
    pub watch_state: Option<WatchState>,
    pub toast: Option<ToastState>,

    pub is_busy: bool,
    pub is_streaming_reply: bool,
    pub status_label: String,
    pub progress: f64,
    pub task_started_at: Option<Instant>,
    pub step_started_at: Option<Instant>,
    pub spinner_tick: usize,
    pub cancel_tx: Option<oneshot::Sender<()>>,

    pub autocomplete_idx: usize,
    pub should_quit: bool,
    pub event_tx: mpsc::UnboundedSender<AgentUpdate>,
}

impl App {
    pub fn new(event_tx: mpsc::UnboundedSender<AgentUpdate>, initial_dir: Option<PathBuf>) -> Self {
        let workspace = initial_dir
            .and_then(|p| std::fs::canonicalize(&p).ok())
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let docker_ok = check_docker_daemon();
        let agent_config = AgentConfig::detect();

        let feed = vec![FeedEntry {
            kind: FeedKind::Info,
            title: format!(
                "BOX ready • Workspace: {} • Docker: {}",
                workspace.display(),
                if docker_ok { "connected" } else { "offline" }
            ),
            detail: Some(
                "Describe what to containerize & test (e.g. \"Dockerize this app and test it\"), or type / for commands."
                    .to_string(),
            ),
            steps: Vec::new(),
        }];

        Self {
            input: String::new(),
            cursor: 0,
            input_history: Vec::new(),
            history_idx: None,
            feed,
            feed_cache: FeedRenderCache::default(),
            scroll_from_bottom: 0,
            workspace,
            docker_ok,
            k8s_status: None,
            agent_config,
            permission_mode: PermissionMode::Auto,
            session_id: new_session_id(),
            session_title: String::new(),
            chat_history: Vec::new(),
            last_usage: None,
            total_usage: TokenUsage::default(),
            cached_context_stats: compute_context_stats(&[], None),
            cached_files: Vec::new(),
            cached_files_at: None,
            resume_picker: None,
            pending_confirm: None,
            show_context_modal: false,
            show_step_logs: false,
            setup_wizard: None,
            containers_modal: None,
            k8s_modal: None,
            watch_state: None,
            toast: None,
            is_busy: false,
            is_streaming_reply: false,
            status_label: String::new(),
            progress: 0.0,
            task_started_at: None,
            step_started_at: None,
            spinner_tick: 0,
            cancel_tx: None,
            autocomplete_idx: 0,
            should_quit: false,
            event_tx,
        }
    }

    pub fn push_feed(&mut self, kind: FeedKind, title: impl Into<String>, detail: Option<String>) {
        self.feed.push(FeedEntry {
            kind,
            title: title.into(),
            detail,
            steps: Vec::new(),
        });
        self.scroll_from_bottom = 0;
    }

    pub fn current_spinner(&self) -> &'static str {
        SPINNER_FRAMES[self.spinner_tick % SPINNER_FRAMES.len()]
    }

    pub fn elapsed_secs(&self) -> f64 {
        self.task_started_at
            .map(|t| t.elapsed().as_secs_f64())
            .unwrap_or(0.0)
    }

    pub fn insert_char(&mut self, c: char) {
        self.input.insert(self.cursor, c);
        self.cursor += c.len_utf8();
        self.autocomplete_idx = 0;
    }

    pub fn insert_str(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        self.input.insert_str(self.cursor, s);
        self.cursor += s.len();
        self.autocomplete_idx = 0;
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let prev = self.input[..self.cursor]
            .char_indices()
            .next_back()
            .map(|(idx, _)| idx)
            .unwrap_or(0);
        self.input.drain(prev..self.cursor);
        self.cursor = prev;
        self.autocomplete_idx = 0;
    }

    pub fn delete(&mut self) {
        if self.cursor >= self.input.len() {
            return;
        }
        let next = self.input[self.cursor..]
            .char_indices()
            .nth(1)
            .map(|(idx, _)| self.cursor + idx)
            .unwrap_or(self.input.len());
        self.input.drain(self.cursor..next);
        self.autocomplete_idx = 0;
    }

    pub fn move_left(&mut self) {
        if self.cursor == 0 {
            return;
        }
        self.cursor = self.input[..self.cursor]
            .char_indices()
            .next_back()
            .map(|(idx, _)| idx)
            .unwrap_or(0);
    }

    pub fn move_right(&mut self) {
        if self.cursor >= self.input.len() {
            return;
        }
        self.cursor = self.input[self.cursor..]
            .char_indices()
            .nth(1)
            .map(|(idx, _)| self.cursor + idx)
            .unwrap_or(self.input.len());
    }

    pub fn move_home(&mut self) {
        self.cursor = 0;
    }

    pub fn move_end(&mut self) {
        self.cursor = self.input.len();
    }

    pub fn clear_input(&mut self) {
        self.input.clear();
        self.cursor = 0;
        self.autocomplete_idx = 0;
        self.history_idx = None;
    }

    pub fn history_prev(&mut self) {
        if self.input_history.is_empty() {
            return;
        }
        let next_idx = match self.history_idx {
            None => self.input_history.len() - 1,
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.history_idx = Some(next_idx);
        self.input = self.input_history[next_idx].clone();
        self.cursor = self.input.len();
    }

    pub fn history_next(&mut self) {
        let Some(idx) = self.history_idx else {
            return;
        };
        if idx + 1 >= self.input_history.len() {
            self.clear_input();
        } else {
            let next_idx = idx + 1;
            self.history_idx = Some(next_idx);
            self.input = self.input_history[next_idx].clone();
            self.cursor = self.input.len();
        }
    }

    pub fn apply_autocomplete(&mut self) -> bool {
        let matches = matching_commands(&self.input);
        if matches.is_empty() {
            return false;
        }
        let idx = self.autocomplete_idx.min(matches.len() - 1);
        let chosen = matches[idx].name;
        self.input = format!("{chosen} ");
        self.cursor = self.input.len();
        self.autocomplete_idx = 0;
        true
    }

    pub fn refresh_context_stats(&mut self) {
        self.cached_context_stats =
            compute_context_stats(&self.chat_history, self.last_usage.as_ref());
    }

    pub fn invalidate_file_cache(&mut self) {
        self.cached_files.clear();
        self.cached_files_at = None;
    }

    /// Return `(prefix_start_byte, matching_relative_paths)` when typing `@...` before cursor.
    pub fn matching_at_files(&mut self) -> Option<(usize, Vec<String>)> {
        let before = &self.input[..self.cursor];
        let at_idx = before.rfind('@')?;
        // Ensure '@' is at start or preceded by whitespace
        if at_idx > 0 && !before[..at_idx].chars().last()?.is_whitespace() {
            return None;
        }
        let query = &before[at_idx + 1..];
        if query.chars().any(char::is_whitespace) {
            return None;
        }
        let q = query.to_lowercase();
        let stale = self
            .cached_files_at
            .map(|t| t.elapsed() > std::time::Duration::from_secs(3))
            .unwrap_or(true);
        if stale {
            self.cached_files = list_workspace_files(&self.workspace, 2, 120);
            self.cached_files_at = Some(Instant::now());
        }
        let filtered: Vec<String> = self
            .cached_files
            .iter()
            .filter(|f| q.is_empty() || f.to_lowercase().contains(&q))
            .cloned()
            .collect();
        if filtered.is_empty() {
            None
        } else {
            Some((at_idx, filtered))
        }
    }

    pub fn apply_at_autocomplete(&mut self) -> bool {
        let Some((at_idx, matches)) = self.matching_at_files() else {
            return false;
        };
        let chosen = &matches[self.autocomplete_idx.min(matches.len() - 1)];
        let replacement = format!("@{chosen} ");
        self.input.replace_range(at_idx..self.cursor, &replacement);
        self.cursor = at_idx + replacement.len();
        self.autocomplete_idx = 0;
        true
    }

    pub fn cancel_task(&mut self) {
        if let Some(tx) = self.cancel_tx.take() {
            let _ = tx.send(());
        }
    }

    pub fn submit(&mut self) {
        let raw = self.input.trim().to_string();
        if raw.is_empty() {
            return;
        }
        self.input_history.push(raw.clone());
        self.clear_input();

        if raw.starts_with('/') {
            self.handle_command(&raw);
        } else {
            self.start_agent(raw);
        }
    }

    fn handle_command(&mut self, raw: &str) {
        let mut parts = raw.splitn(2, char::is_whitespace);
        let cmd = parts.next().unwrap_or("").to_lowercase();
        let arg = parts.next().unwrap_or("").trim();

        match cmd.as_str() {
            "/dir" => {
                if arg.is_empty() {
                    self.push_feed(
                        FeedKind::Info,
                        format!("Workspace: {}", self.workspace.display()),
                        Some("Usage: /dir <path>".to_string()),
                    );
                    return;
                }
                let expanded = if let Some(rest) = arg.strip_prefix("~/") {
                    if let Some(home) = std::env::var_os("HOME") {
                        PathBuf::from(home).join(rest)
                    } else {
                        PathBuf::from(arg)
                    }
                } else {
                    PathBuf::from(arg)
                };
                let resolved = if expanded.is_absolute() {
                    expanded
                } else {
                    self.workspace.join(expanded)
                };
                match std::fs::canonicalize(&resolved) {
                    Ok(p) if p.is_dir() => {
                        self.workspace = p.clone();
                        self.invalidate_file_cache();
                        self.push_feed(
                            FeedKind::Success,
                            format!("Switched workspace to {}", p.display()),
                            None,
                        );
                    }
                    _ => {
                        self.push_feed(
                            FeedKind::Error,
                            format!("Directory not found: {}", resolved.display()),
                            None,
                        );
                    }
                }
            }
            "/model" => {
                if arg.is_empty() {
                    let available = list_ollama_models(&self.agent_config.base_url);
                    let list = if available.is_empty() {
                        "No local Ollama models detected.".to_string()
                    } else {
                        format!("Available: {}", available.join(", "))
                    };
                    self.push_feed(
                        FeedKind::Info,
                        format!(
                            "Active model: {} ({})",
                            self.agent_config.model,
                            self.agent_config.provider.label()
                        ),
                        Some(list),
                    );
                } else {
                    self.agent_config.model = arg.to_string();
                    self.push_feed(
                        FeedKind::Success,
                        format!("Switched model to {arg}"),
                        None,
                    );
                }
            }
            "/setup" => {
                self.setup_wizard = Some(SetupWizardState::new());
            }
            "/update" => {
                if self.is_busy {
                    self.cancel_task();
                }
                self.is_busy = true;
                self.status_label = "Updating BOX…".to_string();
                self.task_started_at = Some(Instant::now());
                let tx = self.event_tx.clone();
                tokio::spawn(async move {
                    match run_self_update().await {
                        Ok(msg) => {
                            let _ = tx.send(AgentUpdate::ToolDone {
                                name: "update".to_string(),
                                ok: true,
                                summary: msg,
                                detail: None,
                            });
                        }
                        Err(err) => {
                            let _ = tx.send(AgentUpdate::Error(format!("Update failed: {err}")));
                        }
                    }
                    let _ = tx.send(AgentUpdate::Finished);
                });
            }
            "/mode" => {
                if arg.is_empty() {
                    self.permission_mode = self.permission_mode.next();
                    self.show_toast(
                        format!("Mode → {}", self.permission_mode.label()),
                        false,
                    );
                } else {
                    let target = match arg.to_lowercase().as_str() {
                        "auto" => Some(PermissionMode::Auto),
                        "ask" => Some(PermissionMode::Ask),
                        "plan" | "readonly" | "read-only" => Some(PermissionMode::Plan),
                        _ => None,
                    };
                    if let Some(m) = target {
                        self.permission_mode = m;
                        self.show_toast(format!("Mode → {}", m.label()), false);
                    } else {
                        self.push_feed(
                            FeedKind::Error,
                            "Usage: /mode <auto|ask|plan>",
                            None,
                        );
                    }
                }
            }
            "/inspect" => {
                let ws = self.workspace.clone();
                let tx = self.event_tx.clone();
                self.is_busy = true;
                self.status_label = "Inspecting workspace...".to_string();
                self.progress = 0.5;
                self.task_started_at = Some(Instant::now());
                tokio::spawn(async move {
                    let out = execute_tool(&ws, "inspect_repo", &serde_json::json!({})).await;
                    let _ = tx.send(AgentUpdate::ToolDone {
                        name: "inspect_repo".to_string(),
                        ok: out.ok,
                        summary: out.summary,
                        detail: None,
                    });
                    let _ = tx.send(AgentUpdate::Finished);
                });
            }
            "/ps" => {
                self.open_containers_modal();
            }
            "/k8s" => {
                self.open_k8s_modal();
            }
            "/watch" => {
                if arg.is_empty() {
                    self.push_feed(
                        FeedKind::Error,
                        "Usage: /watch <container>",
                        None,
                    );
                } else {
                    self.start_watch(arg.to_string());
                    self.show_toast(format!("Watching {arg}"), false);
                    self.push_feed(
                        FeedKind::Info,
                        format!("Watching container '{arg}' (polling every 2s)"),
                        Some("Use /unwatch to stop watching.".to_string()),
                    );
                }
            }
            "/unwatch" => {
                if self.watch_state.is_some() {
                    self.stop_watch();
                    self.show_toast("Stopped watching", false);
                } else {
                    self.show_toast("No active watch", false);
                }
            }
            "/status" => {
                self.docker_ok = check_docker_daemon();
                self.push_feed(
                    FeedKind::Info,
                    "Current BOX configuration",
                    Some(format!(
                        "Workspace: {}  •  Docker: {}  •  LLM: {} ({})",
                        self.workspace.display(),
                        if self.docker_ok { "connected" } else { "offline" },
                        self.agent_config.model,
                        self.agent_config.provider.label()
                    )),
                );
            }
            "/context" => {
                self.show_context_modal = true;
            }
            "/copy" => {
                self.copy_last_response();
            }
            "/compact" => {
                if self.chat_history.len() <= 3 {
                    self.push_feed(
                        FeedKind::Info,
                        "Conversation is already compact",
                        Some("Nothing older to summarize yet.".to_string()),
                    );
                    return;
                }
                if self.is_busy {
                    self.cancel_task();
                }
                let (cancel_tx, cancel_rx) = oneshot::channel();
                self.cancel_tx = Some(cancel_tx);
                self.is_busy = true;
                self.status_label = "Compacting context…".to_string();
                self.task_started_at = Some(Instant::now());

                let config = self.agent_config.clone();
                let history = self.chat_history.clone();
                let focus = arg.to_string();
                let tx = self.event_tx.clone();
                tokio::spawn(async move {
                    run_compact_task(config, history, focus, tx, cancel_rx).await;
                });
            }
            "/new" => {
                self.save_current_session();
                self.session_id = new_session_id();
                self.session_title.clear();
                self.chat_history.clear();
                self.last_usage = None;
                self.total_usage = TokenUsage::default();
                self.refresh_context_stats();
                self.feed.clear();
                self.feed_cache.invalidate();
                self.scroll_from_bottom = 0;
                self.push_feed(
                    FeedKind::Info,
                    format!("Started new conversation ({})", self.session_id),
                    None,
                );
            }
            "/resume" => {
                let sessions = list_sessions();
                if sessions.is_empty() {
                    self.push_feed(
                        FeedKind::Info,
                        "No saved conversations yet",
                        Some("Send a prompt first; conversations auto-save after each turn.".to_string()),
                    );
                    return;
                }
                if arg.is_empty() {
                    self.resume_picker = Some(ResumePickerState {
                        query: String::new(),
                        selected: 0,
                        sessions,
                    });
                } else {
                    let q = arg.to_lowercase();
                    if let Some(found) = sessions
                        .into_iter()
                        .find(|s| s.id.to_lowercase().contains(&q) || s.title.to_lowercase().contains(&q))
                    {
                        self.load_session(found);
                    } else {
                        self.push_feed(
                            FeedKind::Error,
                            format!("No saved conversation matching \"{arg}\""),
                            None,
                        );
                    }
                }
            }
            "/clear" => {
                self.chat_history.clear();
                self.last_usage = None;
                self.total_usage = TokenUsage::default();
                self.refresh_context_stats();
                self.session_title.clear();
                self.feed.clear();
                self.feed_cache.invalidate();
                self.scroll_from_bottom = 0;
                self.push_feed(FeedKind::Info, "Transcript & memory cleared", None);
            }
            "/help" => {
                self.push_feed(
                    FeedKind::Info,
                    "BOX Deployment Agent Commands",
                    Some(
                        "/dir <path>      Switch target project directory\n\
                         /model [name]    Show or switch LLM model\n\
                         /inspect         Inspect target project files & manifests\n\
                         /ps              Open live container dashboard (Ctrl+P)\n\
                         /watch <name>    Watch a running container & auto-alert\n\
                         /new             Start a new conversation\n\
                         /resume [query]  Resume a previous conversation\n\
                         /status          Show workspace, Docker, and LLM status\n\
                         /clear           Clear transcript & memory\n\
                         /exit            Exit BOX\n\
                         Tools: inspect_repo • read_file • write_dockerfile • docker_build • docker_test"
                            .to_string(),
                    ),
                );
            }
            "/quit" | "/exit" => {
                self.cancel_task();
                self.should_quit = true;
            }
            _ => {
                self.push_feed(
                    FeedKind::Error,
                    format!("Unknown command: {cmd}"),
                    Some("Type /help to see available commands.".to_string()),
                );
            }
        }
    }

    pub fn save_current_session(&self) {
        let title = if self.session_title.is_empty() {
            "Untitled session".to_string()
        } else {
            self.session_title.clone()
        };
        save_session(&SessionData {
            id: self.session_id.clone(),
            title,
            workspace: self.workspace.clone(),
            updated_at: now_epoch_secs(),
            messages: self.chat_history.clone(),
            feed: self.feed.clone(),
        });
    }

    pub fn load_session(&mut self, data: SessionData) {
        self.save_current_session();
        self.session_id = data.id;
        self.session_title = data.title.clone();
        if data.workspace.is_dir() {
            self.workspace = data.workspace;
            self.invalidate_file_cache();
        }
        self.chat_history = data.messages;
        self.last_usage = None;
        self.refresh_context_stats();
        self.feed = data.feed;
        self.feed_cache.invalidate();
        self.scroll_from_bottom = 0;
        self.push_feed(
            FeedKind::Success,
            format!("Resumed conversation: {}", data.title),
            Some(format!("Workspace: {}", self.workspace.display())),
        );
    }

    pub fn copy_last_response(&mut self) {
        let content = self
            .feed
            .iter()
            .rev()
            .find_map(|e| match e.kind {
                FeedKind::Info if e.title == "BOX" => e.detail.clone(),
                _ => None,
            })
            .or_else(|| {
                self.feed
                    .iter()
                    .rev()
                    .find_map(|e| e.detail.clone())
            });

        let Some(text) = content.filter(|s| !s.trim().is_empty()) else {
            self.show_toast("Nothing to copy yet", false);
            return;
        };

        match copy_to_clipboard(&text) {
            Ok(tool) => {
                let lines = text.lines().count();
                self.show_toast(format!("Copied {lines} line(s) via {tool}"), false);
            }
            Err(e) => {
                self.show_toast(format!("Copy failed: {e}"), true);
            }
        }
    }

    pub fn show_toast(&mut self, message: impl Into<String>, is_error: bool) {
        self.toast = Some(ToastState {
            message: message.into(),
            is_error,
            expires_at: Instant::now() + std::time::Duration::from_secs(3),
        });
    }

    pub fn open_containers_modal(&mut self) {
        self.containers_modal = Some(ContainersModalState::new());
        self.refresh_containers_modal();
    }

    pub fn refresh_containers_modal(&mut self) {
        if let Some(m) = &mut self.containers_modal {
            m.loading = true;
        }
        let tx = self.event_tx.clone();
        tokio::spawn(async move {
            let res = list_containers_snapshot().await;
            let _ = tx.send(AgentUpdate::ContainersLoaded(res));
        });
    }

    pub fn peek_container_logs(&mut self, container: String) {
        if let Some(m) = &mut self.containers_modal {
            m.peek_title = Some(format!("Logs: {container}"));
            m.peek_body = Some("Loading recent logs…".to_string());
            m.peek_scroll = 0;
        }
        let tx = self.event_tx.clone();
        tokio::spawn(async move {
            let body = fetch_container_logs(&container, 80).await;
            let _ = tx.send(AgentUpdate::ContainerPeek {
                title: format!("Logs: {container}"),
                body,
            });
        });
    }

    pub fn peek_container_inspect(&mut self, container: String) {
        if let Some(m) = &mut self.containers_modal {
            m.peek_title = Some(format!("Inspect: {container}"));
            m.peek_body = Some("Inspecting container…".to_string());
            m.peek_scroll = 0;
        }
        let tx = self.event_tx.clone();
        tokio::spawn(async move {
            let body = inspect_container_quick(&container).await;
            let _ = tx.send(AgentUpdate::ContainerPeek {
                title: format!("Inspect: {container}"),
                body,
            });
        });
    }

    pub fn stop_container_from_modal(&mut self, container: String) {
        self.show_toast(format!("Stopping {container}…"), false);
        let tx = self.event_tx.clone();
        tokio::spawn(async move {
            match stop_container_quick(&container).await {
                Ok(msg) => {
                    let _ = tx.send(AgentUpdate::Toast {
                        message: msg,
                        is_error: false,
                    });
                }
                Err(e) => {
                    let _ = tx.send(AgentUpdate::Toast {
                        message: format!("Stop failed: {e}"),
                        is_error: true,
                    });
                }
            }
            let res = list_containers_snapshot().await;
            let _ = tx.send(AgentUpdate::ContainersLoaded(res));
        });
    }

    pub fn open_k8s_modal(&mut self) {
        self.k8s_modal = Some(K8sModalState::new());
        self.refresh_k8s_modal();
    }

    pub fn refresh_k8s_modal(&mut self) {
        if let Some(m) = &mut self.k8s_modal {
            m.loading = true;
        }
        let tx = self.event_tx.clone();
        tokio::spawn(async move {
            let res = list_k8s_profiles_snapshot().await;
            let _ = tx.send(AgentUpdate::K8sProfilesLoaded(res));
        });
    }

    pub fn k8s_action_from_modal(
        &mut self,
        action: &'static str,
        profile: String,
        driver: Option<String>,
    ) {
        if let Some(m) = &mut self.k8s_modal {
            m.busy_profile = Some(format!("{action}:{profile}"));
        }
        let verb = if action == "start" {
            "Starting"
        } else {
            "Stopping"
        };
        self.show_toast(format!("{verb} cluster {profile}…"), false);
        let tx = self.event_tx.clone();
        tokio::spawn(async move {
            match k8s_cluster_action_quick(action, &profile, driver.as_deref()).await {
                Ok(msg) => {
                    let _ = tx.send(AgentUpdate::Toast {
                        message: msg,
                        is_error: false,
                    });
                }
                Err(e) => {
                    let _ = tx.send(AgentUpdate::Toast {
                        message: e,
                        is_error: true,
                    });
                }
            }
            let res = list_k8s_profiles_snapshot().await;
            let _ = tx.send(AgentUpdate::K8sProfilesLoaded(res));
        });
    }

    pub fn apply_setup(&mut self, wizard: SetupWizardState) {
        let preset = wizard.preset();
        let saved = SavedConfig {
            provider: preset.id().to_string(),
            base_url: wizard.base_url.trim().to_string(),
            model: wizard.model.trim().to_string(),
            api_key: if preset.needs_key() && !wizard.api_key.trim().is_empty() {
                Some(wizard.api_key.trim().to_string())
            } else {
                None
            },
        };

        match save_config(&saved) {
            Ok(path) => {
                self.agent_config = AgentConfig::from_saved(&saved);
                self.push_feed(
                    FeedKind::Success,
                    format!(
                        "Configured {} ({})",
                        preset.display_name(),
                        self.agent_config.model
                    ),
                    Some(format!("Saved to {}", path.display())),
                );
            }
            Err(e) => {
                self.push_feed(FeedKind::Error, "Failed to save config", Some(e));
            }
        }
    }

    pub fn stop_watch(&mut self) {
        if let Some(mut ws) = self.watch_state.take() {
            if let Some(tx) = ws.cancel_tx.take() {
                let _ = tx.send(());
            }
        }
    }

    pub fn start_watch(&mut self, container: String) {
        self.stop_watch();
        let (cancel_tx, mut cancel_rx) = oneshot::channel();
        self.watch_state = Some(WatchState {
            container: container.clone(),
            snapshot: None,
            cpu_history: Vec::new(),
            cancel_tx: Some(cancel_tx),
        });

        let tx = self.event_tx.clone();
        tokio::spawn(async move {
            let mut prev_restarts: Option<u64> = None;
            let mut was_running = false;
            let mut alerted = false;
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(2));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            loop {
                tokio::select! {
                    _ = &mut cancel_rx => break,
                    _ = interval.tick() => {
                        match probe_container_watch(&container).await {
                            Ok(snap) => {
                                let running = snap.running;
                                let exit_code = snap.exit_code;
                                let restarts = snap.restarts;
                                let unhealthy = snap.health == "unhealthy";
                                let crashed = !running && (was_running || exit_code != 0);
                                let restarted = prev_restarts.is_some_and(|r| restarts > r);

                                was_running = running;
                                prev_restarts = Some(restarts);

                                let _ = tx.send(AgentUpdate::WatchTick(snap));

                                if !alerted && (crashed || restarted || unhealthy) {
                                    alerted = true;
                                    let reason = if crashed {
                                        format!("Container exited (code {exit_code})")
                                    } else if unhealthy {
                                        "Container healthcheck reported unhealthy".to_string()
                                    } else {
                                        format!("Container restarted (count: {restarts})")
                                    };
                                    let logs = fetch_container_logs(&container, 40).await;
                                    let _ = tx.send(AgentUpdate::WatchAlert {
                                        container: container.clone(),
                                        reason,
                                        logs,
                                    });
                                } else if running && !unhealthy {
                                    alerted = false;
                                }
                            }
                            Err(err) => {
                                let _ = tx.send(AgentUpdate::WatchEnded {
                                    container: container.clone(),
                                    reason: err,
                                });
                                break;
                            }
                        }
                    }
                }
            }
        });
    }

    fn start_agent(&mut self, goal: String) {
        if self.is_busy {
            self.cancel_task();
        }
        if self.session_title.is_empty() {
            self.session_title = if goal.chars().count() > 52 {
                let s: String = goal.chars().take(49).collect();
                format!("{s}...")
            } else {
                goal.clone()
            };
        }
        self.push_feed(FeedKind::UserPrompt, goal.clone(), None);

        let (cancel_tx, cancel_rx) = oneshot::channel();
        self.cancel_tx = Some(cancel_tx);
        self.is_busy = true;
        self.status_label = "Starting deployment agent...".to_string();
        self.progress = 0.05;
        self.task_started_at = Some(Instant::now());

        let config = self.agent_config.clone();
        let ws = self.workspace.clone();
        let prior = self.chat_history.clone();
        let mode = self.permission_mode;
        let tx = self.event_tx.clone();

        tokio::spawn(async move {
            run_agent_task(config, ws, prior, goal, mode, tx, cancel_rx).await;
        });
    }

    pub fn handle_update(&mut self, upd: AgentUpdate) -> bool {
        match upd {
            AgentUpdate::Status(label, pct) => {
                self.status_label = label;
                self.progress = pct;
            }
            AgentUpdate::ToolStart { name, detail } => {
                self.is_streaming_reply = false;
                self.step_started_at = Some(Instant::now());
                let step = ToolStep {
                    name,
                    status: StepStatus::Running,
                    detail,
                    duration_secs: None,
                    output: None,
                };
                if let Some(last) = self
                    .feed
                    .last_mut()
                    .filter(|e| matches!(e.kind, FeedKind::StepTree))
                {
                    last.steps.push(step);
                    self.scroll_from_bottom = 0;
                } else {
                    self.feed.push(FeedEntry {
                        kind: FeedKind::StepTree,
                        title: "Steps".to_string(),
                        detail: None,
                        steps: vec![step],
                    });
                    self.scroll_from_bottom = 0;
                }
            }
            AgentUpdate::ToolDone {
                name,
                ok,
                summary,
                detail,
            } => {
                self.is_streaming_reply = false;
                let elapsed = self.step_started_at.take().map(|t| t.elapsed().as_secs_f64());
                let new_status = if ok {
                    StepStatus::Success
                } else {
                    StepStatus::Failed
                };
                if let Some(last) = self
                    .feed
                    .last_mut()
                    .filter(|e| matches!(e.kind, FeedKind::StepTree))
                {
                    if let Some(step) = last
                        .steps
                        .iter_mut()
                        .rev()
                        .find(|s| s.name == name && s.status == StepStatus::Running)
                    {
                        step.status = new_status;
                        step.detail = summary;
                        step.duration_secs = elapsed;
                        step.output = detail;
                    } else {
                        last.steps.push(ToolStep {
                            name,
                            status: new_status,
                            detail: summary,
                            duration_secs: elapsed,
                            output: detail,
                        });
                    }
                    self.scroll_from_bottom = 0;
                } else {
                    let kind = if ok {
                        FeedKind::Success
                    } else {
                        FeedKind::Error
                    };
                    self.push_feed(kind, format!("{name}: {summary}"), detail);
                }
            }
            AgentUpdate::StreamDelta(delta) => {
                if self.is_streaming_reply {
                    if let Some(last) = self.feed.last_mut() {
                        let d = last.detail.get_or_insert_with(String::new);
                        d.push_str(&delta);
                    }
                    self.scroll_from_bottom = 0;
                } else {
                    self.is_streaming_reply = true;
                    self.push_feed(FeedKind::Info, "BOX", Some(delta));
                }
            }
            AgentUpdate::Confirm {
                title,
                detail,
                reply,
            } => {
                self.is_streaming_reply = false;
                self.pending_confirm = Some(ConfirmPrompt {
                    title,
                    detail,
                    selected_yes: false, // Safe default: No
                    reply,
                });
            }
            AgentUpdate::HistoryUpdated(hist) => {
                self.chat_history = hist;
                self.refresh_context_stats();
            }
            AgentUpdate::Compacted {
                new_history,
                summary,
                before_msgs,
                after_msgs,
            } => {
                self.chat_history = new_history;
                self.last_usage = None;
                self.refresh_context_stats();
                self.push_feed(
                    FeedKind::Success,
                    format!("Compacted context ({before_msgs} → {after_msgs} messages)"),
                    Some(summary),
                );
                self.save_current_session();
            }
            AgentUpdate::Usage(u) => {
                self.total_usage.prompt_tokens += u.prompt_tokens;
                self.total_usage.completion_tokens += u.completion_tokens;
                self.total_usage.total_tokens += u.total_tokens;
                self.last_usage = Some(u);
                self.refresh_context_stats();
            }
            AgentUpdate::StartWatch(container) => {
                self.start_watch(container);
            }
            AgentUpdate::WatchTick(snap) => {
                if let Some(ws) = &mut self.watch_state {
                    if ws.container == snap.container {
                        if let Some(cpu) = snap.cpu_pct {
                            ws.cpu_history.push(cpu);
                            if ws.cpu_history.len() > 14 {
                                ws.cpu_history.remove(0);
                            }
                        }
                        ws.snapshot = Some(snap);
                    }
                }
            }
            AgentUpdate::WatchAlert {
                container,
                reason,
                logs,
            } => {
                self.push_feed(
                    FeedKind::Error,
                    format!("Watch alert for {container}: {reason}"),
                    None,
                );
                if !self.is_busy {
                    let (cancel_tx, cancel_rx) = oneshot::channel();
                    self.cancel_tx = Some(cancel_tx);
                    self.is_busy = true;
                    self.status_label = format!("Watch subagent diagnosing {container}…");
                    self.task_started_at = Some(Instant::now());

                    let config = self.agent_config.clone();
                    let ws = self.workspace.clone();
                    let prior = self.chat_history.clone();
                    let mode = self.permission_mode;
                    let tx = self.event_tx.clone();

                    tokio::spawn(async move {
                        run_watch_subagent_and_report(
                            config, ws, prior, mode, container, reason, logs, tx, cancel_rx,
                        )
                        .await;
                    });
                }
            }
            AgentUpdate::WatchEnded { container, reason } => {
                if self
                    .watch_state
                    .as_ref()
                    .is_some_and(|w| w.container == container)
                {
                    self.watch_state = None;
                    self.push_feed(
                        FeedKind::Info,
                        format!("Stopped watching {container}"),
                        Some(reason),
                    );
                }
            }
            AgentUpdate::ContainersLoaded(res) => {
                if let Some(m) = &mut self.containers_modal {
                    m.loading = false;
                    m.last_refreshed = Some(Instant::now());
                    match res {
                        Ok(items) => {
                            let len = items.len();
                            m.items = items;
                            m.error = None;
                            if len == 0 {
                                m.selected = 0;
                            } else {
                                m.selected = m.selected.min(len - 1);
                            }
                        }
                        Err(e) => {
                            m.error = Some(e);
                        }
                    }
                }
            }
            AgentUpdate::ContainerPeek { title, body } => {
                if let Some(m) = &mut self.containers_modal {
                    if m.peek_title.as_deref() == Some(title.as_str()) {
                        m.peek_body = Some(body);
                    }
                }
            }
            AgentUpdate::K8sStatus(status) => {
                if self.k8s_status != status {
                    self.k8s_status = status;
                    return true;
                }
                return false;
            }
            AgentUpdate::K8sProfilesLoaded(res) => {
                if let Ok(items) = &res {
                    let derived = if items.is_empty() {
                        None
                    } else if items
                        .iter()
                        .any(|p| p.status.eq_ignore_ascii_case("Running"))
                    {
                        Some("running".to_string())
                    } else {
                        Some("stopped".to_string())
                    };
                    self.k8s_status = derived;
                }
                if let Some(m) = &mut self.k8s_modal {
                    m.loading = false;
                    m.busy_profile = None;
                    m.last_refreshed = Some(Instant::now());
                    match res {
                        Ok(items) => {
                            let len = items.len();
                            m.items = items;
                            m.error = None;
                            m.selected = if len == 0 {
                                0
                            } else {
                                m.selected.min(len - 1)
                            };
                        }
                        Err(e) => {
                            m.error = Some(e);
                        }
                    }
                }
            }
            AgentUpdate::Toast { message, is_error } => {
                self.show_toast(message, is_error);
            }
            AgentUpdate::DockerStatus(ok) => {
                if self.docker_ok != ok {
                    self.docker_ok = ok;
                    if ok {
                        self.show_toast("Docker daemon connected", false);
                    } else {
                        self.show_toast("Docker daemon offline / stalled", true);
                    }
                    return true;
                }
                return false;
            }
            AgentUpdate::AssistantReply(text) => {
                if self.is_streaming_reply {
                    if let Some(last) = self.feed.last_mut() {
                        last.detail = Some(text);
                    }
                    self.is_streaming_reply = false;
                } else {
                    self.push_feed(FeedKind::Info, "BOX", Some(text));
                }
                self.save_current_session();
            }
            AgentUpdate::Error(err) => {
                self.is_streaming_reply = false;
                self.push_feed(FeedKind::Error, "Agent error", Some(err));
            }
            AgentUpdate::Cancelled => {
                self.is_streaming_reply = false;
                self.pending_confirm = None;
                self.step_started_at = None;
                self.push_feed(FeedKind::Info, "Cancelled by user", None);
            }
            AgentUpdate::Finished => {
                self.is_busy = false;
                self.is_streaming_reply = false;
                self.task_started_at = None;
                self.step_started_at = None;
                self.cancel_tx = None;
                self.pending_confirm = None;
                self.progress = 0.0;
            }
        }
        true
    }
}

pub struct ContextStats {
    pub user_msgs: usize,
    pub assistant_msgs: usize,
    pub tool_msgs: usize,
    pub system_tools_tokens: u64,
    pub convo_tokens: u64,
    pub tool_output_tokens: u64,
    pub free_tokens: u64,
    pub est_history_tokens: u64,
    pub active_tokens: u64,
    pub ctx_limit: u64,
    pub pct: f64,
}

fn estimate_json_char_len(val: &Value) -> usize {
    match val {
        Value::Null => 4,
        Value::Bool(b) => {
            if *b {
                4
            } else {
                5
            }
        }
        Value::Number(_) => 6,
        Value::String(s) => s.len() + 2,
        Value::Array(arr) => arr.iter().map(estimate_json_char_len).sum::<usize>() + 2,
        Value::Object(map) => map
            .iter()
            .map(|(k, v)| k.len() + 4 + estimate_json_char_len(v))
            .sum::<usize>()
            + 2,
    }
}

pub fn compute_context_stats(history: &[Value], last: Option<&TokenUsage>) -> ContextStats {
    const CTX_LIMIT: u64 = 128_000;
    const BASE_TOOLS_TOKENS: u64 = 2_200; // ~22 tool schemas + system prompt baseline

    let mut user_msgs = 0usize;
    let mut assistant_msgs = 0usize;
    let mut tool_msgs = 0usize;
    let mut sys_chars = 0usize;
    let mut convo_chars = 0usize;
    let mut tool_chars = 0usize;

    for m in history {
        let len = estimate_json_char_len(m);
        match m.get("role").and_then(|r| r.as_str()).unwrap_or("") {
            "system" => sys_chars += len,
            "user" => {
                user_msgs += 1;
                convo_chars += len;
            }
            "assistant" => {
                assistant_msgs += 1;
                convo_chars += len;
            }
            "tool" => {
                tool_msgs += 1;
                tool_chars += len;
            }
            _ => {}
        }
    }

    let mut system_tools_tokens = ((sys_chars / 4) as u64).max(BASE_TOOLS_TOKENS);
    let convo_tokens = (convo_chars / 4) as u64;
    let tool_output_tokens = (tool_chars / 4) as u64;
    let est_history_tokens = system_tools_tokens + convo_tokens + tool_output_tokens;
    let active_tokens = last.map(|u| u.total_tokens).unwrap_or(est_history_tokens);

    if let Some(u) = last {
        let accounted = convo_tokens + tool_output_tokens;
        if u.total_tokens > accounted {
            system_tools_tokens = u.total_tokens - accounted;
        }
    }

    let free_tokens = CTX_LIMIT.saturating_sub(active_tokens);
    let pct = ((active_tokens as f64 / CTX_LIMIT as f64) * 100.0).clamp(0.0, 100.0);

    ContextStats {
        user_msgs,
        assistant_msgs,
        tool_msgs,
        system_tools_tokens,
        convo_tokens,
        tool_output_tokens,
        free_tokens,
        est_history_tokens,
        active_tokens,
        ctx_limit: CTX_LIMIT,
        pct,
    }
}

async fn run_self_update() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("Cannot locate current binary: {e}"))?;

    // If running from a local git checkout (`.../target/release/box`), pull & rebuild in place
    if let Some(repo_root) = exe
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .filter(|p| p.join(".git").is_dir() && p.join("Cargo.toml").is_file())
    {
        let pull = tokio::process::Command::new("git")
            .args(["pull", "--ff-only"])
            .current_dir(repo_root)
            .output()
            .await
            .map_err(|e| format!("git pull failed: {e}"))?;

        if !pull.status.success() {
            return Err(String::from_utf8_lossy(&pull.stderr).trim().to_string());
        }

        let build = tokio::process::Command::new("cargo")
            .args(["build", "--release"])
            .current_dir(repo_root)
            .output()
            .await
            .map_err(|e| format!("cargo build failed: {e}"))?;

        if !build.status.success() {
            return Err(String::from_utf8_lossy(&build.stderr).trim().to_string());
        }

        return Ok(format!(
            "Updated & rebuilt {} — restart box to use the new build",
            repo_root.display()
        ));
    }

    // Otherwise download the release tarball directly (no `curl | bash`) and verify SHA-256 checksum.
    let install_dir = exe
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| "Cannot determine install directory".to_string())?;
    let target_bin = install_dir.join("box");

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_dir = std::env::temp_dir().join(format!("box-update-{}-{nonce}", std::process::id()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&tmp_dir)
            .map_err(|e| format!("Cannot create temp update dir: {e}"))?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(&tmp_dir)
        .map_err(|e| format!("Cannot create temp update dir: {e}"))?;
    struct UpdateTempDirGuard(PathBuf);
    impl Drop for UpdateTempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _tmp_guard = UpdateTempDirGuard(tmp_dir.clone());

    let tarball = tmp_dir.join("box-linux-x86_64.tar.gz");
    let sums = tmp_dir.join("SHA256SUMS");

    let base_url = "https://github.com/parameters-tools/box/releases/latest/download";
    let dl_tar = tokio::process::Command::new("curl")
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--tlsv1.2",
            "--max-time",
            "60",
            "--max-filesize",
            "52428800",
            &format!("{base_url}/box-linux-x86_64.tar.gz"),
            "-o",
        ])
        .arg(&tarball)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| format!("curl failed: {e}"))?;
    if !dl_tar.status.success() {
        return Err("Failed to download release archive".to_string());
    }

    let dl_sums = tokio::process::Command::new("curl")
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--tlsv1.2",
            "--max-time",
            "30",
            "--max-filesize",
            "65536",
            &format!("{base_url}/SHA256SUMS"),
            "-o",
        ])
        .arg(&sums)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| format!("curl SHA256SUMS failed: {e}"))?;
    if !dl_sums.status.success() {
        return Err(
            "Release is missing SHA256SUMS; refusing unverified binary update".to_string(),
        );
    }

    let sums_text = std::fs::read_to_string(&sums)
        .map_err(|e| format!("Failed to read SHA256SUMS: {e}"))?;
    let has_tarball_entry = sums_text.lines().any(|line| {
        let mut parts = line.split_whitespace();
        let (Some(hash), Some(file)) = (parts.next(), parts.next()) else {
            return false;
        };
        let file = file.trim_start_matches('*');
        hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && file == "box-linux-x86_64.tar.gz"
    });
    if !has_tarball_entry {
        return Err(
            "SHA256SUMS does not contain a valid checksum entry for box-linux-x86_64.tar.gz"
                .to_string(),
        );
    }

    let verify = tokio::process::Command::new("sha256sum")
        .args(["-c", "SHA256SUMS"])
        .current_dir(&tmp_dir)
        .output()
        .await
        .map_err(|e| format!("sha256sum failed: {e}"))?;
    if !verify.status.success() {
        return Err("SHA-256 checksum verification failed; update aborted".to_string());
    }

    let unpack = tokio::process::Command::new("tar")
        .args(["-xzf"])
        .arg(&tarball)
        .arg("-C")
        .arg(&tmp_dir)
        .arg("box")
        .output()
        .await
        .map_err(|e| format!("tar extract failed: {e}"))?;
    if !unpack.status.success() {
        return Err("Failed to extract verified binary".to_string());
    }

    let extracted = tmp_dir.join("box");
    let install = tokio::process::Command::new("install")
        .args(["-m", "755"])
        .arg(&extracted)
        .arg(&target_bin)
        .output()
        .await
        .map_err(|e| format!("install failed: {e}"))?;
    if !install.status.success() {
        return Err(String::from_utf8_lossy(&install.stderr).trim().to_string());
    }

    Ok(format!(
        "Verified & updated binary in {} — restart box to use the new version",
        install_dir.display()
    ))
}

fn copy_to_clipboard(text: &str) -> Result<&'static str, String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let candidates: &[(&str, &[&str])] = &[
        ("wl-copy", &[]),
        ("xclip", &["-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--input"]),
    ];

    for (bin, args) in candidates {
        if let Ok(mut child) = Command::new(bin)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            if child.wait().map(|s| s.success()).unwrap_or(false) {
                return Ok(*bin);
            }
        }
    }

    Err("No clipboard tool succeeded (install wl-copy, xclip, or xsel)".to_string())
}

fn list_workspace_files(root: &PathBuf, max_depth: usize, limit: usize) -> Vec<String> {
    let ignore = [
        ".git",
        "target",
        "node_modules",
        ".venv",
        "venv",
        "__pycache__",
        ".next",
        "dist",
    ];
    let mut out = Vec::new();
    let mut stack = vec![(root.clone(), String::new(), 0usize)];

    while let Some((dir, prefix, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            if out.len() >= limit {
                break;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if ignore.contains(&name.as_str()) {
                continue;
            }
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir {
                if depth < max_depth {
                    stack.push((entry.path(), rel, depth + 1));
                }
            } else {
                out.push(rel);
            }
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn computes_context_stats_with_usage() {
        let history = vec![
            json!({"role": "system", "content": "sys"}),
            json!({"role": "user", "content": "hello"}),
            json!({"role": "assistant", "content": "hi"}),
        ];
        let last = TokenUsage {
            prompt_tokens: 1200,
            completion_tokens: 300,
            total_tokens: 1500,
        };
        let stats = compute_context_stats(&history, Some(&last));
        assert_eq!(stats.active_tokens, 1500);
        assert_eq!(stats.user_msgs, 1);
        assert_eq!(stats.assistant_msgs, 1);
        assert_eq!(stats.tool_msgs, 0);
    }
}
