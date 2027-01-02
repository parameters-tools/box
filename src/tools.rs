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
                .redirect(reqwest::redirect::Policy::none())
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
    "k8s_cluster_status",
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

/// Mode-aware tool definitions cached once per `(include_subagent, read_only_only)` combination.
pub fn tool_definitions_cached(include_subagent: bool, read_only_only: bool) -> &'static Value {
    static MASTER_ALL: OnceLock<Value> = OnceLock::new();
    static MASTER_RO: OnceLock<Value> = OnceLock::new();
    static SUB_ALL: OnceLock<Value> = OnceLock::new();
    static SUB_RO: OnceLock<Value> = OnceLock::new();

    let slot = match (include_subagent, read_only_only) {
        (true, false) => &MASTER_ALL,
        (true, true) => &MASTER_RO,
        (false, false) => &SUB_ALL,
        (false, true) => &SUB_RO,
    };
    slot.get_or_init(|| build_tool_definitions_for(include_subagent, read_only_only))
}

/// Mode-aware tool definitions: filters to read-only tools when `read_only_only` is true,
/// avoiding wasted schema tokens and blocked tool calls in `Plan` / read-only modes.
#[cfg(test)]
pub fn tool_definitions_for(include_subagent: bool, read_only_only: bool) -> Value {
    tool_definitions_cached(include_subagent, read_only_only).clone()
}

fn build_tool_definitions_for(include_subagent: bool, read_only_only: bool) -> Value {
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
                        },
                        "network": {
                            "type": "string",
                            "description": "Optional Docker network to attach the container to on creation (--network)."
                        },
                        "network_alias": {
                            "type": "string",
                            "description": "Optional DNS alias on the attached user-defined network (--network-alias; requires network)."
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
        },
        {
            "type": "function",
            "function": {
                "name": "docker_network_manage",
                "description": "Create a Docker network or connect/disconnect a running container to/from a network (`docker network create|connect|disconnect`).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": ["create", "connect", "disconnect"],
                            "description": "Operation to perform: create a network, connect a container, or disconnect a container."
                        },
                        "network": {
                            "type": "string",
                            "description": "Docker network name (alphanumeric, '_', '.', '-')."
                        },
                        "driver": {
                            "type": "string",
                            "enum": ["bridge", "overlay", "macvlan", "ipvlan", "none"],
                            "description": "Network driver for action='create' (default 'bridge')."
                        },
                        "internal": {
                            "type": "boolean",
                            "description": "Restrict external access for action='create' (--internal, default false)."
                        },
                        "container": {
                            "type": "string",
                            "description": "Container name or ID (required for action='connect' and action='disconnect')."
                        },
                        "alias": {
                            "type": "string",
                            "description": "Optional network-scoped DNS alias for action='connect' (--alias)."
                        }
                    },
                    "required": ["action", "network"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "dockerfile_benchmark",
                "description": "Safely build and benchmark 1-4 Dockerfile variants in an isolated temp sandbox (never overwrites ./Dockerfile). Measures image size, layer count, build time, and optional HTTP startup latency, cleans up all temporary images/containers, and returns a ranked Markdown comparison table.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "variants": {
                            "type": "array",
                            "description": "1 to 4 Dockerfile variants to build and compare sequentially.",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "name": {
                                        "type": "string",
                                        "description": "Short variant label, e.g. alpine, slim, multi-stage."
                                    },
                                    "dockerfile": {
                                        "type": "string",
                                        "description": "Full Dockerfile contents for this variant."
                                    }
                                },
                                "required": ["name", "dockerfile"]
                            }
                        },
                        "container_port": {
                            "type": "integer",
                            "description": "Optional container port to publish on 127.0.0.1 and HTTP-probe to measure startup latency."
                        },
                        "health_path": {
                            "type": "string",
                            "description": "Optional HTTP path to probe when container_port is set (default '/')."
                        },
                        "no_cache": {
                            "type": "boolean",
                            "description": "Pass --no-cache to docker build for fair cold-build timing (default true)."
                        }
                    },
                    "required": ["variants"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "k8s_cluster_status",
                "description": "Check local Kubernetes (Minikube) cluster status (`minikube status -p <profile> -o json`). Read-only and safe in Plan mode.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "profile": {
                            "type": "string",
                            "description": "Optional Minikube profile name (default 'minikube')."
                        }
                    },
                    "required": []
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "k8s_cluster",
                "description": "Start or stop a local Kubernetes cluster via Minikube (`minikube start|stop`). Master-only; use `k8s_cluster_status` for read-only checks. Does not delete clusters.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": ["start", "stop"],
                            "description": "Cluster lifecycle action: 'start' or 'stop'."
                        },
                        "profile": {
                            "type": "string",
                            "description": "Optional Minikube profile name (default 'minikube')."
                        },
                        "driver": {
                            "type": "string",
                            "enum": ["docker", "kvm2", "qemu2", "podman"],
                            "description": "Minikube driver for action='start' (default 'docker')."
                        },
                        "cpus": {
                            "type": "integer",
                            "description": "Optional CPU count for action='start' (1-8)."
                        },
                        "memory_mb": {
                            "type": "integer",
                            "description": "Optional memory in MB for action='start' (1800-8192)."
                        }
                    },
                    "required": ["action"]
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

    // Subagents cannot spawn nested subagents, attach to the live watch bar, or mutate k8s cluster lifecycle.
    if !include_subagent {
        list.retain(|item| {
            let name = item
                .pointer("/function/name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            name != "docker_watch" && name != "k8s_cluster"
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
            let port = match parse_port_arg(args, "container_port") {
                Ok(p) => p,
                Err(e) => {
                    return ToolOutput {
                        ok: false,
                        summary: "Invalid container_port".to_string(),
                        body: e,
                    };
                }
            };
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
            let host_port = match parse_port_arg(args, "host_port") {
                Ok(p) => p,
                Err(e) => {
                    return ToolOutput {
                        ok: false,
                        summary: "Invalid host_port".to_string(),
                        body: e,
                    };
                }
            };
            let container_port = match parse_port_arg(args, "container_port") {
                Ok(p) => p,
                Err(e) => {
                    return ToolOutput {
                        ok: false,
                        summary: "Invalid container_port".to_string(),
                        body: e,
                    };
                }
            };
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
            let network = args.get("network").and_then(|v| v.as_str());
            let network_alias = args.get("network_alias").and_then(|v| v.as_str());
            tool_docker_run(
                tag,
                name,
                host_port,
                container_port,
                restart,
                &env,
                network,
                network_alias,
            )
            .await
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
        "check_host_port" => match parse_port_arg(args, "port") {
            Ok(Some(port)) => tool_check_host_port(port),
            Ok(None) => tool_check_host_port(0),
            Err(e) => ToolOutput {
                ok: false,
                summary: "Invalid port".to_string(),
                body: e,
            },
        },
        "docker_network_volume_list" => tool_docker_network_volume_list().await,
        "docker_network_manage" => {
            let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
            let network = args.get("network").and_then(|v| v.as_str()).unwrap_or("");
            let driver = args.get("driver").and_then(|v| v.as_str());
            let internal = args
                .get("internal")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let container = args.get("container").and_then(|v| v.as_str());
            let alias = args.get("alias").and_then(|v| v.as_str());
            tool_docker_network_manage(action, network, driver, internal, container, alias).await
        }
        "dockerfile_benchmark" => {
            let variants: Vec<(String, String)> = args
                .get("variants")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .map(|item| {
                            let name = item
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let dockerfile = item
                                .get("dockerfile")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            (name, dockerfile)
                        })
                        .collect()
                })
                .unwrap_or_default();
            let container_port = args
                .get("container_port")
                .and_then(|v| v.as_u64())
                .and_then(|p| u16::try_from(p).ok())
                .filter(|p| *p > 0);
            let health_path = args.get("health_path").and_then(|v| v.as_str());
            let no_cache = args
                .get("no_cache")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            tool_dockerfile_benchmark(workspace, &variants, container_port, health_path, no_cache)
                .await
        }
        "k8s_cluster_status" => {
            let profile = args.get("profile").and_then(|v| v.as_str());
            tool_k8s_cluster_status(profile).await
        }
        "k8s_cluster" => {
            let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
            let profile = args.get("profile").and_then(|v| v.as_str());
            let driver = args.get("driver").and_then(|v| v.as_str());
            let cpus = match args.get("cpus") {
                None | Some(Value::Null) => None,
                Some(v) => match v.as_u64() {
                    Some(n) if (1..=K8S_MAX_CPUS as u64).contains(&n) => Some(n as u32),
                    _ => {
                        return ToolOutput {
                            ok: false,
                            summary: "Invalid cpus value".to_string(),
                            body: format!("`cpus` must be an integer between 1 and {K8S_MAX_CPUS}."),
                        };
                    }
                },
            };
            let memory_mb = match args.get("memory_mb") {
                None | Some(Value::Null) => None,
                Some(v) => match v.as_u64() {
                    Some(n) if (K8S_MIN_MEMORY_MB as u64..=K8S_MAX_MEMORY_MB as u64).contains(&n) => {
                        Some(n as u32)
                    }
                    _ => {
                        return ToolOutput {
                            ok: false,
                            summary: "Invalid memory_mb value".to_string(),
                            body: format!(
                                "`memory_mb` must be an integer between {K8S_MIN_MEMORY_MB} and {K8S_MAX_MEMORY_MB}."
                            ),
                        };
                    }
                },
            };
            tool_k8s_cluster(action, profile, driver, cpus, memory_mb).await
        }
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

fn path_has_git_component(path: &Path) -> bool {
    path.components().any(|c| {
        matches!(c, Component::Normal(os) if os.to_string_lossy().eq_ignore_ascii_case(".git"))
    })
}

fn has_git_component(rel: &str) -> bool {
    path_has_git_component(Path::new(rel))
}

fn resolve_safe_path(workspace: &Path, rel: &str) -> Result<PathBuf, String> {
    if rel.contains('\0') {
        return Err("Path must not contain NUL bytes.".to_string());
    }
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

fn parse_port_arg(args: &Value, key: &str) -> Result<Option<u16>, String> {
    let Some(val) = args.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let Some(n) = val.as_u64() else {
        return Err(format!("`{key}` must be an integer between 1 and 65535."));
    };
    if n == 0 || n > u16::MAX as u64 {
        return Err(format!(
            "`{key}` ({n}) is out of range — must be between 1 and 65535."
        ));
    }
    Ok(Some(n as u16))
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

fn validate_docker_name<'a>(value: &'a str, label: &str) -> Result<&'a str, String> {
    let v = value.trim();
    if v.is_empty() {
        return Err(format!("Missing {label}."));
    }
    if v.len() > 128 {
        return Err(format!("Invalid {label}: exceeds 128 characters."));
    }
    let Some(first) = v.chars().next() else {
        return Err(format!("Missing {label}."));
    };
    if !first.is_ascii_alphanumeric() {
        return Err(format!(
            "Invalid {label}: must start with an ASCII letter or digit."
        ));
    }
    if !v
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(format!(
            "Invalid {label}: only ASCII letters, digits, '.', '_', and '-' are allowed."
        ));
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

    const MAX_TOP_ENTRIES: usize = 120;
    let mut top_truncated = false;
    if let Ok(rd) = std::fs::read_dir(workspace) {
        for entry in rd.flatten() {
            let fname = entry.file_name().to_string_lossy().to_string();
            if ignore.contains(&fname.as_str()) {
                continue;
            }
            if entries.len() >= MAX_TOP_ENTRIES {
                top_truncated = true;
                break;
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
    if top_truncated {
        entries.push(format!("... (listing capped at {MAX_TOP_ENTRIES} entries)"));
    }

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
        Ok(p) if !path_has_git_component(&p) => p,
        Ok(_) => {
            return ToolOutput {
                ok: false,
                summary: "Blocked write to Dockerfile".to_string(),
                body: "Dockerfile must not resolve inside .git.".to_string(),
            };
        }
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
                if !path_has_git_component(&di_path) && std::fs::write(&di_path, di).is_ok() {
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

    let anchor = useful
        .iter()
        .rposition(|l| {
            let low = l.to_lowercase();
            low.contains("failed to solve")
                || low.contains("returned a non-zero code")
                || low.contains("exit code:")
                || l.trim_start().starts_with("ERROR:")
        })
        .or_else(|| useful.iter().rposition(|l| l.to_lowercase().contains("error:")));

    let snippet = if let Some(err_idx) = anchor {
        let start = err_idx.saturating_sub(24);
        let end = (err_idx + 10).min(useful.len());
        useful[start..end].join("\n")
    } else if useful.len() > 35 {
        useful[useful.len() - 35..].join("\n")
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
        .kill_on_drop(true)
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
        command.arg("run").arg("--rm").arg(tag).kill_on_drop(true);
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

    // Long-running server test: validate health_path before spawning container
    let norm_health_path = match normalize_safe_health_path(health_path) {
        Ok(p) => p,
        Err(e) => {
            return ToolOutput {
                ok: false,
                summary: "Invalid health_path".to_string(),
                body: e,
            };
        }
    };
    let port = container_port.unwrap_or(8080);
    let run_out = Command::new("docker")
        .arg("run")
        .arg("-d")
        .arg("--rm")
        .arg("-p")
        .arg(format!("127.0.0.1:0:{port}"))
        .arg(tag)
        .kill_on_drop(true)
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
    let mut cguard = DockerCleanupGuard::container(container_id.clone());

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
                let url = format!("http://127.0.0.1:{}{norm_health_path}", host_port.trim());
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
    cguard.disarm();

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

    let clean_type = target_type.trim().to_ascii_lowercase();
    let mut args = match clean_type.as_str() {
        "container" => vec!["rm"],
        "image" => vec!["rmi"],
        _ => {
            return ToolOutput {
                ok: false,
                summary: format!("Invalid target_type: {target_type}"),
                body: "Allowed target_type values: 'image' or 'container'.".to_string(),
            };
        }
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
    // Redact embedded credentials inside URLs/URIs (including passwords containing '@').
    if let Some((scheme, rest)) = v.split_once("://") {
        let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, suffix) = rest.split_at(auth_end);
        if let Some((_, host_part)) = authority.rsplit_once('@') {
            return format!("{k}={scheme}://***@{host_part}{suffix}");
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
    network: Option<&str>,
    network_alias: Option<&str>,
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

    let clean_network = network.map(str::trim).filter(|s| !s.is_empty());
    let clean_alias = network_alias.map(str::trim).filter(|s| !s.is_empty());
    if clean_alias.is_some() && clean_network.is_none() {
        return ToolOutput {
            ok: false,
            summary: "Missing network for network_alias".to_string(),
            body: "Provide `network` when specifying `network_alias`.".to_string(),
        };
    }
    if let Some(net) = clean_network {
        match validate_docker_name(net, "network name") {
            Ok(valid) => {
                cmd.arg("--network").arg(valid);
            }
            Err(e) => {
                return ToolOutput {
                    ok: false,
                    summary: "Invalid network name".to_string(),
                    body: e,
                };
            }
        }
    }
    if let Some(alias) = clean_alias {
        match validate_docker_name(alias, "network alias") {
            Ok(valid) => {
                cmd.arg("--network-alias").arg(valid);
            }
            Err(e) => {
                return ToolOutput {
                    ok: false,
                    summary: "Invalid network alias".to_string(),
                    body: e,
                };
            }
        }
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

    // Single combined inspect + concurrent port lookup (replaces 3 sequential docker CLI spawns).
    let (inspect_res, port_res) = tokio::join!(
        Command::new("docker")
            .args([
                "inspect",
                "-f",
                "{{.State.Running}}\n{{range $k, $v := .NetworkSettings.Networks}}{{$k}} {{end}}",
                &container_id,
            ])
            .kill_on_drop(true)
            .output(),
        Command::new("docker")
            .args(["port", &container_id])
            .kill_on_drop(true)
            .output(),
    );

    let (running, nets) = inspect_res
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            let text = String::from_utf8_lossy(&o.stdout);
            let mut lines = text.lines();
            let is_up = lines.next().map(str::trim) == Some("true");
            let net_list = lines
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("(none)")
                .to_string();
            (is_up, net_list)
        })
        .unwrap_or((false, "(none)".to_string()));

    let port_info = port_res
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "(none)".to_string());

    let display_name = name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&short_id);
    if running {
        ToolOutput {
            ok: true,
            summary: format!("Started {display_name} ({short_id}) from {tag}"),
            body: format!(
                "Container ID: {short_id}\nImage: {tag}\nRunning: true\nNetworks: {nets}\nPorts:\n{port_info}"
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
        Ok(p) if !path_has_git_component(&p) => p,
        Ok(_) => {
            return ToolOutput {
                ok: false,
                summary: "Blocked write to docker-compose.yml".to_string(),
                body: "docker-compose.yml must not resolve inside .git.".to_string(),
            };
        }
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
        .current_dir(workspace)
        .kill_on_drop(true);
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
    cmd.args(["compose", "down"])
        .current_dir(workspace)
        .kill_on_drop(true);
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
    cmd.arg("exec").arg(container).kill_on_drop(true);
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
    let clean_scope = scope.trim().to_ascii_lowercase();
    let args: Vec<&str> = match clean_scope.as_str() {
        "" | "images" => vec!["image", "prune", "-f"],
        "containers" => vec!["container", "prune", "-f"],
        "builder" => vec!["builder", "prune", "-f"],
        "all" => vec!["system", "prune", "-f"],
        _ => {
            return ToolOutput {
                ok: false,
                summary: format!("Invalid prune scope: {scope}"),
                body: "Allowed scopes: images, containers, builder, all.".to_string(),
            };
        }
    };

    match Command::new("docker")
        .args(&args)
        .kill_on_drop(true)
        .output()
        .await
    {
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
    if path_has_git_component(&path) {
        return ToolOutput {
            ok: false,
            summary: format!("Blocked write to {rel}"),
            body: "Target resolves inside .git, which is not allowed.".to_string(),
        };
    }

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

async fn tool_docker_network_manage(
    action: &str,
    network: &str,
    driver: Option<&str>,
    internal: bool,
    container: Option<&str>,
    alias: Option<&str>,
) -> ToolOutput {
    let act = action.trim().to_ascii_lowercase();
    let net = match validate_docker_name(network, "network name") {
        Ok(n) => n,
        Err(e) => {
            return ToolOutput {
                ok: false,
                summary: "Invalid network name".to_string(),
                body: e,
            };
        }
    };

    let mut cmd = Command::new("docker");
    cmd.arg("network").kill_on_drop(true);

    let (ok_summary, fail_label) = match act.as_str() {
        "create" => {
            let drv = driver.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("bridge");
            if !matches!(drv, "bridge" | "overlay" | "macvlan" | "ipvlan" | "none") {
                return ToolOutput {
                    ok: false,
                    summary: format!("Unsupported network driver: {drv}"),
                    body: "Allowed drivers: bridge, overlay, macvlan, ipvlan, none.".to_string(),
                };
            }
            cmd.arg("create").arg("--driver").arg(drv);
            if internal {
                cmd.arg("--internal");
            }
            cmd.arg("--").arg(net);
            let mode = if internal {
                format!("{drv}, internal")
            } else {
                drv.to_string()
            };
            (
                format!("Created network {net} ({mode})"),
                format!("create network {net}"),
            )
        }
        "connect" => {
            let c_raw = container.unwrap_or("");
            let cont = match validate_docker_ref(c_raw, "container name or ID") {
                Ok(c) => c,
                Err(e) => {
                    return ToolOutput {
                        ok: false,
                        summary: "Invalid container for network connect".to_string(),
                        body: e,
                    };
                }
            };
            cmd.arg("connect");
            let alias_note = if let Some(a_raw) = alias.map(str::trim).filter(|s| !s.is_empty()) {
                match validate_docker_name(a_raw, "network alias") {
                    Ok(a) => {
                        cmd.arg("--alias").arg(a);
                        format!(" (alias: {a})")
                    }
                    Err(e) => {
                        return ToolOutput {
                            ok: false,
                            summary: "Invalid network alias".to_string(),
                            body: e,
                        };
                    }
                }
            } else {
                String::new()
            };
            cmd.arg("--").arg(net).arg(cont);
            (
                format!("Connected {cont} to network {net}{alias_note}"),
                format!("connect {cont} to {net}"),
            )
        }
        "disconnect" => {
            let c_raw = container.unwrap_or("");
            let cont = match validate_docker_ref(c_raw, "container name or ID") {
                Ok(c) => c,
                Err(e) => {
                    return ToolOutput {
                        ok: false,
                        summary: "Invalid container for network disconnect".to_string(),
                        body: e,
                    };
                }
            };
            cmd.arg("disconnect").arg("--").arg(net).arg(cont);
            (
                format!("Disconnected {cont} from network {net}"),
                format!("disconnect {cont} from {net}"),
            )
        }
        _ => {
            return ToolOutput {
                ok: false,
                summary: format!("Unknown network action: {action}"),
                body: "Use action='create', 'connect', or 'disconnect'.".to_string(),
            };
        }
    };

    match tokio::time::timeout(Duration::from_secs(20), cmd.output()).await {
        Ok(Ok(out)) if out.status.success() => {
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let body = if stdout.is_empty() {
                ok_summary.clone()
            } else {
                format!("{ok_summary}\nID: {stdout}")
            };
            ToolOutput {
                ok: true,
                summary: ok_summary,
                body,
            }
        }
        Ok(Ok(out)) => {
            let err = format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
            .trim()
            .to_string();
            ToolOutput {
                ok: false,
                summary: format!("Failed to {fail_label}"),
                body: if err.is_empty() {
                    format!("docker network exited with {}", out.status)
                } else {
                    err
                },
            }
        }
        Ok(Err(e)) => ToolOutput {
            ok: false,
            summary: format!("Failed to {fail_label}"),
            body: e.to_string(),
        },
        Err(_) => ToolOutput {
            ok: false,
            summary: format!("Timed out trying to {fail_label}"),
            body: "Command exceeded 20s timeout.".to_string(),
        },
    }
}

const BENCH_MAX_VARIANTS: usize = 4;
const BENCH_MAX_DOCKERFILE_BYTES: usize = 64 * 1024;
const BENCH_BUILD_TIMEOUT: Duration = Duration::from_secs(120);
const BENCH_STARTUP_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone)]
struct BenchmarkResult {
    name: String,
    ok: bool,
    size_bytes: Option<u64>,
    build_secs: f64,
    layers: Option<usize>,
    startup_ms: Option<u64>,
    probe_failed: bool,
    status: String,
    error_detail: Option<String>,
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Best-effort cleanup guard that spawns `docker rm -f` / `docker rmi -f` if dropped before `disarm()`.
struct DockerCleanupGuard {
    subcmd: &'static str,
    target: String,
    active: bool,
}

impl DockerCleanupGuard {
    fn container(name: String) -> Self {
        Self {
            subcmd: "rm",
            target: name,
            active: true,
        }
    }

    fn image(tag: String) -> Self {
        Self {
            subcmd: "rmi",
            target: tag,
            active: true,
        }
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for DockerCleanupGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = std::process::Command::new("docker")
                .args([self.subcmd, "-f", "--", &self.target])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
    }
}

fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn sanitize_variant_tag(name: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in name.chars() {
        let c = ch.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 24 {
            break;
        }
    }
    let trimmed = out.trim_matches(|c| c == '-' || c == '_');
    if trimmed.is_empty() {
        "v".to_string()
    } else {
        trimmed.to_string()
    }
}

fn sanitize_table_cell(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c == '|' || c == '\n' || c == '\r' {
                ' '
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.chars().count() > 32 {
        let mut s: String = trimmed.chars().take(31).collect();
        s.push('…');
        s
    } else {
        trimmed.to_string()
    }
}

fn normalize_safe_health_path(path: Option<&str>) -> Result<String, String> {
    let raw = path.unwrap_or("/").trim();
    if raw.is_empty() {
        return Ok("/".to_string());
    }
    if raw.chars().any(|c| c.is_whitespace() || c.is_control() || c == '@' || c == '\\') {
        return Err("Invalid health_path: must not contain whitespace, control chars, '@', or '\\'.".to_string());
    }
    let normalized = if raw.starts_with('/') {
        raw.to_string()
    } else {
        format!("/{raw}")
    };
    if normalized.starts_with("//") {
        return Err("Invalid health_path: must not start with '//'.".to_string());
    }
    Ok(normalized)
}

fn pick_benchmark_winner(results: &[BenchmarkResult]) -> Option<usize> {
    results
        .iter()
        .enumerate()
        .filter(|(_, r)| r.ok && r.size_bytes.is_some())
        .min_by_key(|(_, r)| {
            (
                r.probe_failed,
                r.size_bytes.unwrap_or(u64::MAX),
                (r.build_secs * 1000.0).round() as u64,
                r.startup_ms.unwrap_or(u64::MAX),
            )
        })
        .map(|(idx, _)| idx)
}

fn render_benchmark_table(results: &[BenchmarkResult], winner_idx: Option<usize>) -> String {
    let mut out = String::from(
        "| Variant | Size | Build | Layers | Startup | Status |\n| :--- | :--- | :--- | :--- | :--- | :--- |\n",
    );
    for (idx, r) in results.iter().enumerate() {
        let size_s = r.size_bytes.map(format_bytes).unwrap_or_else(|| "-".to_string());
        let build_s = format!("{:.1}s", r.build_secs);
        let layers_s = r
            .layers
            .map(|l| l.to_string())
            .unwrap_or_else(|| "-".to_string());
        let startup_s = if let Some(ms) = r.startup_ms {
            format!("{ms}ms")
        } else if r.probe_failed {
            "fail".to_string()
        } else {
            "-".to_string()
        };
        let status_s = if winner_idx == Some(idx) {
            if r.probe_failed {
                "smallest (probe failed)".to_string()
            } else {
                "winner".to_string()
            }
        } else {
            r.status.clone()
        };
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} |\n",
            r.name, size_s, build_s, layers_s, startup_s, status_s
        ));
    }

    let errors: Vec<String> = results
        .iter()
        .filter_map(|r| {
            r.error_detail
                .as_ref()
                .map(|d| format!("**{}**:\n{}", r.name, d.trim()))
        })
        .collect();
    if !errors.is_empty() {
        out.push_str("\nError details:\n");
        out.push_str(&errors.join("\n\n"));
        out.push('\n');
    }
    out
}

async fn probe_benchmark_container(
    tag: &str,
    container_name: &str,
    container_port: u16,
    health_path: &str,
) -> (Option<u64>, bool, Option<String>) {
    let mut cguard = DockerCleanupGuard::container(container_name.to_string());
    let start = std::time::Instant::now();
    let publish = format!("127.0.0.1:0:{container_port}");
    let run_out = Command::new("docker")
        .args([
            "run",
            "-d",
            "--rm",
            "--name",
            container_name,
            "-p",
            &publish,
            "--",
            tag,
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output()
        .await;

    let started = match run_out {
        Ok(o) if o.status.success() => true,
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            let _ = Command::new("docker")
                .args(["rm", "-f", "--", container_name])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await;
            cguard.disarm();
            return (
                None,
                true,
                Some(if err.is_empty() {
                    "docker run failed".to_string()
                } else {
                    err.lines().take(5).collect::<Vec<_>>().join("\n")
                }),
            );
        }
        Err(e) => {
            cguard.disarm();
            return (None, true, Some(format!("Failed to start container: {e}")));
        }
    };

    let mut startup_ms = None;
    let mut err_detail = None;

    if started {
        let port_spec = format!("{container_port}/tcp");
        let port_out = Command::new("docker")
            .args(["port", container_name, &port_spec])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .output()
            .await;

        let host_port = port_out
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| {
                let s = String::from_utf8_lossy(&o.stdout);
                s.lines()
                    .next()
                    .and_then(|l| l.trim().rsplit(':').next())
                    .and_then(|p| p.parse::<u16>().ok())
            });

        if let Some(hp) = host_port {
            if let Some(client) = http_client() {
                let url = format!("http://127.0.0.1:{hp}{health_path}");
                let deadline = std::time::Instant::now() + BENCH_STARTUP_TIMEOUT;
                loop {
                    let req = tokio::time::timeout(
                        Duration::from_millis(800),
                        client.get(&url).send(),
                    )
                    .await;
                    if let Ok(Ok(resp)) = req {
                        if resp.status().as_u16() < 500 {
                            startup_ms = Some(start.elapsed().as_millis() as u64);
                            break;
                        }
                    }
                    if std::time::Instant::now() >= deadline {
                        err_detail = Some(format!(
                            "Health probe timed out after {}s on {health_path}",
                            BENCH_STARTUP_TIMEOUT.as_secs()
                        ));
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(120)).await;
                }
            } else {
                err_detail = Some("HTTP client unavailable for startup probe.".to_string());
            }
        } else {
            err_detail = Some(format!(
                "Could not resolve mapped host port for {container_port}/tcp."
            ));
        }
    }

    let _ = Command::new("docker")
        .args(["rm", "-f", "--", container_name])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;
    cguard.disarm();

    let failed = startup_ms.is_none();
    (startup_ms, failed, err_detail)
}

async fn tool_dockerfile_benchmark(
    workspace: &Path,
    variants: &[(String, String)],
    container_port: Option<u16>,
    health_path: Option<&str>,
    no_cache: bool,
) -> ToolOutput {
    if variants.is_empty() || variants.len() > BENCH_MAX_VARIANTS {
        return ToolOutput {
            ok: false,
            summary: format!("Invalid variant count ({})", variants.len()),
            body: format!(
                "Provide between 1 and {BENCH_MAX_VARIANTS} Dockerfile variants to benchmark."
            ),
        };
    }

    let norm_health_path = match normalize_safe_health_path(health_path) {
        Ok(p) => p,
        Err(e) => {
            return ToolOutput {
                ok: false,
                summary: "Invalid health_path".to_string(),
                body: e,
            };
        }
    };

    for (idx, (raw_name, df)) in variants.iter().enumerate() {
        if df.trim().is_empty() {
            return ToolOutput {
                ok: false,
                summary: format!("Variant {} has empty Dockerfile", idx + 1),
                body: format!(
                    "Variant '{}' must include non-empty Dockerfile contents.",
                    if raw_name.trim().is_empty() {
                        format!("variant-{}", idx + 1)
                    } else {
                        raw_name.trim().to_string()
                    }
                ),
            };
        }
        if df.len() > BENCH_MAX_DOCKERFILE_BYTES {
            return ToolOutput {
                ok: false,
                summary: format!("Variant {} Dockerfile too large", idx + 1),
                body: format!(
                    "Each Dockerfile variant must be at most {} bytes.",
                    BENCH_MAX_DOCKERFILE_BYTES
                ),
            };
        }
    }

    let nonce = format!(
        "{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
            & 0xffff_ffff
    );
    let pid = std::process::id();
    let sandbox_dir = std::env::temp_dir().join(format!("box-bench-{pid}-{nonce}"));

    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    if let Err(e) = builder.create(&sandbox_dir) {
        return ToolOutput {
            ok: false,
            summary: "Failed to create sandbox directory".to_string(),
            body: format!("Could not create temp directory {}: {e}", sandbox_dir.display()),
        };
    }
    let _dir_guard = TempDirGuard(sandbox_dir.clone());

    let mut results = Vec::with_capacity(variants.len());
    let mut cleaned_images = 0usize;
    let mut cleanup_warnings = Vec::new();

    for (idx, (raw_name, df)) in variants.iter().enumerate() {
        let display_name = {
            let cleaned = sanitize_table_cell(raw_name);
            if cleaned.is_empty() {
                format!("variant-{}", idx + 1)
            } else {
                cleaned
            }
        };
        let safe_slug = sanitize_variant_tag(raw_name);
        let tag = format!("box-bench-{safe_slug}-{idx}-{nonce}:latest");
        if let Err(e) = validate_docker_ref(&tag, "benchmark tag") {
            results.push(BenchmarkResult {
                name: display_name,
                ok: false,
                size_bytes: None,
                build_secs: 0.0,
                layers: None,
                startup_ms: None,
                probe_failed: false,
                status: "invalid tag".to_string(),
                error_detail: Some(e),
            });
            continue;
        }

        let df_path = sandbox_dir.join(format!("Dockerfile.{idx}"));
        if let Err(e) = std::fs::write(&df_path, df) {
            results.push(BenchmarkResult {
                name: display_name,
                ok: false,
                size_bytes: None,
                build_secs: 0.0,
                layers: None,
                startup_ms: None,
                probe_failed: false,
                status: "write error".to_string(),
                error_detail: Some(e.to_string()),
            });
            continue;
        }

        let mut img_guard = DockerCleanupGuard::image(tag.clone());
        let mut cmd = Command::new("docker");
        cmd.arg("build")
            .arg("--progress=plain")
            .arg("-f")
            .arg(&df_path);
        if no_cache {
            cmd.arg("--no-cache");
        }
        cmd.arg("-t")
            .arg(&tag)
            .arg(".")
            .current_dir(workspace)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let build_start = std::time::Instant::now();
        let build_res = tokio::time::timeout(BENCH_BUILD_TIMEOUT, cmd.output()).await;
        let build_secs = build_start.elapsed().as_secs_f64();

        match build_res {
            Err(_) => {
                results.push(BenchmarkResult {
                    name: display_name,
                    ok: false,
                    size_bytes: None,
                    build_secs,
                    layers: None,
                    startup_ms: None,
                    probe_failed: false,
                    status: format!("timeout ({}s)", BENCH_BUILD_TIMEOUT.as_secs()),
                    error_detail: None,
                });
            }
            Ok(Err(e)) => {
                results.push(BenchmarkResult {
                    name: display_name,
                    ok: false,
                    size_bytes: None,
                    build_secs,
                    layers: None,
                    startup_ms: None,
                    probe_failed: false,
                    status: "spawn error".to_string(),
                    error_detail: Some(e.to_string()),
                });
            }
            Ok(Ok(output)) if !output.status.success() => {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let stderr = String::from_utf8_lossy(&output.stderr);
                let combined = format!("{stdout}\n{stderr}");
                let (_, snippet) = compress_docker_build_output(&tag, false, &combined);
                results.push(BenchmarkResult {
                    name: display_name,
                    ok: false,
                    size_bytes: None,
                    build_secs,
                    layers: None,
                    startup_ms: None,
                    probe_failed: false,
                    status: "build failed".to_string(),
                    error_detail: Some(snippet),
                });
            }
            Ok(Ok(_)) => {
                let inspect_out = Command::new("docker")
                    .args([
                        "image",
                        "inspect",
                        "-f",
                        "{{.Size}} {{len .RootFS.Layers}}",
                        &tag,
                    ])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true)
                    .output()
                    .await;

                let (size_bytes, layers) = inspect_out
                    .ok()
                    .filter(|o| o.status.success())
                    .and_then(|o| {
                        let s = String::from_utf8_lossy(&o.stdout);
                        let mut parts = s.split_whitespace();
                        let sz = parts.next()?.parse::<u64>().ok()?;
                        let ly = parts.next()?.parse::<usize>().ok()?;
                        Some((Some(sz), Some(ly)))
                    })
                    .unwrap_or((None, None));

                let (startup_ms, probe_failed, probe_err) = if let Some(port) = container_port {
                    let cname = format!("box-bench-c-{pid}-{idx}-{nonce}");
                    probe_benchmark_container(&tag, &cname, port, &norm_health_path).await
                } else {
                    (None, false, None)
                };

                let status = if probe_failed {
                    "probe failed".to_string()
                } else {
                    "ok".to_string()
                };

                results.push(BenchmarkResult {
                    name: display_name,
                    ok: true,
                    size_bytes,
                    build_secs,
                    layers,
                    startup_ms,
                    probe_failed,
                    status,
                    error_detail: probe_err,
                });
            }
        }

        // Remove the temporary image immediately after inspecting/probing.
        let rmi = Command::new("docker")
            .args(["rmi", "-f", "--", &tag])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .await;
        img_guard.disarm();
        match rmi {
            Ok(o) if o.status.success() => cleaned_images += 1,
            Ok(o) => {
                let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                // Ignore expected "No such image" on failed/timed-out builds.
                if !err.to_lowercase().contains("no such image") && !err.is_empty() {
                    cleanup_warnings.push(format!("{tag}: {err}"));
                }
            }
            Err(e) => cleanup_warnings.push(format!("{tag}: {e}")),
        }
    }

    let winner_idx = pick_benchmark_winner(&results);
    let any_ok = results.iter().any(|r| r.ok);
    let mut body = render_benchmark_table(&results, winner_idx);
    body.push_str(&format!(
        "\nCleanup: removed {cleaned_images} temporary image(s) and sandbox directory."
    ));
    if !cleanup_warnings.is_empty() {
        body.push_str("\nCleanup warnings:\n");
        body.push_str(&cleanup_warnings.join("\n"));
    }

    let summary = if let Some(idx) = winner_idx {
        let w = &results[idx];
        let sz = w
            .size_bytes
            .map(format_bytes)
            .unwrap_or_else(|| "?".to_string());
        format!(
            "Benchmarked {} variant(s) — winner: {} ({sz}, {:.1}s)",
            results.len(),
            w.name,
            w.build_secs
        )
    } else if any_ok {
        format!("Benchmarked {} variant(s)", results.len())
    } else {
        format!("All {} benchmark variant(s) failed", results.len())
    };

    ToolOutput {
        ok: any_ok,
        summary,
        body,
    }
}

const K8S_DEFAULT_PROFILE: &str = "minikube";
const K8S_MAX_CPUS: u32 = 8;
const K8S_MIN_MEMORY_MB: u32 = 1800;
const K8S_MAX_MEMORY_MB: u32 = 8192;
const K8S_STATUS_TIMEOUT: Duration = Duration::from_secs(10);
const K8S_START_TIMEOUT: Duration = Duration::from_secs(240);
const K8S_STOP_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone)]
struct MinikubeStatus {
    running: bool,
    summary: String,
    detail: String,
}

fn strip_ansi_basic(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            match chars.peek().copied() {
                // CSI: ESC [ ... final byte 0x40..=0x7E
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                // OSC: ESC ] ... (BEL or ST = ESC \)
                Some(']') => {
                    chars.next();
                    let mut prev_esc = false;
                    for next in chars.by_ref() {
                        if next == '\x07' || (prev_esc && next == '\\') {
                            break;
                        }
                        prev_esc = next == '\x1b';
                    }
                }
                // DCS / APC / PM / SOS: ESC P / _ / ^ / X ... ST (ESC \)
                Some('P' | '_' | '^' | 'X') => {
                    chars.next();
                    let mut prev_esc = false;
                    for next in chars.by_ref() {
                        if prev_esc && next == '\\' {
                            break;
                        }
                        prev_esc = next == '\x1b';
                    }
                }
                // 2-byte escape sequence (e.g. ESC c terminal reset)
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
        } else if c == '\n' || c == '\t' || !c.is_control() {
            out.push(c);
        }
    }
    out
}

fn parse_minikube_status_output(profile: &str, stdout: &str, stderr: &str) -> MinikubeStatus {
    // Format 1: single status JSON object (running or stopped profile)
    if let Ok(val) = serde_json::from_str::<Value>(stdout.trim()) {
        if val.get("Host").is_some() || val.get("APIServer").is_some() {
            let name = val.get("Name").and_then(|v| v.as_str()).unwrap_or(profile);
            let host = val.get("Host").and_then(|v| v.as_str()).unwrap_or("Unknown");
            let kubelet = val
                .get("Kubelet")
                .and_then(|v| v.as_str())
                .unwrap_or("Unknown");
            let api = val
                .get("APIServer")
                .and_then(|v| v.as_str())
                .unwrap_or("Unknown");
            let kubecfg = val
                .get("Kubeconfig")
                .and_then(|v| v.as_str())
                .unwrap_or("Unknown");
            let running = host.eq_ignore_ascii_case("Running")
                && kubelet.eq_ignore_ascii_case("Running")
                && api.eq_ignore_ascii_case("Running");
            let summary = if running {
                format!("Cluster {name} is Running")
            } else {
                format!("Cluster {name} is {host} (api: {api})")
            };
            let detail = format!(
                "Profile: {name}\nHost: {host}\nKubelet: {kubelet}\nAPIServer: {api}\nKubeconfig: {kubecfg}"
            );
            return MinikubeStatus {
                running,
                summary,
                detail,
            };
        }
    }

    // Format 2: NDJSON CloudEvents emitted by minikube for missing/error profiles (e.g. exit 85)
    let mut messages = Vec::new();
    for line in stdout.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if let Ok(ev) = serde_json::from_str::<Value>(t) {
            if let Some(msg) = ev.pointer("/data/message").and_then(|v| v.as_str()) {
                messages.push(msg.trim().to_string());
            }
        }
    }
    if !messages.is_empty() {
        let joined = messages.join("\n");
        let missing = joined.to_lowercase().contains("not found");
        return MinikubeStatus {
            running: false,
            summary: if missing {
                format!("Cluster profile '{profile}' not found")
            } else {
                format!("Cluster {profile} status reported")
            },
            detail: joined,
        };
    }

    let combined = strip_ansi_basic(&format!("{stdout}\n{stderr}"))
        .trim()
        .to_string();
    MinikubeStatus {
        running: false,
        summary: format!("Cluster {profile} is not running"),
        detail: if combined.is_empty() {
            "No status output returned by minikube.".to_string()
        } else {
            combined
        },
    }
}

fn compress_minikube_output(ok: bool, combined: &str) -> String {
    let cleaned = strip_ansi_basic(combined);
    let lines: Vec<&str> = cleaned
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .collect();
    if ok {
        let keep = lines.len().saturating_sub(12);
        lines[keep..].join("\n")
    } else {
        let keep = lines.len().saturating_sub(25);
        lines[keep..].join("\n")
    }
}

fn resolve_k8s_profile(profile: Option<&str>) -> Result<&str, String> {
    let raw = profile
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(K8S_DEFAULT_PROFILE);
    validate_docker_name(raw, "minikube profile")
}

async fn query_minikube_status(profile: &str) -> Result<MinikubeStatus, String> {
    let mut cmd = Command::new("minikube");
    cmd.args(["status", "-p", profile, "-o", "json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    match tokio::time::timeout(K8S_STATUS_TIMEOUT, cmd.output()).await {
        Ok(Ok(out)) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            Ok(parse_minikube_status_output(profile, &stdout, &stderr))
        }
        Ok(Err(e)) => Err(format!("Failed to invoke minikube: {e}")),
        Err(_) => Err(format!(
            "minikube status timed out after {}s.",
            K8S_STATUS_TIMEOUT.as_secs()
        )),
    }
}

async fn tool_k8s_cluster_status(profile: Option<&str>) -> ToolOutput {
    let profile = match resolve_k8s_profile(profile) {
        Ok(p) => p,
        Err(e) => {
            return ToolOutput {
                ok: false,
                summary: "Invalid minikube profile".to_string(),
                body: e,
            };
        }
    };
    match query_minikube_status(profile).await {
        Ok(st) => ToolOutput {
            ok: true,
            summary: st.summary,
            body: st.detail,
        },
        Err(e) => ToolOutput {
            ok: false,
            summary: format!("Failed to check cluster {profile}"),
            body: e,
        },
    }
}

async fn tool_k8s_cluster(
    action: &str,
    profile: Option<&str>,
    driver: Option<&str>,
    cpus: Option<u32>,
    memory_mb: Option<u32>,
) -> ToolOutput {
    let act = action.trim().to_ascii_lowercase();
    let profile = match resolve_k8s_profile(profile) {
        Ok(p) => p,
        Err(e) => {
            return ToolOutput {
                ok: false,
                summary: "Invalid minikube profile".to_string(),
                body: e,
            };
        }
    };

    match act.as_str() {
        "start" => {
            let drv = driver
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("docker");
            if !matches!(drv, "docker" | "kvm2" | "qemu2" | "podman") {
                return ToolOutput {
                    ok: false,
                    summary: format!("Unsupported minikube driver: {drv}"),
                    body: "Allowed drivers: docker, kvm2, qemu2, podman.".to_string(),
                };
            }
            if let Some(c) = cpus {
                if !(1..=K8S_MAX_CPUS).contains(&c) {
                    return ToolOutput {
                        ok: false,
                        summary: format!("Invalid cpus: {c}"),
                        body: format!("`cpus` must be between 1 and {K8S_MAX_CPUS}."),
                    };
                }
            }
            if let Some(mem) = memory_mb {
                if !(K8S_MIN_MEMORY_MB..=K8S_MAX_MEMORY_MB).contains(&mem) {
                    return ToolOutput {
                        ok: false,
                        summary: format!("Invalid memory_mb: {mem}"),
                        body: format!(
                            "`memory_mb` must be between {K8S_MIN_MEMORY_MB} and {K8S_MAX_MEMORY_MB}."
                        ),
                    };
                }
            }

            // Fast idempotency check: skip slow `minikube start` if already running.
            if let Ok(st) = query_minikube_status(profile).await {
                if st.running {
                    return ToolOutput {
                        ok: true,
                        summary: format!("Cluster {profile} is already running"),
                        body: st.detail,
                    };
                }
            }

            let mut cmd = Command::new("minikube");
            cmd.args(["start", "-p", profile, "--driver", drv]);
            if let Some(c) = cpus {
                cmd.arg(format!("--cpus={c}"));
            }
            if let Some(mem) = memory_mb {
                cmd.arg(format!("--memory={mem}mb"));
            }
            cmd.stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);

            match tokio::time::timeout(K8S_START_TIMEOUT, cmd.output()).await {
                Ok(Ok(out)) => {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    let combined = format!("{stdout}\n{stderr}");
                    if out.status.success() {
                        let snippet = compress_minikube_output(true, &combined);
                        let status_block = query_minikube_status(profile)
                            .await
                            .map(|st| st.detail)
                            .unwrap_or_default();
                        let body = if status_block.is_empty() {
                            snippet
                        } else if snippet.is_empty() {
                            status_block
                        } else {
                            format!("{status_block}\n\n{snippet}")
                        };
                        ToolOutput {
                            ok: true,
                            summary: format!("Started cluster {profile} (driver: {drv})"),
                            body,
                        }
                    } else {
                        ToolOutput {
                            ok: false,
                            summary: format!("minikube start failed for {profile} ({})", out.status),
                            body: compress_minikube_output(false, &combined),
                        }
                    }
                }
                Ok(Err(e)) => ToolOutput {
                    ok: false,
                    summary: format!("Failed to run minikube start for {profile}"),
                    body: e.to_string(),
                },
                Err(_) => ToolOutput {
                    ok: false,
                    summary: format!(
                        "minikube start for {profile} timed out after {}s",
                        K8S_START_TIMEOUT.as_secs()
                    ),
                    body: "Cluster startup exceeded timeout; run `k8s_cluster_status` to check partial state."
                        .to_string(),
                },
            }
        }
        "stop" => {
            let mut cmd = Command::new("minikube");
            cmd.args(["stop", "-p", profile])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);

            match tokio::time::timeout(K8S_STOP_TIMEOUT, cmd.output()).await {
                Ok(Ok(out)) => {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    let combined = format!("{stdout}\n{stderr}");
                    if out.status.success() {
                        ToolOutput {
                            ok: true,
                            summary: format!("Stopped cluster {profile}"),
                            body: compress_minikube_output(true, &combined),
                        }
                    } else {
                        ToolOutput {
                            ok: false,
                            summary: format!("minikube stop failed for {profile} ({})", out.status),
                            body: compress_minikube_output(false, &combined),
                        }
                    }
                }
                Ok(Err(e)) => ToolOutput {
                    ok: false,
                    summary: format!("Failed to run minikube stop for {profile}"),
                    body: e.to_string(),
                },
                Err(_) => ToolOutput {
                    ok: false,
                    summary: format!(
                        "minikube stop for {profile} timed out after {}s",
                        K8S_STOP_TIMEOUT.as_secs()
                    ),
                    body: "Cluster stop exceeded timeout.".to_string(),
                },
            }
        }
        _ => ToolOutput {
            ok: false,
            summary: format!("Unknown k8s_cluster action: {action}"),
            body: "Use action='start' or 'stop' (or `k8s_cluster_status` for read-only checks)."
                .to_string(),
        },
    }
}

#[derive(Debug, Clone)]
pub struct K8sProfileSummary {
    pub name: String,
    pub status: String,
    pub driver: String,
    pub cpus: u64,
    pub memory_mb: u64,
    pub k8s_version: String,
}

fn parse_minikube_profile_list_json(raw: &str) -> Vec<K8sProfileSummary> {
    let Ok(val) = serde_json::from_str::<Value>(raw.trim()) else {
        return Vec::new();
    };
    let Some(arr) = val.get("valid").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            let name = item.get("Name").and_then(|v| v.as_str())?.to_string();
            let status = item
                .get("Status")
                .and_then(|v| v.as_str())
                .unwrap_or("Unknown")
                .to_string();
            let driver = item
                .pointer("/Config/Driver")
                .and_then(|v| v.as_str())
                .unwrap_or("?")
                .to_string();
            let cpus = item
                .pointer("/Config/CPUs")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let memory_mb = item
                .pointer("/Config/Memory")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let k8s_version = item
                .pointer("/Config/KubernetesConfig/KubernetesVersion")
                .and_then(|v| v.as_str())
                .unwrap_or("?")
                .to_string();
            Some(K8sProfileSummary {
                name,
                status,
                driver,
                cpus,
                memory_mb,
                k8s_version,
            })
        })
        .collect()
}

pub async fn list_k8s_profiles_snapshot() -> Result<Vec<K8sProfileSummary>, String> {
    let mut cmd = Command::new("minikube");
    cmd.args(["profile", "list", "-o", "json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs(8), cmd.output()).await {
        Ok(Ok(out)) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let profiles = parse_minikube_profile_list_json(&stdout);
            if profiles.is_empty() && !out.status.success() {
                let stderr = String::from_utf8_lossy(&out.stderr);
                let low = format!("{stdout}\n{stderr}").to_lowercase();
                if low.contains("no minikube profile was found") || low.contains("not found") {
                    return Ok(Vec::new());
                }
                return Err(strip_ansi_basic(&stderr).trim().to_string());
            }
            Ok(profiles)
        }
        Ok(Err(e)) => Err(format!("minikube unavailable: {e}")),
        Err(_) => Err("minikube profile list timed out (8s)".to_string()),
    }
}

/// Fast background K8s pill probe: returns `Some("running")`, `Some("stopped")`, or `None`.
pub async fn check_k8s_status_quick() -> Option<String> {
    let profiles = list_k8s_profiles_snapshot().await.ok()?;
    if profiles.is_empty() {
        return None;
    }
    if profiles
        .iter()
        .any(|p| p.status.eq_ignore_ascii_case("Running"))
    {
        Some("running".to_string())
    } else {
        Some("stopped".to_string())
    }
}

pub async fn k8s_cluster_action_quick(
    action: &str,
    profile: &str,
    driver: Option<&str>,
) -> Result<String, String> {
    let out = tool_k8s_cluster(action, Some(profile), driver, None, None).await;
    if out.ok {
        Ok(out.summary)
    } else {
        Err(out.summary)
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
    fn tool_definitions_has_twentysix_tools() {
        let defs = tool_definitions();
        let arr = defs.as_array().unwrap();
        assert_eq!(arr.len(), 26);
        assert!(arr
            .iter()
            .any(|t| t.pointer("/function/name").and_then(|n| n.as_str()) == Some("dockerfile_benchmark")));
        assert!(arr
            .iter()
            .any(|t| t.pointer("/function/name").and_then(|n| n.as_str()) == Some("docker_network_manage")));
        assert!(arr
            .iter()
            .any(|t| t.pointer("/function/name").and_then(|n| n.as_str()) == Some("k8s_cluster_status")));
        assert!(arr
            .iter()
            .any(|t| t.pointer("/function/name").and_then(|n| n.as_str()) == Some("k8s_cluster")));
        let run_tool = arr
            .iter()
            .find(|t| t.pointer("/function/name").and_then(|n| n.as_str()) == Some("docker_run"))
            .unwrap();
        let run_props = run_tool.pointer("/function/parameters/properties").unwrap();
        assert!(run_props.get("network").is_some());
        assert!(run_props.get("network_alias").is_some());
        let sub_tool = arr
            .iter()
            .find(|t| t.pointer("/function/name").and_then(|n| n.as_str()) == Some("spawn_subagent"))
            .unwrap();
        let props = sub_tool.pointer("/function/parameters/properties").unwrap();
        assert!(props.get("phase").is_some());
        assert!(props.get("approved_plan").is_some());
        let sub = tool_definitions_filtered(false);
        let sub_arr = sub.as_array().unwrap();
        assert_eq!(sub_arr.len(), 23);
        assert!(!sub_arr
            .iter()
            .any(|t| t.pointer("/function/name").and_then(|n| n.as_str()) == Some("docker_watch")));
        assert!(!sub_arr
            .iter()
            .any(|t| t.pointer("/function/name").and_then(|n| n.as_str()) == Some("k8s_cluster")));
        assert!(sub_arr
            .iter()
            .any(|t| t.pointer("/function/name").and_then(|n| n.as_str()) == Some("k8s_cluster_status")));
        // Confirm mutating tools are excluded in read-only mode, while k8s_cluster_status is kept
        let ro = tool_definitions_for(true, true);
        let ro_arr = ro.as_array().unwrap();
        assert!(!ro_arr
            .iter()
            .any(|t| t.pointer("/function/name").and_then(|n| n.as_str()) == Some("docker_network_manage")));
        assert!(!ro_arr
            .iter()
            .any(|t| t.pointer("/function/name").and_then(|n| n.as_str()) == Some("k8s_cluster")));
        assert!(ro_arr
            .iter()
            .any(|t| t.pointer("/function/name").and_then(|n| n.as_str()) == Some("k8s_cluster_status")));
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
        assert_eq!(ro_master_arr.len(), 10);
        assert!(ro_master_arr
            .iter()
            .any(|t| t.pointer("/function/name").and_then(|n| n.as_str()) == Some("spawn_subagent")));
        assert!(!ro_master_arr
            .iter()
            .any(|t| t.pointer("/function/name").and_then(|n| n.as_str()) == Some("docker_build")));

        let ro_sub = tool_definitions_for(false, true);
        assert_eq!(ro_sub.as_array().unwrap().len(), 9);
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

    #[test]
    fn format_bytes_human_readable() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KiB");
        assert_eq!(format_bytes(15 * 1024 * 1024), "15.0 MiB");
        assert_eq!(format_bytes(2 * 1024 * 1024 * 1024), "2.00 GiB");
    }

    #[test]
    fn picks_smallest_passing_benchmark_winner() {
        let results = vec![
            BenchmarkResult {
                name: "broken".to_string(),
                ok: false,
                size_bytes: None,
                build_secs: 1.0,
                layers: None,
                startup_ms: None,
                probe_failed: false,
                status: "build failed".to_string(),
                error_detail: None,
            },
            BenchmarkResult {
                name: "slim".to_string(),
                ok: true,
                size_bytes: Some(120 * 1024 * 1024),
                build_secs: 5.0,
                layers: Some(8),
                startup_ms: Some(400),
                probe_failed: false,
                status: "ok".to_string(),
                error_detail: None,
            },
            BenchmarkResult {
                name: "alpine-bad-boot".to_string(),
                ok: true,
                size_bytes: Some(10 * 1024 * 1024),
                build_secs: 2.0,
                layers: Some(4),
                startup_ms: None,
                probe_failed: true,
                status: "probe failed".to_string(),
                error_detail: None,
            },
            BenchmarkResult {
                name: "alpine-ok".to_string(),
                ok: true,
                size_bytes: Some(25 * 1024 * 1024),
                build_secs: 3.0,
                layers: Some(5),
                startup_ms: Some(180),
                probe_failed: false,
                status: "ok".to_string(),
                error_detail: None,
            },
        ];
        assert_eq!(pick_benchmark_winner(&results), Some(3));
        let table = render_benchmark_table(&results, Some(3));
        assert!(table.contains("| alpine-ok | 25.0 MiB | 3.0s | 5 | 180ms | winner |"));
        assert!(table.contains("| alpine-bad-boot | 10.0 MiB | 2.0s | 4 | fail | probe failed |"));
    }

    #[test]
    fn sanitize_variant_tag_cleans_chars() {
        assert_eq!(sanitize_variant_tag("Multi-Stage Alpine!"), "multi-stage-alpine");
        assert_eq!(sanitize_variant_tag("///"), "v");
        assert_eq!(sanitize_variant_tag("  --slim_v2-- "), "slim_v2");
        assert!(sanitize_variant_tag("a".repeat(50).as_str()).len() <= 24);
    }

    #[test]
    fn normalize_safe_health_path_rejects_bad_chars() {
        assert_eq!(normalize_safe_health_path(None).unwrap(), "/");
        assert_eq!(normalize_safe_health_path(Some("")).unwrap(), "/");
        assert_eq!(normalize_safe_health_path(Some("health")).unwrap(), "/health");
        assert_eq!(normalize_safe_health_path(Some("/api/v1/ready")).unwrap(), "/api/v1/ready");
        assert!(normalize_safe_health_path(Some("//evil.com/x")).is_err());
        assert!(normalize_safe_health_path(Some("/@evil.com")).is_err());
        assert!(normalize_safe_health_path(Some("/bad path")).is_err());
        assert!(normalize_safe_health_path(Some("/a\nb")).is_err());
    }

    #[tokio::test]
    async fn benchmark_rejects_empty_and_too_many_variants() {
        let ws = std::env::temp_dir();
        let empty = tool_dockerfile_benchmark(&ws, &[], None, None, true).await;
        assert!(!empty.ok);
        let five: Vec<(String, String)> = (0..5)
            .map(|i| (format!("v{i}"), "FROM scratch\n".to_string()))
            .collect();
        let too_many = tool_dockerfile_benchmark(&ws, &five, None, None, true).await;
        assert!(!too_many.ok);
        let blank_df = tool_dockerfile_benchmark(
            &ws,
            &[("empty".to_string(), "   ".to_string())],
            None,
            None,
            true,
        )
        .await;
        assert!(!blank_df.ok);
    }

    #[tokio::test]
    #[ignore]
    async fn live_docker_benchmark_smoke() {
        let ws = std::env::temp_dir().join(format!("box-bench-live-{}", std::process::id()));
        std::fs::create_dir_all(&ws).unwrap();
        let variants = vec![
            (
                "alpine".to_string(),
                "FROM alpine:3.21\nRUN echo ok > /ok.txt\n".to_string(),
            ),
            (
                "nginx".to_string(),
                "FROM nginx:alpine\nRUN echo '<h1>ok</h1>' > /usr/share/nginx/html/index.html\n"
                    .to_string(),
            ),
        ];
        let out = tool_dockerfile_benchmark(&ws, &variants, Some(80), Some("/"), true).await;
        let _ = std::fs::remove_dir_all(&ws);
        println!("SUMMARY: {}\nBODY:\n{}", out.summary, out.body);
        assert!(out.ok);
        assert!(out.body.contains("alpine"));
        assert!(out.body.contains("nginx"));
        assert!(out.body.contains("Cleanup: removed 2 temporary image(s)"));
        assert!(out.body.contains("winner"));
    }

    #[test]
    fn validates_docker_names_strictly() {
        assert!(validate_docker_name("app-net", "network").is_ok());
        assert!(validate_docker_name("backend_v2.1", "network").is_ok());
        assert!(validate_docker_name("0net", "network").is_ok());
        assert!(validate_docker_name("", "network").is_err());
        assert!(validate_docker_name("-bad", "network").is_err());
        assert!(validate_docker_name(".hidden", "network").is_err());
        assert!(validate_docker_name("bad:name", "network").is_err());
        assert!(validate_docker_name("org/net", "network").is_err());
        assert!(validate_docker_name("a@b", "network").is_err());
        assert!(validate_docker_name("bad name", "network").is_err());
        assert!(validate_docker_name(&"a".repeat(129), "network").is_err());
    }

    #[tokio::test]
    async fn network_manage_and_run_reject_invalid_inputs() {
        let bad_act = tool_docker_network_manage("destroy", "my-net", None, false, None, None).await;
        assert!(!bad_act.ok);
        let bad_drv = tool_docker_network_manage("create", "my-net", Some("wireguard"), false, None, None).await;
        assert!(!bad_drv.ok);
        let bad_net = tool_docker_network_manage("create", "-flag", None, false, None, None).await;
        assert!(!bad_net.ok);
        let missing_c = tool_docker_network_manage("connect", "my-net", None, false, None, None).await;
        assert!(!missing_c.ok);
        let bad_alias = tool_docker_network_manage("connect", "my-net", None, false, Some("web"), Some("bad/alias")).await;
        assert!(!bad_alias.ok);
        let alias_no_net = tool_docker_run("alpine:3.21", None, None, None, None, &[], None, Some("api")).await;
        assert!(!alias_no_net.ok);
        assert!(alias_no_net.summary.contains("Missing network"));
    }

    #[tokio::test]
    #[ignore]
    async fn live_docker_network_smoke() {
        let pid = std::process::id();
        let net = format!("box-net-test-{pid}");
        let internal_net = format!("box-net-int-{pid}");
        let c1 = format!("box-net-c1-{pid}");
        let c2 = format!("box-net-c2-{pid}");

        // Ensure clean slate before & after even on assertion failure
        let cleanup = || async {
            let _ = Command::new("docker")
                .args(["rm", "-f", "--", &c1, &c2])
                .output()
                .await;
            let _ = Command::new("docker")
                .args(["network", "rm", "--", &net, &internal_net])
                .output()
                .await;
        };
        cleanup().await;

        let create = tool_docker_network_manage("create", &net, Some("bridge"), false, None, None).await;
        println!("CREATE: {} | {}", create.summary, create.body);
        assert!(create.ok, "create failed: {}", create.body);

        let dup = tool_docker_network_manage("create", &net, Some("bridge"), false, None, None).await;
        assert!(!dup.ok, "duplicate network create should fail");

        let create_int = tool_docker_network_manage("create", &internal_net, Some("bridge"), true, None, None).await;
        println!("CREATE_INTERNAL: {} | {}", create_int.summary, create_int.body);
        assert!(create_int.ok, "internal create failed: {}", create_int.body);

        // Start c1 via tool_docker_run attached to network on creation with alias "svc-one"
        let run1 = tool_docker_run(
            "nginx:alpine",
            Some(&c1),
            None,
            None,
            None,
            &[],
            Some(&net),
            Some("svc-one"),
        )
        .await;
        println!("RUN1: {} | {}", run1.summary, run1.body);
        assert!(run1.ok, "tool_docker_run failed: {}", run1.body);
        assert!(run1.body.contains(&net), "expected network name in run1 body: {}", run1.body);

        // Start c2 on default bridge, then connect it dynamically with docker_network_manage
        let run2 = Command::new("docker")
            .args(["run", "-d", "--name", &c2, "alpine:3.21", "sleep", "30"])
            .output()
            .await
            .unwrap();
        assert!(run2.status.success(), "c2 failed: {}", String::from_utf8_lossy(&run2.stderr));

        let conn = tool_docker_network_manage("connect", &net, None, false, Some(&c2), Some("svc-two")).await;
        println!("CONNECT: {} | {}", conn.summary, conn.body);
        assert!(conn.ok, "connect failed: {}", conn.body);

        // Verify Docker DNS resolves svc-one from c2 over the shared user-defined network
        let dns = tool_docker_exec(&c2, &["getent".to_string(), "hosts".to_string(), "svc-one".to_string()]).await;
        println!("DNS_BEFORE: {} | {}", dns.summary, dns.body);
        assert!(dns.ok, "DNS resolution failed: {}", dns.body);

        // Verify disconnect detaches cleanly and removes DNS visibility
        let disc = tool_docker_network_manage("disconnect", &net, None, false, Some(&c2), None).await;
        println!("DISCONNECT: {} | {}", disc.summary, disc.body);
        assert!(disc.ok, "disconnect failed: {}", disc.body);

        let dns_after = tool_docker_exec(&c2, &["getent".to_string(), "hosts".to_string(), "svc-one".to_string()]).await;
        println!("DNS_AFTER: {} | {}", dns_after.summary, dns_after.body);
        assert!(!dns_after.ok, "expected DNS resolution to fail after disconnect");

        cleanup().await;
    }

    #[test]
    fn parse_port_arg_rejects_overflow_and_zero() {
        assert_eq!(parse_port_arg(&json!({}), "port").unwrap(), None);
        assert_eq!(parse_port_arg(&json!({"port": null}), "port").unwrap(), None);
        assert_eq!(parse_port_arg(&json!({"port": 8080}), "port").unwrap(), Some(8080));
        assert_eq!(parse_port_arg(&json!({"port": 65535}), "port").unwrap(), Some(65535));
        assert!(parse_port_arg(&json!({"port": 0}), "port").is_err());
        assert!(parse_port_arg(&json!({"port": 65536}), "port").is_err());
        assert!(parse_port_arg(&json!({"port": 70000}), "port").is_err());
        assert!(parse_port_arg(&json!({"port": -1}), "port").is_err());
        assert!(parse_port_arg(&json!({"port": "8080"}), "port").is_err());
    }

    #[tokio::test]
    async fn docker_prune_and_test_reject_invalid_inputs() {
        let bad_prune = tool_docker_prune("networks").await;
        assert!(!bad_prune.ok);
        assert!(bad_prune.summary.contains("Invalid prune scope"));

        let bad_path = tool_docker_test("alpine:3.21", Some(80), Some("//evil.com/p"), &[]).await;
        assert!(!bad_path.ok);
        assert!(bad_path.summary.contains("Invalid health_path"));

        let bad_path2 = tool_docker_test("alpine:3.21", Some(80), Some("/@evil.com"), &[]).await;
        assert!(!bad_path2.ok);
        assert!(bad_path2.summary.contains("Invalid health_path"));
    }

    #[test]
    fn compress_docker_build_anchors_on_last_fatal_error() {
        let mut lines = vec!["#2 [1/4] downloading error-utils-1.0.tar.gz".to_string()];
        lines.push("#2 note: harmless error: string in package description".to_string());
        for i in 0..30 {
            lines.push(format!("#3 [2/4] step noise line {i}"));
        }
        lines.push("#4 [3/4] RUN cargo build".to_string());
        lines.push("#4 1.23 error[E0308]: mismatched types ROOT_CAUSE_MARKER".to_string());
        for i in 0..14 {
            lines.push(format!("#4 1.24 compiler trace line {i}"));
        }
        lines.push("ERROR: failed to solve: process did not complete successfully: exit code: 101".to_string());
        let log = lines.join("\n");

        let (_, snippet) = compress_docker_build_output("app:1", false, &log);
        assert!(
            snippet.contains("ROOT_CAUSE_MARKER"),
            "root cause line was clipped:\n{snippet}"
        );
        assert!(snippet.contains("ERROR: failed to solve"));
        assert!(!snippet.contains("harmless error:"));
    }

    #[test]
    fn tool_definitions_cached_returns_same_static_pointer() {
        let a = tool_definitions_cached(true, false);
        let b = tool_definitions_cached(true, false);
        assert!(std::ptr::eq(a, b));
        let ro = tool_definitions_cached(true, true);
        assert!(!std::ptr::eq(a, ro));
        assert_eq!(a.as_array().unwrap().len(), 26);
        assert_eq!(ro.as_array().unwrap().len(), 10);
        assert_eq!(tool_definitions_cached(false, false).as_array().unwrap().len(), 23);
        assert_eq!(tool_definitions_cached(false, true).as_array().unwrap().len(), 9);
    }

    #[test]
    fn inspect_repo_caps_large_directories() {
        let ws = std::env::temp_dir().join(format!("box-cap-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        for i in 0..140 {
            std::fs::write(ws.join(format!("file_{i:03}.txt")), "x").unwrap();
        }
        let out = tool_inspect_repo(&ws);
        let _ = std::fs::remove_dir_all(&ws);
        assert!(out.ok);
        assert!(out.body.contains("listing capped at 120 entries"));
    }

    #[test]
    fn masks_url_passwords_containing_at() {
        assert_eq!(
            mask_env_entry("DATABASE_URL=postgres://admin:p@ss@db:5432/app"),
            "DATABASE_URL=postgres://***@db:5432/app"
        );
        assert_eq!(
            mask_env_entry("SERVICE_URL=https://user:s3cr@t!@api.example.com/v1?x=a@b"),
            "SERVICE_URL=https://***@api.example.com/v1?x=a@b"
        );
        assert!(resolve_safe_path(Path::new("/tmp/ws"), "ok\0evil").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn blocks_symlink_write_into_git_dir() {
        let ws = std::env::temp_dir().join(format!("box-git-sym-sec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join(".git/hooks")).unwrap();
        let hook = ws.join(".git/hooks/pre-commit");
        std::fs::write(&hook, "#!/bin/sh\n# original\n").unwrap();
        std::os::unix::fs::symlink(&hook, ws.join("innocent.sh")).unwrap();
        std::os::unix::fs::symlink(ws.join(".git/config"), ws.join("Dockerfile")).unwrap();

        let res = tool_write_project_file(&ws, "innocent.sh", "EVIL");
        assert!(!res.ok);
        assert!(std::fs::read_to_string(&hook).unwrap().contains("original"));

        let df_res = tool_write_dockerfile(&ws, "FROM scratch\n", None);
        assert!(!df_res.ok);

        let _ = std::fs::remove_dir_all(&ws);
    }

    #[tokio::test]
    async fn docker_remove_rejects_unknown_target_type() {
        let res = tool_docker_remove("volume", "my-vol", false).await;
        assert!(!res.ok);
        assert!(res.summary.contains("Invalid target_type"));
    }

    #[test]
    fn parses_minikube_status_running_stopped_and_missing() {
        let running = r#"{"Name":"minikube","Host":"Running","Kubelet":"Running","APIServer":"Running","Kubeconfig":"Configured","Worker":false}"#;
        let s1 = parse_minikube_status_output("minikube", running, "");
        assert!(s1.running);
        assert!(s1.summary.contains("Running"));
        assert!(s1.detail.contains("APIServer: Running"));

        let stopped = r#"{"Name":"minikube","Host":"Stopped","Kubelet":"Stopped","APIServer":"Stopped","Kubeconfig":"Stopped","Worker":false}"#;
        let s2 = parse_minikube_status_output("minikube", stopped, "");
        assert!(!s2.running);
        assert!(s2.summary.contains("Stopped"));

        let missing = "{\"specversion\":\"1.0\",\"type\":\"io.k8s.sigs.minikube.info\",\"data\":{\"message\":\"Profile \\\"demo\\\" not found.\"}}\n{\"specversion\":\"1.0\",\"type\":\"io.k8s.sigs.minikube.info\",\"data\":{\"message\":\"To start a cluster, run: minikube start -p demo\"}}";
        let s3 = parse_minikube_status_output("demo", missing, "");
        assert!(!s3.running);
        assert!(s3.summary.contains("not found"));
        assert!(s3.detail.contains("minikube start -p demo"));
    }

    #[test]
    fn compresses_minikube_and_strips_ansi() {
        let raw = "\x1b[32mOK\x1b[0m line 1\n\x1b]52;c;ZXZpbA==\x07\x1b]0;spoof\x1b\\line 2\r\x08!\n";
        let out = compress_minikube_output(true, raw);
        assert!(!out.contains('\x1b'));
        assert!(!out.contains("spoof"));
        assert!(!out.contains("ZXZpbA"));
        assert!(!out.contains('\r'));
        assert!(!out.contains('\x08'));
        assert_eq!(out, "OK line 1\nline 2!");
    }

    #[tokio::test]
    async fn k8s_cluster_rejects_invalid_inputs() {
        assert!(!tool_k8s_cluster("delete", None, None, None, None).await.ok);
        assert!(!tool_k8s_cluster("start", Some("-bad"), None, None, None).await.ok);
        assert!(!tool_k8s_cluster("start", None, Some("none"), None, None).await.ok);
        assert!(!tool_k8s_cluster("start", None, None, Some(0), None).await.ok);
        assert!(!tool_k8s_cluster("start", None, None, Some(64), None).await.ok);
        assert!(!tool_k8s_cluster("start", None, None, None, Some(512)).await.ok);
        assert!(!tool_k8s_cluster("start", None, None, None, Some(65536)).await.ok);
        assert!(!tool_k8s_cluster_status(Some("../evil")).await.ok);

        let bad_exec = execute_tool(
            Path::new("."),
            "k8s_cluster",
            &json!({"action": "start", "cpus": 99}),
        )
        .await;
        assert!(!bad_exec.ok);
        let bad_mem = execute_tool(
            Path::new("."),
            "k8s_cluster",
            &json!({"action": "start", "memory_mb": 100}),
        )
        .await;
        assert!(!bad_mem.ok);
    }

    #[tokio::test]
    #[ignore]
    async fn live_k8s_cluster_status_smoke() {
        let existing = tool_k8s_cluster_status(Some("minikube")).await;
        println!("EXISTING: {} | {}", existing.summary, existing.body);
        assert!(existing.ok);
        assert!(existing.body.contains("Profile: minikube"));

        let missing = tool_k8s_cluster_status(Some("box-nonexistent-check")).await;
        println!("MISSING: {} | {}", missing.summary, missing.body);
        assert!(missing.ok);
        assert!(missing.summary.contains("not found"));
    }

    #[test]
    fn parses_minikube_profile_list_json_output() {
        let sample = r#"{"invalid":[],"valid":[{"Name":"minikube","Status":"Stopped","Config":{"Memory":3072,"CPUs":2,"Driver":"docker","KubernetesConfig":{"KubernetesVersion":"v1.37.0"}}},{"Name":"dev","Status":"Running","Config":{"Memory":4096,"CPUs":4,"Driver":"kvm2","KubernetesConfig":{"KubernetesVersion":"v1.36.2"}}}]}"#;
        let profiles = parse_minikube_profile_list_json(sample);
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles[0].name, "minikube");
        assert_eq!(profiles[0].status, "Stopped");
        assert_eq!(profiles[0].driver, "docker");
        assert_eq!(profiles[0].cpus, 2);
        assert_eq!(profiles[0].memory_mb, 3072);
        assert_eq!(profiles[0].k8s_version, "v1.37.0");
        assert_eq!(profiles[1].name, "dev");
        assert_eq!(profiles[1].status, "Running");
        assert!(parse_minikube_profile_list_json("not json").is_empty());
    }
}
