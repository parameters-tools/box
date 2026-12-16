# BOX — Container Deployment Agent

**BOX** is a Claude Code-style terminal agent built in Rust for containerizing, building, running, inspecting, and continuously monitoring Docker workloads from your terminal.

---

## Features

- **Claude Code-Style TUI (`ratatui` + `crossterm`)**
  - Top ASCII banner with live workspace path, active LLM provider/model, Docker daemon status, and permission mode.
  - Real-time **token streaming** for Sarvam AI / OpenAI-compatible SSE and Ollama NDJSON.
  - **Tree-structured multi-step tool execution** (`Steps (N)` with live `⠋` spinner, `✓`, and `✗` status per step).
  - Rich **Markdown renderer** supporting headings, bold, nested inline code, bullet lists, blockquotes (`▎`), horizontal rules, syntax-highlighted `Dockerfile`/`bash` code blocks, and box-drawn Unicode tables.
  - Scrollable **slash-command (`/`)** and **`@file`** autocomplete popups.
- **Permission Modes (`Shift+Tab` or `/mode`)**
  - **`Auto`**: Runs read-only, build, run, and test tools automatically; prompts `[y/N]` before `docker_remove`.
  - **`Ask`**: Prompts `[y/N]` before *any* mutating or execution tool (`write_dockerfile`, `docker_build`, `docker_test`, `docker_run`, `docker_stop`, `docker_remove`).
  - **`Plan (Read-Only)`**: Blocks all mutating/execution tools; only read-only inspection tools are permitted.
- **Continuous Container Watch (`/watch` & `docker_watch`)**
  - Polls `docker inspect` + `docker stats --no-stream` every **2 seconds** locally (zero LLM tokens while healthy).
  - Displays a live status bar above the prompt (`◉ Watching <container> • running • CPU ... • Mem ...`).
  - Automatically wakes the agent with the exit code and recent logs if the container crashes, restarts, or becomes `unhealthy`, and auto-clears if the container is removed.
- **Multi-Turn Memory & Persistent Sessions (`/new`, `/resume`)**
  - Keeps full conversation and tool-call context across turns.
  - Auto-saves sessions to `~/.local/share/box/sessions/<id>.json` so you can switch and resume conversations anytime.
- **Context & Token Usage (`/context` & `ctx: %` pill)**
  - Live `ctx: X.X%` indicator in the bottom status bar (amber at 70%+, red at 90%+).
  - Dismissible `/context` modal (`Esc` to close) showing capacity gauge, message breakdown, last-turn tokens, and cumulative session usage.

---

## Prerequisites

- **Rust** (1.85+ / Edition 2024) & **Cargo**
- **Docker** daemon running locally (`docker info` succeeds)
- An LLM backend:
  - **Sarvam AI** (`SARVAM_API_KEY`),
  - **OpenAI-compatible API** (`BOX_API_KEY` or `OPENAI_API_KEY`), or
  - **Local Ollama** (`ollama` running on `http://127.0.0.1:11434`)

---

## Installation & Quick Start

### One-Line Install (Linux)

Downloads the latest prebuilt release binary (or builds from source if needed) and installs to `~/.local/bin/box`:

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

### Easiest: Interactive `/setup`

Inside BOX, run **`/setup`** to pick a provider preset (**Sarvam AI**, **OpenAI**, **Groq**, **OpenRouter**, **Ollama**, or **Custom**), enter your API key, and save it to `~/.config/box/config.json` (`0600` permissions).

### Or via Environment Variables

BOX auto-detects saved config first, then falls back to environment variables:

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
| `/mode [auto\|ask\|plan]` | Cycle or set permission mode |
| `/inspect` | Run `inspect_repo` directly on the active workspace |
| `/watch <container>` | Continuously monitor a container (2s polling + crash auto-alert) |
| `/unwatch` | Stop watching the active container |
| `/context` | Open the context window & token usage modal (`Esc` to close) |
| `/new` | Save current session and start a new conversation |
| `/resume [query]` | Open the saved-sessions picker (or jump to a matching session) |
| `/status` | Display workspace, Docker daemon, and LLM configuration |
| `/clear` | Clear the current transcript and conversation memory |
| `/help` | Show commands and tool summary |
| `/quit` | Save session and exit BOX |

### Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Enter` | Send prompt / run command / accept autocomplete |
| `Tab` | Apply `/` command or `@file` autocomplete |
| `Shift+Tab` | Cycle permission mode (`Auto` → `Ask` → `Plan`) |
| `Ctrl+J` / `Shift+Enter` | Insert newline in prompt |
| `Up` / `Down` | Navigate autocomplete menu or input history |
| `PgUp` / `PgDn` / Mouse Wheel | Scroll transcript feed |
| `Esc` | Cancel active agent run / close modal / clear input |
| `Ctrl+C` | Cancel active task, save session, and quit |

---

## Focused Tools (12)

| Tool | Access | Purpose |
| :--- | :--- | :--- |
| `inspect_repo` | Read-only | Lists workspace files and reads key manifests (`Dockerfile`, `Cargo.toml`, `package.json`, `pyproject.toml`, `requirements.txt`, `go.mod`) |
| `read_file` | Read-only | Reads a workspace-relative file (blocks `..` path traversal) |
| `docker_list` | Read-only | Lists local Docker images (`docker images`) and containers (`docker ps -a`) |
| `docker_inspect` | Read-only | Inspects container state, health, ports, networks, mounts, live CPU/mem stats, recent logs, and env vars (automatically masks `*KEY*`, `*SECRET*`, `*TOKEN*`, `*PASS*`, `*AUTH*`) |
| `docker_disk_usage` | Read-only | Reports Docker disk usage across images, containers, volumes, and build cache (`docker system df`) |
| `docker_watch` | Read-only | Starts continuous background monitoring on a container |
| `write_dockerfile` | Mutating | Writes or updates `Dockerfile` and `.dockerignore` in the workspace |
| `docker_build` | Mutating | Runs `docker build -t <tag> .` and returns build logs |
| `docker_test` | Mutating | Runs an isolated `--rm` container smoke test (HTTP health probe or CLI command) and cleans up |
| `docker_run` | Mutating | Spawns a detached container (`docker run -d`) with port mapping, restart policy, and env vars |
| `docker_stop` | Mutating | Gracefully stops a running container (`docker stop`) |
| `docker_remove` | Destructive | Removes a Docker image (`docker rmi`) or container (`docker rm`), gated by `[y/N]` confirmation |

---

## Project Structure

```text
box/
├── Cargo.toml
├── README.md
└── src/
    ├── main.rs       # Terminal setup/teardown, async event loop, keybindings
    ├── app.rs        # Application state, session/watch orchestration, context stats
    ├── agent.rs      # Streaming LLM client (Sarvam AI, OpenAI-compat, Ollama) & tool loop
    ├── tools.rs      # 12 focused workspace & Docker tools + watch probes
    ├── ui.rs         # Ratatui rendering, Markdown/table/code-block renderer, modals
    ├── commands.rs   # Slash-command registry & prefix matching
    └── sessions.rs   # JSON session persistence (~/.local/share/box/sessions/)
```

---

## Development & Testing

```bash
cargo test
cargo build --release
```
