# BOX — Container Deployment Agent

A Claude Code-style Rust terminal interface for containerizing, building, running, watching, and smoke-testing projects with Docker.

## Features
- **TUI**: ASCII banner, live status spinner, tree-structured multi-step tool view, Markdown rendering (tables, syntax-highlighted code blocks, blockquotes, horizontal rules), slash-command autocomplete, `@file` mentions, and `/context` usage modal + live `ctx: %` pill.
- **Permission Modes (`Shift+Tab` or `/mode`)**: Cycle between `Auto`, `Ask` (confirm mutating tools), and `Plan (Read-Only)`.
- **Continuous Container Watch (`/watch <container>` / `docker_watch`)**: Polls container health and CPU/memory stats every 2s and auto-wakes the agent on crash or unhealthy status.
- **Multi-Turn Memory & Sessions**: Persistent conversation history with `/new` and `/resume`.
- **Safety Gate**: Interactive `[y/N]` confirmation modal before destructive `docker_remove` actions (and all mutating tools in `Ask` mode).
- **LLM Backends**: Supports **Sarvam AI** (`SARVAM_API_KEY`), **OpenAI-compatible APIs** (`BOX_API_KEY` / `OPENAI_API_KEY`), and local **Ollama**.

## Focused Tools (12)
- `inspect_repo` — Inspect files and project manifests
- `read_file` — Read a specific file inside the workspace
- `write_dockerfile` — Write/update `Dockerfile` and `.dockerignore`
- `docker_build` — Build Docker images (`docker build`)
- `docker_test` — Run isolated container smoke tests (HTTP probe or CLI command)
- `docker_run` — Spawn a container in detached mode (`docker run -d`) and keep it running
- `docker_list` — List local Docker images and containers
- `docker_inspect` — Inspect container state, health, ports, networks, mounts, masked env vars, stats, and logs
- `docker_stop` — Gracefully stop running containers
- `docker_remove` — Remove images or containers (with confirmation)
- `docker_disk_usage` — Check Docker disk usage (`docker system df`)
- `docker_watch` — Continuously monitor a running container and auto-alert on failure

## Build & Run
```bash
cargo build --release
./target/release/box [project-dir]
```
