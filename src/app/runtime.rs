//! Terminal lifecycle, panic/signal restoration, file logging, and async TEA event loop.

use std::fs;
use std::io;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use color_eyre::eyre::{Result, WrapErr};
use crossterm::cursor::{Hide, Show};
use crossterm::event::{Event, EventStream, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use futures::StreamExt;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use tokio::sync::mpsc;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::EnvFilter;

use crate::app::{App, Effect, Msg, Toast, ToastLevel, update};
use crate::backend::{DEFAULT_LIST_FIELDS, JiraBackend};
use crate::config::default_log_dir;
use crate::ui;

/// Initializes structured tracing output to a rolling log file in the platform state/cache dir.
///
/// Logs are never written to stdout/stderr so they cannot corrupt the terminal UI.
pub fn init_logging(log_level: &str) -> Result<WorkerGuard> {
    let log_dir = default_log_dir();
    fs::create_dir_all(&log_dir)
        .with_context(|| format!("failed to create log directory {}", log_dir.display()))?;

    let file_appender = tracing_appender::rolling::daily(&log_dir, "jtui.log");
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);

    let filter = EnvFilter::try_new(log_level).unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(non_blocking)
        .with_ansi(false)
        .try_init();

    tracing::info!(log_dir = %log_dir.display(), "jtui logging initialized");
    Ok(guard)
}

/// Restores terminal raw mode, alternate screen, and cursor visibility.
pub fn restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(io::stdout(), LeaveAlternateScreen, Show);
}

/// Installs a panic hook that always restores the terminal before printing the panic report.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        restore_terminal();
        previous(panic_info);
    }));
}

/// RAII guard that enters raw mode and alternate screen and always restores on drop.
struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> Result<Self> {
        enable_raw_mode().wrap_err("failed to enable terminal raw mode")?;
        if let Err(err) = execute!(io::stdout(), EnterAlternateScreen, Hide) {
            let _ = disable_raw_mode();
            return Err(err).wrap_err("failed to enter alternate screen");
        }
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

/// Runs the interactive TEA event loop until the user quits or a termination signal arrives.
pub async fn run_tui(mut app: App, backend: Arc<dyn JiraBackend>) -> Result<()> {
    install_panic_hook();
    let _guard = TerminalGuard::enter()?;

    let stdout = io::stdout();
    let term_backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(term_backend)?;
    terminal.clear()?;

    if let Ok(size) = terminal.size() {
        app.terminal_size = (size.width, size.height);
    }

    let (tx, mut rx) = mpsc::unbounded_channel::<Msg>();
    let mut events = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_secs(30));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    // Kick off initial API requests (`myself` + default filter search).
    let initial_effects = app.startup_effects();
    spawn_effects(initial_effects, &backend, &tx);

    terminal.draw(|frame| ui::view(frame, &app))?;

    #[cfg(unix)]
    let mut sigterm =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();

    while !app.should_quit {
        let mut needs_redraw = false;

        tokio::select! {
            maybe_event = events.next() => {
                match maybe_event {
                    Some(Ok(Event::Key(key))) if key.kind == KeyEventKind::Press => {
                        let effects = update(&mut app, Msg::Key(key));
                        spawn_effects(effects, &backend, &tx);
                        needs_redraw = true;
                    }
                    Some(Ok(Event::Resize(w, h))) => {
                        let effects = update(&mut app, Msg::Resize(w, h));
                        spawn_effects(effects, &backend, &tx);
                        needs_redraw = true;
                    }
                    Some(Ok(_)) => {}
                    Some(Err(err)) => {
                        tracing::error!(error = %err, "terminal event stream error");
                        break;
                    }
                    None => break,
                }
            }
            Some(msg) = rx.recv() => {
                let effects = update(&mut app, msg);
                spawn_effects(effects, &backend, &tx);
                needs_redraw = true;
            }
            _ = tick.tick() => {
                let now_unix_secs = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(app.now_unix_secs);
                let _ = update(&mut app, Msg::Tick { now_unix_secs });
                needs_redraw = true;
            }
            _ = tokio::signal::ctrl_c() => {
                let _ = update(&mut app, Msg::Quit);
            }
            _ = wait_sigterm(&mut sigterm) => {
                tracing::info!("received SIGTERM; shutting down cleanly");
                let _ = update(&mut app, Msg::Quit);
            }
        }

        if app.should_quit {
            break;
        }

        if needs_redraw {
            terminal.draw(|frame| ui::view(frame, &app))?;
        }
    }

    Ok(())
}

#[cfg(unix)]
async fn wait_sigterm(signal: &mut Option<tokio::signal::unix::Signal>) {
    match signal {
        Some(sig) => {
            let _ = sig.recv().await;
        }
        None => std::future::pending::<()>().await,
    }
}

#[cfg(not(unix))]
async fn wait_sigterm(_signal: &mut Option<()>) {
    std::future::pending::<()>().await;
}

fn spawn_effects(
    effects: Vec<Effect>,
    backend: &Arc<dyn JiraBackend>,
    tx: &mpsc::UnboundedSender<Msg>,
) {
    for effect in effects {
        let backend = Arc::clone(backend);
        let tx = tx.clone();
        tokio::spawn(async move {
            match effect {
                Effect::FetchMyself => {
                    let result = backend.myself().await.map_err(|e| e.to_string());
                    let _ = tx.send(Msg::MyselfLoaded(result));
                }
                Effect::Search {
                    seq,
                    jql,
                    cursor,
                    append,
                } => {
                    let result = backend
                        .search(&jql, DEFAULT_LIST_FIELDS, cursor.as_ref())
                        .await
                        .map_err(|e| e.to_string());
                    let _ = tx.send(Msg::SearchLoaded {
                        seq,
                        append,
                        result,
                    });
                }
                Effect::FetchIssue { seq, key } => {
                    let result = backend.issue(&key).await.map_err(|e| e.to_string());
                    let _ = tx.send(Msg::IssueLoaded { seq, key, result });
                }
                Effect::FetchComments {
                    seq,
                    key,
                    cursor,
                    append,
                } => {
                    let result = backend
                        .comments(&key, cursor.as_ref())
                        .await
                        .map_err(|e| e.to_string());
                    let _ = tx.send(Msg::CommentsLoaded {
                        seq,
                        key,
                        append,
                        result,
                    });
                }
                Effect::FetchPreview { key } => {
                    let result = backend.issue(&key).await.map_err(|e| e.to_string());
                    let _ = tx.send(Msg::PreviewLoaded { key, result });
                }
                Effect::OpenBrowser { url, key } => {
                    let toast =
                        tokio::task::spawn_blocking(move || open_url_in_browser(&url, &key))
                            .await
                            .unwrap_or_else(|err| Toast {
                                message: format!("Browser task failed: {err}"),
                                level: ToastLevel::Error,
                            });
                    let _ = tx.send(Msg::ActionFeedback(toast));
                }
                Effect::CopyToClipboard { label, text } => {
                    let toast =
                        tokio::task::spawn_blocking(move || copy_to_clipboard(label, &text))
                            .await
                            .unwrap_or_else(|err| Toast {
                                message: format!("Clipboard task failed: {err}"),
                                level: ToastLevel::Error,
                            });
                    let _ = tx.send(Msg::ActionFeedback(toast));
                }
            }
        });
    }
}

fn open_url_in_browser(url: &str, key: &str) -> Toast {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Toast {
            message: format!("Cannot open non-HTTP URL for {key}"),
            level: ToastLevel::Error,
        };
    }

    #[cfg(target_os = "macos")]
    let spawn_result = Command::new("open").arg(url).spawn();

    #[cfg(target_os = "linux")]
    let spawn_result = Command::new("xdg-open").arg(url).spawn();

    #[cfg(target_os = "windows")]
    let spawn_result = Command::new("cmd").args(["/C", "start", "", url]).spawn();

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    let spawn_result: io::Result<std::process::Child> = Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "unsupported platform for browser launch",
    ));

    match spawn_result {
        Ok(_) => Toast {
            message: format!("Opened {key} in browser"),
            level: ToastLevel::Info,
        },
        Err(err) => Toast {
            message: format!("Failed to open browser: {err}"),
            level: ToastLevel::Error,
        },
    }
}

fn copy_to_clipboard(label: &'static str, text: &str) -> Toast {
    match arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text.to_string())) {
        Ok(()) => Toast {
            message: format!("Copied {label}: {text}"),
            level: ToastLevel::Info,
        },
        Err(err) => Toast {
            message: format!("Clipboard unavailable ({label}): {err}"),
            level: ToastLevel::Error,
        },
    }
}
