```text
 ██████╗  ██████╗ ██╗  ██╗
 ██╔══██╗██╔═══██╗╚██╗██╔╝
 ██████╔╝██║   ██║ ╚███╔╝ 
 ██╔══██╗██║   ██║ ██╔██╗ 
 ██████╔╝╚██████╔╝██╔╝ ██╗
 ╚═════╝  ╚═════╝ ╚═╝  ╚═╝
 Container Deployment Agent • Dockerfile • Compose • Watch • Subagents
```

**BOX** is a Claude Code-style terminal agent written in Rust for containerizing, building, running, inspecting, and continuously monitoring Docker and Docker Compose workloads.

---

## Key Features

- **Claude Code-Style TUI (`ratatui` + `crossterm`)**
  - Warm sunset-gradient `BOX` ASCII banner with live workspace path, active LLM provider/model, Docker daemon status, and permission mode.
  - Real-time **token streaming** (Sarvam AI / OpenAI-compatible SSE & Ollama NDJSON) and shimmering active status indicator.
  - **Tree-structured `Steps (N)` view** with live `⠋` spinners, `✓` / `✗` badges, and per-step elapsed duration (`(1.4s)`).
  - Rich **Markdown renderer**: headings, bold, `*italic*`, nested inline code, bullet lists, blockquotes (`▎`), horizontal rules, syntax-highlighted `Dockerfile`/`bash` code blocks, and Unicode box-drawn tables.
  - **Multi-line copy & paste**: bracketed paste (`EnableBracketedPaste`) for multi-line prompts + `/copy` (`Ctrl+Y`) to copy the latest response to clipboard.
  - Scrollable **slash-command (`/`)** and **`@file`** autocomplete popups.
- **Parallel Subagents & Watch Subagent (`spawn_subagent`)**
  - Master Agent can delegate tasks to isolated subagents (`role`, `task`, `subdir?`, `read_only?`), running up to **3 subagents in parallel** (`tokio::sync::Semaphore` + `join_all`) with a 6-step cap and depth-1 safety (no recursive spawning).
  - Dedicated **`subagent[watcher]`** investigates `/watch` crash/restart/unhealthy alerts in isolation and hands a structured **Incident Report** back to the Master Agent without polluting the main context.
- **Continuous Container Watch (`/watch` & `docker_watch`)**
  - Polls `docker inspect` + `docker stats --no-stream` every **2 seconds** locally (zero LLM tokens while healthy).
  - Live watch bar above the prompt with a **pulsing heartbeat (`◉`/`◎`)** and **real-time CPU sparkline (`▁▂▃▄▅▆▇█`)**.
  - Auto-clears cleanly if the watched container is removed.
- **Permission Modes (`Shift+Tab` or `/mode`) & Safety Gate**
  - **`Auto`**: Runs read-only, build, run, exec, and test tools automatically; prompts `[y/N]` before destructive actions (`docker_remove`, `docker_prune`, `docker_compose_down -v`).
  - **`Ask`**: Prompts `[y/N]` before *any* mutating or execution tool.
  - **`Plan (Read-Only)`**: Blocks all mutating/execution tools; only read-only inspection tools are permitted.
- **Memory, Compaction & Self-Update**
  - Persistent multi-turn sessions saved to `~/.local/share/box/sessions/<id>.json` (`/new`, `/resume`).
  - `/compact [focus]` summarizes older turns to free context window space.
  - `/context` modal (`Esc` to close) + live `ctx: X.X%` pill in the status bar.
  - `/update` pulls & rebuilds (or re-runs `install.sh`) right from inside BOX.

---

## Installation & Quick Start

### One-Line Install (Linux)

Installs to `~/.local/bin/box` (uses prebuilt GitHub Release binary if available, or builds from source):

```bash
curl -fsSL https://raw.githubusercontent.com/parameters-tools/box/main/install.sh | bash
```

### Build from Source

```bash
git clone https://github.com/parameters-tools/box.git
cd box
./install.sh
```

Run BOX pointing to any project directory (or the current directory if omitted):

```bash
box /path/to/your-project
```

---

## LLM Backend Configuration

### Interactive Setup (`/setup`)

Run **`/setup`** inside BOX to pick a provider preset (**Sarvam AI**, **OpenAI**, **Groq**, **OpenRouter**, **Ollama**, or **Custom**), enter your API key, and save it to `~/.config/box/config.json` (`0600` permissions).

### Environment Variables Fallback

If `~/.config/box/config.json` is not present, BOX checks environment variables in this order:

| Priority | Provider | Environment Variables | Defaults |
| :--- | :--- | :--- | :--- |
| 1 | **Sarvam AI** | `SARVAM_API_KEY`, `SARVAM_BASE_URL`, `SARVAM_MODEL` / `BOX_MODEL` | `https://api.sarvam.ai/v2`, `deepseekv4.1-flash-1017` |
| 2 | **OpenAI-Compatible** | `BOX_API_KEY` or `OPENAI_API_KEY`, `BOX_BASE_URL`, `BOX_MODEL` | `https://api.openai.com/v1/chat/completions`, `gpt-4o-mini` |
| 3 | **Ollama (Local)** | `OLLAMA_HOST`, `BOX_MODEL` | `http://127.0.0.1:11434`, auto-detected via `ollama list` |

---

## Slash Commands & Shortcuts

### Slash Commands

| Command | Description |
| :--- | :--- |
| `/dir <path>` | Switch target workspace directory (supports `~/...`) |
| `/model [name]` | Show active model & list Ollama models, or switch model |
| `/setup` | Interactive wizard to configure provider, API key, and model |
| `/update` | Self-update BOX from GitHub |
| `/mode [auto\|ask\|plan]` | Cycle or set permission mode |
| `/inspect` | Run `inspect_repo` directly on the active workspace |
| `/watch <container>` | Continuously monitor a container (2s polling + Watch Subagent on failure) |
| `/unwatch` | Stop watching the active container |
| `/status` | Display workspace, Docker daemon, and LLM configuration |
| `/context` | Open the context window & token usage modal (`Esc` to close) |
| `/compact [focus]` | Summarize older turns to free context window space |
| `/copy` | Copy the latest BOX response to clipboard |
| `/new` | Save current session and start a new conversation |
| `/resume [query]` | Open the saved-sessions picker (or jump to a matching session) |
| `/clear` | Clear the current transcript and conversation memory |
| `/help` | Show commands and tool summary |
| `/exit` | Save session and exit BOX (`/quit` also supported) |

### Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Enter` | Send prompt / run command / accept autocomplete |
| `Tab` | Apply `/` command or `@file` autocomplete |
| `Shift+Tab` | Cycle permission mode (`Auto` → `Ask` → `Plan`) |
| `Ctrl+J` / `Shift+Enter` | Insert newline in prompt |
| `Ctrl+Y` | Copy latest BOX response to clipboard |
| `Ctrl+U` | Clear input box |
| `Up` / `Down` | Navigate autocomplete menu or input history |
| `PgUp` / `PgDn` / Mouse Wheel | Scroll transcript feed |
| `Esc` | Cancel active agent run / close modal / clear input |
| `Ctrl+C` | Cancel active task, save session, and exit |

---

## Focused Tools (22)

| Tool | Access | Purpose |
| :--- | :--- | :--- |
| `inspect_repo` | Read-only | Lists workspace files and reads manifests (`Dockerfile`, `Cargo.toml`, `package.json`, `pyproject.toml`, `requirements.txt`, `go.mod`, `docker-compose.yml`) |
| `read_file` | Read-only | Reads a workspace-relative file (blocks `..` path traversal) |
| `check_host_port` | Read-only | Checks if a localhost port (`127.0.0.1:<port>`) is free or already in use |
| `docker_list` | Read-only | Lists local Docker images (`docker images`) and containers (`docker ps -a`) |
| `docker_inspect` | Read-only | Inspects container state, health, ports, networks, mounts, live stats, logs, and env vars (masks `*KEY*`, `*SECRET*`, `*TOKEN*`, `*PASS*`, `*AUTH*`) |
| `docker_compose_logs` | Read-only | Tails logs across services in the project's Compose stack (`docker compose logs`) |
| `docker_network_volume_list` | Read-only | Lists Docker networks (`docker network ls`) and volumes (`docker volume ls`) |
| `docker_disk_usage` | Read-only | Reports Docker disk usage across images, containers, volumes, and build cache (`docker system df`) |
| `docker_watch` | Read-only | Starts continuous background monitoring on a container |
| `write_dockerfile` | Mutating | Writes or updates `Dockerfile` and `.dockerignore` |
| `write_compose` | Mutating | Writes or updates `docker-compose.yml` |
| `write_project_file` | Mutating | Writes or updates a config/app file inside the workspace (blocks `..` and `.git/`) |
| `docker_build` | Mutating | Runs `docker build -t <tag> .` and returns build logs |
| `docker_test` | Mutating | Runs an isolated `--rm` container smoke test (HTTP health probe or CLI command) |
| `docker_run` | Mutating | Spawns a detached container (`docker run -d`) with port mapping, restart policy, and env vars |
| `docker_compose_up` | Mutating | Runs `docker compose up -d --build` and reports service status |
| `docker_compose_down` | Mutating / Destructive (`-v`) | Stops and removes the Compose stack (prompts `[y/N]` if `volumes: true`) |
| `docker_exec` | Mutating | Executes a command inside a running container (`docker exec`, 20s timeout) |
| `docker_stop` | Mutating | Gracefully stops a running container (`docker stop`) |
| `docker_remove` | Destructive | Removes a Docker image or container, gated by `[y/N]` confirmation |
| `docker_prune` | Destructive | Prunes unused Docker `images`, `containers`, `builder`, or `all`, gated by `[y/N]` confirmation |
| `spawn_subagent` | Delegation | Runs up to 3 isolated subagents in parallel (`role`, `task`, `subdir?`, `read_only?`) |

---

## Project Structure

```text
box/
├── .github/workflows/
│   ├── ci.yml        # Automated cargo test + release build on main
│   └── release.yml   # Publishes box-linux-x86_64.tar.gz on v* tags
├── Cargo.toml
├── install.sh        # One-line Linux installer (~/.local/bin/box)
├── README.md
└── src/
    ├── main.rs       # Terminal setup/teardown, bracketed paste, async event loop
    ├── app.rs        # State, watch loop, /compact, /update, /copy, context stats
    ├── agent.rs      # Streaming LLM client, parallel subagents, Watch Subagent
    ├── tools.rs      # 18 focused workspace & Docker tools + watch probes
    ├── ui.rs         # Ratatui rendering, gradient banner, shimmer, Markdown/tables, modals
    ├── commands.rs   # Slash-command registry & prefix matching
    ├── config.rs     # Provider presets & ~/.config/box/config.json persistence
    └── sessions.rs   # JSON session persistence (~/.local/share/box/sessions/)
```

---

## Development & Testing

```bash
cargo test
cargo build --release
```
