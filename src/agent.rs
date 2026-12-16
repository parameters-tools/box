use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use tokio::sync::{mpsc, oneshot};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TokenUsage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
}

use crate::tools::{execute_tool, tool_definitions};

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
    pub fn detect() -> Self {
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
    ToolDone { name: String, ok: bool, summary: String },
    Confirm {
        title: String,
        detail: String,
        reply: oneshot::Sender<bool>,
    },
    StreamDelta(String),
    Usage(TokenUsage),
    AssistantReply(String),
    HistoryUpdated(Vec<Value>),
    Error(String),
    Cancelled,
    Finished,
}

const SYSTEM_PROMPT: &str = "\
You are BOX, a focused Docker deployment agent.
Your job is to containerize, build, and test the user's project inside the active workspace.
You have 9 focused tools:
1. inspect_repo: inspect files and manifests in the workspace.
2. read_file: read a specific file inside the workspace.
3. write_dockerfile: write Dockerfile and optional .dockerignore.
4. docker_build: run `docker build -t <tag> .`.
5. docker_test: run and test the built container (with container_port + health_path for servers, or command for CLI tools).
6. docker_list: list local Docker images and running/stopped containers.
7. docker_stop: gracefully stop a running container without removing it.
8. docker_remove: remove a Docker image or container.
9. docker_disk_usage: check Docker disk usage across images, containers, volumes, and build cache.

Workflow:
- First call inspect_repo (and read_file if needed) to understand the runtime, dependencies, entrypoint, and port.
- Write a clean, minimal, multi-stage (where appropriate) Dockerfile + .dockerignore using write_dockerfile.
- Build the image with docker_build. If the build fails, inspect the error, fix the Dockerfile, and rebuild.
- Test the image with docker_test. Verify it starts cleanly and responds/exits as expected.
- Once verified, give a concise final summary with the image tag, exposed port/command, and test result.";

pub async fn run_agent_task(
    config: AgentConfig,
    workspace: PathBuf,
    prior_messages: Vec<Value>,
    user_goal: String,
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

            let detail = summarize_tool_args(&name, &args);

            // Require explicit Yes/No confirmation from the user before destructive removal
            if name == "docker_remove" {
                let target_type = args
                    .get("target_type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("image");
                let target = args.get("target").and_then(|v| v.as_str()).unwrap_or("");
                let _ = tx.send(AgentUpdate::Status(
                    format!("Waiting for confirmation to remove {target_type} {target}..."),
                    progress,
                ));
                let (reply_tx, reply_rx) = oneshot::channel();
                let _ = tx.send(AgentUpdate::Confirm {
                    title: format!("Remove Docker {target_type}?"),
                    detail: format!("Target: {target}"),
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
                    let msg = format!("Declined removing {target_type} {target} (user answered No).");
                    let _ = tx.send(AgentUpdate::ToolDone {
                        name: name.clone(),
                        ok: false,
                        summary: msg.clone(),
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
                    messages.push(tool_msg);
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
            });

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
            messages.push(tool_msg);
        }
    }

    let _ = tx.send(AgentUpdate::Error(
        "Reached maximum agent steps (10) without finishing.".to_string(),
    ));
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

fn summarize_tool_args(name: &str, args: &Value) -> String {
    match name {
        "read_file" => args
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        "docker_build" => args
            .get("tag")
            .and_then(|v| v.as_str())
            .unwrap_or("box-app:latest")
            .to_string(),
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
        "docker_stop" => args
            .get("container")
            .and_then(|v| v.as_str())
            .unwrap_or("")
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
            let payload = json!({
                "model": config.model,
                "messages": messages,
                "tools": tools,
                "stream": true
            });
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
            let mut buf = String::new();

            while let Some(bytes) = resp
                .chunk()
                .await
                .map_err(|e| format!("Ollama stream error: {e}"))?
            {
                buf.push_str(&String::from_utf8_lossy(&bytes));

                while let Some(nl) = buf.find('\n') {
                    let line = buf[..nl].trim().to_string();
                    buf.drain(..=nl);
                    if line.is_empty() {
                        continue;
                    }
                    if let Ok(val) = serde_json::from_str::<Value>(&line) {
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
            let payload = json!({
                "model": config.model,
                "messages": messages,
                "tools": tools,
                "stream": true,
                "stream_options": { "include_usage": true }
            });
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
            let mut buf = String::new();

            while let Some(bytes) = resp
                .chunk()
                .await
                .map_err(|e| format!("Stream read error: {e}"))?
            {
                buf.push_str(&String::from_utf8_lossy(&bytes));

                while let Some(nl) = buf.find('\n') {
                    let line = buf[..nl].trim().to_string();
                    buf.drain(..=nl);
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
