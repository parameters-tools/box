use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::time::Instant;
use tokio::sync::{mpsc, oneshot};

use crate::agent::{AgentConfig, AgentUpdate, TokenUsage, list_ollama_models, run_agent_task};
use crate::commands::matching_commands;
use crate::sessions::{SessionData, list_sessions, new_session_id, now_epoch_secs, save_session};
use crate::tools::{check_docker_daemon, execute_tool};

pub const SPINNER_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum FeedKind {
    UserPrompt,
    Info,
    Tool,
    Success,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedEntry {
    pub kind: FeedKind,
    pub title: String,
    pub detail: Option<String>,
}

#[derive(Debug)]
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

pub struct App {
    pub input: String,
    pub cursor: usize,
    pub input_history: Vec<String>,
    pub history_idx: Option<usize>,

    pub feed: Vec<FeedEntry>,
    pub scroll_from_bottom: u16,

    pub workspace: PathBuf,
    pub docker_ok: bool,
    pub agent_config: AgentConfig,

    pub session_id: String,
    pub session_title: String,
    pub chat_history: Vec<Value>,
    pub last_usage: Option<TokenUsage>,
    pub total_usage: TokenUsage,
    pub resume_picker: Option<ResumePickerState>,
    pub pending_confirm: Option<ConfirmPrompt>,
    pub show_context_modal: bool,

    pub is_busy: bool,
    pub is_streaming_reply: bool,
    pub status_label: String,
    pub progress: f64,
    pub task_started_at: Option<Instant>,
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
        }];

        Self {
            input: String::new(),
            cursor: 0,
            input_history: Vec::new(),
            history_idx: None,
            feed,
            scroll_from_bottom: 0,
            workspace,
            docker_ok,
            agent_config,
            session_id: new_session_id(),
            session_title: String::new(),
            chat_history: Vec::new(),
            last_usage: None,
            total_usage: TokenUsage::default(),
            resume_picker: None,
            pending_confirm: None,
            show_context_modal: false,
            is_busy: false,
            is_streaming_reply: false,
            status_label: String::new(),
            progress: 0.0,
            task_started_at: None,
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
                    });
                    let _ = tx.send(AgentUpdate::Finished);
                });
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
            "/new" => {
                self.save_current_session();
                self.session_id = new_session_id();
                self.session_title.clear();
                self.chat_history.clear();
                self.last_usage = None;
                self.total_usage = TokenUsage::default();
                self.feed.clear();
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
                self.session_title.clear();
                self.feed.clear();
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
                         /new             Start a new conversation\n\
                         /resume [query]  Resume a previous conversation\n\
                         /status          Show workspace, Docker, and LLM status\n\
                         /clear           Clear transcript & memory\n\
                         /quit            Exit BOX\n\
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
        }
        self.chat_history = data.messages;
        self.feed = data.feed;
        self.scroll_from_bottom = 0;
        self.push_feed(
            FeedKind::Success,
            format!("Resumed conversation: {}", data.title),
            Some(format!("Workspace: {}", self.workspace.display())),
        );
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
        let tx = self.event_tx.clone();

        tokio::spawn(async move {
            run_agent_task(config, ws, prior, goal, tx, cancel_rx).await;
        });
    }

    pub fn handle_update(&mut self, upd: AgentUpdate) {
        match upd {
            AgentUpdate::Status(label, pct) => {
                self.status_label = label;
                self.progress = pct;
            }
            AgentUpdate::ToolStart { name, detail } => {
                self.is_streaming_reply = false;
                let title = if detail.is_empty() {
                    format!("Running {name}...")
                } else {
                    format!("Running {name} ({detail})...")
                };
                self.push_feed(FeedKind::Tool, title, None);
            }
            AgentUpdate::ToolDone { name, ok, summary } => {
                self.is_streaming_reply = false;
                let kind = if ok {
                    FeedKind::Success
                } else {
                    FeedKind::Error
                };
                self.push_feed(kind, format!("{name}: {summary}"), None);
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
            }
            AgentUpdate::Usage(u) => {
                self.total_usage.prompt_tokens += u.prompt_tokens;
                self.total_usage.completion_tokens += u.completion_tokens;
                self.total_usage.total_tokens += u.total_tokens;
                self.last_usage = Some(u);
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
                self.push_feed(FeedKind::Info, "Cancelled by user", None);
            }
            AgentUpdate::Finished => {
                self.is_busy = false;
                self.is_streaming_reply = false;
                self.task_started_at = None;
                self.cancel_tx = None;
                self.pending_confirm = None;
                self.progress = 0.0;
            }
        }
    }
}

pub struct ContextStats {
    pub user_msgs: usize,
    pub assistant_msgs: usize,
    pub tool_msgs: usize,
    pub est_history_tokens: u64,
    pub active_tokens: u64,
    pub ctx_limit: u64,
    pub pct: f64,
}

pub fn compute_context_stats(history: &[Value], last: Option<&TokenUsage>) -> ContextStats {
    const CTX_LIMIT: u64 = 128_000;
    let mut user_msgs = 0usize;
    let mut assistant_msgs = 0usize;
    let mut tool_msgs = 0usize;
    let mut history_chars = 0usize;

    for m in history {
        history_chars += m.to_string().len();
        match m.get("role").and_then(|r| r.as_str()).unwrap_or("") {
            "user" => user_msgs += 1,
            "assistant" => assistant_msgs += 1,
            "tool" => tool_msgs += 1,
            _ => {}
        }
    }

    let est_history_tokens = (history_chars / 4) as u64;
    let active_tokens = last.map(|u| u.total_tokens).unwrap_or(est_history_tokens);
    let pct = ((active_tokens as f64 / CTX_LIMIT as f64) * 100.0).clamp(0.0, 100.0);

    ContextStats {
        user_msgs,
        assistant_msgs,
        tool_msgs,
        est_history_tokens,
        active_tokens,
        ctx_limit: CTX_LIMIT,
        pct,
    }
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
