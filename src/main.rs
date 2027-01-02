mod agent;
mod app;
mod commands;
mod config;
mod sessions;
mod tools;
mod ui;

use std::io::{self, Stdout};
use std::time::Duration;

use crossterm::{
    event::{
        DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use futures::StreamExt;
use ratatui::{Terminal, backend::CrosstermBackend};
use tokio::sync::mpsc;

use crate::agent::{AgentConfig, AgentUpdate, TokenUsage, run_agent_task};
use crate::app::{App, PermissionMode};
use crate::commands::matching_commands;

const HEADLESS_MAX_STDIN_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
struct HeadlessOptions {
    prompt: Option<String>,
    read_stdin: bool,
    dir: Option<std::path::PathBuf>,
    mode: PermissionMode,
    model: Option<String>,
    json: bool,
    yes: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CliAction {
    Tui(Option<std::path::PathBuf>),
    Headless(HeadlessOptions),
    Help,
    Version,
}

fn expand_tilde_path(raw: &str) -> std::path::PathBuf {
    if let Some(rest) = raw.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return std::path::PathBuf::from(home).join(rest);
        }
    } else if raw == "~" {
        if let Some(home) = std::env::var_os("HOME") {
            return std::path::PathBuf::from(home);
        }
    }
    std::path::PathBuf::from(raw)
}

fn parse_permission_mode(raw: &str) -> Result<PermissionMode, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" => Ok(PermissionMode::Auto),
        "ask" => Ok(PermissionMode::Ask),
        "plan" | "read-only" | "readonly" => Ok(PermissionMode::Plan),
        other => Err(format!(
            "Invalid --mode '{other}' (expected auto, ask, or plan)."
        )),
    }
}

fn parse_cli_args<I>(args: I) -> Result<CliAction, String>
where
    I: IntoIterator<Item = String>,
{
    let mut iter = args.into_iter().peekable();
    let mut prompt: Option<String> = None;
    let mut read_stdin = false;
    let mut dir: Option<std::path::PathBuf> = None;
    let mut mode = PermissionMode::Auto;
    let mut model: Option<String> = None;
    let mut json = false;
    let mut yes = false;
    let mut headless_flag_seen = false;
    let mut after_double_dash = false;

    while let Some(arg) = iter.next() {
        if after_double_dash {
            if dir.is_none() {
                dir = Some(expand_tilde_path(&arg));
            } else {
                return Err(format!("Unexpected extra positional argument: '{arg}'."));
            }
            continue;
        }
        match arg.as_str() {
            "--" => after_double_dash = true,
            "-h" | "--help" => return Ok(CliAction::Help),
            "-V" | "--version" => return Ok(CliAction::Version),
            "-p" | "--prompt" => {
                let val = iter
                    .next()
                    .ok_or_else(|| format!("Missing prompt value after '{arg}'."))?;
                headless_flag_seen = true;
                if val == "-" {
                    read_stdin = true;
                } else if val.trim().is_empty() {
                    return Err("Prompt cannot be empty.".to_string());
                } else {
                    prompt = Some(val);
                }
            }
            "--stdin" => {
                headless_flag_seen = true;
                read_stdin = true;
            }
            "--dir" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "Missing path after '--dir'.".to_string())?;
                dir = Some(expand_tilde_path(&val));
            }
            "--mode" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "Missing mode after '--mode'.".to_string())?;
                mode = parse_permission_mode(&val)?;
            }
            "--model" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "Missing model name after '--model'.".to_string())?;
                if val.trim().is_empty() {
                    return Err("Model name cannot be empty.".to_string());
                }
                model = Some(val.trim().to_string());
            }
            "--json" => {
                headless_flag_seen = true;
                json = true;
            }
            "-y" | "--yes" => {
                yes = true;
            }
            s if s.starts_with('-') => {
                return Err(format!("Unknown flag: '{s}'. Run `box --help` for usage."));
            }
            positional => {
                if dir.is_none() {
                    dir = Some(expand_tilde_path(positional));
                } else {
                    return Err(format!(
                        "Unexpected extra positional argument: '{positional}'."
                    ));
                }
            }
        }
    }

    if headless_flag_seen {
        if prompt.is_none() && !read_stdin {
            return Err(
                "Headless mode requires a prompt: use `-p \"...\"` or `--stdin`.".to_string(),
            );
        }
        Ok(CliAction::Headless(HeadlessOptions {
            prompt,
            read_stdin,
            dir,
            mode,
            model,
            json,
            yes,
        }))
    } else {
        Ok(CliAction::Tui(dir))
    }
}

fn print_cli_help() {
    println!(
        concat!(
            "BOX {} — AI Container & Local Kubernetes Deployment Agent\n\n",
            "USAGE:\n",
            "  box [dir]                         Launch interactive TUI\n",
            "  box -p \"<prompt>\" [options]       Run one-shot headless mode (CI / scripting)\n\n",
            "HEADLESS OPTIONS:\n",
            "  -p, --prompt <text|->   Prompt to execute ('-' reads from stdin, max 64 KiB)\n",
            "      --stdin             Read prompt from stdin (max 64 KiB)\n",
            "      --dir <path>        Target workspace directory (default: current dir)\n",
            "      --mode <mode>       Permission mode: auto | ask | plan (default: auto)\n",
            "      --model <name>      Override LLM model for this run\n",
            "      --json              Print a single JSON result object to stdout\n",
            "  -y, --yes               Approve confirmation prompts (default: auto-deny)\n",
            "  -h, --help              Show this help\n",
            "  -V, --version           Show version\n\n",
            "EXIT CODES:\n",
            "  0  Success\n",
            "  1  Agent error or cancelled\n",
            "  2  Invalid CLI arguments or missing workspace"
        ),
        env!("CARGO_PKG_VERSION")
    );
}

#[derive(serde::Serialize)]
struct HeadlessStepRecord {
    name: String,
    ok: bool,
    summary: String,
}

#[derive(serde::Serialize)]
struct HeadlessJsonReport {
    ok: bool,
    response: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    steps: Vec<HeadlessStepRecord>,
    usage: TokenUsage,
    duration_secs: f64,
}

async fn run_headless(opts: HeadlessOptions) -> i32 {
    use std::io::{Read, Write};

    let prompt = if let Some(p) = opts.prompt {
        p
    } else {
        let mut buf = Vec::new();
        if let Err(e) = io::stdin()
            .take(HEADLESS_MAX_STDIN_BYTES + 1)
            .read_to_end(&mut buf)
        {
            eprintln!("box: failed to read stdin: {e}");
            return 2;
        }
        if (buf.len() as u64) > HEADLESS_MAX_STDIN_BYTES {
            eprintln!("box: stdin prompt exceeds {HEADLESS_MAX_STDIN_BYTES} bytes");
            return 2;
        }
        let text = String::from_utf8_lossy(&buf).trim().to_string();
        if text.is_empty() {
            eprintln!("box: stdin prompt is empty");
            return 2;
        }
        text
    };

    let raw_dir = opts
        .dir
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")));
    let workspace = match std::fs::canonicalize(&raw_dir) {
        Ok(p) if p.is_dir() => p,
        Ok(p) => {
            eprintln!("box: workspace is not a directory: {}", p.display());
            return 2;
        }
        Err(e) => {
            eprintln!("box: invalid workspace '{}': {e}", raw_dir.display());
            return 2;
        }
    };

    let mut config = AgentConfig::detect();
    if let Some(m) = opts.model {
        config.model = m;
    }

    let started = std::time::Instant::now();
    let (tx, mut rx) = mpsc::unbounded_channel::<AgentUpdate>();
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel::<()>();
    let mut cancel_tx = Some(cancel_tx);

    let agent_handle = tokio::spawn(run_agent_task(
        config,
        workspace,
        Vec::new(),
        prompt,
        opts.mode,
        tx,
        cancel_rx,
    ));

    let mut streamed = String::new();
    let mut final_reply: Option<String> = None;
    let mut error_msg: Option<String> = None;
    let mut steps: Vec<HeadlessStepRecord> = Vec::new();
    let mut total_usage = TokenUsage::default();
    let mut ended_with_nl = true;

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c(), if cancel_tx.is_some() => {
                if let Some(c) = cancel_tx.take() {
                    let _ = c.send(());
                }
                eprintln!("\n[cancelled]");
            }
            maybe_upd = rx.recv() => {
                let Some(upd) = maybe_upd else {
                    break;
                };
                match upd {
                    AgentUpdate::StreamDelta(delta) => {
                        if !opts.json {
                            let _ = io::stdout().write_all(delta.as_bytes());
                            let _ = io::stdout().flush();
                            ended_with_nl = delta.ends_with('\n');
                        }
                        streamed.push_str(&delta);
                    }
                    AgentUpdate::AssistantReply(text) => {
                        if streamed.is_empty() && !opts.json {
                            println!("{text}");
                            ended_with_nl = true;
                        }
                        final_reply = Some(text);
                    }
                    AgentUpdate::ToolStart { name, detail } => {
                        if detail.is_empty() {
                            eprintln!("[step] {name}");
                        } else {
                            eprintln!("[step] {name} ({detail})");
                        }
                    }
                    AgentUpdate::ToolDone { name, ok, summary, .. } => {
                        let mark = if ok { "✓" } else { "✗" };
                        eprintln!("  [{mark}] {name}: {summary}");
                        steps.push(HeadlessStepRecord { name, ok, summary });
                    }
                    AgentUpdate::Confirm { title, detail, reply } => {
                        if opts.yes {
                            eprintln!("[approved --yes] {title}");
                            let _ = reply.send(true);
                        } else {
                            eprintln!("[denied — pass --yes to approve] {title}: {detail}");
                            let _ = reply.send(false);
                        }
                    }
                    AgentUpdate::Usage(u) => {
                        total_usage.prompt_tokens += u.prompt_tokens;
                        total_usage.completion_tokens += u.completion_tokens;
                        total_usage.total_tokens += u.total_tokens;
                    }
                    AgentUpdate::DockerStatus(false) => {
                        eprintln!("[warn] Docker daemon offline or unresponsive");
                    }
                    AgentUpdate::StartWatch(c) => {
                        eprintln!("[info] /watch is TUI-only; skipped watching {c}");
                    }
                    AgentUpdate::Error(msg) => {
                        eprintln!("[error] {msg}");
                        error_msg = Some(msg);
                    }
                    AgentUpdate::Cancelled => {
                        error_msg = Some("Cancelled.".to_string());
                    }
                    AgentUpdate::Finished => break,
                    _ => {}
                }
            }
        }
    }

    let _ = agent_handle.await;

    let response = final_reply.unwrap_or(streamed);
    let ok = error_msg.is_none();
    if opts.json {
        let report = HeadlessJsonReport {
            ok,
            response,
            error: error_msg,
            steps,
            usage: total_usage,
            duration_secs: (started.elapsed().as_secs_f64() * 100.0).round() / 100.0,
        };
        match serde_json::to_string_pretty(&report) {
            Ok(j) => println!("{j}"),
            Err(e) => {
                eprintln!("box: failed to serialize JSON output: {e}");
                return 1;
            }
        }
    } else if !ended_with_nl {
        println!();
    }

    if ok { 0 } else { 1 }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let action = match parse_cli_args(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("box: {e}");
            std::process::exit(2);
        }
    };

    let initial_dir = match action {
        CliAction::Help => {
            print_cli_help();
            return Ok(());
        }
        CliAction::Version => {
            println!("box {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        CliAction::Headless(opts) => {
            let code = run_headless(opts).await;
            std::process::exit(code);
        }
        CliAction::Tui(dir) => dir,
    };

    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = restore_terminal();
        default_hook(info);
    }));

    let mut terminal = setup_terminal()?;
    let result = run_app(&mut terminal, initial_dir).await;
    restore_terminal()?;

    if let Err(err) = result {
        eprintln!("BOX error: {err}");
    }
    Ok(())
}

fn setup_terminal() -> io::Result<Terminal<CrosstermBackend<Stdout>>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste
    )?;
    let backend = CrosstermBackend::new(stdout);
    Terminal::new(backend)
}

fn restore_terminal() -> io::Result<()> {
    disable_raw_mode()?;
    execute!(
        io::stdout(),
        LeaveAlternateScreen,
        DisableMouseCapture,
        DisableBracketedPaste
    )?;
    Ok(())
}

async fn run_app(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    initial_dir: Option<std::path::PathBuf>,
) -> io::Result<()> {
    let (event_tx, mut event_rx) = mpsc::unbounded_channel::<AgentUpdate>();
    let mut app = App::new(event_tx, initial_dir);

    let mut term_events = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(80));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last_docker_check = std::time::Instant::now();
    let docker_check_inflight = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut last_k8s_check = std::time::Instant::now()
        .checked_sub(Duration::from_secs(14))
        .unwrap_or_else(std::time::Instant::now);
    let k8s_check_inflight = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut needs_redraw = true;

    loop {
        if needs_redraw {
            terminal.draw(|f| ui::render(f, &mut app))?;
            needs_redraw = false;
        }

        if app.should_quit {
            break;
        }

        tokio::select! {
            _ = tick.tick() => {
                if let Some(t) = &app.toast {
                    if std::time::Instant::now() >= t.expires_at {
                        app.toast = None;
                        needs_redraw = true;
                    }
                }
                if let Some(m) = &app.containers_modal {
                    let due = !m.loading
                        && m.peek_title.is_none()
                        && m.last_refreshed
                            .map(|t| t.elapsed() >= Duration::from_secs(3))
                            .unwrap_or(false);
                    if due {
                        app.refresh_containers_modal();
                    }
                }
                if let Some(m) = &app.k8s_modal {
                    let due = !m.loading
                        && m.busy_profile.is_none()
                        && m.last_refreshed
                            .map(|t| t.elapsed() >= Duration::from_secs(5))
                            .unwrap_or(false);
                    if due {
                        app.refresh_k8s_modal();
                    }
                }
                if last_k8s_check.elapsed() >= Duration::from_secs(15)
                    && k8s_check_inflight
                        .compare_exchange(
                            false,
                            true,
                            std::sync::atomic::Ordering::SeqCst,
                            std::sync::atomic::Ordering::SeqCst,
                        )
                        .is_ok()
                {
                    last_k8s_check = std::time::Instant::now();
                    let tx = app.event_tx.clone();
                    let flag = k8s_check_inflight.clone();
                    tokio::spawn(async move {
                        let st = crate::tools::check_k8s_status_quick().await;
                        flag.store(false, std::sync::atomic::Ordering::SeqCst);
                        let _ = tx.send(crate::agent::AgentUpdate::K8sStatus(st));
                    });
                }
                if last_docker_check.elapsed() >= Duration::from_secs(10)
                    && docker_check_inflight
                        .compare_exchange(
                            false,
                            true,
                            std::sync::atomic::Ordering::SeqCst,
                            std::sync::atomic::Ordering::SeqCst,
                        )
                        .is_ok()
                {
                    last_docker_check = std::time::Instant::now();
                    let tx = app.event_tx.clone();
                    let flag = docker_check_inflight.clone();
                    tokio::spawn(async move {
                        let ok = crate::tools::check_docker_daemon_async().await;
                        flag.store(false, std::sync::atomic::Ordering::SeqCst);
                        let _ = tx.send(crate::agent::AgentUpdate::DockerStatus(ok));
                    });
                }
                if app.is_busy || app.watch_state.is_some() {
                    app.spinner_tick = app.spinner_tick.wrapping_add(1);
                    needs_redraw = true;
                }
            }
            Some(upd) = event_rx.recv() => {
                let mut changed = app.handle_update(upd);
                while let Ok(more) = event_rx.try_recv() {
                    changed |= app.handle_update(more);
                }
                if changed {
                    needs_redraw = true;
                }
            }
            Some(Ok(ev)) = term_events.next() => {
                match ev {
                    Event::Key(key) if key.kind == KeyEventKind::Press => {
                        handle_key(&mut app, key);
                        needs_redraw = true;
                    }
                    Event::Paste(text) => {
                        handle_paste(&mut app, &text);
                        needs_redraw = true;
                    }
                    Event::Mouse(mouse) => match mouse.kind {
                        MouseEventKind::ScrollUp => {
                            app.scroll_from_bottom = app.scroll_from_bottom.saturating_add(3);
                            needs_redraw = true;
                        }
                        MouseEventKind::ScrollDown => {
                            app.scroll_from_bottom = app.scroll_from_bottom.saturating_sub(3);
                            needs_redraw = true;
                        }
                        _ => {}
                    }
                    Event::Resize(_, _) => {
                        needs_redraw = true;
                    }
                    _ => {}
                }
            }
        }
    }

    Ok(())
}

fn handle_key(app: &mut App, key: KeyEvent) {
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        app.cancel_task();
        app.save_current_session();
        app.should_quit = true;
        return;
    }

    if app.containers_modal.is_some() {
        handle_containers_key(app, key);
        return;
    }

    if app.k8s_modal.is_some() {
        handle_k8s_key(app, key);
        return;
    }

    if app.setup_wizard.is_some() {
        handle_setup_key(app, key);
        return;
    }

    if app.pending_confirm.is_some() {
        handle_confirm_key(app, key);
        return;
    }

    if app.show_context_modal {
        match key.code {
            KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => {
                app.show_context_modal = false;
            }
            _ => {}
        }
        return;
    }

    if app.resume_picker.is_some() {
        handle_resume_picker_key(app, key);
        return;
    }

    if key.code == KeyCode::Esc {
        if app.is_busy {
            app.cancel_task();
        } else if !app.input.is_empty() {
            app.clear_input();
        }
        return;
    }

    let ac_matches = matching_commands(&app.input);
    let ac_open = !ac_matches.is_empty();
    let at_matches = app.matching_at_files().map(|(_, f)| f).unwrap_or_default();
    let at_open = !ac_open && !at_matches.is_empty();

    match key.code {
        KeyCode::BackTab => {
            app.permission_mode = app.permission_mode.next();
            app.show_toast(format!("Mode → {}", app.permission_mode.label()), false);
        }
        KeyCode::Tab if key.modifiers.contains(KeyModifiers::SHIFT) => {
            app.permission_mode = app.permission_mode.next();
            app.show_toast(format!("Mode → {}", app.permission_mode.label()), false);
        }
        KeyCode::Enter => {
            if key.modifiers.contains(KeyModifiers::SHIFT)
                || key.modifiers.contains(KeyModifiers::ALT)
            {
                app.insert_char('\n');
            } else if at_open {
                app.apply_at_autocomplete();
            } else if ac_open
                && ac_matches.len() > 1
                && !ac_matches
                    .iter()
                    .any(|c| c.name.eq_ignore_ascii_case(app.input.trim()))
            {
                let chosen = ac_matches[app.autocomplete_idx.min(ac_matches.len() - 1)].name;
                app.input = chosen.to_string();
                app.cursor = app.input.len();
                if chosen == "/dir" || chosen == "/model" || chosen == "/watch" {
                    app.insert_char(' ');
                } else {
                    app.submit();
                }
            } else {
                app.submit();
            }
        }
        KeyCode::Tab => {
            if ac_open {
                app.apply_autocomplete();
            } else if at_open {
                app.apply_at_autocomplete();
            }
        }
        KeyCode::Char('j') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.insert_char('\n');
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.clear_input();
        }
        KeyCode::Char('y') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.copy_last_response();
        }
        KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.open_containers_modal();
        }
        KeyCode::Char('o') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.show_step_logs = !app.show_step_logs;
            app.show_toast(
                if app.show_step_logs {
                    "Step logs expanded"
                } else {
                    "Step logs collapsed"
                },
                false,
            );
        }
        KeyCode::Up => {
            if ac_open {
                let len = ac_matches.len();
                app.autocomplete_idx = if app.autocomplete_idx == 0 {
                    len - 1
                } else {
                    app.autocomplete_idx - 1
                };
            } else if at_open {
                let len = at_matches.len();
                app.autocomplete_idx = if app.autocomplete_idx == 0 {
                    len - 1
                } else {
                    app.autocomplete_idx - 1
                };
            } else {
                app.history_prev();
            }
        }
        KeyCode::Down => {
            if ac_open {
                let len = ac_matches.len();
                app.autocomplete_idx = (app.autocomplete_idx + 1) % len;
            } else if at_open {
                let len = at_matches.len();
                app.autocomplete_idx = (app.autocomplete_idx + 1) % len;
            } else {
                app.history_next();
            }
        }
        KeyCode::PageUp => {
            app.scroll_from_bottom = app.scroll_from_bottom.saturating_add(5);
        }
        KeyCode::PageDown => {
            app.scroll_from_bottom = app.scroll_from_bottom.saturating_sub(5);
        }
        KeyCode::Left => app.move_left(),
        KeyCode::Right => app.move_right(),
        KeyCode::Home => app.move_home(),
        KeyCode::End => {
            if key.modifiers.contains(KeyModifiers::CONTROL)
                || (app.scroll_from_bottom > 0 && app.cursor == app.input.len())
            {
                app.scroll_from_bottom = 0;
            } else {
                app.move_end();
            }
        }
        KeyCode::Backspace => app.backspace(),
        KeyCode::Delete => app.delete(),
        KeyCode::Char(c) => {
            if !key.modifiers.contains(KeyModifiers::CONTROL) {
                app.insert_char(c);
            }
        }
        _ => {}
    }
}

fn handle_paste(app: &mut App, text: &str) {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    if let Some(wizard) = &mut app.setup_wizard {
        use crate::app::SetupStep;
        let single = normalized.replace('\n', "");
        match wizard.step {
            SetupStep::EnterKey => wizard.api_key.push_str(single.trim()),
            SetupStep::EnterModel => wizard.model.push_str(single.trim()),
            SetupStep::EnterBaseUrl => wizard.base_url.push_str(single.trim()),
            SetupStep::PickProvider => {}
        }
        return;
    }
    if let Some(picker) = &mut app.resume_picker {
        let single = normalized.replace('\n', " ");
        picker.query.push_str(&single);
        picker.selected = 0;
        return;
    }
    app.insert_str(&normalized);
}

fn handle_resume_picker_key(app: &mut App, key: KeyEvent) {
    let Some(mut picker) = app.resume_picker.take() else {
        return;
    };

    let count = picker.filtered().len();

    match key.code {
        KeyCode::Esc => {
            return;
        }
        KeyCode::Enter => {
            let chosen = picker
                .filtered()
                .get(picker.selected.min(count.saturating_sub(1)))
                .cloned()
                .cloned();
            if let Some(session) = chosen {
                app.load_session(session);
            }
            return;
        }
        KeyCode::Up => {
            if count > 0 {
                picker.selected = if picker.selected == 0 {
                    count - 1
                } else {
                    picker.selected - 1
                };
            }
        }
        KeyCode::Down => {
            if count > 0 {
                picker.selected = (picker.selected + 1) % count;
            }
        }
        KeyCode::PageUp => {
            picker.selected = picker.selected.saturating_sub(8);
        }
        KeyCode::PageDown => {
            if count > 0 {
                picker.selected = (picker.selected + 8).min(count - 1);
            }
        }
        KeyCode::Backspace => {
            picker.query.pop();
            picker.selected = 0;
        }
        KeyCode::Char(c) => {
            if !key.modifiers.contains(KeyModifiers::CONTROL) {
                picker.query.push(c);
                picker.selected = 0;
            }
        }
        _ => {}
    }

    app.resume_picker = Some(picker);
}

fn handle_containers_key(app: &mut App, key: KeyEvent) {
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('p') {
        app.containers_modal = None;
        return;
    }

    let Some(mut modal) = app.containers_modal.take() else {
        return;
    };

    if modal.peek_title.is_some() {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Backspace => {
                modal.peek_title = None;
                modal.peek_body = None;
                modal.peek_scroll = 0;
            }
            KeyCode::Up => {
                modal.peek_scroll = modal.peek_scroll.saturating_sub(1);
            }
            KeyCode::Down => {
                modal.peek_scroll = modal.peek_scroll.saturating_add(1);
            }
            KeyCode::PageUp => {
                modal.peek_scroll = modal.peek_scroll.saturating_sub(8);
            }
            KeyCode::PageDown => {
                modal.peek_scroll = modal.peek_scroll.saturating_add(8);
            }
            _ => {}
        }
        app.containers_modal = Some(modal);
        return;
    }

    let count = modal.items.len();
    match key.code {
        KeyCode::Esc | KeyCode::Char('q') => {
            return;
        }
        KeyCode::Up => {
            if count > 0 {
                modal.selected = if modal.selected == 0 {
                    count - 1
                } else {
                    modal.selected - 1
                };
            }
        }
        KeyCode::Down => {
            if count > 0 {
                modal.selected = (modal.selected + 1) % count;
            }
        }
        KeyCode::Char('r') | KeyCode::Char('R') => {
            app.containers_modal = Some(modal);
            app.refresh_containers_modal();
            return;
        }
        KeyCode::Char('w') | KeyCode::Char('W') => {
            if let Some(c) = modal.selected_item().map(|i| i.name.clone()) {
                app.start_watch(c.clone());
                app.show_toast(format!("Watching {c}"), false);
                return;
            }
        }
        KeyCode::Char('l') | KeyCode::Char('L') => {
            if let Some(c) = modal.selected_item().map(|i| i.name.clone()) {
                app.containers_modal = Some(modal);
                app.peek_container_logs(c);
                return;
            }
        }
        KeyCode::Char('i') | KeyCode::Char('I') => {
            if let Some(c) = modal.selected_item().map(|i| i.name.clone()) {
                app.containers_modal = Some(modal);
                app.peek_container_inspect(c);
                return;
            }
        }
        KeyCode::Char('s') | KeyCode::Char('S') => {
            if let Some(item) = modal.selected_item() {
                let name = item.name.clone();
                if item.running {
                    app.containers_modal = Some(modal);
                    app.stop_container_from_modal(name);
                    return;
                } else {
                    app.show_toast(format!("{name} is not running"), false);
                }
            }
        }
        _ => {}
    }

    app.containers_modal = Some(modal);
}

fn handle_k8s_key(app: &mut App, key: KeyEvent) {
    let Some(mut modal) = app.k8s_modal.take() else {
        return;
    };

    let count = modal.items.len();
    match key.code {
        KeyCode::Esc | KeyCode::Char('q') => {
            return;
        }
        KeyCode::Up => {
            if count > 0 {
                modal.selected = if modal.selected == 0 {
                    count - 1
                } else {
                    modal.selected - 1
                };
            }
        }
        KeyCode::Down => {
            if count > 0 {
                modal.selected = (modal.selected + 1) % count;
            }
        }
        KeyCode::Char('r') | KeyCode::Char('R') => {
            app.k8s_modal = Some(modal);
            app.refresh_k8s_modal();
            return;
        }
        KeyCode::Char('s') | KeyCode::Char('S') => {
            if modal.busy_profile.is_some() {
                app.show_toast("A cluster operation is already in progress", false);
            } else if let Some(item) = modal.selected_item() {
                let name = item.name.clone();
                if item.status.eq_ignore_ascii_case("Running") {
                    app.show_toast(format!("{name} is already running"), false);
                } else {
                    let drv = if item.driver.is_empty() || item.driver == "?" {
                        None
                    } else {
                        Some(item.driver.clone())
                    };
                    app.k8s_modal = Some(modal);
                    app.k8s_action_from_modal("start", name, drv);
                    return;
                }
            }
        }
        KeyCode::Char('x') | KeyCode::Char('X') => {
            if modal.busy_profile.is_some() {
                app.show_toast("A cluster operation is already in progress", false);
            } else if let Some(item) = modal.selected_item() {
                let name = item.name.clone();
                if item.status.eq_ignore_ascii_case("Running") {
                    app.k8s_modal = Some(modal);
                    app.k8s_action_from_modal("stop", name, None);
                    return;
                } else {
                    app.show_toast(format!("{name} is not running"), false);
                }
            }
        }
        _ => {}
    }

    app.k8s_modal = Some(modal);
}

fn handle_confirm_key(app: &mut App, key: KeyEvent) {
    let Some(mut confirm) = app.pending_confirm.take() else {
        return;
    };

    match key.code {
        KeyCode::Char('y') | KeyCode::Char('Y') => {
            let _ = confirm.reply.send(true);
        }
        KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
            let _ = confirm.reply.send(false);
        }
        KeyCode::Enter => {
            let _ = confirm.reply.send(confirm.selected_yes);
        }
        KeyCode::Left | KeyCode::Right | KeyCode::Tab => {
            confirm.selected_yes = !confirm.selected_yes;
            app.pending_confirm = Some(confirm);
        }
        _ => {
            app.pending_confirm = Some(confirm);
        }
    }
}

fn handle_setup_key(app: &mut App, key: KeyEvent) {
    use crate::app::SetupStep;
    use crate::config::ALL_PRESETS;

    let Some(mut wizard) = app.setup_wizard.take() else {
        return;
    };

    if key.code == KeyCode::Esc {
        return;
    }

    match wizard.step {
        SetupStep::PickProvider => match key.code {
            KeyCode::Up => {
                wizard.preset_idx = if wizard.preset_idx == 0 {
                    ALL_PRESETS.len() - 1
                } else {
                    wizard.preset_idx - 1
                };
            }
            KeyCode::Down => {
                wizard.preset_idx = (wizard.preset_idx + 1) % ALL_PRESETS.len();
            }
            KeyCode::Enter => {
                let p = wizard.preset();
                wizard.model = p.default_model().to_string();
                wizard.base_url = p.default_base_url().to_string();
                wizard.step = if p.needs_key() {
                    SetupStep::EnterKey
                } else {
                    SetupStep::EnterModel
                };
            }
            _ => {}
        },
        SetupStep::EnterKey => match key.code {
            KeyCode::Backspace => {
                wizard.api_key.pop();
            }
            KeyCode::Enter => {
                wizard.step = SetupStep::EnterModel;
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                wizard.api_key.push(c);
            }
            _ => {}
        },
        SetupStep::EnterModel => match key.code {
            KeyCode::Backspace => {
                wizard.model.pop();
            }
            KeyCode::Enter => {
                if wizard.preset() == crate::config::ProviderPreset::Custom {
                    wizard.step = SetupStep::EnterBaseUrl;
                } else {
                    app.apply_setup(wizard);
                    return;
                }
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                wizard.model.push(c);
            }
            _ => {}
        },
        SetupStep::EnterBaseUrl => match key.code {
            KeyCode::Backspace => {
                wizard.base_url.pop();
            }
            KeyCode::Enter => {
                app.apply_setup(wizard);
                return;
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                wizard.base_url.push(c);
            }
            _ => {}
        },
    }

    app.setup_wizard = Some(wizard);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_tui_and_help_version_flags() {
        assert_eq!(parse_cli_args(args(&[])).unwrap(), CliAction::Tui(None));
        assert_eq!(
            parse_cli_args(args(&["./proj"])).unwrap(),
            CliAction::Tui(Some(std::path::PathBuf::from("./proj")))
        );
        assert_eq!(parse_cli_args(args(&["--help"])).unwrap(), CliAction::Help);
        assert_eq!(parse_cli_args(args(&["-V"])).unwrap(), CliAction::Version);
    }

    #[test]
    fn parses_headless_options_and_rejects_bad_args() {
        let act = parse_cli_args(args(&[
            "-p",
            "check ports",
            "--dir",
            "/tmp",
            "--mode",
            "plan",
            "--model",
            "gpt-4o-mini",
            "--json",
            "--yes",
        ]))
        .unwrap();
        assert_eq!(
            act,
            CliAction::Headless(HeadlessOptions {
                prompt: Some("check ports".to_string()),
                read_stdin: false,
                dir: Some(std::path::PathBuf::from("/tmp")),
                mode: PermissionMode::Plan,
                model: Some("gpt-4o-mini".to_string()),
                json: true,
                yes: true,
            })
        );

        let stdin_act = parse_cli_args(args(&["-p", "-"])).unwrap();
        assert!(matches!(
            stdin_act,
            CliAction::Headless(HeadlessOptions {
                read_stdin: true,
                prompt: None,
                ..
            })
        ));

        assert!(parse_cli_args(args(&["--json"])).is_err());
        assert!(parse_cli_args(args(&["--unknown"])).is_err());
        assert!(parse_cli_args(args(&["-p"])).is_err());
        assert!(parse_cli_args(args(&["-p", "   "])).is_err());
        assert!(parse_cli_args(args(&["--mode", "yolo", "-p", "hi"])).is_err());
        assert!(parse_cli_args(args(&["a", "b"])).is_err());
    }

    #[test]
    fn headless_json_report_serializes_cleanly() {
        let report = HeadlessJsonReport {
            ok: true,
            response: "All good".to_string(),
            error: None,
            steps: vec![HeadlessStepRecord {
                name: "inspect_repo".to_string(),
                ok: true,
                summary: "Inspected".to_string(),
            }],
            usage: TokenUsage {
                prompt_tokens: 100,
                completion_tokens: 25,
                total_tokens: 125,
            },
            duration_secs: 1.23,
        };
        let s = serde_json::to_string(&report).unwrap();
        assert!(s.contains("\"ok\":true"));
        assert!(!s.contains("\"error\""));
        assert!(s.contains("\"inspect_repo\""));
    }
}
