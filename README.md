# BOX — Container Deployment Agent

A Claude Code-style Rust terminal interface for containerizing, building, and smoke-testing projects with Docker.

## Features
- **TUI**: ASCII banner, live status spinner, scrollable Markdown feed (tables, syntax-highlighted code blocks, blockquotes, horizontal rules), slash-command autocomplete, and `/context` usage modal.
- **Multi-Turn Memory & Sessions**: Persistent conversation history with `/new` and `/resume`.
- **Safety Gate**: Interactive `[y/N]` confirmation prompt before destructive `docker_remove` actions.
- **LLM Backends**: Supports **Sarvam AI** (`SARVAM_API_KEY`), **OpenAI-compatible APIs** (`BOX_API_KEY` / `OPENAI_API_KEY`), and local **Ollama**.

## Focused Tools
- `inspect_repo` — Inspect files and project manifests
- `read_file` — Read a specific file inside the workspace
- `write_dockerfile` — Write/update `Dockerfile` and `.dockerignore`
- `docker_build` — Build Docker images (`docker build`)
- `docker_test` — Run isolated container smoke tests (HTTP probe or CLI command)
- `docker_list` — List local Docker images and containers
- `docker_stop` — Gracefully stop running containers
- `docker_remove` — Remove images or containers (with confirmation)
- `docker_disk_usage` — Check Docker disk usage (`docker system df`)

## Build & Run
```bash
cargo build --release
./target/release/box [project-dir]
```
