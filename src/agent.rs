use futures::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{Semaphore, mpsc, oneshot};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TokenUsage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
}

use crate::app::PermissionMode;
use crate::config::{SavedConfig, load_saved_config};
use crate::tools::{
    ContainerSummary, WatchSnapshot, execute_tool, resolve_safe_subdir, tool_definitions,
    tool_definitions_filtered,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentPhase {
    Plan,
    Execute,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LlmProvider {
    SarvamAi,
    Ollama,
    OpenAiCompat,
}

impl LlmProvider {
    pub fn label(&self) -> &'static str {
        match self {
            LlmProvider::SarvamAi => "sarvam-ai",
            LlmProvider::Ollama => "ollama",
            LlmProvider::OpenAiCompat => "openai-api",
        }
    }
}

#[derive(Debug, Clone)]
pub struct AgentConfig {
    pub provider: LlmProvider,
    pub model: String,
    pub base_url: String,
    pub api_key: Option<String>,
}

impl AgentConfig {
    pub fn from_saved(saved: &SavedConfig) -> Self {
        let provider = match saved.provider.as_str() {
            "sarvam-ai" => LlmProvider::SarvamAi,
            "ollama" => LlmProvider::Ollama,
            _ => LlmProvider::OpenAiCompat,
        };
        Self {
            provider,
            model: saved.model.clone(),
            base_url: saved.base_url.clone(),
            api_key: saved.api_key.clone(),
        }
    }

    pub fn detect() -> Self {
        if let Some(saved) = load_saved_config() {
            return Self::from_saved(&saved);
        }

        if let Ok(key) = std::env::var("SARVAM_API_KEY") {
            if !key.trim().is_empty() {
                let raw_base = std::env::var("SARVAM_BASE_URL")
                    .unwrap_or_else(|_| "https://api.sarvam.ai/v2".to_string());
                let base_url = if raw_base.trim_end_matches('/').ends_with("/chat/completions") {
                    raw_base
                } else {
                    format!("{}/chat/completions", raw_base.trim_end_matches('/'))
                };
                let model = std::env::var("BOX_MODEL")
                    .or_else(|_| std::env::var("SARVAM_MODEL"))
                    .unwrap_or_else(|_| "deepseekv4.1-flash-1017".to_string());
                return Self {
                    provider: LlmProvider::SarvamAi,
                    model,
                    base_url,
                    api_key: Some(key),
                };
            }
        }

        if let Ok(key) = std::env::var("BOX_API_KEY").or_else(|_| std::env::var("OPENAI_API_KEY")) {
            if !key.trim().is_empty() {
                let base_url = std::env::var("BOX_BASE_URL")
                    .unwrap_or_else(|_| "https://api.openai.com/v1/chat/completions".to_string());
                let model =
                    std::env::var("BOX_MODEL").unwrap_or_else(|_| "gpt-4o-mini".to_string());
                return Self {
                    provider: LlmProvider::OpenAiCompat,
                    model,
                    base_url,
                    api_key: Some(key),
                };
            }
        }

        let base_url = std::env::var("OLLAMA_HOST")
            .unwrap_or_else(|_| "http://127.0.0.1:11434".to_string());
        let model = std::env::var("BOX_MODEL").unwrap_or_else(|_| detect_ollama_model(&base_url));
        Self {
            provider: LlmProvider::Ollama,
            model,
            base_url,
            api_key: None,
        }
    }
}

pub fn list_ollama_models(_base_url: &str) -> Vec<String> {
    let Ok(out) = std::process::Command::new("ollama").arg("list").output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    stdout
        .lines()
        .skip(1) // header: NAME ID SIZE MODIFIED
        .filter_map(|line| line.split_whitespace().next().map(String::from))
        .filter(|name| !name.contains("embed"))
        .collect()
}

fn detect_ollama_model(base_url: &str) -> String {
    let models = list_ollama_models(base_url);
    // Prefer fast/capable chat models
    for preferred in ["gemma4", "glm-5.3-flash", "qwen", "llama", "nemotron"] {
        if let Some(m) = models.iter().find(|m| m.contains(preferred)) {
            return m.clone();
        }
    }
    models
        .into_iter()
        .next()
        .unwrap_or_else(|| "gemma4:31b-cloud".to_string())
}

#[derive(Debug)]
pub enum AgentUpdate {
    Status(String, f64),
    ToolStart { name: String, detail: String },
    ToolDone {
        name: String,
        ok: bool,
        summary: String,
        #[allow(dead_code)]
        detail: Option<String>,
    },
    Confirm {
        title: String,
        detail: String,
        reply: oneshot::Sender<bool>,
    },
    StreamDelta(String),
    Usage(TokenUsage),
    StartWatch(String),
    WatchTick(WatchSnapshot),
    WatchAlert {
        container: String,
        reason: String,
        logs: String,
    },
    WatchEnded {
        container: String,
        reason: String,
    },
    ContainersLoaded(Result<Vec<ContainerSummary>, String>),
    ContainerPeek {
        title: String,
        body: String,
    },
    Toast {
        message: String,
        is_error: bool,
    },
    AssistantReply(String),
    HistoryUpdated(Vec<Value>),
    Compacted {
        new_history: Vec<Value>,
        summary: String,
        before_msgs: usize,
        after_msgs: usize,
    },
    Error(String),
    Cancelled,
    Finished,
}

const SYSTEM_PROMPT: &str = "\
You are BOX, a focused Docker deployment agent.
Your job is to containerize, build, and test the user's project inside the active workspace.
You have 22 focused tools:
1. inspect_repo: inspect files and manifests in the workspace.
2. read_file: read a specific file inside the workspace.
3. write_dockerfile: write Dockerfile and optional .dockerignore.
4. docker_build: run `docker build -t <tag> .`.
5. docker_test: run and test the built container (temporary --rm smoke test).
6. docker_run: spawn a container in detached mode (`docker run -d`) and keep it running.
7. docker_list: list local Docker images and running/stopped containers.
8. docker_stop: gracefully stop a running container without removing it.
9. docker_remove: remove a Docker image or container.
10. docker_disk_usage: check Docker disk usage across images, containers, volumes, and build cache.
11. docker_inspect: inspect a running or stopped container in detail (state, health, ports, networks, mounts, masked env vars, live stats, and logs).
12. docker_watch: continuously watch a running container in the background and auto-alert on crash, restart, or unhealthy state.
13. write_compose: write or update docker-compose.yml in the workspace.
14. docker_compose_up: build and start multi-container stack (`docker compose up -d --build`).
15. docker_compose_down: stop and remove multi-container stack (`docker compose down`).
16. docker_exec: execute a command inside a running container (`docker exec`).
17. docker_prune: reclaim disk space by pruning unused Docker images, containers, or build cache.
18. spawn_subagent: delegate a focused task (`role`, `task`, `subdir?`, `read_only?`, `phase?`, `approved_plan?`) to an isolated subagent.
19. docker_compose_logs: tail logs across services in the project's Compose stack.
20. write_project_file: write or update a config/app file inside the workspace (e.g. nginx.conf, entrypoint.sh, .env.example).
21. check_host_port: check if a localhost port is free or already in use.
22. docker_network_volume_list: list Docker networks and volumes.

Rules:
- Strictly follow the user's actual request. Do NOT perform unrequested write, build, stop, or remove actions.
- If the user only asks to inspect, read, check, or explain (e.g. 'inspect the Dockerfile' or 'inspect running containers'), ONLY use read-only tools (inspect_repo, read_file, docker_list, docker_disk_usage, docker_inspect) and answer directly without modifying files or building/running containers.
- Only run the full write_dockerfile -> docker_build -> docker_test workflow when the user explicitly asks to dockerize, containerize, build, or test the app.
- When delegating mutating/deployment tasks to multiple subagents: first spawn them with `phase: \"plan\"` so each subagent inspects and returns its proposed plan (files to edit, ports, container names, image tags). Review all plans for conflicts (file overlaps, port collisions, duplicate container/image names), resolve/update any conflicting plans, and then re-spawn with `phase: \"execute\"` and `approved_plan` so each subagent executes its non-conflicting plan.
- When building/fixing an app: inspect first, write a clean minimal Dockerfile + .dockerignore, build with docker_build (fixing errors if needed), test with docker_test, and summarize concisely.";

pub async fn run_agent_task(
    config: AgentConfig,
    workspace: PathBuf,
    prior_messages: Vec<Value>,
    user_goal: String,
    permission_mode: PermissionMode,
    tx: mpsc::UnboundedSender<AgentUpdate>,
    mut cancel_rx: oneshot::Receiver<()>,
) {
    let mut messages = if prior_messages.is_empty() {
        vec![json!({ "role": "system", "content": SYSTEM_PROMPT })]
    } else {
        let mut hist = prior_messages;
        if hist.first().and_then(|m| m.get("role")).and_then(|r| r.as_str()) == Some("system") {
            hist[0] = json!({ "role": "system", "content": SYSTEM_PROMPT });
        }
        hist
    };
    messages.push(json!({ "role": "user", "content": user_goal }));

    let tools = tool_definitions();
    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            let _ = tx.send(AgentUpdate::Error(format!("HTTP client error: {e}")));
            let _ = tx.send(AgentUpdate::Finished);
            return;
        }
    };

    let max_steps = 10usize;
    for step in 0..max_steps {
        let progress = ((step as f64 + 0.3) / max_steps as f64).clamp(0.08, 0.92);
        let status_msg = if step == 0 {
            "Thinking…".to_string()
        } else {
            format!("Thinking (step {})…", step + 1)
        };
        let _ = tx.send(AgentUpdate::Status(status_msg, progress));

        let llm_res = tokio::select! {
            res = call_llm(&client, &config, &messages, &tools, &tx) => res,
            _ = &mut cancel_rx => {
                let _ = tx.send(AgentUpdate::Cancelled);
                let _ = tx.send(AgentUpdate::Finished);
                return;
            }
        };

        let assistant_msg = match llm_res {
            Ok(m) => m,
            Err(e) => {
                let _ = tx.send(AgentUpdate::Error(e));
                let _ = tx.send(AgentUpdate::Finished);
                return;
            }
        };

        let tool_calls = assistant_msg
            .get("tool_calls")
            .and_then(|tc| tc.as_array())
            .cloned()
            .unwrap_or_default();

        messages.push(assistant_msg.clone());

        if tool_calls.is_empty() {
            let content = extract_assistant_text(&assistant_msg);
            let _ = tx.send(AgentUpdate::HistoryUpdated(messages));
            let _ = tx.send(AgentUpdate::AssistantReply(content));
            let _ = tx.send(AgentUpdate::Finished);
            return;
        }

        // Partition turn tool_calls: run `spawn_subagent` calls concurrently (up to 3 at a time),
        // and run regular tools sequentially.
        let mut sub_batch: Vec<(usize, Value)> = Vec::new();
        let mut seq_calls: Vec<(usize, Value)> = Vec::new();
        for (idx, tc) in tool_calls.into_iter().enumerate() {
            let name = tc
                .pointer("/function/name")
                .and_then(|n| n.as_str())
                .unwrap_or("");
            if name == "spawn_subagent" {
                sub_batch.push((idx, tc));
            } else {
                seq_calls.push((idx, tc));
            }
        }

        let mut indexed_results: Vec<(usize, Value)> = Vec::new();

        if !sub_batch.is_empty() {
            let sem = Arc::new(Semaphore::new(3));
            let _ = tx.send(AgentUpdate::Status(
                format!("Running {} subagent(s) in parallel…", sub_batch.len()),
                progress,
            ));

            let futs = sub_batch.into_iter().map(|(idx, tc)| {
                let sem = Arc::clone(&sem);
                let client = client.clone();
                let config = config.clone();
                let workspace = workspace.clone();
                let tx = tx.clone();

                async move {
                    let _permit = sem.acquire_owned().await;
                    let fn_obj = tc.get("function").unwrap_or(&Value::Null);
                    let raw_args = fn_obj.get("arguments").cloned().unwrap_or(json!({}));
                    let args = match raw_args {
                        Value::String(s) => serde_json::from_str::<Value>(&s).unwrap_or(json!({})),
                        other => other,
                    };

                    let role = args
                        .get("role")
                        .and_then(|v| v.as_str())
                        .unwrap_or("worker")
                        .trim()
                        .to_string();
                    let task = args
                        .get("task")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let read_only = args
                        .get("read_only")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let approved_plan = args
                        .get("approved_plan")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from);
                    let phase = match args.get("phase").and_then(|v| v.as_str()) {
                        Some("execute") => SubagentPhase::Execute,
                        Some("plan") => SubagentPhase::Plan,
                        _ if read_only || approved_plan.is_some() => SubagentPhase::Execute,
                        _ => SubagentPhase::Plan,
                    };

                    let phase_tag = match phase {
                        SubagentPhase::Plan if !read_only => ":plan",
                        SubagentPhase::Execute if approved_plan.is_some() => ":exec",
                        _ => "",
                    };
                    let step_name = format!("subagent[{role}{phase_tag}]");
                    let sub_ws = match args.get("subdir").and_then(|v| v.as_str()) {
                        Some(rel) if !rel.trim().is_empty() => {
                            match resolve_safe_subdir(&workspace, rel.trim()) {
                                Ok(p) => p,
                                Err(e) => {
                                    let _ = tx.send(AgentUpdate::ToolStart {
                                        name: step_name.clone(),
                                        detail: e.clone(),
                                    });
                                    let _ = tx.send(AgentUpdate::ToolDone {
                                        name: step_name,
                                        ok: false,
                                        summary: e.clone(),
                                        detail: None,
                                    });
                                    let mut tool_msg = json!({ "role": "tool", "content": e });
                                    if let Some(id) = tc.get("id").and_then(|i| i.as_str()) {
                                        tool_msg["tool_call_id"] = json!(id);
                                    }
                                    if config.provider == LlmProvider::Ollama {
                                        tool_msg["name"] = json!("spawn_subagent");
                                    }
                                    return (idx, tool_msg);
                                }
                            }
                        }
                        _ => workspace.clone(),
                    };

                    let preview: String = task.chars().take(48).collect();
                    let _ = tx.send(AgentUpdate::ToolStart {
                        name: step_name.clone(),
                        detail: preview,
                    });

                    let sub_mode = if read_only
                        || phase == SubagentPhase::Plan
                        || permission_mode == PermissionMode::Plan
                    {
                        PermissionMode::Plan
                    } else {
                        PermissionMode::Auto
                    };

                    let sub_task = match (&phase, &approved_plan) {
                        (SubagentPhase::Plan, _) if !read_only => format!(
                            "PLANNING PHASE ONLY (do NOT write files or run/modify containers).\n\
                             Task: {task}\n\n\
                             Inspect the workspace/containers and return a structured Execution Plan for the Master Agent with:\n\
                             1. Files to create/modify (exact paths)\n\
                             2. Ports, container names, and image tags to use\n\
                             3. Ordered execution steps & verification check."
                        ),
                        (SubagentPhase::Execute, Some(plan)) => format!(
                            "EXECUTION PHASE (Master Agent approved/updated plan).\n\
                             Original Task: {task}\n\n\
                             Approved Plan (follow this strictly so your work does not conflict with sibling subagents):\n\
                             {plan}"
                        ),
                        _ => task.clone(),
                    };

                    let (ok, summary, report) = match run_subagent_task(
                        &client,
                        &config,
                        sub_ws,
                        &role,
                        &sub_task,
                        sub_mode,
                    )
                    .await
                    {
                        Ok(rep) => {
                            let label = if phase == SubagentPhase::Plan && !read_only {
                                format!("{role} plan ready")
                            } else {
                                format!("{role} completed")
                            };
                            (true, label, rep)
                        }
                        Err(e) => (false, format!("{role} failed: {e}"), e),
                    };

                    let _ = tx.send(AgentUpdate::ToolDone {
                        name: step_name,
                        ok,
                        summary,
                        detail: None,
                    });

                    let mut tool_msg = json!({
                        "role": "tool",
                        "content": report,
                    });
                    if let Some(id) = tc.get("id").and_then(|i| i.as_str()) {
                        tool_msg["tool_call_id"] = json!(id);
                    }
                    if config.provider == LlmProvider::Ollama {
                        tool_msg["name"] = json!("spawn_subagent");
                    }
                    (idx, tool_msg)
                }
            });

            let batch_res = tokio::select! {
                res = join_all(futs) => res,
                _ = &mut cancel_rx => {
                    let _ = tx.send(AgentUpdate::Cancelled);
                    let _ = tx.send(AgentUpdate::Finished);
                    return;
                }
            };
            indexed_results.extend(batch_res);
        }

        for (idx, tc) in seq_calls {
            let fn_obj = tc.get("function").unwrap_or(&Value::Null);
            let name = fn_obj
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("unknown")
                .to_string();

            let raw_args = fn_obj.get("arguments").cloned().unwrap_or(json!({}));
            let args = match raw_args {
                Value::String(s) => serde_json::from_str::<Value>(&s).unwrap_or(json!({})),
                other => other,
            };

            let detail = summarize_tool_args(&name, &args);

            let is_mutating = matches!(
                name.as_str(),
                "write_dockerfile"
                    | "write_compose"
                    | "write_project_file"
                    | "docker_build"
                    | "docker_test"
                    | "docker_run"
                    | "docker_stop"
                    | "docker_remove"
                    | "docker_compose_up"
                    | "docker_compose_down"
                    | "docker_exec"
                    | "docker_prune"
            );

            // Enforce Plan (Read-Only) mode
            if permission_mode == PermissionMode::Plan && is_mutating {
                let msg = format!(
                    "Blocked `{name}` in Plan (Read-Only) mode — press Shift+Tab to switch to Ask or Auto."
                );
                let _ = tx.send(AgentUpdate::ToolDone {
                    name: name.clone(),
                    ok: false,
                    summary: msg.clone(),
                    detail: None,
                });
                let mut tool_msg = json!({
                    "role": "tool",
                    "content": msg,
                });
                if let Some(id) = tc.get("id").and_then(|i| i.as_str()) {
                    tool_msg["tool_call_id"] = json!(id);
                }
                if config.provider == LlmProvider::Ollama {
                    tool_msg["name"] = json!(name);
                }
                indexed_results.push((idx, tool_msg));
                continue;
            }

            // Require explicit Yes/No confirmation in Ask mode (for any mutating tool)
            // or in Auto mode for destructive `docker_remove`, `docker_prune`, or `docker_compose_down -v`.
            let destructive_compose_down = name == "docker_compose_down"
                && args
                    .get("volumes")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            let needs_confirm = name == "docker_remove"
                || name == "docker_prune"
                || destructive_compose_down
                || (permission_mode == PermissionMode::Ask && is_mutating);

            if needs_confirm {
                let (confirm_title, confirm_detail) = if name == "docker_remove" {
                    let target_type = args
                        .get("target_type")
                        .and_then(|v| v.as_str())
                        .unwrap_or("image");
                    let target = args.get("target").and_then(|v| v.as_str()).unwrap_or("");
                    (
                        format!("Remove Docker {target_type}?"),
                        format!("Target: {target}"),
                    )
                } else if name == "docker_prune" {
                    let scope = args
                        .get("scope")
                        .and_then(|v| v.as_str())
                        .unwrap_or("images");
                    (
                        format!("Prune unused Docker {scope}?"),
                        format!("Runs prune for scope: {scope}"),
                    )
                } else {
                    (
                        format!("Approve `{name}`?"),
                        if detail.is_empty() {
                            "Mutating action in Ask mode".to_string()
                        } else {
                            detail.clone()
                        },
                    )
                };

                let _ = tx.send(AgentUpdate::Status(
                    format!("Waiting for confirmation ({name})..."),
                    progress,
                ));
                let (reply_tx, reply_rx) = oneshot::channel();
                let _ = tx.send(AgentUpdate::Confirm {
                    title: confirm_title,
                    detail: confirm_detail,
                    reply: reply_tx,
                });

                let approved = tokio::select! {
                    res = reply_rx => res.unwrap_or(false),
                    _ = &mut cancel_rx => {
                        let _ = tx.send(AgentUpdate::Cancelled);
                        let _ = tx.send(AgentUpdate::Finished);
                        return;
                    }
                };

                if !approved {
                    let msg = format!("Declined `{name}` (user answered No).");
                    let _ = tx.send(AgentUpdate::ToolDone {
                        name: name.clone(),
                        ok: false,
                        summary: msg.clone(),
                        detail: None,
                    });
                    let mut tool_msg = json!({
                        "role": "tool",
                        "content": msg,
                    });
                    if let Some(id) = tc.get("id").and_then(|i| i.as_str()) {
                        tool_msg["tool_call_id"] = json!(id);
                    }
                    if config.provider == LlmProvider::Ollama {
                        tool_msg["name"] = json!(name);
                    }
                    indexed_results.push((idx, tool_msg));
                    continue;
                }
            }

            let _ = tx.send(AgentUpdate::ToolStart {
                name: name.clone(),
                detail,
            });
            let _ = tx.send(AgentUpdate::Status(
                format!("Running {name}..."),
                ((step as f64 + 0.7) / max_steps as f64).clamp(0.12, 0.95),
            ));

            let tool_out = tokio::select! {
                res = execute_tool(&workspace, &name, &args) => res,
                _ = &mut cancel_rx => {
                    let _ = tx.send(AgentUpdate::Cancelled);
                    let _ = tx.send(AgentUpdate::Finished);
                    return;
                }
            };

            let _ = tx.send(AgentUpdate::ToolDone {
                name: name.clone(),
                ok: tool_out.ok,
                summary: tool_out.summary.clone(),
                detail: extract_step_detail(&name, &tool_out.body),
            });

            if name == "docker_watch" && tool_out.ok {
                if let Some(c) = args.get("container").and_then(|v| v.as_str()) {
                    let _ = tx.send(AgentUpdate::StartWatch(c.trim().to_string()));
                }
            }

            let mut tool_msg = json!({
                "role": "tool",
                "content": tool_out.body,
            });
            if let Some(id) = tc.get("id").and_then(|i| i.as_str()) {
                tool_msg["tool_call_id"] = json!(id);
            }
            if config.provider == LlmProvider::Ollama {
                tool_msg["name"] = json!(name);
            }
            indexed_results.push((idx, tool_msg));
        }

        indexed_results.sort_by_key(|(idx, _)| *idx);
        for (_, msg) in indexed_results {
            messages.push(msg);
        }
    }

    let _ = tx.send(AgentUpdate::Error(
        "Reached maximum agent steps (10) without finishing.".to_string(),
    ));
    let _ = tx.send(AgentUpdate::Finished);
}

/// Run an isolated subagent loop (no recursive `spawn_subagent`, max 12 steps).
pub async fn run_subagent_task(
    client: &reqwest::Client,
    config: &AgentConfig,
    workspace: PathBuf,
    role: &str,
    task: &str,
    mode: PermissionMode,
) -> Result<String, String> {
    let sys = format!(
        "You are a focused BOX subagent with role `{role}`. \
         Complete ONLY the assigned task inside `{}` and return a crisp, factual report for the Master Agent.{}",
        workspace.display(),
        if mode == PermissionMode::Plan {
            " You are in READ-ONLY mode: only use inspect_repo, read_file, docker_list, docker_inspect, docker_disk_usage."
        } else {
            ""
        }
    );

    let mut messages = vec![
        json!({ "role": "system", "content": sys }),
        json!({ "role": "user", "content": task }),
    ];
    let tools = tool_definitions_filtered(false);
    let (quiet_tx, _quiet_rx) = mpsc::unbounded_channel();

    for _ in 0..12 {
        let assistant_msg = call_llm(client, config, &messages, &tools, &quiet_tx).await?;
        let tool_calls = assistant_msg
            .get("tool_calls")
            .and_then(|tc| tc.as_array())
            .cloned()
            .unwrap_or_default();
        messages.push(assistant_msg.clone());

        if tool_calls.is_empty() {
            return Ok(extract_assistant_text(&assistant_msg));
        }

        for tc in tool_calls {
            let fn_obj = tc.get("function").unwrap_or(&Value::Null);
            let name = fn_obj
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("unknown")
                .to_string();
            let raw_args = fn_obj.get("arguments").cloned().unwrap_or(json!({}));
            let args = match raw_args {
                Value::String(s) => serde_json::from_str::<Value>(&s).unwrap_or(json!({})),
                other => other,
            };

            let is_mutating = matches!(
                name.as_str(),
                "write_dockerfile"
                    | "write_compose"
                    | "write_project_file"
                    | "docker_build"
                    | "docker_test"
                    | "docker_run"
                    | "docker_stop"
                    | "docker_remove"
                    | "docker_compose_up"
                    | "docker_compose_down"
                    | "docker_exec"
                    | "docker_prune"
            );

            let destructive_compose_down = name == "docker_compose_down"
                && args
                    .get("volumes")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            let is_destructive =
                name == "docker_remove" || name == "docker_prune" || destructive_compose_down;

            let out_body = if mode == PermissionMode::Plan && is_mutating {
                format!("Blocked `{name}` in read-only subagent.")
            } else if mode == PermissionMode::Ask && is_mutating {
                format!(
                    "Blocked `{name}` inside subagent while Ask mode is active. \
                     Return this action to the master agent so the user can confirm it."
                )
            } else if is_destructive {
                format!(
                    "Blocked destructive `{name}` inside subagent. \
                     Return this action to the master agent so the user can explicitly confirm it."
                )
            } else {
                execute_tool(&workspace, &name, &args).await.body
            };

            let mut tool_msg = json!({
                "role": "tool",
                "content": out_body,
            });
            if let Some(id) = tc.get("id").and_then(|i| i.as_str()) {
                tool_msg["tool_call_id"] = json!(id);
            }
            if config.provider == LlmProvider::Ollama {
                tool_msg["name"] = json!(name);
            }
            messages.push(tool_msg);
        }
    }

    Err("Subagent reached max steps (12)".to_string())
}

/// Dedicated Watch Subagent: inspects a failing container in isolation and hands a clean
/// incident report to the Master Agent.
pub async fn run_watch_subagent_and_report(
    config: AgentConfig,
    workspace: PathBuf,
    prior_master_history: Vec<Value>,
    mode: PermissionMode,
    container: String,
    reason: String,
    logs: String,
    tx: mpsc::UnboundedSender<AgentUpdate>,
    mut cancel_rx: oneshot::Receiver<()>,
) {
    let step_name = "subagent[watcher]".to_string();
    let _ = tx.send(AgentUpdate::ToolStart {
        name: step_name.clone(),
        detail: format!("Diagnosing {container} ({reason})"),
    });
    let _ = tx.send(AgentUpdate::Status(
        format!("Watch subagent diagnosing {container}…"),
        0.3,
    ));

    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(90))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            let _ = tx.send(AgentUpdate::ToolDone {
                name: step_name,
                ok: false,
                summary: format!("HTTP error: {e}"),
                detail: None,
            });
            let _ = tx.send(AgentUpdate::Finished);
            return;
        }
    };

    let watch_task = format!(
        "Container `{container}` triggered a watch alert: {reason}.\n\n\
         Recent logs:\n```\n{logs}\n```\n\n\
         Inspect the container (using `docker_inspect`) and relevant project files if needed, \
         then return a concise Incident Report with:\n\
         1) Root Cause\n\
         2) Key Evidence\n\
         3) Recommended Fix for the Master Agent."
    );

    let sub_res = tokio::select! {
        r = run_subagent_task(&client, &config, workspace.clone(), "watcher", &watch_task, PermissionMode::Plan) => r,
        _ = &mut cancel_rx => {
            let _ = tx.send(AgentUpdate::Cancelled);
            let _ = tx.send(AgentUpdate::Finished);
            return;
        }
    };

    let incident_report = match sub_res {
        Ok(rep) => {
            let _ = tx.send(AgentUpdate::ToolDone {
                name: step_name,
                ok: true,
                summary: format!("Incident report ready for {container}"),
                detail: None,
            });
            rep
        }
        Err(e) => {
            let _ = tx.send(AgentUpdate::ToolDone {
                name: step_name,
                ok: false,
                summary: format!("Watcher error: {e}"),
                detail: None,
            });
            format!("Watcher subagent failed ({e}). Raw reason: {reason}")
        }
    };

    let master_goal = format!(
        "Watch Subagent Incident Report for `{container}`:\n\n{incident_report}\n\n\
         Review this report and take appropriate action (or advise the user)."
    );
    run_agent_task(
        config,
        workspace,
        prior_master_history,
        master_goal,
        mode,
        tx,
        cancel_rx,
    )
    .await;
}

pub async fn run_compact_task(
    config: AgentConfig,
    history: Vec<Value>,
    focus: String,
    tx: mpsc::UnboundedSender<AgentUpdate>,
    mut cancel_rx: oneshot::Receiver<()>,
) {
    let before_msgs = history.len();
    if before_msgs <= 3 {
        let _ = tx.send(AgentUpdate::Error(
            "Conversation is already compact (nothing older to summarize).".to_string(),
        ));
        let _ = tx.send(AgentUpdate::Finished);
        return;
    }

    let _ = tx.send(AgentUpdate::Status(
        "Compacting conversation history…".to_string(),
        0.5,
    ));

    // Keep system prompt (index 0) and the latest complete user turn intact; summarize earlier turns.
    let mut split_at = history
        .iter()
        .rposition(|m| m.get("role").and_then(|r| r.as_str()) == Some("user"))
        .unwrap_or_else(|| before_msgs.saturating_sub(2));
    if split_at <= 1 {
        let _ = tx.send(AgentUpdate::Error(
            "Conversation has only one turn — nothing older to compact yet.".to_string(),
        ));
        let _ = tx.send(AgentUpdate::Finished);
        return;
    }
    while split_at < before_msgs
        && history[split_at]
            .get("role")
            .and_then(|r| r.as_str())
            == Some("tool")
    {
        split_at += 1;
    }
    let middle = &history[1..split_at];
    let mut transcript = String::new();
    for m in middle {
        let role = m.get("role").and_then(|r| r.as_str()).unwrap_or("unknown");
        let content = m
            .get("content")
            .and_then(|c| c.as_str())
            .unwrap_or("")
            .trim();
        if !content.is_empty() {
            let clipped: String = content.chars().take(600).collect();
            transcript.push_str(&format!("[{role}]: {clipped}\n"));
        } else if let Some(tcs) = m.get("tool_calls").and_then(|v| v.as_array()) {
            let names: Vec<&str> = tcs
                .iter()
                .filter_map(|tc| tc.pointer("/function/name").and_then(|n| n.as_str()))
                .collect();
            transcript.push_str(&format!("[assistant tool_calls]: {}\n", names.join(", ")));
        }
    }

    let focus_note = if focus.trim().is_empty() {
        String::new()
    } else {
        format!("\nFocus especially on: {}", focus.trim())
    };

    let compact_prompt = format!(
        "Summarize the following deployment conversation concisely so the agent can continue seamlessly. \
         Preserve exact file paths, Dockerfile/compose decisions, image tags, container names, ports, and any remaining issues.{focus_note}\n\n\
         {transcript}"
    );

    let compact_messages = vec![
        json!({
            "role": "system",
            "content": "You produce crisp, factual technical summaries of Docker deployment sessions."
        }),
        json!({ "role": "user", "content": compact_prompt }),
    ];

    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            let _ = tx.send(AgentUpdate::Error(format!("HTTP client error: {e}")));
            let _ = tx.send(AgentUpdate::Finished);
            return;
        }
    };

    let empty_tools = json!([]);
    let (quiet_tx, _quiet_rx) = mpsc::unbounded_channel();
    let res = tokio::select! {
        r = call_llm(&client, &config, &compact_messages, &empty_tools, &quiet_tx) => r,
        _ = &mut cancel_rx => {
            let _ = tx.send(AgentUpdate::Cancelled);
            let _ = tx.send(AgentUpdate::Finished);
            return;
        }
    };

    match res {
        Ok(msg) => {
            let summary = extract_assistant_text(&msg);
            let mut new_history = vec![json!({ "role": "system", "content": SYSTEM_PROMPT })];
            new_history.push(json!({
                "role": "assistant",
                "content": format!("Compacted session summary:\n{summary}")
            }));
            new_history.extend(history[split_at..].iter().cloned());
            let after_msgs = new_history.len();

            let _ = tx.send(AgentUpdate::Compacted {
                new_history,
                summary,
                before_msgs,
                after_msgs,
            });
        }
        Err(e) => {
            let _ = tx.send(AgentUpdate::Error(format!("Compact failed: {e}")));
        }
    }
    let _ = tx.send(AgentUpdate::Finished);
}

fn extract_assistant_text(msg: &Value) -> String {
    let raw = msg
        .get("content")
        .and_then(|c| c.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            msg.get("reasoning_content")
                .and_then(|c| c.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("Done.");

    // Strip <think>...</think> blocks if a model embeds reasoning in content
    if let Some(end_idx) = raw.find("</think>") {
        let after = raw[end_idx + "</think>".len()..].trim();
        if !after.is_empty() {
            return after.to_string();
        }
    }
    raw.to_string()
}

fn extract_step_detail(tool_name: &str, body: &str) -> Option<String> {
    if let Some((_, diff)) = body.split_once("\n\nDiff:\n") {
        let d = diff.trim();
        if !d.is_empty() {
            return Some(d.to_string());
        }
    }
    if matches!(
        tool_name,
        "docker_build" | "docker_test" | "docker_compose_up" | "docker_exec"
    ) {
        let lines: Vec<&str> = body.trim().lines().collect();
        if !lines.is_empty() {
            let start = lines.len().saturating_sub(24);
            return Some(lines[start..].join("\n"));
        }
    }
    None
}

fn summarize_tool_args(name: &str, args: &Value) -> String {
    match name {
        "read_file" | "write_project_file" => args
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        "check_host_port" => args
            .get("port")
            .and_then(|v| v.as_u64())
            .map(|p| format!("port {p}"))
            .unwrap_or_default(),
        "docker_compose_logs" => args
            .get("service")
            .and_then(|v| v.as_str())
            .unwrap_or("all")
            .to_string(),
        "docker_build" => args
            .get("tag")
            .and_then(|v| v.as_str())
            .unwrap_or("box-app:latest")
            .to_string(),
        "docker_run" => {
            let tag = args
                .get("tag")
                .and_then(|v| v.as_str())
                .unwrap_or("box-app:latest");
            if let Some(name) = args.get("name").and_then(|v| v.as_str()) {
                format!("{tag} --name {name}")
            } else {
                tag.to_string()
            }
        }
        "docker_test" => {
            let tag = args
                .get("tag")
                .and_then(|v| v.as_str())
                .unwrap_or("box-app:latest");
            if let Some(p) = args.get("container_port").and_then(|v| v.as_u64()) {
                format!("{tag} (port {p})")
            } else {
                tag.to_string()
            }
        }
        "docker_list" => args
            .get("filter")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        "docker_remove" => {
            let kind = args
                .get("target_type")
                .and_then(|v| v.as_str())
                .unwrap_or("image");
            let target = args.get("target").and_then(|v| v.as_str()).unwrap_or("");
            format!("{kind} {target}")
        }
        "docker_stop" | "docker_inspect" | "docker_watch" | "docker_exec" => args
            .get("container")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        "docker_prune" => args
            .get("scope")
            .and_then(|v| v.as_str())
            .unwrap_or("images")
            .to_string(),
        "docker_disk_usage" => {
            if args
                .get("verbose")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                "verbose".to_string()
            } else {
                String::new()
            }
        }
        _ => String::new(),
    }
}

async fn call_llm(
    client: &reqwest::Client,
    config: &AgentConfig,
    messages: &[Value],
    tools: &Value,
    tx: &mpsc::UnboundedSender<AgentUpdate>,
) -> Result<Value, String> {
    match config.provider {
        LlmProvider::Ollama => {
            let url = format!("{}/api/chat", config.base_url.trim_end_matches('/'));
            let mut payload = json!({
                "model": config.model,
                "messages": messages,
                "stream": true
            });
            if !tools.as_array().is_some_and(|a| a.is_empty()) {
                payload["tools"] = tools.clone();
            }
            let mut resp = client
                .post(&url)
                .json(&payload)
                .send()
                .await
                .map_err(|e| format!("Ollama request failed ({url}): {e}"))?;

            let status = resp.status();
            if !status.is_success() {
                let text = resp.text().await.unwrap_or_default();
                return Err(format!("Ollama error ({status}): {text}"));
            }

            let mut content_acc = String::new();
            let mut tool_calls_acc: Vec<Value> = Vec::new();
            let mut buf: Vec<u8> = Vec::new();

            while let Some(bytes) = resp
                .chunk()
                .await
                .map_err(|e| format!("Ollama stream error: {e}"))?
            {
                buf.extend_from_slice(&bytes);

                let mut start = 0;
                while let Some(nl) = buf[start..].iter().position(|&b| b == b'\n') {
                    let raw_line = &buf[start..start + nl];
                    start += nl + 1;
                    let line = String::from_utf8_lossy(raw_line);
                    let line = line.trim();
                    if line.is_empty() {
                        continue;
                    }
                    if let Ok(val) = serde_json::from_str::<Value>(line) {
                        if let Some(msg) = val.get("message") {
                            if let Some(c) = msg.get("content").and_then(|v| v.as_str()) {
                                if !c.is_empty() {
                                    content_acc.push_str(c);
                                    let _ = tx.send(AgentUpdate::StreamDelta(c.to_string()));
                                }
                            }
                            if let Some(tcs) = msg.get("tool_calls").and_then(|v| v.as_array()) {
                                tool_calls_acc.extend(tcs.iter().cloned());
                            }
                        }
                        if val.get("done").and_then(|v| v.as_bool()) == Some(true) {
                            let prompt = val
                                .get("prompt_eval_count")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0);
                            let completion = val
                                .get("eval_count")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0);
                            if prompt > 0 || completion > 0 {
                                let _ = tx.send(AgentUpdate::Usage(TokenUsage {
                                    prompt_tokens: prompt,
                                    completion_tokens: completion,
                                    total_tokens: prompt + completion,
                                }));
                            }
                        }
                    }
                }
                if start > 0 {
                    buf.drain(..start);
                }
            }

            let mut msg = json!({
                "role": "assistant",
                "content": content_acc,
            });
            if !tool_calls_acc.is_empty() {
                msg["tool_calls"] = Value::Array(tool_calls_acc);
            }
            Ok(msg)
        }
        LlmProvider::SarvamAi | LlmProvider::OpenAiCompat => {
            let mut payload = json!({
                "model": config.model,
                "messages": messages,
                "stream": true,
                "stream_options": { "include_usage": true }
            });
            if !tools.as_array().is_some_and(|a| a.is_empty()) {
                payload["tools"] = tools.clone();
            }
            let mut req = client.post(&config.base_url).json(&payload);
            if let Some(key) = &config.api_key {
                req = req.bearer_auth(key);
                if config.provider == LlmProvider::SarvamAi {
                    req = req.header("api-subscription-key", key);
                }
            }
            let mut resp = req
                .send()
                .await
                .map_err(|e| format!("API request failed: {e}"))?;

            let status = resp.status();
            if !status.is_success() {
                let text = resp.text().await.unwrap_or_default();
                return Err(format!("API error ({status}): {text}"));
            }

            let mut content_acc = String::new();
            let mut reasoning_acc = String::new();
            // (id, name, arguments) indexed by tool call index
            let mut tc_acc: Vec<(String, String, String)> = Vec::new();
            let mut buf: Vec<u8> = Vec::new();

            while let Some(bytes) = resp
                .chunk()
                .await
                .map_err(|e| format!("Stream read error: {e}"))?
            {
                buf.extend_from_slice(&bytes);

                let mut start = 0;
                while let Some(nl) = buf[start..].iter().position(|&b| b == b'\n') {
                    let raw_line = &buf[start..start + nl];
                    start += nl + 1;
                    let line = String::from_utf8_lossy(raw_line);
                    let line = line.trim();
                    if line.is_empty() || !line.starts_with("data:") {
                        continue;
                    }
                    let data = line.trim_start_matches("data:").trim();
                    if data == "[DONE]" {
                        continue;
                    }
                    let Ok(val) = serde_json::from_str::<Value>(data) else {
                        continue;
                    };
                    if let Some(u) = val.get("usage").and_then(|v| v.as_object()) {
                        let prompt = u.get("prompt_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                        let completion = u
                            .get("completion_tokens")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0);
                        let total = u
                            .get("total_tokens")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(prompt + completion);
                        if total > 0 {
                            let _ = tx.send(AgentUpdate::Usage(TokenUsage {
                                prompt_tokens: prompt,
                                completion_tokens: completion,
                                total_tokens: total,
                            }));
                        }
                    }
                    let Some(delta) = val
                        .get("choices")
                        .and_then(|c| c.as_array())
                        .and_then(|a| a.first())
                        .and_then(|c| c.get("delta"))
                    else {
                        continue;
                    };

                    if let Some(c) = delta.get("content").and_then(|v| v.as_str()) {
                        if !c.is_empty() {
                            content_acc.push_str(c);
                            let _ = tx.send(AgentUpdate::StreamDelta(c.to_string()));
                        }
                    }
                    if let Some(r) = delta.get("reasoning_content").and_then(|v| v.as_str()) {
                        reasoning_acc.push_str(r);
                    }
                    if let Some(tcs) = delta.get("tool_calls").and_then(|v| v.as_array()) {
                        for tc in tcs {
                            let idx = tc.get("index").and_then(|i| i.as_u64()).unwrap_or(0) as usize;
                            while tc_acc.len() <= idx {
                                tc_acc.push((String::new(), String::new(), String::new()));
                            }
                            if let Some(id) = tc.get("id").and_then(|v| v.as_str()) {
                                tc_acc[idx].0.push_str(id);
                            }
                            if let Some(func) = tc.get("function") {
                                if let Some(name) = func.get("name").and_then(|v| v.as_str()) {
                                    tc_acc[idx].1.push_str(name);
                                }
                                if let Some(args) = func.get("arguments").and_then(|v| v.as_str()) {
                                    tc_acc[idx].2.push_str(args);
                                }
                            }
                        }
                    }
                }
                if start > 0 {
                    buf.drain(..start);
                }
            }

            let mut msg = json!({
                "role": "assistant",
                "content": if content_acc.is_empty() { Value::Null } else { json!(content_acc) },
            });
            if !reasoning_acc.is_empty() {
                msg["reasoning_content"] = json!(reasoning_acc);
            }
            if !tc_acc.is_empty() {
                let calls: Vec<Value> = tc_acc
                    .into_iter()
                    .map(|(id, name, arguments)| {
                        json!({
                            "id": id,
                            "type": "function",
                            "function": {
                                "name": name,
                                "arguments": arguments
                            }
                        })
                    })
                    .collect();
                msg["tool_calls"] = Value::Array(calls);
            }
            Ok(msg)
        }
    }
}
