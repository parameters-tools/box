```text
 ██████╗  ██████╗ ██╗  ██╗
 ██╔══██╗██╔═══██╗╚██╗██╔╝
 ██████╔╝██║   ██║ ╚███╔╝
 ██╔══██╗██║   ██║ ██╔██╗
 ██████╔╝╚██████╔╝██╔╝ ██╗
 ╚═════╝  ╚═════╝ ╚═╝  ╚═╝
 AI Container & Local Kubernetes Deployment Agent
```

**BOX** is a fast, Claude Code-style terminal agent written in **Rust** that inspects repositories, writes and benchmarks Dockerfiles, runs and networks containers, manages Docker Compose stacks, monitors running containers locally, and controls local **Minikube** Kubernetes clusters — all inside one streaming TUI.

> **Why BOX?** Instead of copy-pasting YAML and `docker` commands from a chat window, BOX executes against your real workspace and Docker/Minikube daemons behind explicit permission gates (`Auto`, `Ask`, `Plan`).

---

## Table of Contents

- [Quick Start](#quick-start)
- [Headless / CI Mode](#headless--ci-mode)
- [Example Prompts](#example-prompts)
- [How It Works](#how-it-works)
- [Highlights](#highlights)
- [LLM Configuration](#llm-configuration)
- [Commands & Shortcuts](#commands--shortcuts)
- [Tool Reference (26 Tools)](#tool-reference-26-tools)
- [Project Structure](#project-structure)
- [Development & Testing](#development--testing)

---

## Quick Start

### 1. Install (Linux)

Installs to `~/.local/bin/box` (downloads the SHA-256 verified GitHub Release binary, or builds from source):

```bash
curl -fsSL https://raw.githubusercontent.com/parameters-tools/box/main/install.sh | bash
```

<details>
<summary>Or build from source</summary>

```bash
git clone https://github.com/parameters-tools/box.git
cd box
./install.sh
```

</details>

### 2. Launch on any project

```bash
box /path/to/your-project
# or simply `box` to use the current directory
```

### 3. Pick your LLM backend

Inside BOX, run **`/setup`** to choose a provider preset (**Sarvam AI**, **OpenAI**, **Groq**, **OpenRouter**, **Ollama**, or **Custom**), enter your API key, and save to `~/.config/box/config.json` (`0600` permissions).

---

## Headless / CI Mode

Skip the TUI completely for **CI/CD pipelines, scripts, cron jobs, and non-TTY shells**:

```bash
# Plain streaming output on stdout, step progress on stderr
box -p "inspect this repo and check if port 8080 is free" --mode plan

# Read prompt from stdin (max 64 KiB)
echo "benchmark alpine vs slim Dockerfiles" | box --stdin --dir ./api

# Machine-readable JSON output for jq / PR comments
box -p "check Minikube cluster status" --mode plan --json

# Allow destructive/confirmed actions non-interactively
box -p "prune unused Docker images" --yes
```

| Flag | Description |
| :--- | :--- |
| `-p`, `--prompt <text\|->` | Prompt to execute (`-` reads from stdin, max 64 KiB) |
| `--stdin` | Read prompt from stdin (max 64 KiB) |
| `--dir <path>` | Target workspace directory (default: current directory) |
| `--mode <auto\|ask\|plan>` | Permission mode (default: `auto`) |
| `--model <name>` | Override active LLM model for this run |
| `--json` | Print a single JSON result (`ok`, `response`, `error?`, `steps`, `usage`, `duration_secs`) |
| `-y`, `--yes` | Approve confirmation prompts (without `--yes`, confirmations are **auto-denied** — never hangs on stdin) |
| `-h`, `--help` | Show CLI usage |
| `-V`, `--version` | Show version |

**Exit codes:** `0` success · `1` agent error or cancelled · `2` invalid CLI args or missing workspace.

---

## Example Prompts

Once launched, talk to BOX like a deployment teammate:

- **Containerize & verify:** *"Inspect this repo, write a multi-stage Dockerfile and `.dockerignore`, build it, and smoke-test the health endpoint."*
- **Benchmark Dockerfile strategies:** *"Benchmark alpine vs slim vs multi-stage Dockerfiles for this app and recommend the smallest image that boots cleanly."*
- **Wire container networking:** *"Create an internal bridge network `app-net`, start the API container on it with alias `api`, and connect the existing `worker` container."*
- **Monitor locally at zero token cost:** *"`/watch my-api` — keep an eye on health, CPU, and restarts."*
- **Inspect or boot local Kubernetes:** *"Check if Minikube is running; if it's stopped, start it with 2 CPUs and 3072 MB RAM."*
- **Parallel subagent workflow:** *"Inspect the `api/` and `worker/` subdirectories in parallel, check for port or name conflicts, then build both."*

---

## How It Works

```text
  You (TUI) ──► Master Agent (max 10 steps, Auto / Ask / Plan)
                    │
                    ├──► Streaming LLM (Sarvam AI / OpenAI-compat / Ollama)
                    ├──► Up to 3 Parallel Subagents (12 steps, depth-1, plan → execute)
                    ├──► Local Watch Loop (2s poll, 0 tokens when healthy)
                    │       └──► Watch Subagent (investigates crashes in isolation)
                    └──► 26 Focused Tools
                            ├── Workspace & Repo (safe paths, symlink/.git guards)
                            ├── Docker & Compose (build, run, bench, network, exec)
                            └── Minikube (k8s_cluster_status, master-only k8s_cluster)
```

---

## Highlights

### Terminal UI & Live Dashboards
- Sunset-gradient `BOX` banner showing active directory, model, **Docker** status, **K8s** status pill (`● running` / `○ stopped`), and permission mode.
- Real-time token streaming, shimmering status bar with `MM:SS` elapsed timer, expandable **`Steps (N)`** tree with subagent role/phase badges, and rich Markdown rendering (syntax highlighting for `Dockerfile`, `bash`, `yaml`, `json`, and HTTP + Unicode box-drawn tables).
- **`/ps` (`Ctrl+P`)** live container dashboard (CPU, memory, health, ports, logs/inspect peek, stop, watch).
- **`/k8s`** live Minikube dashboard (`PROFILE`, `STATUS`, `DRIVER`, `VERSION`, `CPU / MEM`, one-key start/stop preserving each profile's driver).
- **1-column feed scrollbar** with `↓ PgDn / End` jump-to-bottom pill, non-intrusive toast notifications, bracketed multi-line paste, and `/copy` (`Ctrl+Y`).

### Dockerfile Sandbox Benchmarking (`dockerfile_benchmark`)
- Builds **1–4 Dockerfile variants** sequentially in an isolated `0700` temp directory without ever touching `./Dockerfile`.
- Measures **image size**, **layer count**, **build time** (optional `--no-cache`), and **end-to-end HTTP startup latency** on `127.0.0.1:0:<port>`.
- Renders **proportional `█`/`░` size bars** next to each variant and highlights the **`winner`** row in green (working startup probes rank ahead of broken smaller images).
- Always cleans up temporary containers, images, and sandbox directories — including on failure or `Esc` cancellation.

### Container Networking & Local Kubernetes
- **`docker_network_manage`**: create custom networks (`bridge`, `overlay`, `macvlan`, `ipvlan`, `none`, optional `--internal`) and dynamically `connect`/`disconnect` running containers with optional DNS aliases.
- **`docker_run`**: attach containers to a network at creation time via `network` and `network_alias`, reporting attached networks on startup.
- **`k8s_cluster_status` & `k8s_cluster`**: split read-only status (parses both Minikube JSON and NDJSON CloudEvents, safe in `Plan` mode) from master-only `start`/`stop` lifecycle management (idempotent start, resource guardrails, Docker liveness check, cluster deletion intentionally excluded).

### Two-Phase Parallel Subagents & Zero-Token Watch
- Run up to **3 subagents concurrently** (`tokio::sync::Semaphore`), each isolated with a **12-step cap** and **depth-1** safety (no recursive spawning).
- Delegate mutating work with **`phase: "plan"`** first so the Master Agent resolves file, port, or name collisions before re-spawning with **`phase: "execute"`** and `approved_plan`.
- **`/watch <container>`** polls `docker inspect` + `docker stats` every **2 seconds** locally (pulsing heartbeat + live CPU sparkline, **zero LLM tokens while healthy**). Only wakes a dedicated **`subagent[watcher]`** on crashes, restarts, or `unhealthy` transitions.

### Safety, Security & Token Efficiency
- **Permission modes (`Shift+Tab` or `/mode`)**:
  - **`Auto`** — runs read-only, write, build, run, exec, benchmark, and test tools automatically; prompts `[y/N]` before destructive actions (`docker_remove`, `docker_prune`, `docker_compose_down -v`).
  - **`Ask`** — prompts `[y/N]` before *any* mutating or execution tool (subagents block mutations in `Ask` mode and hand them back to the master).
  - **`Plan`** — strictly read-only; mutating schemas are stripped from LLM requests altogether.
- **Security hardening**:
  - Blocks `..` traversal, NUL bytes, symlink escapes (including `inspect_repo` manifests), and symlinks resolving inside `.git/`.
  - Strict validation for Docker/Minikube names, env entries, ports (`1–65535`), `health_path`, prune scopes, and remove targets.
  - Enforces HTTPS for remote API keys (blocks userinfo/`@`, backslashes, and non-loopback `http://`), disables cross-origin redirects on LLM and health-probe HTTP clients, masks secrets and URL passwords containing `@`, strips ANSI/OSC 52/control sequences, and verifies `/update` downloads against `SHA256SUMS` over HTTPS.
- **Token efficiency**:
  - Cached mode-aware tool schemas (`OnceLock`), sending only **10/9 read-only tools** in `Plan` mode.
  - Smart build-log compression (`--progress=plain`, step/cache summary on success, last fatal error anchored with 24 lines lookback on failure).
  - Automatic pruning of oversized tool outputs from older rounds and capped `inspect_repo` directory listings.

---

## LLM Configuration

If `~/.config/box/config.json` does not exist (created via `/setup`), BOX checks environment variables in this order:

| Priority | Provider | Environment Variables | Defaults |
| :--- | :--- | :--- | :--- |
| 1 | **Sarvam AI** | `SARVAM_API_KEY`, `SARVAM_BASE_URL`, `SARVAM_MODEL` / `BOX_MODEL` | `https://api.sarvam.ai/v2`, `deepseekv4.1-flash-1017` |
| 2 | **OpenAI-Compatible** | `BOX_API_KEY` or `OPENAI_API_KEY`, `BOX_BASE_URL`, `BOX_MODEL` | `https://api.openai.com/v1/chat/completions`, `gpt-4o-mini` |
| 3 | **Ollama (Local)** | `OLLAMA_HOST`, `BOX_MODEL` | `http://127.0.0.1:11434`, auto-detected via `ollama list` |

> Remote endpoints using an API key **must** use `https://`. Plaintext `http://` is permitted only for loopback hosts (`localhost`, `127.0.0.1`, `[::1]`).

---

## Commands & Shortcuts

### Slash Commands

| Command | Description |
| :--- | :--- |
| `/dir <path>` | Switch target workspace directory (supports `~/...`) |
| `/model [name]` | Show active model & list Ollama models, or switch model |
| `/setup` | Interactive wizard to configure provider, API key, and model |
| `/update` | Self-update BOX from GitHub (SHA-256 verified binary or source rebuild) |
| `/mode [auto\|ask\|plan]` | Cycle or set permission mode |
| `/inspect` | Run `inspect_repo` directly on the active workspace |
| `/ps` | Open the live Docker container dashboard (`Ctrl+P`) |
| `/k8s` | Open the live Minikube cluster dashboard |
| `/watch <container>` | Continuously monitor a container (2s local poll + Watch Subagent) |
| `/unwatch` | Stop watching the active container |
| `/status` | Display workspace, Docker daemon, and LLM configuration |
| `/context` | Open the context window & token usage modal |
| `/compact [focus]` | Summarize older turns to free context window space |
| `/copy` | Copy the latest BOX response to clipboard |
| `/new` | Save current session and start a new conversation |
| `/resume [query]` | Open the saved-sessions picker (or jump to a matching session) |
| `/clear` | Clear the current transcript and conversation memory |
| `/help` | Show commands and keyboard shortcuts |
| `/exit` | Save session and exit BOX (`/quit` also supported) |

### Global Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Enter` | Send prompt / run command / accept autocomplete |
| `Tab` | Apply `/` command or `@file` autocomplete |
| `Shift+Tab` | Cycle permission mode (`Auto` → `Ask` → `Plan`) |
| `Ctrl+P` | Toggle live container dashboard (`/ps`) |
| `Ctrl+J` / `Shift+Enter` | Insert newline in prompt |
| `Ctrl+Y` | Copy latest BOX response to clipboard |
| `Ctrl+U` | Clear input box |
| `Up` / `Down` | Navigate autocomplete menu or input history |
| `PgUp` / `PgDn` / Mouse Wheel | Scroll transcript feed |
| `End` / `Ctrl+End` | Jump to bottom of feed (when at end of input, or always with `Ctrl+End`) |
| `Esc` | Cancel active agent run / close modal / clear input |
| `Ctrl+C` | Cancel active task, save session, and exit |

### Dashboard Modal Shortcuts

| Dashboard | Keys |
| :--- | :--- |
| **`/ps` (Containers)** | `↑`/`↓` select · `l` logs · `i` inspect · `w` watch · `s` stop · `r` refresh · `Esc`/`q` close |
| **`/k8s` (Minikube)** | `↑`/`↓` select · `s` start · `x` stop · `r` refresh · `Esc`/`q` close |

---

## Tool Reference (26 Tools)

### Read-Only (Safe in `Plan`, `Ask`, and `Auto`)

| Tool | Purpose |
| :--- | :--- |
| `inspect_repo` | Lists workspace files (capped at 120 top-level entries) and reads key manifests |
| `read_file` | Reads a workspace-relative file (bounded, blocks traversal & symlink escapes) |
| `check_host_port` | Checks whether `127.0.0.1:<port>` (`1–65535`) is free |
| `docker_list` | Lists local Docker images and containers (`docker ps -a`) |
| `docker_inspect` | Inspects state, health, ports, networks, mounts, live stats, logs (`--tail`), and masked env vars |
| `docker_compose_logs` | Tails logs across Compose services (`--tail` up to 300 lines) |
| `docker_network_volume_list` | Lists Docker networks and volumes |
| `docker_disk_usage` | Reports Docker disk usage (`docker system df`) |
| `docker_watch` | Starts background monitoring on a container (**master-only**, omitted from `Plan`-mode schemas) |
| `k8s_cluster_status` | Checks Minikube cluster state (`minikube status -o json` / CloudEvents) |

### Workspace & Configuration (Mutating)

| Tool | Purpose |
| :--- | :--- |
| `write_dockerfile` | Writes or updates `Dockerfile` and `.dockerignore` (blocks symlink `.git/` writes) |
| `write_compose` | Writes or updates `docker-compose.yml` |
| `write_project_file` | Writes or updates a workspace file (blocks traversal, symlinks escaping workspace, and `.git/`) |

### Docker & Compose Lifecycle (Mutating)

| Tool | Purpose |
| :--- | :--- |
| `docker_build` | Runs `docker build --progress=plain -t <tag> .` with compressed output |
| `dockerfile_benchmark` | Benchmarks 1–4 Dockerfile variants in an isolated `0700` sandbox with full cleanup |
| `docker_test` | Runs an isolated `--rm` container smoke test (HTTP probe or CLI command) |
| `docker_run` | Starts a detached container with port mapping, restart policy, env vars, and optional `network` / `network_alias` |
| `docker_network_manage` | Creates networks (`bridge`, `overlay`, `macvlan`, `ipvlan`, `none`, `--internal`) or connects/disconnects containers |
| `docker_compose_up` | Runs `docker compose up -d --build` and reports service status |
| `docker_compose_down` | Stops and removes the Compose stack (prompts `[y/N]` when `volumes: true`) |
| `docker_exec` | Executes a command inside a running container (20s timeout, `kill_on_drop`) |
| `docker_stop` | Gracefully stops a running container |

### Kubernetes — Minikube (Mutating, Master-Only)

| Tool | Purpose |
| :--- | :--- |
| `k8s_cluster` | Starts or stops a Minikube cluster (`docker`, `kvm2`, `qemu2`, `podman`; `cpus: 1–8`, `memory_mb: 1800–8192`; no cluster deletion) |

### Destructive (`[y/N]` Confirmation Required)

| Tool | Purpose |
| :--- | :--- |
| `docker_remove` | Removes an `image` or `container` (strict `target_type` validation) |
| `docker_prune` | Prunes unused `images`, `containers`, `builder`, or `all` (strict `scope` validation) |

### Delegation

| Tool | Purpose |
| :--- | :--- |
| `spawn_subagent` | Runs up to 3 isolated subagents in parallel (12 steps max, depth-1, optional `phase: "plan"` / `"execute"` + `approved_plan`) |

---

## Project Structure

```text
box/
├── .github/workflows/
│   ├── ci.yml        # Automated cargo test + release build on main
│   └── release.yml   # Publishes box-linux-x86_64.tar.gz + SHA256SUMS on v* tags
├── Cargo.toml
├── install.sh        # One-line Linux installer (~/.local/bin/box)
├── README.md
└── src/
    ├── main.rs       # CLI/headless runner, terminal setup, event loop, /ps & /k8s handlers
    ├── app.rs        # State, watch loop, /compact, /update, /copy, modals, context stats
    ├── agent.rs      # Streaming LLM client, parallel subagents, Watch Subagent, prompts
    ├── tools.rs      # 26 focused workspace, Docker, benchmark, network & Minikube tools
    ├── ui.rs         # Ratatui TUI, gradient banner, scrollbar, syntax highlighting, tables, modals
    ├── commands.rs   # Slash-command registry & prefix matching
    ├── config.rs     # Provider presets, URL validation & ~/.config/box/config.json
    └── sessions.rs   # JSON session persistence (~/.local/share/box/sessions/)
```

---

## Development & Testing

```bash
# Run all 65 unit tests
cargo test

# Optional live integration tests (requires local Docker / Minikube)
cargo test live_docker_benchmark_smoke -- --ignored --nocapture
cargo test live_docker_network_smoke -- --ignored --nocapture
cargo test live_k8s_cluster_status_smoke -- --ignored --nocapture

# Optimized release build
cargo build --release
```

---

<p align="center">
  Built by <strong>parameters</strong> · Part of <strong>parameters-tools</strong>
</p>
