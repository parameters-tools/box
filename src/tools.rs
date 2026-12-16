use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

/// Check if Docker daemon is reachable.
pub fn check_docker_daemon() -> bool {
    std::process::Command::new("docker")
        .arg("info")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// JSON schemas for BOX's 5 focused deployment tools (Ollama / OpenAI tool-calling format).
pub fn tool_definitions() -> Value {
    json!([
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
        }
    ])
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
        _ => ToolOutput {
            ok: false,
            summary: format!("Unknown tool: {name}"),
            body: format!("Tool '{name}' is not supported."),
        },
    }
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
    Ok(workspace.join(p))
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
        let path = workspace.join(m);
        if path.is_file() {
            if let Ok(content) = std::fs::read_to_string(&path) {
                let snippet: String = content.chars().take(2500).collect();
                manifest_sections.push(format!("=== {m} ===\n{snippet}"));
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

    match std::fs::read_to_string(&path) {
        Ok(content) => {
            let truncated = content.chars().count() > 8000;
            let snippet: String = content.chars().take(8000).collect();
            let body = if truncated {
                format!("{snippet}\n... [truncated]")
            } else {
                snippet
            };
            ToolOutput {
                ok: true,
                summary: format!("Read {rel} ({} bytes)", content.len()),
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

    let df_path = workspace.join("Dockerfile");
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
            let di_path = workspace.join(".dockerignore");
            if std::fs::write(&di_path, di).is_ok() {
                msg.push_str(" + .dockerignore");
            }
        }
    }

    ToolOutput {
        ok: true,
        summary: msg.clone(),
        body: msg,
    }
}

async fn tool_docker_build(workspace: &Path, tag: &str) -> ToolOutput {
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
            let lines: Vec<&str> = combined.lines().collect();
            let tail = if lines.len() > 70 {
                lines[lines.len() - 70..].join("\n")
            } else {
                combined.trim().to_string()
            };

            if output.status.success() {
                ToolOutput {
                    ok: true,
                    summary: format!("Built image {tag}"),
                    body: tail,
                }
            } else {
                ToolOutput {
                    ok: false,
                    summary: format!("docker build failed for {tag} ({})", output.status),
                    body: tail,
                }
            }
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

    // Check if container is still running
    let inspect_out = Command::new("docker")
        .args(["inspect", "-f", "{{.State.Running}}", &container_id])
        .output()
        .await;
    let is_running = inspect_out
        .as_ref()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "true")
        .unwrap_or(false);

    let logs_out = Command::new("docker")
        .args(["logs", "--tail", "40", &container_id])
        .output()
        .await;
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
                let normalized = if path.starts_with('/') {
                    path.to_string()
                } else {
                    format!("/{path}")
                };
                let url = format!("http://127.0.0.1:{}{normalized}", host_port.trim());
                let client = reqwest::Client::builder()
                    .timeout(Duration::from_secs(5))
                    .build()
                    .ok();
                if let Some(c) = client {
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
    let images_out = Command::new("docker")
        .args([
            "images",
            "--format",
            "{{.Repository}}:{{.Tag}}\t{{.ID}}\t{{.Size}}",
        ])
        .output()
        .await;
    let ps_out = Command::new("docker")
        .args([
            "ps",
            "-a",
            "--format",
            "{{.Names}}\t{{.Image}}\t{{.Status}}\t{{.ID}}",
        ])
        .output()
        .await;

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
    let target = target.trim();
    if target.is_empty() {
        return ToolOutput {
            ok: false,
            summary: "Missing target to remove".to_string(),
            body: "Provide a non-empty image tag/ID or container name/ID.".to_string(),
        };
    }

    let mut args = match target_type {
        "container" => vec!["rm"],
        _ => vec!["rmi"],
    };
    if force {
        args.push("-f");
    }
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
    let container = container.trim();
    if container.is_empty() {
        return ToolOutput {
            ok: false,
            summary: "Missing container name or ID".to_string(),
            body: "Provide a non-empty container name or ID to stop.".to_string(),
        };
    }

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
    fn tool_definitions_has_nine_tools() {
        let defs = tool_definitions();
        assert_eq!(defs.as_array().unwrap().len(), 9);
    }
}
