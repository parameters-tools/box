use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::process::Command;

fn http_client() -> Option<&'static reqwest::Client> {
    static CLIENT: OnceLock<Option<reqwest::Client>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .timeout(Duration::from_secs(5))
                .build()
                .ok()
        })
        .as_ref()
}

/// Check if Docker daemon is reachable (sync, bounded to 2s so a stalled daemon cannot freeze startup).
pub fn check_docker_daemon() -> bool {
    let mut child = match std::process::Command::new("docker")
        .arg("info")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return false,
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(40));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// Async non-blocking Docker daemon liveness probe with a 2s timeout (catches offline and stalled daemons).
pub async fn check_docker_daemon_async() -> bool {
    let fut = Command::new("docker")
        .arg("info")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .status();
    match tokio::time::timeout(Duration::from_secs(2), fut).await {
        Ok(Ok(status)) => status.success(),
        _ => false,
    }
}

/// Detect whether tool stderr/body indicates the Docker daemon is offline or unreachable.
pub fn is_docker_daemon_error(text: &str) -> bool {
    let low = text.to_lowercase();
    low.contains("cannot connect to the docker daemon")
        || low.contains("is the docker daemon running")
        || low.contains("docker daemon is not running")
        || low.contains("error during connect")
        || low.contains("permission denied while trying to connect to the docker daemon")
}

/// Read-only tools that are safe in `Plan` mode and read-only subagents.
pub const READ_ONLY_TOOLS: &[&str] = &[
    "inspect_repo",
    "read_file",
    "docker_list",
    "docker_disk_usage",
    "docker_inspect",
    "docker_compose_logs",
    "check_host_port",
    "docker_network_volume_list",
];

/// JSON schemas for BOX's focused deployment tools (Ollama / OpenAI tool-calling format).
#[cfg(test)]
pub fn tool_definitions() -> Value {
    tool_definitions_for(true, false)
}

/// Tool definitions with optional inclusion of `spawn_subagent` (excluded inside subagents to prevent recursion).
#[cfg(test)]
pub fn tool_definitions_filtered(include_subagent: bool) -> Value {
    tool_definitions_for(include_subagent, false)
}

/// Mode-aware tool definitions: filters to read-only tools when `read_only_only` is true,
/// avoiding wasted schema tokens and blocked tool calls in `Plan` / read-only modes.
pub fn tool_definitions_for(include_subagent: bool, read_only_only: bool) -> Value {
    let mut list = json!([
        {
            "type": "function",
            "function": {
                "name": "inspect_repo",
                "description": "Inspect the target project directory: lists project files and reads key manifests (Dockerfile, Cargo.toml, package.json, pyproject.toml, requirements.txt, go.mod) to detect runtime, dependencies, entrypoint, and ports.",
                "parameters": {
                    "type": "object",
                    "properties": {},
                    "required": []
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "read_file",
                "description": "Read a specific file inside the project directory (e.g. src/main.rs, app.py, package.json) to check startup commands, ports, or environment variables.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": {
                            "type": "string",
                            "description": "Relative path inside the project directory."
                        }
                    },
                    "required": ["path"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "write_dockerfile",
                "description": "Write or update Dockerfile (and optionally .dockerignore) in the project directory.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "dockerfile": {
                            "type": "string",
                            "description": "Full contents of the Dockerfile."
                        },
                        "dockerignore": {
                            "type": "string",
                            "description": "Optional contents of .dockerignore."
                        }
                    },
                    "required": ["dockerfile"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "docker_build",
                "description": "Build a Docker image from the project's Dockerfile using `docker build -t <tag> .`.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "tag": {
                            "type": "string",
                            "description": "Image tag, e.g. my-app:latest"
                        }
                    },
                    "required": ["tag"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "docker_test",
                "description": "Test a built Docker image by running it in an isolated container, checking logs/status, optionally probing an HTTP endpoint, and cleaning up the test container.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "tag": {
                            "type": "string",
                            "description": "Image tag to test, e.g. my-app:latest"
                        },
                        "container_port": {
                            "type": "integer",
                            "description": "Optional container port to publish and probe (for web/server apps)."
                        },
                        "health_path": {
                            "type": "string",
                            "description": "Optional HTTP path to probe on the published port, e.g. / or /health."
                        },
                        "command": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Optional one-shot command to run inside the container for CLI/batch apps."
                        }
                    },
                    "required": ["tag"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "docker_list",
                "description": "List local Docker images and running/stopped containers (optionally filtered by name/tag).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "filter": {
                            "type": "string",
                            "description": "Optional substring filter for image repository/tag or container name."
                        }
                    },
                    "required": []
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "docker_remove",
                "description": "Remove a Docker image (`docker rmi`) or container (`docker rm`).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "target_type": {
                            "type": "string",
                            "enum": ["image", "container"],
                            "description": "Whether to remove an image or a container."
                        },
                        "target": {
                            "type": "string",
                            "description": "Image tag/ID or container name/ID to remove."
                        },
                        "force": {
                            "type": "boolean",
                            "description": "Force removal (-f)."
                        }
                    },
                    "required": ["target_type", "target"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "docker_stop",
                "description": "Gracefully stop a running Docker container using `docker stop <container>` without removing it.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "container": {
                            "type": "string",
                            "description": "Container name or ID to stop."
                        }
                    },
                    "required": ["container"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "docker_disk_usage",
                "description": "Check Docker disk usage across images, containers, local volumes, and build cache using `docker system df`.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "verbose": {
                            "type": "boolean",
                            "description": "Include per-image and per-container breakdown (`docker system df -v`)."
                        }
                    },
                    "required": []
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "docker_inspect",
                "description": "Inspect a running or stopped Docker container in detail: state, health, ports, networks, mounts, masked env vars, live CPU/memory stats, and recent logs.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "container": {
                            "type": "string",
                            "description": "Container name or ID to inspect."
                        },
                        "include_logs": {
                            "type": "boolean",
                            "description": "Whether to include recent container logs (default true)."
                        },
                        "tail": {
                            "type": "integer",
                            "description": "Number of log lines to fetch (default 40)."
                        }
                    },
                    "required": ["container"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "docker_run",
                "description": "Spawn a Docker container in detached mode (`docker run -d`) and keep it running in the background.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "tag": {
                            "type": "string",
                            "description": "Image tag to run, e.g. box-demo-api:latest"
                        },
                        "name": {
                            "type": "string",
                            "description": "Optional container name (--name)."
                        },
                        "host_port": {
                            "type": "integer",
                            "description": "Optional host port to bind on 127.0.0.1."
                        },
                        "container_port": {
                            "type": "integer",
                            "description": "Optional container port to expose."
                        },
                        "restart": {
                            "type": "string",
                            "enum": ["no", "unless-stopped", "always"],
                            "description": "Optional restart policy (default 'no')."
                        },
                        "env": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Optional environment variables in KEY=VALUE format."
                        }
                    },
                    "required": ["tag"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "docker_watch",
                "description": "Start continuously watching a running Docker container in the background (polls health/stats every 2s and auto-alerts on crash, restart, or unhealthy state).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "container": {
                            "type": "string",
                            "description": "Container name or ID to watch."
                        }
                    },
                    "required": ["container"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "write_compose",
                "description": "Write or update docker-compose.yml in the project directory for multi-container stacks.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "compose_yaml": {
                            "type": "string",
                            "description": "Full YAML contents of docker-compose.yml."
                        }
                    },
                    "required": ["compose_yaml"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "docker_compose_up",
                "description": "Build and start the multi-container stack with `docker compose up -d --build` in the project directory.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "service": {
                            "type": "string",
                            "description": "Optional specific service name to start."
                        }
                    },
                    "required": []
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "docker_compose_down",
                "description": "Stop and remove the multi-container stack with `docker compose down`.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "volumes": {
                            "type": "boolean",
                            "description": "Also remove named volumes (-v). Defaults to false."
                        }
                    },
                    "required": []
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "docker_exec",
                "description": "Execute a command inside a running Docker container (`docker exec <container> <command...>`).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "container": {
                            "type": "string",
                            "description": "Running container name or ID."
                        },
                        "command": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Command and arguments to run inside the container, e.g. [\"sh\", \"-c\", \"ls -la /app\"]."
                        }
                    },
                    "required": ["container", "command"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "docker_prune",
                "description": "Reclaim disk space by pruning unused Docker resources (`images`, `containers`, `builder`, or `all`).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "scope": {
                            "type": "string",
                            "enum": ["images", "containers", "builder", "all"],
                            "description": "Which unused resources to prune (default: images)."
                        }
                    },
                    "required": []
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "docker_compose_logs",
                "description": "Tail logs across all services (or a specific service) in the project's Docker Compose stack.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "service": {
                            "type": "string",
                            "description": "Optional specific Compose service name."
                        },
                        "tail": {
                            "type": "integer",
                            "description": "Number of log lines per service (default 50)."
                        }
                    },
                    "required": []
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "write_project_file",
                "description": "Write or update a file inside the project workspace (e.g. nginx.conf, entrypoint.sh, .env.example, or app config). Blocks path traversal.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": {
                            "type": "string",
                            "description": "Relative path inside the project workspace."
                        },
                        "content": {
                            "type": "string",
                            "description": "Full file contents to write."
                        }
                    },
                    "required": ["path", "content"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "check_host_port",
                "description": "Check if a TCP port on localhost (127.0.0.1) is free or already in use before starting a container.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "port": {
                            "type": "integer",
                            "description": "Host port number (1-65535) to check."
                        }
                    },
                    "required": ["port"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "docker_network_volume_list",
                "description": "List Docker networks (`docker network ls`) and volumes (`docker volume ls`).",
                "parameters": {
                    "type": "object",
                    "properties": {},
                    "required": []
                }
            }
        }
    ])
    .as_array()
    .cloned()
    .unwrap_or_default();

    if include_subagent {
        list.push(json!({
            "type": "function",
            "function": {
                "name": "spawn_subagent",
                "description": "Delegate a focused task to an isolated subagent (e.g. auditing a directory, debugging container logs, or containerizing a subdirectory). Returns the subagent's final report.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "role": {
                            "type": "string",
                            "description": "Short role name for the subagent, e.g. 'watcher', 'auditor', 'api-builder'."
                        },
                        "task": {
                            "type": "string",
                            "description": "Clear task description and what to return."
                        },
                        "subdir": {
                            "type": "string",
                            "description": "Optional relative subdirectory inside the workspace to scope the subagent."
                        },
                        "read_only": {
                            "type": "boolean",
                            "description": "Run the subagent in read-only Plan mode (default false)."
                        },
                        "phase": {
                            "type": "string",
                            "enum": ["plan", "execute"],
                            "description": "Subagent phase: 'plan' generates a non-mutating execution plan (files, ports, containers, steps) for Master Agent review; 'execute' runs the Master-approved plan."
                        },
                        "approved_plan": {
                            "type": "string",
                            "description": "Updated/approved plan from the Master Agent for phase='execute'."
                        }
                    },
                    "required": ["role", "task"]
                }
            }
        }));
    }

    // Subagents cannot spawn nested subagents or attach to the UI's live watch bar.
    if !include_subagent {
        list.retain(|item| {
            let name = item
                .pointer("/function/name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            name != "docker_watch"
        });
    }

    if read_only_only {
        list.retain(|item| {
            let name = item
                .pointer("/function/name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            READ_ONLY_TOOLS.contains(&name) || (include_subagent && name == "spawn_subagent")
        });
    }

    Value::Array(list)
}

#[derive(Debug, Clone)]
pub struct ToolOutput {
    pub ok: bool,
    pub summary: String,
    pub body: String,
}

pub async fn execute_tool(workspace: &Path, name: &str, args: &Value) -> ToolOutput {
    match name {
        "inspect_repo" => tool_inspect_repo(workspace),
        "read_file" => {
            let rel = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            tool_read_file(workspace, rel)
        }
        "write_dockerfile" => {
            let df = args
                .get("dockerfile")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let di = args.get("dockerignore").and_then(|v| v.as_str());
            tool_write_dockerfile(workspace, df, di)
        }
        "docker_build" => {
            let tag = args
                .get("tag")
                .and_then(|v| v.as_str())
                .unwrap_or("box-app:latest");
            tool_docker_build(workspace, tag).await
        }
        "docker_test" => {
            let tag = args
                .get("tag")
                .and_then(|v| v.as_str())
                .unwrap_or("box-app:latest");
            let port = args
                .get("container_port")
                .and_then(|v| v.as_u64())
                .map(|p| p as u16);
            let health_path = args.get("health_path").and_then(|v| v.as_str());
            let cmd: Vec<String> = args
                .get("command")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            tool_docker_test(tag, port, health_path, &cmd).await
        }
        "docker_list" => {
            let filter = args.get("filter").and_then(|v| v.as_str());
            tool_docker_list(filter).await
        }
        "docker_remove" => {
            let target_type = args
                .get("target_type")
                .and_then(|v| v.as_str())
                .unwrap_or("image");
            let target = args.get("target").and_then(|v| v.as_str()).unwrap_or("");
            let force = args.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
            tool_docker_remove(target_type, target, force).await
        }
        "docker_stop" => {
            let container = args.get("container").and_then(|v| v.as_str()).unwrap_or("");
            tool_docker_stop(container).await
        }
        "docker_disk_usage" => {
            let verbose = args
                .get("verbose")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            tool_docker_disk_usage(verbose).await
        }
        "docker_inspect" => {
            let container = args.get("container").and_then(|v| v.as_str()).unwrap_or("");
            let include_logs = args
                .get("include_logs")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let tail = args.get("tail").and_then(|v| v.as_u64()).unwrap_or(40).min(200) as u32;
            tool_docker_inspect(container, include_logs, tail).await
        }
        "docker_run" => {
            let tag = args
                .get("tag")
                .and_then(|v| v.as_str())
                .unwrap_or("box-app:latest");
            let name = args.get("name").and_then(|v| v.as_str());
            let host_port = args
                .get("host_port")
                .and_then(|v| v.as_u64())
                .map(|p| p as u16);
            let container_port = args
                .get("container_port")
                .and_then(|v| v.as_u64())
                .map(|p| p as u16);
            let restart = args.get("restart").and_then(|v| v.as_str());
            let env: Vec<String> = args
                .get("env")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            tool_docker_run(tag, name, host_port, container_port, restart, &env).await
        }
        "docker_watch" => {
            let container = args.get("container").and_then(|v| v.as_str()).unwrap_or("");
            match probe_container_watch(container).await {
                Ok(snap) => ToolOutput {
                    ok: true,
                    summary: format!("Started watching {container} ({})", snap.status),
                    body: format!(
                        "Now watching {container}. Status: {}, Health: {}, Stats: {}",
                        snap.status, snap.health, snap.stats
                    ),
                },
                Err(e) => ToolOutput {
                    ok: false,
                    summary: format!("Cannot watch {container}"),
                    body: e,
                },
            }
        }
        "write_compose" => {
            let yaml = args
                .get("compose_yaml")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            tool_write_compose(workspace, yaml)
        }
        "docker_compose_up" => {
            let service = args.get("service").and_then(|v| v.as_str());
            tool_docker_compose_up(workspace, service).await
        }
        "docker_compose_down" => {
            let volumes = args
                .get("volumes")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            tool_docker_compose_down(workspace, volumes).await
        }
        "docker_exec" => {
            let container = args.get("container").and_then(|v| v.as_str()).unwrap_or("");
            let cmd: Vec<String> = args
                .get("command")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            tool_docker_exec(container, &cmd).await
        }
        "docker_prune" => {
            let scope = args
                .get("scope")
                .and_then(|v| v.as_str())
                .unwrap_or("images");
            tool_docker_prune(scope).await
        }
        "docker_compose_logs" => {
            let service = args.get("service").and_then(|v| v.as_str());
            let tail = args.get("tail").and_then(|v| v.as_u64()).unwrap_or(50).min(300) as u32;
            tool_docker_compose_logs(workspace, service, tail).await
        }
        "write_project_file" => {
            let rel = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
            tool_write_project_file(workspace, rel, content)
        }
        "check_host_port" => {
            let port = args.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
            tool_check_host_port(port)
        }
        "docker_network_volume_list" => tool_docker_network_volume_list().await,
        _ => ToolOutput {
            ok: false,
            summary: format!("Unknown tool: {name}"),
            body: format!("Tool '{name}' is not supported."),
        },
    }
}

pub fn resolve_safe_subdir(workspace: &Path, rel: &str) -> Result<PathBuf, String> {
    let p = resolve_safe_path(workspace, rel)?;
    if !p.is_dir() {
        return Err(format!("Subdirectory does not exist: {}", p.display()));
    }
    Ok(p)
}

fn has_git_component(rel: &str) -> bool {
    Path::new(rel).components().any(|c| {
        matches!(c, Component::Normal(os) if os.to_string_lossy().eq_ignore_ascii_case(".git"))
    })
}

fn resolve_safe_path(workspace: &Path, rel: &str) -> Result<PathBuf, String> {
    let p = Path::new(rel);
    if p.is_absolute() {
        return Err("Absolute paths are not allowed; use a relative path.".to_string());
    }
    for comp in p.components() {
        if matches!(comp, Component::ParentDir) {
            return Err("Parent directory traversal ('..') is not allowed.".to_string());
        }
    }

    // If workspace exists on disk, canonicalize workspace and the deepest existing
    // ancestor of the target to block symlinks that escape the workspace.
    if let Ok(canon_ws) = std::fs::canonicalize(workspace) {
        let candidate = canon_ws.join(p);
        let mut ancestor = candidate.as_path();
        let mut suffix: Vec<std::ffi::OsString> = Vec::new();
        while !ancestor.exists() {
            // Also reject a dangling symlink whose link target escapes workspace.
            if let Ok(meta) = std::fs::symlink_metadata(ancestor) {
                if meta.file_type().is_symlink() {
                    return Err("Symlink target cannot be verified inside workspace.".to_string());
                }
            }
            if let Some(name) = ancestor.file_name() {
                suffix.push(name.to_os_string());
            }
            match ancestor.parent() {
                Some(parent) => ancestor = parent,
                None => return Err("Path escapes workspace.".to_string()),
            }
        }
        let canon_anc = std::fs::canonicalize(ancestor)
            .map_err(|e| format!("Failed to resolve path safely: {e}"))?;
        if !canon_anc.starts_with(&canon_ws) {
            return Err("Symlink or path escapes the active workspace.".to_string());
        }
        let mut resolved = canon_anc;
        for part in suffix.into_iter().rev() {
            resolved.push(part);
        }
        return Ok(resolved);
    }

    Ok(workspace.join(p))
}

fn validate_docker_ref<'a>(value: &'a str, label: &str) -> Result<&'a str, String> {
    let v = value.trim();
    if v.is_empty() {
        return Err(format!("Missing {label}."));
    }
    if v.starts_with('-') {
        return Err(format!("Invalid {label}: cannot start with '-'."));
    }
    if v.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!(
            "Invalid {label}: whitespace and control characters are not allowed."
        ));
    }
    if !v
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':' | '/' | '@'))
    {
        return Err(format!("Invalid {label}: contains disallowed characters."));
    }
    Ok(v)
}

fn validate_env_entry(entry: &str) -> Result<&str, String> {
    let e = entry.trim();
    if e.is_empty() || e.starts_with('-') {
        return Err("Invalid env entry: cannot be empty or start with '-'.".to_string());
    }
    if e.chars().any(|c| c == '\0' || c == '\n' || c == '\r') {
        return Err("Invalid env entry: control characters are not allowed.".to_string());
    }
    let key = e.split_once('=').map(|(k, _)| k).unwrap_or(e);
    let mut chars = key.chars();
    let valid_start = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    let valid_rest = chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !valid_start || !valid_rest {
        return Err(format!("Invalid env variable name: '{key}'."));
    }
    Ok(e)
}

fn read_file_bounded(path: &Path, max_bytes: u64) -> std::io::Result<(String, bool)> {
    use std::io::Read;
    let file = std::fs::File::open(path)?;
    let mut buf = Vec::new();
    file.take(max_bytes + 1).read_to_end(&mut buf)?;
    let truncated = (buf.len() as u64) > max_bytes;
    if truncated {
        buf.truncate(max_bytes as usize);
    }
    Ok((String::from_utf8_lossy(&buf).into_owned(), truncated))
}

fn tool_inspect_repo(workspace: &Path) -> ToolOutput {
    let mut entries = Vec::new();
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

    if let Ok(rd) = std::fs::read_dir(workspace) {
        for entry in rd.flatten() {
            let fname = entry.file_name().to_string_lossy().to_string();
            if ignore.contains(&fname.as_str()) {
                continue;
            }
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir {
                entries.push(format!("{fname}/"));
                if let Ok(sub) = std::fs::read_dir(entry.path()) {
                    for s in sub.flatten().take(20) {
                        let sname = s.file_name().to_string_lossy().to_string();
                        let sdir = s.file_type().map(|t| t.is_dir()).unwrap_or(false);
                        entries.push(format!("  {fname}/{sname}{}", if sdir { "/" } else { "" }));
                    }
                }
            } else {
                entries.push(fname);
            }
        }
    }
    entries.sort();

    let manifests = [
        "Dockerfile",
        ".dockerignore",
        "Cargo.toml",
        "package.json",
        "pyproject.toml",
        "requirements.txt",
        "go.mod",
        "docker-compose.yml",
    ];
    let mut manifest_sections = Vec::new();
    for m in manifests {
        let Ok(path) = resolve_safe_path(workspace, m) else {
            continue;
        };
        if path.is_file() {
            if let Ok((content, was_cut)) = read_file_bounded(&path, 16 * 1024) {
                let snippet: String = content.chars().take(2500).collect();
                let suffix = if was_cut || content.chars().count() > 2500 {
                    "\n... [truncated]"
                } else {
                    ""
                };
                manifest_sections.push(format!("=== {m} ===\n{snippet}{suffix}"));
            }
        }
    }

    let summary = format!(
        "Inspected {} ({} items, {} manifests)",
        workspace.display(),
        entries.len(),
        manifest_sections.len()
    );
    let body = format!(
        "Project: {}\n\nFiles:\n{}\n\n{}",
        workspace.display(),
        entries.join("\n"),
        manifest_sections.join("\n\n")
    );
    ToolOutput {
        ok: true,
        summary,
        body,
    }
}

fn tool_read_file(workspace: &Path, rel: &str) -> ToolOutput {
    let path = match resolve_safe_path(workspace, rel) {
        Ok(p) => p,
        Err(e) => {
            return ToolOutput {
                ok: false,
                summary: format!("Blocked read_file({rel})"),
                body: e,
            };
        }
    };

    match read_file_bounded(&path, 64 * 1024) {
        Ok((content, bytes_truncated)) => {
            let truncated = bytes_truncated || content.chars().count() > 8000;
            let snippet: String = content.chars().take(8000).collect();
            let body = if truncated {
                format!("{snippet}\n... [truncated]")
            } else {
                snippet
            };
            ToolOutput {
                ok: true,
                summary: format!(
                    "Read {rel} ({} bytes{})",
                    content.len(),
                    if bytes_truncated { ", capped" } else { "" }
                ),
                body,
            }
        }
        Err(e) => ToolOutput {
            ok: false,
            summary: format!("Failed to read {rel}"),
            body: e.to_string(),
        },
    }
}

fn compact_line_diff(old: &str, new: &str, max_lines: usize) -> Option<String> {
    if old == new {
        return None;
    }
    let old_lines: Vec<&str> = old.lines().collect();
    let new_lines: Vec<&str> = new.lines().collect();
    let mut out = Vec::new();
    let mut o_idx = 0usize;
    let mut n_idx = 0usize;

    while o_idx < old_lines.len() || n_idx < new_lines.len() {
        if out.len() >= max_lines {
            out.push("... (diff truncated)".to_string());
            break;
        }
        match (old_lines.get(o_idx), new_lines.get(n_idx)) {
            (Some(&ol), Some(&nl)) if ol == nl => {
                o_idx += 1;
                n_idx += 1;
            }
            (Some(&ol), Some(&nl)) => {
                if new_lines.get(n_idx + 1).is_some_and(|&x| x == ol) {
                    out.push(format!("+ {nl}"));
                    n_idx += 1;
                } else if old_lines.get(o_idx + 1).is_some_and(|&x| x == nl) {
                    out.push(format!("- {ol}"));
                    o_idx += 1;
                } else {
                    out.push(format!("- {ol}"));
                    out.push(format!("+ {nl}"));
                    o_idx += 1;
                    n_idx += 1;
                }
            }
            (Some(&ol), None) => {
                out.push(format!("- {ol}"));
                o_idx += 1;
            }
            (None, Some(&nl)) => {
                out.push(format!("+ {nl}"));
                n_idx += 1;
            }
            (None, None) => break,
        }
    }

    if out.is_empty() {
        None
    } else {
        Some(out.join("\n"))
    }
}

fn tool_write_dockerfile(
    workspace: &Path,
    dockerfile: &str,
    dockerignore: Option<&str>,
) -> ToolOutput {
    if dockerfile.trim().is_empty() {
        return ToolOutput {
            ok: false,
            summary: "Empty Dockerfile rejected".to_string(),
            body: "Dockerfile contents cannot be empty.".to_string(),
        };
    }

    let df_path = match resolve_safe_path(workspace, "Dockerfile") {
        Ok(p) => p,
        Err(e) => {
            return ToolOutput {
                ok: false,
                summary: "Blocked write to Dockerfile".to_string(),
                body: e,
            };
        }
    };
    let prev = std::fs::read_to_string(&df_path).ok();
    if let Err(e) = std::fs::write(&df_path, dockerfile) {
        return ToolOutput {
            ok: false,
            summary: "Failed to write Dockerfile".to_string(),
            body: e.to_string(),
        };
    }

    let mut msg = format!("Wrote Dockerfile ({} lines)", dockerfile.lines().count());
    if let Some(di) = dockerignore {
        if !di.trim().is_empty() {
            if let Ok(di_path) = resolve_safe_path(workspace, ".dockerignore") {
                if std::fs::write(&di_path, di).is_ok() {
                    msg.push_str(" + .dockerignore");
                }
            }
        }
    }

    let body = match prev.as_deref().and_then(|old| compact_line_diff(old, dockerfile, 30)) {
        Some(diff) => format!("{msg}\n\nDiff:\n{diff}"),
        None => msg.clone(),
    };

    ToolOutput {
        ok: true,
        summary: msg,
        body,
    }
}

fn compress_docker_build_output(tag: &str, ok: bool, combined: &str) -> (String, String) {
    if ok {
        let mut steps = 0usize;
        let mut cached = 0usize;
        for line in combined.lines() {
            let t = line.trim();
            if t.starts_with('#') && t.chars().nth(1).is_some_and(|c| c.is_ascii_digit()) {
                if t.contains("DONE ") || t.contains("CACHED") {
                    steps += 1;
                    if t.contains("CACHED") {
                        cached += 1;
                    }
                }
            } else if t.starts_with("Step ") && t.contains('/') {
                steps += 1;
            } else if t.contains("Using cache") {
                cached += 1;
            }
        }
        let body = if steps > 0 {
            format!("Built {tag} successfully ({steps} steps, {cached} cached).")
        } else {
            format!("Built {tag} successfully.")
        };
        return (format!("Built image {tag}"), body);
    }

    // Failure: drop noisy BuildKit internal/transfer lines and focus on the error region.
    let useful: Vec<&str> = combined
        .lines()
        .map(str::trim_end)
        .filter(|l| {
            let t = l.trim();
            !t.is_empty()
                && !t.contains("[internal] load ")
                && !t.contains("transferring context:")
                && !t.contains("transferring dockerfile:")
                && !t.ends_with("DONE 0.0s")
                && !t.starts_with("#0 building with")
        })
        .collect();

    let snippet = if let Some(err_idx) = useful.iter().position(|l| {
        let low = l.to_lowercase();
        low.contains("error:")
            || low.contains("failed to solve")
            || low.contains("returned a non-zero code")
            || low.contains("exit code:")
    }) {
        let start = err_idx.saturating_sub(8);
        let end = (err_idx + 22).min(useful.len());
        useful[start..end].join("\n")
    } else if useful.len() > 30 {
        useful[useful.len() - 30..].join("\n")
    } else {
        useful.join("\n")
    };

    (format!("docker build failed for {tag}"), snippet)
}

async fn tool_docker_build(workspace: &Path, tag: &str) -> ToolOutput {
    let tag = match validate_docker_ref(tag, "image tag") {
        Ok(t) => t,
        Err(e) => {
            return ToolOutput {
                ok: false,
                summary: "Invalid image tag".to_string(),
                body: e,
            };
        }
    };
    let out = Command::new("docker")
        .arg("build")
        .arg("--progress=plain")
        .arg("-t")
        .arg(tag)
        .arg(".")
        .current_dir(workspace)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await;

    match out {
        Ok(output) => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let combined = format!("{stdout}\n{stderr}");
            let ok = output.status.success();
            let (base_summary, body) = compress_docker_build_output(tag, ok, &combined);
            let summary = if ok {
                base_summary
            } else {
                format!("{base_summary} ({})", output.status)
            };
            ToolOutput { ok, summary, body }
        }
        Err(e) => ToolOutput {
            ok: false,
            summary: "Failed to invoke docker build".to_string(),
            body: e.to_string(),
        },
    }
}

async fn tool_docker_test(
    tag: &str,
    container_port: Option<u16>,
    health_path: Option<&str>,
    cmd: &[String],
) -> ToolOutput {
    let tag = match validate_docker_ref(tag, "image tag") {
        Ok(t) => t,
        Err(e) => {
            return ToolOutput {
                ok: false,
                summary: "Invalid image tag".to_string(),
                body: e,
            };
        }
    };
    // One-shot command test for CLI / batch images
    if !cmd.is_empty() || container_port.is_none() {
        let mut command = Command::new("docker");
        command.arg("run").arg("--rm").arg(tag);
        for arg in cmd {
            command.arg(arg);
        }
        let res = tokio::time::timeout(Duration::from_secs(20), command.output()).await;
        return match res {
            Ok(Ok(out)) => {
                let text = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                )
                .trim()
                .to_string();
                let ok = out.status.success();
                ToolOutput {
                    ok,
                    summary: if ok {
                        format!("Container {tag} exited 0")
                    } else {
                        format!("Container {tag} failed ({})", out.status)
                    },
                    body: text,
                }
            }
            Ok(Err(e)) => ToolOutput {
                ok: false,
                summary: format!("Failed to run {tag}"),
                body: e.to_string(),
            },
            Err(_) => ToolOutput {
                ok: false,
                summary: format!("Container {tag} timed out after 20s"),
                body: "Consider passing container_port for long-running server images."
                    .to_string(),
            },
        };
    }

    // Long-running server test: run detached with ephemeral host port (-p 127.0.0.1:0:<port>)
    let port = container_port.unwrap_or(8080);
    let run_out = Command::new("docker")
        .arg("run")
        .arg("-d")
        .arg("--rm")
        .arg("-p")
        .arg(format!("127.0.0.1:0:{port}"))
        .arg(tag)
        .output()
        .await;

    let container_id = match run_out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
        Ok(o) => {
            return ToolOutput {
                ok: false,
                summary: format!("Failed to start container for {tag}"),
                body: String::from_utf8_lossy(&o.stderr).trim().to_string(),
            };
        }
        Err(e) => {
            return ToolOutput {
                ok: false,
                summary: "Failed to run docker".to_string(),
                body: e.to_string(),
            };
        }
    };

    // Wait briefly for server startup
    tokio::time::sleep(Duration::from_millis(1800)).await;

    // Check if container is still running and fetch recent logs in parallel
    let (inspect_out, logs_out) = tokio::join!(
        Command::new("docker")
            .args(["inspect", "-f", "{{.State.Running}}", &container_id])
            .output(),
        Command::new("docker")
            .args(["logs", "--tail", "40", &container_id])
            .output()
    );
    let is_running = inspect_out
        .as_ref()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "true")
        .unwrap_or(false);
    let logs = logs_out
        .map(|o| {
            format!(
                "{}\n{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            )
            .trim()
            .to_string()
        })
        .unwrap_or_default();

    let mut http_result = String::new();
    let mut http_ok = true;

    if is_running {
        // Resolve mapped host port
        let port_out = Command::new("docker")
            .args(["port", &container_id, &format!("{port}/tcp")])
            .output()
            .await;
        if let Ok(po) = port_out {
            let mapping = String::from_utf8_lossy(&po.stdout);
            if let Some(host_port) = mapping.lines().next().and_then(|l| l.rsplit(':').next()) {
                let path = health_path.unwrap_or("/");
                let safe_path = if path.chars().any(|c| c.is_whitespace() || c.is_control() || c == '@') {
                    "/"
                } else {
                    path
                };
                let normalized = if safe_path.starts_with('/') {
                    safe_path.to_string()
                } else {
                    format!("/{safe_path}")
                };
                let url = format!("http://127.0.0.1:{}{normalized}", host_port.trim());
                if let Some(c) = http_client() {
                    match c.get(&url).send().await {
                        Ok(resp) => {
                            let status = resp.status();
                            http_ok = status.is_success() || status.is_redirection();
                            http_result = format!("HTTP GET {url} -> {status}");
                        }
                        Err(e) => {
                            http_ok = false;
                            http_result = format!("HTTP GET {url} failed: {e}");
                        }
                    }
                }
            }
        }
    }

    // Always clean up the test container
    let _ = Command::new("docker")
        .args(["rm", "-f", &container_id])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;

    let ok = is_running && http_ok;
    let summary = if ok {
        if http_result.is_empty() {
            format!("Container {tag} running cleanly on port {port}")
        } else {
            format!("Container {tag} passed: {http_result}")
        }
    } else if !is_running {
        format!("Container {tag} exited unexpectedly during startup")
    } else {
        format!("Container {tag} failed health check: {http_result}")
    };

    ToolOutput {
        ok,
        summary,
        body: if http_result.is_empty() {
            format!("Logs:\n{logs}")
        } else {
            format!("{http_result}\n\nLogs:\n{logs}")
        },
    }
}

async fn tool_docker_list(filter: Option<&str>) -> ToolOutput {
    let (images_out, ps_out) = tokio::join!(
        Command::new("docker")
            .args([
                "images",
                "--format",
                "{{.Repository}}:{{.Tag}}\t{{.ID}}\t{{.Size}}",
            ])
            .output(),
        Command::new("docker")
            .args([
                "ps",
                "-a",
                "--format",
                "{{.Names}}\t{{.Image}}\t{{.Status}}\t{{.ID}}",
            ])
            .output()
    );

    let f = filter.map(|s| s.trim().to_lowercase()).unwrap_or_default();

    let images: Vec<String> = images_out
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter(|l| f.is_empty() || l.to_lowercase().contains(&f))
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();

    let containers: Vec<String> = ps_out
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter(|l| f.is_empty() || l.to_lowercase().contains(&f))
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();

    let summary = format!(
        "{} image(s), {} container(s){}",
        images.len(),
        containers.len(),
        if f.is_empty() {
            String::new()
        } else {
            format!(" matching '{f}'")
        }
    );

    let body = format!(
        "Images (Repo:Tag | ID | Size):\n{}\n\nContainers (Name | Image | Status | ID):\n{}",
        if images.is_empty() {
            "(none)".to_string()
        } else {
            images.join("\n")
        },
        if containers.is_empty() {
            "(none)".to_string()
        } else {
            containers.join("\n")
        }
    );

    ToolOutput {
        ok: true,
        summary,
        body,
    }
}

async fn tool_docker_remove(target_type: &str, target: &str, force: bool) -> ToolOutput {
    let target = match validate_docker_ref(target, "target") {
        Ok(t) => t,
        Err(e) => {
            return ToolOutput {
                ok: false,
                summary: "Invalid target to remove".to_string(),
                body: e,
            };
        }
    };

    let mut args = match target_type {
        "container" => vec!["rm"],
        _ => vec!["rmi"],
    };
    if force {
        args.push("-f");
    }
    args.push("--");
    args.push(target);

    match Command::new("docker").args(&args).output().await {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let body = if stdout.is_empty() {
                stderr.clone()
            } else if stderr.is_empty() {
                stdout.clone()
            } else {
                format!("{stdout}\n{stderr}")
            };
            let ok = out.status.success();
            ToolOutput {
                ok,
                summary: if ok {
                    format!("Removed {target_type} {target}")
                } else {
                    format!("Failed to remove {target_type} {target}")
                },
                body,
            }
        }
        Err(e) => ToolOutput {
            ok: false,
            summary: format!("Failed to run docker {}", args[0]),
            body: e.to_string(),
        },
    }
}

async fn tool_docker_stop(container: &str) -> ToolOutput {
    let container = match validate_docker_ref(container, "container name or ID") {
        Ok(c) => c,
        Err(e) => {
            return ToolOutput {
                ok: false,
                summary: "Invalid container name or ID".to_string(),
                body: e,
            };
        }
    };

    match Command::new("docker")
        .args(["stop", container])
        .output()
        .await
    {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let body = if stdout.is_empty() {
                stderr
            } else if stderr.is_empty() {
                stdout
            } else {
                format!("{stdout}\n{stderr}")
            };
            let ok = out.status.success();
            ToolOutput {
                ok,
                summary: if ok {
                    format!("Stopped container {container}")
                } else {
                    format!("Failed to stop container {container}")
                },
                body,
            }
        }
        Err(e) => ToolOutput {
            ok: false,
            summary: "Failed to run docker stop".to_string(),
            body: e.to_string(),
        },
    }
}

async fn tool_docker_disk_usage(verbose: bool) -> ToolOutput {
    let mut args = vec!["system", "df"];
    if verbose {
        args.push("-v");
    }

    match Command::new("docker").args(&args).output().await {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let body = if stdout.is_empty() {
                stderr
            } else if stderr.is_empty() {
                stdout
            } else {
                format!("{stdout}\n{stderr}")
            };
            let ok = out.status.success();
            ToolOutput {
                ok,
                summary: if ok {
                    "Fetched Docker disk usage".to_string()
                } else {
                    "Failed to check Docker disk usage".to_string()
                },
                body,
            }
        }
        Err(e) => ToolOutput {
            ok: false,
            summary: "Failed to run docker system df".to_string(),
            body: e.to_string(),
        },
    }
}

fn mask_env_entry(entry: &str) -> String {
    let Some((k, v)) = entry.split_once('=') else {
        return entry.to_string();
    };
    let upper = k.to_uppercase();
    let is_secret = [
        "KEY",
        "SECRET",
        "TOKEN",
        "PASS",
        "PWD",
        "AUTH",
        "CREDENTIAL",
        "COOKIE",
        "SESSION",
        "PRIVATE",
        "CERT",
        "PEM",
        "SALT",
        "SIGNATURE",
        "DSN",
    ]
    .iter()
    .any(|pat| upper.contains(pat))
        || upper == "PAT"
        || upper.ends_with("_PAT");
    if is_secret && !v.is_empty() {
        return format!("{k}=***");
    }
    // Redact embedded credentials inside URLs/URIs (e.g. postgres://user:pass@host/db)
    if let Some((scheme, rest)) = v.split_once("://") {
        if let Some((_, host_part)) = rest.split_once('@') {
            return format!("{k}={scheme}://***@{host_part}");
        }
    }
    entry.to_string()
}

async fn tool_docker_inspect(container: &str, include_logs: bool, tail: u32) -> ToolOutput {
    let container = match validate_docker_ref(container, "container name or ID") {
        Ok(c) => c,
        Err(e) => {
            return ToolOutput {
                ok: false,
                summary: "Invalid container name or ID".to_string(),
                body: e,
            };
        }
    };

    let inspect_out = match Command::new("docker")
        .args(["inspect", container])
        .output()
        .await
    {
        Ok(o) => o,
        Err(e) => {
            return ToolOutput {
                ok: false,
                summary: format!("Failed to run docker inspect {container}"),
                body: e.to_string(),
            };
        }
    };

    if !inspect_out.status.success() {
        let stderr = String::from_utf8_lossy(&inspect_out.stderr).trim().to_string();
        return ToolOutput {
            ok: false,
            summary: format!("Container '{container}' not found"),
            body: stderr,
        };
    }

    let raw_json = String::from_utf8_lossy(&inspect_out.stdout);
    let parsed: Value = serde_json::from_str(&raw_json).unwrap_or(Value::Null);
    let obj = parsed
        .as_array()
        .and_then(|a| a.first())
        .unwrap_or(&Value::Null);

    let name = obj
        .get("Name")
        .and_then(|v| v.as_str())
        .unwrap_or(container)
        .trim_start_matches('/');
    let id_short: String = obj
        .get("Id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .chars()
        .take(12)
        .collect();
    let image = obj
        .pointer("/Config/Image")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");

    let state = obj.get("State").unwrap_or(&Value::Null);
    let status = state
        .get("Status")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    let running = state
        .get("Running")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let exit_code = state
        .get("ExitCode")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let restarts = obj
        .get("RestartCount")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let started_at = state
        .get("StartedAt")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let health = state
        .pointer("/Health/Status")
        .and_then(|v| v.as_str())
        .unwrap_or("none");

    let cmd = obj
        .pointer("/Config/Cmd")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    let entrypoint = obj
        .pointer("/Config/Entrypoint")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();

    let ports = obj
        .pointer("/NetworkSettings/Ports")
        .and_then(|v| v.as_object())
        .map(|map| {
            let mut list = Vec::new();
            for (k, v) in map {
                if let Some(arr) = v.as_array() {
                    for b in arr {
                        let ip = b.get("HostIp").and_then(|x| x.as_str()).unwrap_or("0.0.0.0");
                        let hp = b.get("HostPort").and_then(|x| x.as_str()).unwrap_or("?");
                        list.push(format!("{ip}:{hp} -> {k}"));
                    }
                } else {
                    list.push(format!("{k} (exposed only)"));
                }
            }
            list
        })
        .unwrap_or_default();

    let networks = obj
        .pointer("/NetworkSettings/Networks")
        .and_then(|v| v.as_object())
        .map(|map| {
            map.iter()
                .map(|(n, info)| {
                    let ip = info
                        .get("IPAddress")
                        .and_then(|x| x.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("none");
                    format!("{n} (IP: {ip})")
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let mounts = obj
        .get("Mounts")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .map(|m| {
                    let kind = m.get("Type").and_then(|x| x.as_str()).unwrap_or("bind");
                    let src = m.get("Source").and_then(|x| x.as_str()).unwrap_or("");
                    let dst = m.get("Destination").and_then(|x| x.as_str()).unwrap_or("");
                    let rw = if m.get("RW").and_then(|x| x.as_bool()).unwrap_or(true) {
                        "rw"
                    } else {
                        "ro"
                    };
                    format!("[{kind}] {src} -> {dst} ({rw})")
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let env_vars = obj
        .pointer("/Config/Env")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str())
                .map(mask_env_entry)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let tail_str = tail.to_string();
    let stats_fut = async {
        if running {
            Command::new("docker")
                .args([
                    "stats",
                    "--no-stream",
                    "--format",
                    "CPU: {{.CPUPerc}} | Mem: {{.MemUsage}} ({{.MemPerc}}) | Net: {{.NetIO}} | PIDs: {{.PIDs}}",
                    container,
                ])
                .output()
                .await
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "unavailable".to_string())
        } else {
            "container not running".to_string()
        }
    };
    let logs_fut = async {
        if include_logs {
            Command::new("docker")
                .args(["logs", "--tail", &tail_str, container])
                .output()
                .await
                .ok()
                .map(|o| {
                    let text = format!(
                        "{}\n{}",
                        String::from_utf8_lossy(&o.stdout),
                        String::from_utf8_lossy(&o.stderr)
                    );
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        "(no logs)".to_string()
                    } else {
                        trimmed.to_string()
                    }
                })
                .unwrap_or_else(|| "(failed to read logs)".to_string())
        } else {
            "(skipped)".to_string()
        }
    };
    let (stats_line, logs_section) = tokio::join!(stats_fut, logs_fut);

    let summary = format!("Inspected {name} ({status}, health: {health})");
    let body = format!(
        "Container: {name} ({id_short})\n\
         Image: {image}\n\
         State: {status} | Running: {running} | ExitCode: {exit_code} | Restarts: {restarts} | Health: {health}\n\
         StartedAt: {started_at}\n\
         Entrypoint: {entrypoint}\n\
         Cmd: {cmd}\n\
         Stats: {stats_line}\n\n\
         Ports:\n{}\n\n\
         Networks:\n{}\n\n\
         Mounts:\n{}\n\n\
         Env (masked):\n{}\n\n\
         Recent Logs (tail {tail}):\n{logs_section}",
        if ports.is_empty() {
            "  (none)".to_string()
        } else {
            ports.iter().map(|p| format!("  {p}")).collect::<Vec<_>>().join("\n")
        },
        if networks.is_empty() {
            "  (none)".to_string()
        } else {
            networks.iter().map(|n| format!("  {n}")).collect::<Vec<_>>().join("\n")
        },
        if mounts.is_empty() {
            "  (none)".to_string()
        } else {
            mounts.iter().map(|m| format!("  {m}")).collect::<Vec<_>>().join("\n")
        },
        if env_vars.is_empty() {
            "  (none)".to_string()
        } else {
            env_vars.iter().map(|e| format!("  {e}")).collect::<Vec<_>>().join("\n")
        }
    );

    ToolOutput {
        ok: true,
        summary,
        body,
    }
}

async fn tool_docker_run(
    tag: &str,
    name: Option<&str>,
    host_port: Option<u16>,
    container_port: Option<u16>,
    restart: Option<&str>,
    env: &[String],
) -> ToolOutput {
    let tag = match validate_docker_ref(tag, "image tag") {
        Ok(t) => t,
        Err(e) => {
            return ToolOutput {
                ok: false,
                summary: "Invalid image tag".to_string(),
                body: e,
            };
        }
    };
    let mut cmd = Command::new("docker");
    cmd.arg("run").arg("-d");

    if let Some(n) = name.map(str::trim).filter(|s| !s.is_empty()) {
        match validate_docker_ref(n, "container name") {
            Ok(valid) => {
                cmd.arg("--name").arg(valid);
            }
            Err(e) => {
                return ToolOutput {
                    ok: false,
                    summary: "Invalid container name".to_string(),
                    body: e,
                };
            }
        }
    }

    if let Some(r) = restart.filter(|s| matches!(*s, "no" | "unless-stopped" | "always")) {
        cmd.arg("--restart").arg(r);
    }

    if let (Some(hp), Some(cp)) = (host_port, container_port) {
        cmd.arg("-p").arg(format!("127.0.0.1:{hp}:{cp}"));
    } else if let Some(cp) = container_port {
        cmd.arg("-p").arg(format!("127.0.0.1:0:{cp}"));
    }

    for item in env {
        match validate_env_entry(item) {
            Ok(valid) => {
                cmd.arg("-e").arg(valid);
            }
            Err(e) => {
                return ToolOutput {
                    ok: false,
                    summary: "Invalid env entry".to_string(),
                    body: e,
                };
            }
        }
    }

    cmd.arg(tag);

    let out = match cmd.output().await {
        Ok(o) => o,
        Err(e) => {
            return ToolOutput {
                ok: false,
                summary: format!("Failed to start {tag}"),
                body: e.to_string(),
            };
        }
    };

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return ToolOutput {
            ok: false,
            summary: format!("docker run failed for {tag}"),
            body: stderr,
        };
    }

    let container_id = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let short_id: String = container_id.chars().take(12).collect();

    tokio::time::sleep(Duration::from_millis(900)).await;

    let running = Command::new("docker")
        .args(["inspect", "-f", "{{.State.Running}}", &container_id])
        .output()
        .await
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "true")
        .unwrap_or(false);

    let port_info = Command::new("docker")
        .args(["port", &container_id])
        .output()
        .await
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "(none)".to_string());

    let display_name = name.unwrap_or(&short_id);
    if running {
        ToolOutput {
            ok: true,
            summary: format!("Started {display_name} ({short_id}) from {tag}"),
            body: format!(
                "Container ID: {short_id}\nImage: {tag}\nRunning: true\nPorts:\n{port_info}"
            ),
        }
    } else {
        let logs = Command::new("docker")
            .args(["logs", "--tail", "30", &container_id])
            .output()
            .await
            .ok()
            .map(|o| {
                format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&o.stdout),
                    String::from_utf8_lossy(&o.stderr)
                )
                .trim()
                .to_string()
            })
            .unwrap_or_default();
        ToolOutput {
            ok: false,
            summary: format!("Container {display_name} exited right after startup"),
            body: format!("Container ID: {short_id}\nLogs:\n{logs}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct WatchSnapshot {
    pub container: String,
    pub running: bool,
    pub status: String,
    pub health: String,
    pub restarts: u64,
    pub exit_code: i64,
    pub cpu_pct: Option<f64>,
    pub stats: String,
}

pub async fn probe_container_watch(container: &str) -> Result<WatchSnapshot, String> {
    let container = validate_docker_ref(container, "container name or ID")?;

    let inspect_out = Command::new("docker")
        .args(["inspect", container])
        .output()
        .await
        .map_err(|e| format!("Failed to inspect {container}: {e}"))?;

    if !inspect_out.status.success() {
        return Err(String::from_utf8_lossy(&inspect_out.stderr)
            .trim()
            .to_string());
    }

    let parsed: Value =
        serde_json::from_slice(&inspect_out.stdout).unwrap_or(Value::Null);
    let obj = parsed
        .as_array()
        .and_then(|a| a.first())
        .unwrap_or(&Value::Null);
    let state = obj.get("State").unwrap_or(&Value::Null);

    let running = state
        .get("Running")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let status = state
        .get("Status")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string();
    let health = state
        .pointer("/Health/Status")
        .and_then(|v| v.as_str())
        .unwrap_or("none")
        .to_string();
    let restarts = obj
        .get("RestartCount")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let exit_code = state
        .get("ExitCode")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);

    let (cpu_pct, stats) = if running {
        let raw_stats = Command::new("docker")
            .args([
                "stats",
                "--no-stream",
                "--format",
                "{{.CPUPerc}}|CPU {{.CPUPerc}} • Mem {{.MemUsage}}",
                container,
            ])
            .output()
            .await
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();

        if let Some((cpu_str, label)) = raw_stats.split_once('|') {
            let parsed_cpu = cpu_str.trim().trim_end_matches('%').parse::<f64>().ok();
            (parsed_cpu, label.to_string())
        } else {
            (None, "stats n/a".to_string())
        }
    } else {
        (None, format!("exit {exit_code}"))
    };

    Ok(WatchSnapshot {
        container: container.to_string(),
        running,
        status,
        health,
        restarts,
        exit_code,
        cpu_pct,
        stats,
    })
}

pub async fn fetch_container_logs(container: &str, tail: u32) -> String {
    let Ok(container) = validate_docker_ref(container, "container name or ID") else {
        return "(invalid container name or ID)".to_string();
    };
    let tail_str = tail.to_string();
    Command::new("docker")
        .args(["logs", "--tail", &tail_str, container])
        .output()
        .await
        .ok()
        .map(|o| {
            format!(
                "{}\n{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            )
            .trim()
            .to_string()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "(no logs)".to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerSummary {
    pub id: String,
    pub name: String,
    pub image: String,
    pub status: String,
    pub running: bool,
    pub health: String,
    pub ports: String,
    pub cpu: String,
    pub mem: String,
}

fn parse_health_from_status(status: &str) -> String {
    if status.contains("(unhealthy)") {
        "unhealthy".to_string()
    } else if status.contains("(healthy)") {
        "healthy".to_string()
    } else if status.contains("(health: starting)") || status.contains("(starting)") {
        "starting".to_string()
    } else {
        "-".to_string()
    }
}

/// Fetch all Docker containers with live CPU/mem stats concurrently (for `/ps` dashboard).
pub async fn list_containers_snapshot() -> Result<Vec<ContainerSummary>, String> {
    let (ps_out, stats_out) = tokio::join!(
        Command::new("docker")
            .args([
                "ps",
                "-a",
                "--format",
                "{{.ID}}\t{{.Names}}\t{{.Image}}\t{{.Status}}\t{{.Ports}}",
            ])
            .output(),
        Command::new("docker")
            .args([
                "stats",
                "--no-stream",
                "--format",
                "{{.Name}}\t{{.CPUPerc}}\t{{.MemUsage}}",
            ])
            .output()
    );

    let ps = ps_out.map_err(|e| format!("Failed to run docker ps: {e}"))?;
    if !ps.status.success() {
        let err = String::from_utf8_lossy(&ps.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "Docker daemon unavailable".to_string()
        } else {
            err
        });
    }

    let mut stats_map: std::collections::HashMap<String, (String, String)> =
        std::collections::HashMap::new();
    if let Ok(st) = stats_out {
        if st.status.success() {
            let txt = String::from_utf8_lossy(&st.stdout);
            for line in txt.lines() {
                let mut parts = line.split('\t');
                if let (Some(name), Some(cpu), Some(mem)) =
                    (parts.next(), parts.next(), parts.next())
                {
                    let mem_short = mem.split('/').next().unwrap_or(mem).trim().to_string();
                    stats_map.insert(name.trim().to_string(), (cpu.trim().to_string(), mem_short));
                }
            }
        }
    }

    let mut items = Vec::new();
    let txt = String::from_utf8_lossy(&ps.stdout);
    for line in txt.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split('\t');
        let id = parts.next().unwrap_or("").trim().to_string();
        let name = parts.next().unwrap_or("").trim().to_string();
        let image = parts.next().unwrap_or("").trim().to_string();
        let status = parts.next().unwrap_or("").trim().to_string();
        let ports = parts.next().unwrap_or("").trim().to_string();
        let running = status.starts_with("Up");
        let health = parse_health_from_status(&status);
        let (cpu, mem) = stats_map
            .get(&name)
            .cloned()
            .unwrap_or_else(|| ("-".to_string(), "-".to_string()));
        items.push(ContainerSummary {
            id,
            name,
            image,
            status,
            running,
            health,
            ports: if ports.is_empty() { "-".to_string() } else { ports },
            cpu,
            mem,
        });
    }

    // Running containers first, then alphabetical by name
    items.sort_by(|a, b| b.running.cmp(&a.running).then_with(|| a.name.cmp(&b.name)));
    Ok(items)
}

pub async fn stop_container_quick(container: &str) -> Result<String, String> {
    let container = validate_docker_ref(container, "container name or ID")?;
    let out = Command::new("docker")
        .args(["stop", container])
        .output()
        .await
        .map_err(|e| format!("Failed to run docker stop: {e}"))?;
    if out.status.success() {
        Ok(format!("Stopped {container}"))
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub async fn inspect_container_quick(container: &str) -> String {
    let out = tool_docker_inspect(container, true, 30).await;
    if out.ok {
        out.body
    } else {
        format!("{}\n\n{}", out.summary, out.body)
    }
}

fn tool_write_compose(workspace: &Path, compose_yaml: &str) -> ToolOutput {
    if compose_yaml.trim().is_empty() {
        return ToolOutput {
            ok: false,
            summary: "Empty docker-compose.yml rejected".to_string(),
            body: "compose_yaml cannot be empty.".to_string(),
        };
    }
    let path = match resolve_safe_path(workspace, "docker-compose.yml") {
        Ok(p) => p,
        Err(e) => {
            return ToolOutput {
                ok: false,
                summary: "Blocked write to docker-compose.yml".to_string(),
                body: e,
            };
        }
    };
    let prev = std::fs::read_to_string(&path).ok();
    match std::fs::write(&path, compose_yaml) {
        Ok(()) => {
            let msg = format!("Wrote docker-compose.yml ({} lines)", compose_yaml.lines().count());
            let body = match prev.as_deref().and_then(|old| compact_line_diff(old, compose_yaml, 30)) {
                Some(diff) => format!("{msg}\n\nDiff:\n{diff}"),
                None => msg.clone(),
            };
            ToolOutput {
                ok: true,
                summary: msg,
                body,
            }
        }
        Err(e) => ToolOutput {
            ok: false,
            summary: "Failed to write docker-compose.yml".to_string(),
            body: e.to_string(),
        },
    }
}

async fn tool_docker_compose_up(workspace: &Path, service: Option<&str>) -> ToolOutput {
    let mut cmd = Command::new("docker");
    cmd.args(["compose", "up", "-d", "--build"])
        .current_dir(workspace);
    if let Some(s) = service.map(str::trim).filter(|s| !s.is_empty()) {
        match validate_docker_ref(s, "service name") {
            Ok(valid) => {
                cmd.arg(valid);
            }
            Err(e) => {
                return ToolOutput {
                    ok: false,
                    summary: "Invalid service name".to_string(),
                    body: e,
                };
            }
        }
    }

    let out = match cmd.output().await {
        Ok(o) => o,
        Err(e) => {
            return ToolOutput {
                ok: false,
                summary: "Failed to run docker compose up".to_string(),
                body: e.to_string(),
            };
        }
    };

    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
    .trim()
    .to_string();

    if !out.status.success() {
        return ToolOutput {
            ok: false,
            summary: format!("docker compose up failed ({})", out.status),
            body: text,
        };
    }

    let ps = Command::new("docker")
        .args(["compose", "ps"])
        .current_dir(workspace)
        .output()
        .await
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();

    ToolOutput {
        ok: true,
        summary: "Started Compose stack".to_string(),
        body: if ps.is_empty() {
            text
        } else {
            format!("{text}\n\nServices:\n{ps}")
        },
    }
}

async fn tool_docker_compose_down(workspace: &Path, volumes: bool) -> ToolOutput {
    let mut cmd = Command::new("docker");
    cmd.args(["compose", "down"]).current_dir(workspace);
    if volumes {
        cmd.arg("-v");
    }

    match cmd.output().await {
        Ok(out) => {
            let text = format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
            .trim()
            .to_string();
            let ok = out.status.success();
            ToolOutput {
                ok,
                summary: if ok {
                    "Stopped Compose stack".to_string()
                } else {
                    format!("docker compose down failed ({})", out.status)
                },
                body: text,
            }
        }
        Err(e) => ToolOutput {
            ok: false,
            summary: "Failed to run docker compose down".to_string(),
            body: e.to_string(),
        },
    }
}

async fn tool_docker_exec(container: &str, cmd_args: &[String]) -> ToolOutput {
    let container = match validate_docker_ref(container, "container name or ID") {
        Ok(c) => c,
        Err(e) => {
            return ToolOutput {
                ok: false,
                summary: "Invalid container name or ID".to_string(),
                body: e,
            };
        }
    };
    if cmd_args.is_empty() {
        return ToolOutput {
            ok: false,
            summary: "Missing command".to_string(),
            body: "Provide a non-empty command array.".to_string(),
        };
    }

    let mut cmd = Command::new("docker");
    cmd.arg("exec").arg(container);
    for a in cmd_args {
        cmd.arg(a);
    }

    match tokio::time::timeout(Duration::from_secs(20), cmd.output()).await {
        Ok(Ok(out)) => {
            let text = format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
            .trim()
            .to_string();
            let ok = out.status.success();
            ToolOutput {
                ok,
                summary: if ok {
                    format!("Executed in {container} (exit 0)")
                } else {
                    format!("Exec in {container} failed ({})", out.status)
                },
                body: if text.is_empty() {
                    "(no output)".to_string()
                } else {
                    text
                },
            }
        }
        Ok(Err(e)) => ToolOutput {
            ok: false,
            summary: format!("Failed to exec in {container}"),
            body: e.to_string(),
        },
        Err(_) => ToolOutput {
            ok: false,
            summary: format!("docker exec in {container} timed out after 20s"),
            body: "Command exceeded 20s timeout.".to_string(),
        },
    }
}

async fn tool_docker_prune(scope: &str) -> ToolOutput {
    let args: Vec<&str> = match scope {
        "containers" => vec!["container", "prune", "-f"],
        "builder" => vec!["builder", "prune", "-f"],
        "all" => vec!["system", "prune", "-f"],
        _ => vec!["image", "prune", "-f"],
    };

    match Command::new("docker").args(&args).output().await {
        Ok(out) => {
            let text = format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
            .trim()
            .to_string();
            let ok = out.status.success();
            ToolOutput {
                ok,
                summary: if ok {
                    format!("Pruned unused Docker {scope}")
                } else {
                    format!("docker prune ({scope}) failed")
                },
                body: text,
            }
        }
        Err(e) => ToolOutput {
            ok: false,
            summary: "Failed to run docker prune".to_string(),
            body: e.to_string(),
        },
    }
}

async fn tool_docker_compose_logs(
    workspace: &Path,
    service: Option<&str>,
    tail: u32,
) -> ToolOutput {
    let tail_str = tail.to_string();
    let mut cmd = Command::new("docker");
    cmd.args(["compose", "logs", "--no-color", "--tail", &tail_str])
        .current_dir(workspace);
    if let Some(s) = service.map(str::trim).filter(|s| !s.is_empty()) {
        match validate_docker_ref(s, "service name") {
            Ok(valid) => {
                cmd.arg(valid);
            }
            Err(e) => {
                return ToolOutput {
                    ok: false,
                    summary: "Invalid service name".to_string(),
                    body: e,
                };
            }
        }
    }

    match cmd.output().await {
        Ok(out) => {
            let text = format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
            .trim()
            .to_string();
            let ok = out.status.success();
            ToolOutput {
                ok,
                summary: if ok {
                    format!(
                        "Fetched Compose logs{}",
                        service
                            .map(|s| format!(" ({s})"))
                            .unwrap_or_default()
                    )
                } else {
                    format!("docker compose logs failed ({})", out.status)
                },
                body: if text.is_empty() {
                    "(no logs)".to_string()
                } else {
                    text
                },
            }
        }
        Err(e) => ToolOutput {
            ok: false,
            summary: "Failed to run docker compose logs".to_string(),
            body: e.to_string(),
        },
    }
}

fn tool_write_project_file(workspace: &Path, rel: &str, content: &str) -> ToolOutput {
    let rel = rel.trim();
    if rel.is_empty() {
        return ToolOutput {
            ok: false,
            summary: "Missing file path".to_string(),
            body: "Provide a relative file path inside the workspace.".to_string(),
        };
    }
    if has_git_component(rel) {
        return ToolOutput {
            ok: false,
            summary: format!("Blocked write to {rel}"),
            body: "Writing inside .git is not allowed.".to_string(),
        };
    }

    let path = match resolve_safe_path(workspace, rel) {
        Ok(p) => p,
        Err(e) => {
            return ToolOutput {
                ok: false,
                summary: format!("Blocked write_project_file({rel})"),
                body: e,
            };
        }
    };

    if let Some(parent) = path.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            return ToolOutput {
                ok: false,
                summary: format!("Failed to create parent dir for {rel}"),
                body: e.to_string(),
            };
        }
    }

    let prev = std::fs::read_to_string(&path).ok();
    match std::fs::write(&path, content) {
        Ok(()) => {
            let msg = format!("Wrote {rel} ({} lines)", content.lines().count());
            let body = match prev.as_deref().and_then(|old| compact_line_diff(old, content, 30)) {
                Some(diff) => format!("{msg}\n\nDiff:\n{diff}"),
                None => msg.clone(),
            };
            ToolOutput {
                ok: true,
                summary: msg,
                body,
            }
        }
        Err(e) => ToolOutput {
            ok: false,
            summary: format!("Failed to write {rel}"),
            body: e.to_string(),
        },
    }
}

fn tool_check_host_port(port: u16) -> ToolOutput {
    if port == 0 {
        return ToolOutput {
            ok: false,
            summary: "Invalid port 0".to_string(),
            body: "Provide a port between 1 and 65535.".to_string(),
        };
    }
    match std::net::TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => {
            drop(listener);
            ToolOutput {
                ok: true,
                summary: format!("Port {port} is available"),
                body: format!("127.0.0.1:{port} is free and ready to bind."),
            }
        }
        Err(e) => ToolOutput {
            ok: true,
            summary: format!("Port {port} is already in use"),
            body: format!("127.0.0.1:{port} could not be bound ({e})."),
        },
    }
}

async fn tool_docker_network_volume_list() -> ToolOutput {
    let (nets, vols) = tokio::join!(
        Command::new("docker")
            .args(["network", "ls", "--format", "{{.Name}}\t{{.Driver}}\t{{.Scope}}"])
            .output(),
        Command::new("docker")
            .args(["volume", "ls", "--format", "{{.Name}}\t{{.Driver}}"])
            .output()
    );

    let net_str = nets
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "(none)".to_string());
    let vol_str = vols
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "(none)".to_string());

    ToolOutput {
        ok: true,
        summary: "Listed Docker networks and volumes".to_string(),
        body: format!(
            "Networks (Name | Driver | Scope):\n{net_str}\n\nVolumes (Name | Driver):\n{vol_str}"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_parent_traversal() {
        let ws = Path::new("/tmp/myproj");
        assert!(resolve_safe_path(ws, "../etc/passwd").is_err());
        assert!(resolve_safe_path(ws, "/etc/passwd").is_err());
        assert!(resolve_safe_path(ws, "src/main.rs").is_ok());
    }

    #[test]
    fn tool_definitions_has_twentytwo_tools() {
        let defs = tool_definitions();
        let arr = defs.as_array().unwrap();
        assert_eq!(arr.len(), 22);
        let sub_tool = arr
            .iter()
            .find(|t| t.pointer("/function/name").and_then(|n| n.as_str()) == Some("spawn_subagent"))
            .unwrap();
        let props = sub_tool.pointer("/function/parameters/properties").unwrap();
        assert!(props.get("phase").is_some());
        assert!(props.get("approved_plan").is_some());
        let sub = tool_definitions_filtered(false);
        let sub_arr = sub.as_array().unwrap();
        assert_eq!(sub_arr.len(), 20);
        assert!(!sub_arr
            .iter()
            .any(|t| t.pointer("/function/name").and_then(|n| n.as_str()) == Some("docker_watch")));
    }

    #[test]
    fn masks_secret_env_vars() {
        assert_eq!(mask_env_entry("PORT=8080"), "PORT=8080");
        assert_eq!(mask_env_entry("API_KEY=secret123"), "API_KEY=***");
        assert_eq!(mask_env_entry("DB_PASSWORD=hunter2"), "DB_PASSWORD=***");
        assert_eq!(mask_env_entry("SESSION_COOKIE=abc"), "SESSION_COOKIE=***");
        assert_eq!(mask_env_entry("GITHUB_PAT=ghp_123"), "GITHUB_PAT=***");
        assert_eq!(
            mask_env_entry("DATABASE_URL=postgres://admin:secret@db:5432/app"),
            "DATABASE_URL=postgres://***@db:5432/app"
        );
    }

    #[test]
    fn blocks_git_component_variants() {
        assert!(has_git_component(".git"));
        assert!(has_git_component(".git/hooks/pre-commit"));
        assert!(has_git_component("./.git/config"));
        assert!(has_git_component(".GIT/HEAD"));
        assert!(!has_git_component("src/.gitignore"));
        assert!(!has_git_component("src/main.rs"));
    }

    #[test]
    fn validates_docker_refs_and_env_entries() {
        assert!(validate_docker_ref("my-app:1.0", "tag").is_ok());
        assert!(validate_docker_ref("ghcr.io/org/app@sha256:abc", "tag").is_ok());
        assert!(validate_docker_ref("--privileged", "container").is_err());
        assert!(validate_docker_ref("-f", "target").is_err());
        assert!(validate_docker_ref("bad name", "container").is_err());
        assert!(validate_env_entry("PORT=8080").is_ok());
        assert!(validate_env_entry("--volume=/:/host").is_err());
        assert!(validate_env_entry("1BAD=val").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn blocks_symlink_escape_outside_workspace() {
        let base = std::env::temp_dir().join(format!("box-sec-test-{}", std::process::id()));
        let ws = base.join("ws");
        let outside = base.join("outside.txt");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(&outside, "secret").unwrap();
        std::os::unix::fs::symlink(&outside, ws.join("escape.txt")).unwrap();

        assert!(resolve_safe_path(&ws, "escape.txt").is_err());
        assert!(resolve_safe_path(&ws, "ok.txt").is_ok());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn parses_container_health_from_status() {
        assert_eq!(parse_health_from_status("Up 2 minutes (healthy)"), "healthy");
        assert_eq!(parse_health_from_status("Up 10s (unhealthy)"), "unhealthy");
        assert_eq!(parse_health_from_status("Up 3s (health: starting)"), "starting");
        assert_eq!(parse_health_from_status("Exited (0) 5 minutes ago"), "-");
    }

    #[test]
    fn mode_aware_tool_filtering_cuts_schema_count() {
        let ro_master = tool_definitions_for(true, true);
        let ro_master_arr = ro_master.as_array().unwrap();
        assert_eq!(ro_master_arr.len(), 9);
        assert!(ro_master_arr
            .iter()
            .any(|t| t.pointer("/function/name").and_then(|n| n.as_str()) == Some("spawn_subagent")));
        assert!(!ro_master_arr
            .iter()
            .any(|t| t.pointer("/function/name").and_then(|n| n.as_str()) == Some("docker_build")));

        let ro_sub = tool_definitions_for(false, true);
        assert_eq!(ro_sub.as_array().unwrap().len(), 8);
    }

    #[test]
    fn compresses_docker_build_success_and_failure() {
        let ok_log = "#0 building with default\n#1 [internal] load build definition\n#2 [1/3] FROM alpine DONE 0.1s\n#3 [2/3] COPY . . CACHED\n#4 [3/3] RUN echo ok DONE 0.3s\n";
        let (sum, body) = compress_docker_build_output("app:1", true, ok_log);
        assert_eq!(sum, "Built image app:1");
        assert!(body.contains("3 steps") && body.contains("1 cached"));
        assert!(body.len() < ok_log.len());

        let fail_log = "#0 building with default\n#1 [internal] load build definition\n#2 [internal] load metadata\n#3 [2/3] RUN badcmd\n#3 0.20 /bin/sh: badcmd: not found\nERROR: failed to solve: exit code: 127\n";
        let (fsum, fbody) = compress_docker_build_output("app:1", false, fail_log);
        assert!(fsum.contains("failed"));
        assert!(!fbody.contains("[internal] load"));
        assert!(fbody.contains("badcmd: not found"));
        assert!(fbody.contains("ERROR: failed to solve"));
    }

    #[cfg(unix)]
    #[test]
    fn inspect_repo_blocks_symlinked_manifest_outside_workspace() {
        let base = std::env::temp_dir().join(format!("box-inspect-sec-{}", std::process::id()));
        let ws = base.join("ws");
        let outside = base.join("secret.txt");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(&outside, "TOP_SECRET_TOKEN_XYZ").unwrap();
        std::os::unix::fs::symlink(&outside, ws.join("Dockerfile")).unwrap();

        let out = tool_inspect_repo(&ws);
        assert!(!out.body.contains("TOP_SECRET_TOKEN_XYZ"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn read_file_bounded_caps_large_files() {
        let path = std::env::temp_dir().join(format!("box-bounded-test-{}.txt", std::process::id()));
        let data = "a".repeat(2048);
        std::fs::write(&path, &data).unwrap();
        let (content, truncated) = read_file_bounded(&path, 128).unwrap();
        assert!(truncated);
        assert_eq!(content.len(), 128);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn detects_docker_daemon_errors() {
        assert!(is_docker_daemon_error(
            "Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?"
        ));
        assert!(is_docker_daemon_error(
            "permission denied while trying to connect to the Docker daemon socket"
        ));
        assert!(!is_docker_daemon_error("No such container: web"));
    }
}
