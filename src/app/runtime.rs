//! Terminal lifecycle, panic/signal restoration, file logging, and async TEA event loop.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use color_eyre::eyre::{Result, WrapErr};
use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    DisableBracketedPaste, EnableBracketedPaste, Event, EventStream, KeyEventKind,
    PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use futures::StreamExt;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Size;
use ratatui_image::picker::ProtocolType;
use tokio::sync::mpsc;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::EnvFilter;

use crate::app::composer::{resolve_editor_command, split_editor_command};
use crate::app::media_state::{EncodeTarget, EncodedImage, ImageLoadState, kitty_clear_sequence};
use crate::app::terminal::{
    KEYBOARD_ENHANCEMENT_FLAGS, ResilientBackend, TerminalSuspendOps, detect_keyboard_enhancement,
    init_fullscreen_terminal, suspend_for_editor_with,
};
use crate::app::{
    App, Effect, MINE_FILTER_NAME, Msg, Toast, ToastLevel, format_token_resolution_error, update,
};
use crate::backend::{
    BackendError, DEFAULT_LIST_FIELDS, JiraBackend, connect_profile, connect_profile_with_cache,
};
use crate::cache::{CacheHydration, CacheStore};
use crate::config::{
    ProfileConfig, SavedFilter, append_profile_to_file, default_log_dir, mine_all_statuses_jql,
    set_default_profile_in_file,
};
use crate::doc::links::{escape_control_chars, validate_openable_url};
use crate::domain::{Attachment, DeploymentType};
use crate::media::{
    DecodedImage, DiskCache, cleanup_temp_paste_file, decode_image_bytes, detect_picker,
    encode_inline_sliced, encode_thumbnail, encode_viewer, open_path_with_os,
    read_clipboard_for_composer, sanitize_attachment_id, save_bytes_to_downloads, site_hash,
};
use crate::ui;
use crate::ui::form::FormSubmitError;
use crate::ui::theme::detect_color_depth;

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

/// Tracks whether Kitty keyboard enhancement flags are currently pushed on the active terminal.
///
/// Checked atomically by [`restore_terminal`] (including from the panic hook) and [`TerminalGuard`]
/// so flags are popped on every exit path and never left enabled in the user's shell.
static KEYBOARD_ENHANCEMENT_PUSHED: AtomicBool = AtomicBool::new(false);

/// Tracks whether terminal bracketed paste mode (`CSI ? 2004 h`) is currently enabled.
static BRACKETED_PASTE_ENABLED: AtomicBool = AtomicBool::new(false);

fn enable_bracketed_paste_mode() -> io::Result<()> {
    execute!(io::stdout(), EnableBracketedPaste)?;
    BRACKETED_PASTE_ENABLED.store(true, Ordering::SeqCst);
    Ok(())
}

fn disable_bracketed_paste_if_active() {
    if BRACKETED_PASTE_ENABLED.swap(false, Ordering::SeqCst) {
        let _ = execute!(io::stdout(), DisableBracketedPaste);
    }
}

fn push_keyboard_enhancement_flags() -> io::Result<()> {
    execute!(
        io::stdout(),
        PushKeyboardEnhancementFlags(KEYBOARD_ENHANCEMENT_FLAGS)
    )?;
    KEYBOARD_ENHANCEMENT_PUSHED.store(true, Ordering::SeqCst);
    Ok(())
}

fn pop_keyboard_enhancement_flags_if_active() {
    if KEYBOARD_ENHANCEMENT_PUSHED.swap(false, Ordering::SeqCst) {
        let _ = execute!(io::stdout(), PopKeyboardEnhancementFlags);
    }
}

/// Restores bracketed paste, keyboard enhancement flags, alternate screen, cursor visibility, and raw mode.
pub fn restore_terminal() {
    disable_bracketed_paste_if_active();
    pop_keyboard_enhancement_flags_if_active();
    let _ = execute!(io::stdout(), LeaveAlternateScreen, Show);
    let _ = disable_raw_mode();
}

/// Installs a panic hook that always restores the terminal before printing the panic report.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        restore_terminal();
        previous(panic_info);
    }));
}

/// RAII guard that enters raw mode (and optionally the alternate screen) and always restores on drop.
struct TerminalGuard {
    in_alt_screen: bool,
}

impl TerminalGuard {
    /// Enters raw mode first so crossterm snapshots the original shell termios before any
    /// startup stdio queries run (protecting against termios leaks when a query times out).
    fn enter_raw() -> Result<Self> {
        enable_raw_mode().wrap_err("failed to enable terminal raw mode")?;
        Ok(Self {
            in_alt_screen: false,
        })
    }

    /// Switches to the alternate screen buffer and hides the terminal cursor.
    fn enter_alternate_screen(&mut self) -> Result<()> {
        execute!(io::stdout(), EnterAlternateScreen, Hide)
            .wrap_err("failed to enter alternate screen")?;
        self.in_alt_screen = true;
        Ok(())
    }

    /// Pushes [`KEYBOARD_ENHANCEMENT_FLAGS`] on the alternate screen, logging and falling back cleanly on error.
    fn enable_keyboard_enhancement(&mut self) -> bool {
        match push_keyboard_enhancement_flags() {
            Ok(()) => true,
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "failed to push keyboard enhancement flags; continuing without enhanced keyboard mode"
                );
                false
            }
        }
    }
    /// Enables terminal bracketed paste mode on the alternate screen, logging on failure.
    fn enable_bracketed_paste(&mut self) {
        if let Err(err) = enable_bracketed_paste_mode() {
            tracing::warn!(
                error = %err,
                "failed to enable bracketed paste mode; continuing without bracketed paste"
            );
        }
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if self.in_alt_screen {
            restore_terminal();
        } else {
            disable_bracketed_paste_if_active();
            pop_keyboard_enhancement_flags_if_active();
            let _ = execute!(io::stdout(), Show);
            let _ = disable_raw_mode();
        }
    }
}

/// Runs the interactive TEA event loop until the user quits or a termination signal arrives.
pub async fn run_tui(app: App, backend: Arc<dyn JiraBackend>) -> Result<()> {
    run_tui_with_cache(app, backend, None).await
}

/// Runs the interactive TEA event loop with an optional per-profile SQLite [`CacheStore`].
pub async fn run_tui_with_cache(
    mut app: App,
    backend: Arc<dyn JiraBackend>,
    cache: Option<Arc<CacheStore>>,
) -> Result<()> {
    install_panic_hook();

    let color_depth = detect_color_depth();
    tracing::info!(?color_depth, "detected terminal colour depth");
    app.color_depth = color_depth;

    let mut guard = TerminalGuard::enter_raw()?;

    // Query terminal image graphics capabilities before entering the alternate screen.
    let picker_init = detect_picker(&app.config.ui.image_protocol);
    tracing::info!(
        configured = ?picker_init.configured,
        resolved = ?picker_init.resolved,
        fallback_warning = ?picker_init.fallback_warning,
        "initialized terminal image protocol picker"
    );
    app.set_picker_init(picker_init);

    // Probe Kitty keyboard enhancement support with a short bounded timeout before EventStream starts.
    let kb_init = detect_keyboard_enhancement();
    tracing::info!(
        supported = kb_init.supported,
        warning = ?kb_init.warning,
        "probed terminal keyboard enhancement support"
    );

    let max_cache_bytes = app
        .config
        .ui
        .image_cache_max_mb
        .saturating_mul(1024 * 1024)
        .max(1024 * 1024);
    let disk_cache = Arc::new(DiskCache::for_site(&app.base_url, max_cache_bytes));

    guard.enter_alternate_screen()?;
    let keyboard_enhanced = if kb_init.supported {
        guard.enable_keyboard_enhancement()
    } else {
        false
    };
    guard.enable_bracketed_paste();
    app.keyboard_enhanced = keyboard_enhanced;
    app.show_cmd_p_hint = cfg!(target_os = "macos") && keyboard_enhanced;

    let stdout = io::stdout();
    let term_backend = CrosstermBackend::new(stdout);
    let (mut terminal, viewport_init) = init_fullscreen_terminal(term_backend)?;
    app.terminal_size = (viewport_init.size.width, viewport_init.size.height);

    let (mut session, mut rx) =
        RuntimeSession::new(backend, disk_cache, cache, max_cache_bytes, app.profile_gen);
    let mut events = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_secs(30));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut toast_tick = tokio::time::interval(Duration::from_secs(1));
    toast_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut spinner_tick = tokio::time::interval(Duration::from_millis(120));
    spinner_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    // Kick off initial API requests (`myself` + default filter search).
    let initial_effects = app.startup_effects();
    session.spawn_effects(initial_effects, &app);

    terminal.draw(|frame| ui::view(frame, &app))?;

    #[cfg(unix)]
    let mut sigterm =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
    #[cfg(not(unix))]
    let mut sigterm: Option<()> = None;

    while !app.should_quit {
        let mut needs_redraw = false;
        let mut pending_editor: Option<(u64, String, String)> = None;

        tokio::select! {
            maybe_event = events.next() => {
                match maybe_event {
                    Some(Ok(Event::Key(key))) if key.kind == KeyEventKind::Press => {
                        let effects = update(&mut app, Msg::Key(key));
                        let (editor_req, async_effects) = split_editor_effects(effects);
                        pending_editor = editor_req;
                        session.spawn_effects(async_effects, &app);
                        needs_redraw = true;
                    }
                    Some(Ok(Event::Paste(text))) => {
                        let effects = update(&mut app, Msg::Paste(text));
                        let (editor_req, async_effects) = split_editor_effects(effects);
                        pending_editor = editor_req;
                        session.spawn_effects(async_effects, &app);
                        needs_redraw = true;
                    }
                    Some(Ok(Event::Resize(w, h))) => {
                        terminal.backend().set_fallback_size(Size::new(w, h));
                        let effects = update(&mut app, Msg::Resize(w, h));
                        let (editor_req, async_effects) = split_editor_effects(effects);
                        pending_editor = editor_req;
                        session.spawn_effects(async_effects, &app);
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
            Some(prepared) = session.recv_prepared_switch() => {
                let follow_up = session.commit_prepared_switch(&mut app, prepared);
                let (editor_req, async_effects) = split_editor_effects(follow_up);
                pending_editor = editor_req;
                session.spawn_effects(async_effects, &app);
                needs_redraw = true;
            }
            Some(msg) = rx.recv() => {
                let effects = update(&mut app, msg);
                let (editor_req, async_effects) = split_editor_effects(effects);
                pending_editor = editor_req;
                session.spawn_effects(async_effects, &app);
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
            _ = toast_tick.tick(), if app.toast_expires_at.is_some() => {
                let had_toast = app.toast.is_some();
                let now_unix_secs = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(app.now_unix_secs);
                let _ = update(&mut app, Msg::Tick { now_unix_secs });
                if had_toast && app.toast.is_none() {
                    needs_redraw = true;
                }
            }
            _ = spinner_tick.tick(), if app.is_loading() => {
                let _ = update(&mut app, Msg::SpinnerTick);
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

        if let Some((seq, issue_key, initial_text)) = pending_editor {
            // Release stdin from crossterm's EventStream while the external editor owns the TTY.
            drop(events);
            let (editor_result, still_enhanced) = run_external_editor_suspended(
                &mut terminal,
                app.keyboard_enhanced,
                &issue_key,
                seq,
                &initial_text,
            );
            app.keyboard_enhanced = still_enhanced;
            app.show_cmd_p_hint = cfg!(target_os = "macos") && still_enhanced;
            events = EventStream::new();
            let follow_up = update(
                &mut app,
                Msg::ExternalEditorFinished {
                    seq,
                    result: editor_result,
                },
            );
            let (_, async_effects) = split_editor_effects(follow_up);
            session.spawn_effects(async_effects, &app);
            needs_redraw = true;
        }

        if app.should_quit {
            break;
        }

        if needs_redraw {
            if app.take_needs_terminal_clear() {
                if app.media.resolved_protocol == Some(ProtocolType::Kitty) {
                    let is_tmux = std::env::var_os("TMUX").is_some_and(|v| !v.is_empty())
                        || app
                            .media
                            .picker
                            .as_ref()
                            .is_some_and(ratatui_image::picker::Picker::tmux_detected);
                    let mut out = io::stdout();
                    let _ = out.write_all(kitty_clear_sequence(is_tmux));
                    let _ = out.flush();
                }
                let _ = terminal.clear();
            }
            terminal.draw(|frame| ui::view(frame, &app))?;
        }
    }

    Ok(())
}

/// Prepared backend, SQLite cache, attachment cache, and hydration ready to commit a profile switch.
pub struct PreparedProfileSwitch {
    /// Monotonic switch request sequence number.
    pub seq: u64,
    /// Target profile name.
    pub profile_name: String,
    /// Target profile configuration.
    pub profile: ProfileConfig,
    /// Connected Jira backend for the target profile.
    pub backend: Arc<dyn JiraBackend>,
    /// Opened per-profile SQLite cache, if available.
    pub cache: Option<Arc<CacheStore>>,
    /// Per-site attachment disk cache for the target profile.
    pub disk_cache: Arc<DiskCache>,
    /// Detected Jira deployment flavour.
    pub deployment: DeploymentType,
    /// Optional offline fallback reason if `serverInfo` failed with a cached deployment.
    pub offline_reason: Option<String>,
    /// Synchronously loaded cache hydration for instant UI rendering.
    pub hydration: CacheHydration,
}

/// Stateful async effect runner managing the active backend, per-profile caches, and generation
/// isolation across live profile switches (shared by `run_tui_with_cache` and integration tests).
pub struct RuntimeSession {
    backend: Arc<dyn JiraBackend>,
    disk_cache: Arc<DiskCache>,
    sqlite_cache: Option<Arc<CacheStore>>,
    max_cache_bytes: u64,
    cache_root: Option<PathBuf>,
    user_search_seqs: Arc<Mutex<HashMap<String, u64>>>,
    active_profile_gen: Arc<AtomicU64>,
    in_flight: Vec<tokio::task::JoinHandle<()>>,
    tx: mpsc::UnboundedSender<Msg>,
    switch_tx: mpsc::UnboundedSender<PreparedProfileSwitch>,
    switch_rx: mpsc::UnboundedReceiver<PreparedProfileSwitch>,
}

impl RuntimeSession {
    /// Creates a new [`RuntimeSession`] and returns `(session, msg_rx)`.
    #[must_use]
    pub fn new(
        backend: Arc<dyn JiraBackend>,
        disk_cache: Arc<DiskCache>,
        sqlite_cache: Option<Arc<CacheStore>>,
        max_cache_bytes: u64,
        initial_profile_gen: u64,
    ) -> (Self, mpsc::UnboundedReceiver<Msg>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let (switch_tx, switch_rx) = mpsc::unbounded_channel();
        let session = Self {
            backend,
            disk_cache,
            sqlite_cache,
            max_cache_bytes,
            cache_root: None,
            user_search_seqs: Arc::new(Mutex::new(HashMap::new())),
            active_profile_gen: Arc::new(AtomicU64::new(initial_profile_gen)),
            in_flight: Vec::new(),
            tx,
            switch_tx,
            switch_rx,
        };
        (session, rx)
    }

    /// Overrides the root directory where per-profile SQLite and attachment caches are opened
    /// (used by integration tests so real user cache directories are never touched).
    #[must_use]
    pub fn with_cache_root(mut self, cache_root: PathBuf) -> Self {
        self.cache_root = Some(cache_root);
        self
    }

    /// Returns a reference to the currently active [`JiraBackend`].
    #[must_use]
    pub fn backend(&self) -> &Arc<dyn JiraBackend> {
        &self.backend
    }

    /// Returns a reference to the currently active per-profile [`CacheStore`], if open.
    #[must_use]
    pub fn sqlite_cache(&self) -> Option<&Arc<CacheStore>> {
        self.sqlite_cache.as_ref()
    }

    /// Awaits the next prepared profile switch from background connection tasks.
    pub async fn recv_prepared_switch(&mut self) -> Option<PreparedProfileSwitch> {
        self.switch_rx.recv().await
    }

    /// Commits a prepared profile switch: aborts old profile tasks, swaps backend & caches,
    /// advances the generation barrier, updates `app`, and returns fresh startup effects.
    pub fn commit_prepared_switch(
        &mut self,
        app: &mut App,
        prepared: PreparedProfileSwitch,
    ) -> Vec<Effect> {
        if !app.accepts_profile_switch(prepared.seq) {
            return Vec::new();
        }

        // Cancel in-flight profile-scoped tasks from the previous profile so no further work
        // hits the old backend or old cache.
        for handle in self.in_flight.drain(..) {
            handle.abort();
        }
        if let Ok(mut seqs) = self.user_search_seqs.lock() {
            seqs.clear();
        }

        let next_gen = app.profile_gen.saturating_add(1);
        self.active_profile_gen.store(next_gen, Ordering::Release);
        self.backend = prepared.backend;
        self.disk_cache = prepared.disk_cache;
        let cache_enabled = prepared.cache.is_some();
        self.sqlite_cache = prepared.cache;

        update(
            app,
            Msg::ProfileSwitchCommitted {
                seq: prepared.seq,
                profile_name: prepared.profile_name,
                profile: Box::new(prepared.profile),
                deployment: prepared.deployment,
                offline_reason: prepared.offline_reason,
                hydration: Box::new(prepared.hydration),
                cache_enabled,
            },
        )
    }

    /// Spawns asynchronous [`Effect`] tasks tagged with `app.profile_gen`.
    pub fn spawn_effects(&mut self, effects: Vec<Effect>, app: &App) {
        self.in_flight.retain(|h| !h.is_finished());
        let profile_gen = app.profile_gen;
        self.active_profile_gen
            .store(profile_gen, Ordering::Release);

        let media = &app.media;
        let encode_options = app.image_encode_options();
        for effect in effects {
            match effect {
                Effect::SwitchProfile {
                    seq,
                    from_gen: _,
                    profile_name,
                    profile,
                } => {
                    let tx = self.tx.clone();
                    let switch_tx = self.switch_tx.clone();
                    let cache_root = self.cache_root.clone();
                    let max_cache_bytes = self.max_cache_bytes;
                    tokio::spawn(async move {
                        let prepared = prepare_profile_switch(
                            seq,
                            profile_name.clone(),
                            *profile,
                            cache_root,
                            max_cache_bytes,
                        )
                        .await;
                        match prepared {
                            Ok(bundle) => {
                                let _ = switch_tx.send(bundle);
                            }
                            Err(error) => {
                                let _ = tx.send(Msg::ProfileSwitchFailed {
                                    seq,
                                    profile_name,
                                    error,
                                });
                            }
                        }
                    });
                    continue;
                }
                Effect::SetDefaultProfile {
                    config_path,
                    profile_name,
                } => {
                    let tx = self.tx.clone();
                    tokio::spawn(async move {
                        let name_for_work = profile_name.clone();
                        let result = tokio::task::spawn_blocking(move || {
                            set_default_profile_in_file(&config_path, &name_for_work)
                                .map_err(|e| e.to_string())
                        })
                        .await
                        .unwrap_or_else(|err| Err(format!("config write worker failed: {err}")));
                        let _ = tx.send(Msg::ProfileDefaultSaved {
                            profile_name,
                            result,
                        });
                    });
                    continue;
                }
                Effect::TestProfileConnection { seq, profile } => {
                    let tx = self.tx.clone();
                    tokio::spawn(async move {
                        let result = test_profile_connection(*profile).await;
                        let _ = tx.send(Msg::ProfileTestResult { seq, result });
                    });
                    continue;
                }
                Effect::SaveNewProfile {
                    seq,
                    config_path,
                    profile_name,
                    profile,
                } => {
                    let tx = self.tx.clone();
                    tokio::spawn(async move {
                        let name_for_work = profile_name.clone();
                        let profile_for_work = (*profile).clone();
                        let result = tokio::task::spawn_blocking(move || {
                            append_profile_to_file(&config_path, &name_for_work, &profile_for_work)
                                .map_err(|e| e.to_string())
                        })
                        .await
                        .unwrap_or_else(|err| Err(format!("config write worker failed: {err}")));
                        let _ = tx.send(Msg::ProfileSaved {
                            seq,
                            profile_name,
                            profile,
                            result,
                        });
                    });
                    continue;
                }
                _ => {}
            }

            let backend = Arc::clone(&self.backend);
            let disk_cache = Arc::clone(&self.disk_cache);
            let sqlite_cache = self.sqlite_cache.clone();
            let user_search_seqs = Arc::clone(&self.user_search_seqs);
            let active_gen = Arc::clone(&self.active_profile_gen);
            let tx = self.tx.clone();

            // Record latest user-search sequence synchronously so superseded debounced tasks skip HTTP.
            if let Effect::SearchAssignableUsers {
                ref field_key, seq, ..
            } = effect
                && let Ok(mut map) = user_search_seqs.lock()
            {
                map.insert(field_key.clone(), seq);
            }

            // Snapshot picker + decoded image synchronously before spawning for EncodeImage effects.
            let encode_inputs = match &effect {
                Effect::EncodeImage { target } => {
                    let picker = media.picker.clone();
                    let image = match media.images.get(target.attachment_id()) {
                        Some(ImageLoadState::Ready(decoded)) => Some(Arc::clone(&decoded.image)),
                        _ => None,
                    };
                    Some((picker, image))
                }
                _ => None,
            };

            let handle = tokio::spawn(async move {
                let send_msg = |msg: Msg| {
                    if active_gen.load(Ordering::Acquire) == profile_gen {
                        let _ = tx.send(Msg::ForProfile {
                            profile_gen,
                            msg: Box::new(msg),
                        });
                    }
                };
                match effect {
                    Effect::FetchMyself => {
                        let result = backend.myself().await.map_err(|e| e.to_string());
                        if active_gen.load(Ordering::Acquire) == profile_gen
                            && let (Ok(user), Some(store)) = (&result, sqlite_cache)
                        {
                            let user_clone = user.clone();
                            let now = current_unix_secs();
                            let _ = tokio::task::spawn_blocking(move || {
                                if let Err(err) = store.save_current_user(&user_clone, now) {
                                    tracing::warn!(error = %err, "failed to cache current_user");
                                }
                            })
                            .await;
                        }
                        send_msg(Msg::MyselfLoaded(result));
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
                        if active_gen.load(Ordering::Acquire) == profile_gen
                            && let (Ok(page), Some(store)) = (&result, sqlite_cache)
                        {
                            let jql_clone = jql.clone();
                            let issues = page.issues.clone();
                            let total = page.total;
                            let is_last = page.is_last;
                            let now = current_unix_secs();
                            let _ = tokio::task::spawn_blocking(move || {
                                let res = if append {
                                    store.append_search_results(
                                        &jql_clone, &issues, total, is_last, now,
                                    )
                                } else {
                                    store.save_search_results(
                                        None, &jql_clone, &issues, total, is_last, now,
                                    )
                                };
                                if let Err(err) = res {
                                    tracing::warn!(error = %err, "failed to cache search results");
                                }
                            })
                            .await;
                        }
                        send_msg(Msg::SearchLoaded {
                            seq,
                            append,
                            result,
                        });
                    }
                    Effect::FetchIssue { seq, key } => {
                        let result = backend.issue(&key).await.map_err(|e| e.to_string());
                        if active_gen.load(Ordering::Acquire) == profile_gen
                            && let (Ok(issue), Some(store)) = (&result, sqlite_cache)
                        {
                            let issue_clone = issue.clone();
                            let now = current_unix_secs();
                            let _ = tokio::task::spawn_blocking(move || {
                                if let Err(err) = store.upsert_issue_full(&issue_clone, now) {
                                    tracing::warn!(error = %err, key = %issue_clone.key, "failed to cache issue");
                                }
                            })
                            .await;
                        }
                        send_msg(Msg::IssueLoaded { seq, key, result });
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
                        if active_gen.load(Ordering::Acquire) == profile_gen
                            && let (Ok(page), Some(store)) = (&result, sqlite_cache)
                        {
                            let key_clone = key.clone();
                            let comments = page.comments.clone();
                            let total = page.total;
                            let now = current_unix_secs();
                            let _ = tokio::task::spawn_blocking(move || {
                                let res = if append {
                                    store.append_comments(&key_clone, &comments, total, now)
                                } else {
                                    store.save_comments(&key_clone, &comments, total, now)
                                };
                                if let Err(err) = res {
                                    tracing::warn!(error = %err, key = %key_clone, "failed to cache comments");
                                }
                            })
                            .await;
                        }
                        send_msg(Msg::CommentsLoaded {
                            seq,
                            key,
                            append,
                            result,
                        });
                    }
                    Effect::FetchPreview { key } => {
                        let result = backend.issue(&key).await.map_err(|e| e.to_string());
                        if active_gen.load(Ordering::Acquire) == profile_gen
                            && let (Ok(issue), Some(store)) = (&result, sqlite_cache)
                        {
                            let issue_clone = issue.clone();
                            let now = current_unix_secs();
                            let _ = tokio::task::spawn_blocking(move || {
                                if let Err(err) = store.upsert_issue_full(&issue_clone, now) {
                                    tracing::warn!(error = %err, key = %issue_clone.key, "failed to cache preview issue");
                                }
                            })
                            .await;
                        }
                        send_msg(Msg::PreviewLoaded { key, result });
                    }
                    Effect::LoadAttachmentImage { attachment } => {
                        let att_id = attachment.id.clone();
                        let result =
                            load_and_decode_attachment(attachment, backend, disk_cache).await;
                        send_msg(Msg::AttachmentDecoded {
                            attachment_id: att_id,
                            result,
                        });
                    }
                    Effect::EncodeImage { target } => {
                        let Some((Some(picker), Some(image))) = encode_inputs else {
                            send_msg(Msg::ImageEncoded {
                                target,
                                result: Err("image not ready or protocol disabled".to_string()),
                            });
                            return;
                        };
                        let target_for_work = target.clone();
                        let result = tokio::task::spawn_blocking(move || match target_for_work {
                            EncodeTarget::Inline(k) => encode_inline_sliced(
                                &picker,
                                &image,
                                k.width,
                                k.height,
                                encode_options,
                            )
                            .map(EncodedImage::Inline)
                            .map_err(|e| e.to_string()),
                            EncodeTarget::Thumbnail(k) => {
                                encode_thumbnail(&picker, &image, k.width, k.height, encode_options)
                                    .map(EncodedImage::Fixed)
                                    .map_err(|e| e.to_string())
                            }
                            EncodeTarget::Viewer(k) => encode_viewer(
                                &picker,
                                &image,
                                k.width,
                                k.height,
                                k.zoom_pct,
                                encode_options,
                            )
                            .map(EncodedImage::Fixed)
                            .map_err(|e| e.to_string()),
                        })
                        .await
                        .unwrap_or_else(|err| Err(format!("encode worker failed: {err}")));
                        send_msg(Msg::ImageEncoded { target, result });
                    }
                    Effect::OpenAttachmentFile { attachment } => {
                        let toast = open_attachment_with_os(attachment, backend, disk_cache).await;
                        send_msg(Msg::ActionFeedback(toast));
                    }
                    Effect::SaveAttachmentToDownloads { attachment } => {
                        let toast =
                            save_attachment_to_downloads(attachment, backend, disk_cache).await;
                        send_msg(Msg::ActionFeedback(toast));
                    }
                    Effect::OpenBrowser { url, key } => {
                        let toast =
                            tokio::task::spawn_blocking(move || open_url_in_browser(&url, &key))
                                .await
                                .unwrap_or_else(|err| Toast {
                                    message: format!("Browser task failed: {err}"),
                                    level: ToastLevel::Error,
                                });
                        send_msg(Msg::ActionFeedback(toast));
                    }
                    Effect::CopyToClipboard { label, text } => {
                        let toast =
                            tokio::task::spawn_blocking(move || copy_to_clipboard(label, &text))
                                .await
                                .unwrap_or_else(|err| Toast {
                                    message: format!("Clipboard task failed: {err}"),
                                    level: ToastLevel::Error,
                                });
                        send_msg(Msg::ActionFeedback(toast));
                    }
                    Effect::FetchTransitions { seq, key } => {
                        let result = backend.transitions(&key).await.map_err(|e| e.to_string());
                        send_msg(Msg::TransitionsLoaded { seq, key, result });
                    }
                    Effect::SubmitTransition {
                        seq,
                        key,
                        transition_id,
                        transition_name,
                        to_status,
                        fields,
                        comment,
                    } => {
                        let result = backend
                            .transition(&key, &transition_id, &fields, comment.as_ref())
                            .await
                            .map_err(backend_error_to_form_error);
                        send_msg(Msg::TransitionSubmitted {
                            seq,
                            key,
                            transition_name,
                            to_status,
                            result,
                        });
                    }
                    Effect::FetchEditMeta { seq, key } => {
                        let result = backend.edit_meta(&key).await.map_err(|e| e.to_string());
                        send_msg(Msg::EditMetaLoaded { seq, key, result });
                    }
                    Effect::FetchIssueField {
                        seq,
                        key,
                        field_key,
                    } => {
                        let result = backend
                            .issue_fields(&key, &[field_key.as_str()])
                            .await
                            .map(|mut map| {
                                map.remove(&field_key).unwrap_or(serde_json::Value::Null)
                            })
                            .map_err(|e| e.to_string());
                        send_msg(Msg::IssueFieldLoaded {
                            seq,
                            key,
                            field_key,
                            result,
                        });
                    }
                    Effect::FetchComment {
                        seq,
                        key,
                        comment_id,
                    } => {
                        let result = backend
                            .comment(&key, &comment_id)
                            .await
                            .map_err(|e| e.to_string());
                        send_msg(Msg::CommentLoaded {
                            seq,
                            key,
                            comment_id,
                            result,
                        });
                    }
                    Effect::CheckDescriptionBeforeSave { seq, key } => {
                        let result = backend
                            .issue_fields(&key, &["description"])
                            .await
                            .map(|mut map| {
                                map.remove("description").unwrap_or(serde_json::Value::Null)
                            })
                            .map_err(|e| e.to_string());
                        send_msg(Msg::DescriptionCheckedBeforeSave { seq, key, result });
                    }
                    Effect::CheckCommentBeforeSave {
                        seq,
                        key,
                        comment_id,
                    } => {
                        let result = backend
                            .comment(&key, &comment_id)
                            .await
                            .map_err(|e| e.to_string());
                        send_msg(Msg::CommentCheckedBeforeSave {
                            seq,
                            key,
                            comment_id,
                            result,
                        });
                    }
                    Effect::EditIssue {
                        seq,
                        key,
                        field_label,
                        fields,
                    } => {
                        let result = backend
                            .edit(&key, &fields)
                            .await
                            .map_err(backend_error_to_form_error);
                        send_msg(Msg::IssueEdited {
                            seq,
                            key,
                            field_label,
                            result,
                        });
                    }
                    Effect::FetchCreateIssueTypes { seq, project } => {
                        let result = backend
                            .create_issue_types(&project)
                            .await
                            .map_err(|e| e.to_string());
                        send_msg(Msg::CreateIssueTypesLoaded {
                            seq,
                            project,
                            result,
                        });
                    }
                    Effect::FetchCreateMeta {
                        seq,
                        project,
                        issue_type_id,
                    } => {
                        let result = backend
                            .create_meta(&project, &issue_type_id)
                            .await
                            .map_err(|e| e.to_string());
                        send_msg(Msg::CreateMetaLoaded {
                            seq,
                            project,
                            issue_type_id,
                            result,
                        });
                    }
                    Effect::CreateIssue {
                        seq,
                        project,
                        issue_type_name,
                        summary,
                        parent_key,
                        fields,
                    } => {
                        let result = backend
                            .create(&fields)
                            .await
                            .map_err(backend_error_to_form_error);
                        send_msg(Msg::IssueCreated {
                            seq,
                            project,
                            issue_type_name,
                            summary,
                            parent_key,
                            result,
                        });
                    }
                    Effect::SearchAssignableUsers {
                        field_key,
                        issue_key,
                        query,
                        seq,
                        debounce_ms,
                    } => {
                        if debounce_ms > 0 {
                            tokio::time::sleep(Duration::from_millis(debounce_ms)).await;
                            let is_latest = user_search_seqs
                                .lock()
                                .ok()
                                .and_then(|map| map.get(&field_key).copied())
                                == Some(seq);
                            if !is_latest || active_gen.load(Ordering::Acquire) != profile_gen {
                                return;
                            }
                        }
                        let result = backend
                            .assignable_users(&issue_key, &query)
                            .await
                            .map_err(|e| e.to_string());
                        send_msg(Msg::AssignableUsersLoaded {
                            field_key,
                            seq,
                            result,
                        });
                    }
                    Effect::AddComment { seq, key, body } => {
                        let result = backend
                            .add_comment(&key, &body)
                            .await
                            .map_err(|e| e.to_string());
                        send_msg(Msg::CommentSubmitted {
                            seq,
                            key,
                            is_edit: false,
                            result,
                        });
                    }
                    Effect::UpdateComment {
                        seq,
                        key,
                        comment_id,
                        body,
                    } => {
                        let result = backend
                            .update_comment(&key, &comment_id, &body)
                            .await
                            .map_err(|e| e.to_string());
                        send_msg(Msg::CommentSubmitted {
                            seq,
                            key,
                            is_edit: true,
                            result,
                        });
                    }
                    Effect::DeleteComment { key, comment_id } => {
                        let result = backend
                            .delete_comment(&key, &comment_id)
                            .await
                            .map_err(|e| e.to_string());
                        send_msg(Msg::CommentDeleted {
                            key,
                            comment_id,
                            result,
                        });
                    }
                    Effect::OpenExternalEditor { .. }
                    | Effect::SwitchProfile { .. }
                    | Effect::SetDefaultProfile { .. }
                    | Effect::TestProfileConnection { .. }
                    | Effect::SaveNewProfile { .. } => {
                        // Handled above before spawning profile-scoped tasks.
                    }
                    Effect::ReadClipboardForComposer { seq, issue_key } => {
                        let result =
                            tokio::task::spawn_blocking(move || read_clipboard_for_composer(seq))
                                .await
                                .unwrap_or_else(|err| {
                                    Err(format!("clipboard worker failed: {err}"))
                                });
                        send_msg(Msg::ComposerClipboardRead {
                            seq,
                            issue_key,
                            result,
                        });
                    }
                    Effect::UploadAttachment {
                        seq,
                        key,
                        path,
                        filename,
                        source,
                    } => {
                        let delete_temp = matches!(
                            source,
                            crate::app::UploadSource::Composer {
                                delete_temp_after: true,
                                ..
                            }
                        );
                        let result = backend.upload(&key, &path).await.map_err(|e| e.to_string());
                        if delete_temp {
                            let cleanup_path = path.clone();
                            let _ = tokio::task::spawn_blocking(move || {
                                cleanup_temp_paste_file(&cleanup_path);
                            })
                            .await;
                        }
                        send_msg(Msg::AttachmentUploaded {
                            seq,
                            key,
                            filename,
                            source,
                            result,
                        });
                    }
                    Effect::CleanupTempFile { path } => {
                        let _ = tokio::task::spawn_blocking(move || {
                            cleanup_temp_paste_file(&path);
                        })
                        .await;
                    }
                    Effect::FetchBoards { seq, project_key } => {
                        let result = backend
                            .boards(project_key.as_deref(), None)
                            .await
                            .map_err(|e| e.to_string());
                        send_msg(Msg::BoardsLoaded { seq, result });
                    }
                    Effect::FetchStatuses { seq, project_key } => {
                        let result = backend
                            .statuses(project_key.as_deref())
                            .await
                            .map_err(|e| e.to_string());
                        send_msg(Msg::StatusesLoaded { seq, result });
                    }
                    Effect::FetchBoardConfig { seq, board_id } => {
                        let result = backend
                            .board_configuration(board_id)
                            .await
                            .map_err(|e| e.to_string());
                        send_msg(Msg::BoardConfigLoaded {
                            seq,
                            board_id,
                            result,
                        });
                    }
                    Effect::FetchBoardActiveSprint { seq, board_id } => {
                        let result = backend
                            .board_active_sprint(board_id)
                            .await
                            .map_err(|e| e.to_string());
                        send_msg(Msg::BoardActiveSprintLoaded {
                            seq,
                            board_id,
                            result,
                        });
                    }
                    Effect::FetchBoardIssues {
                        seq,
                        board_id,
                        cursor,
                        append,
                    } => {
                        let result = backend
                            .board_issues(board_id, DEFAULT_LIST_FIELDS, cursor.as_ref())
                            .await
                            .map_err(|e| e.to_string());
                        send_msg(Msg::BoardIssuesLoaded {
                            seq,
                            board_id,
                            append,
                            result,
                        });
                    }
                    Effect::FetchSprintIssues {
                        seq,
                        board_id,
                        sprint_id,
                        cursor,
                        append,
                    } => {
                        let result = backend
                            .sprint_issues(sprint_id, DEFAULT_LIST_FIELDS, cursor.as_ref())
                            .await
                            .map_err(|e| e.to_string());
                        send_msg(Msg::BoardIssuesLoaded {
                            seq,
                            board_id,
                            append,
                            result,
                        });
                    }
                    Effect::PersistLastSeen(record) => {
                        if active_gen.load(Ordering::Acquire) == profile_gen
                            && let Some(store) = sqlite_cache
                        {
                            let _ = tokio::task::spawn_blocking(move || {
                                if let Err(err) = store.upsert_last_seen(&record) {
                                    tracing::warn!(
                                        error = %err,
                                        key = %record.issue_key,
                                        "failed to persist last_seen record"
                                    );
                                }
                            })
                            .await;
                        }
                    }
                    Effect::PersistPanelLayout(layout) => {
                        if active_gen.load(Ordering::Acquire) == profile_gen
                            && let Some(store) = sqlite_cache
                        {
                            let now = current_unix_secs();
                            let _ = tokio::task::spawn_blocking(move || {
                                if let Err(err) = store.save_panel_layout(&layout, now) {
                                    tracing::warn!(
                                        error = %err,
                                        "failed to persist panel_layout"
                                    );
                                }
                            })
                            .await;
                        }
                    }
                }
            });
            self.in_flight.push(handle);
        }
    }
}

async fn prepare_profile_switch(
    seq: u64,
    profile_name: String,
    profile: ProfileConfig,
    cache_root: Option<PathBuf>,
    max_cache_bytes: u64,
) -> std::result::Result<PreparedProfileSwitch, String> {
    let profile_for_token = profile.clone();
    let token = tokio::task::spawn_blocking(move || profile_for_token.resolve_token())
        .await
        .map_err(|err| format!("token lookup worker failed: {err}"))?
        .map_err(|err| format_token_resolution_error(&profile, &err.to_string()))?;

    let name_for_cache = profile_name.clone();
    let url_for_cache = profile.base_url.clone();
    let cache_root_for_open = cache_root.clone();
    let cache = tokio::task::spawn_blocking(move || {
        let opened = match cache_root_for_open {
            Some(root) => CacheStore::open_for_profile_in(&root, &name_for_cache, &url_for_cache),
            None => CacheStore::open_for_profile(&name_for_cache, &url_for_cache),
        };
        match opened {
            Ok(store) => Some(Arc::new(store)),
            Err(err) => {
                tracing::warn!(
                    profile = %name_for_cache,
                    error = %err,
                    "failed to open SQLite cache during profile switch; continuing without disk cache"
                );
                None
            }
        }
    })
    .await
    .unwrap_or(None);

    let cached_deployment = if let Some(store) = cache.clone() {
        tokio::task::spawn_blocking(move || store.get_deployment_type().ok().flatten())
            .await
            .unwrap_or(None)
    } else {
        None
    };

    let (backend, offline_reason) = connect_profile_with_cache(&profile, token, cached_deployment)
        .await
        .map_err(|err| err.to_string())?;
    let deployment = backend.deployment_type();

    if offline_reason.is_none()
        && let Some(store) = cache.clone()
    {
        let now = current_unix_secs();
        let _ = tokio::task::spawn_blocking(move || {
            if let Err(err) = store.save_deployment_type(deployment, now) {
                tracing::warn!(error = %err, "failed to persist deployment_type after profile switch");
            }
        })
        .await;
    }

    let hydration = if let Some(store) = cache.clone() {
        let mut hydration_filters = profile.effective_filters();
        let active_jql = hydration_filters
            .first()
            .map(|f| f.jql.clone())
            .unwrap_or_else(|| "ORDER BY updated DESC".to_string());
        hydration_filters.push(SavedFilter {
            name: MINE_FILTER_NAME.to_string(),
            jql: mine_all_statuses_jql(profile.default_project.as_deref()),
        });
        tokio::task::spawn_blocking(move || {
            store
                .load_hydration(&hydration_filters, &active_jql)
                .unwrap_or_default()
        })
        .await
        .unwrap_or_default()
    } else {
        CacheHydration::default()
    };

    let disk_cache = match cache_root {
        Some(root) => Arc::new(DiskCache::new(
            root.join("attachments").join(site_hash(&profile.base_url)),
            max_cache_bytes,
        )),
        None => Arc::new(DiskCache::for_site(&profile.base_url, max_cache_bytes)),
    };

    Ok(PreparedProfileSwitch {
        seq,
        profile_name,
        profile,
        backend,
        cache,
        disk_cache,
        deployment,
        offline_reason,
        hydration,
    })
}

async fn test_profile_connection(profile: ProfileConfig) -> std::result::Result<String, String> {
    let profile_for_token = profile.clone();
    let token = tokio::task::spawn_blocking(move || profile_for_token.resolve_token())
        .await
        .map_err(|err| format!("token lookup worker failed: {err}"))?
        .map_err(|err| format_token_resolution_error(&profile, &err.to_string()))?;

    let backend = connect_profile(&profile, token)
        .await
        .map_err(|err| err.to_string())?;
    let server_info = backend.server_info().await.map_err(|err| err.to_string())?;
    let user = backend.myself().await.map_err(|err| err.to_string())?;

    let dep_label = match server_info
        .deployment_type
        .unwrap_or_else(|| backend.deployment_type())
    {
        DeploymentType::Cloud => "Jira Cloud",
        DeploymentType::DataCenter => "Jira Data Center",
        DeploymentType::Server => "Jira Server",
    };
    let handle = user.short_handle();
    Ok(format!(
        "Connected as {} (@{handle}) · {dep_label}",
        user.display_name
    ))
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

fn current_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn split_editor_effects(effects: Vec<Effect>) -> (Option<(u64, String, String)>, Vec<Effect>) {
    let mut editor = None;
    let mut rest = Vec::with_capacity(effects.len());
    for effect in effects {
        match effect {
            Effect::OpenExternalEditor {
                seq,
                issue_key,
                initial_text,
            } => {
                editor = Some((seq, issue_key, initial_text));
            }
            other => rest.push(other),
        }
    }
    (editor, rest)
}

struct LiveSuspendOps<'a> {
    terminal: &'a mut Terminal<ResilientBackend<CrosstermBackend<io::Stdout>>>,
    repush_ok: bool,
}

impl TerminalSuspendOps for LiveSuspendOps<'_> {
    fn disable_bracketed_paste(&mut self) {
        disable_bracketed_paste_if_active();
    }

    fn pop_keyboard_enhancement(&mut self) {
        pop_keyboard_enhancement_flags_if_active();
    }

    fn leave_alternate_screen(&mut self) {
        let _ = execute!(io::stdout(), LeaveAlternateScreen, Show);
    }

    fn disable_raw_mode(&mut self) {
        let _ = disable_raw_mode();
    }

    fn enable_raw_mode(&mut self) {
        if let Err(err) = enable_raw_mode() {
            tracing::error!(error = %err, "failed to re-enable raw mode after $EDITOR");
        }
    }

    fn enter_alternate_screen(&mut self) {
        if let Err(err) = execute!(io::stdout(), EnterAlternateScreen, Hide) {
            tracing::error!(error = %err, "failed to re-enter alternate screen after $EDITOR");
        }
    }

    fn push_keyboard_enhancement(&mut self) {
        if let Err(err) = push_keyboard_enhancement_flags() {
            tracing::warn!(
                error = %err,
                "failed to re-push keyboard enhancement flags after $EDITOR"
            );
            self.repush_ok = false;
        }
    }

    fn enable_bracketed_paste(&mut self) {
        if let Err(err) = enable_bracketed_paste_mode() {
            tracing::warn!(
                error = %err,
                "failed to re-enable bracketed paste mode after $EDITOR"
            );
        }
    }

    fn clear_terminal(&mut self) {
        if let Err(err) = self.terminal.clear() {
            tracing::error!(error = %err, "failed to clear terminal after $EDITOR");
        }
    }
}

fn run_external_editor_suspended(
    terminal: &mut Terminal<ResilientBackend<CrosstermBackend<io::Stdout>>>,
    keyboard_enhanced: bool,
    issue_key: &str,
    seq: u64,
    initial_text: &str,
) -> (std::result::Result<String, String>, bool) {
    let mut ops = LiveSuspendOps {
        terminal,
        repush_ok: keyboard_enhanced,
    };
    let command = resolve_editor_command();
    let edit_result = suspend_for_editor_with(&mut ops, keyboard_enhanced, || {
        edit_markdown_with_command(&command, issue_key, seq, initial_text)
    });
    (edit_result, ops.repush_ok)
}

/// Writes `initial_text` to a temporary `.md` file, invokes `command <file>`, reads the updated
/// contents back, and removes the temporary file.
pub fn edit_markdown_with_command(
    command: &str,
    issue_key: &str,
    seq: u64,
    initial_text: &str,
) -> std::result::Result<String, String> {
    let parts = split_editor_command(command);
    let program = parts
        .first()
        .ok_or_else(|| "empty external editor command".to_string())?;
    let safe_key: String = issue_key
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let tmp_path = std::env::temp_dir().join(format!(
        "jtui-comment-{safe_key}-{}-{seq}.md",
        std::process::id()
    ));

    fs::write(&tmp_path, initial_text)
        .map_err(|err| format!("failed to write temp draft {}: {err}", tmp_path.display()))?;

    let status_res = Command::new(program)
        .args(&parts[1..])
        .arg(&tmp_path)
        .status();

    let read_result = match status_res {
        Ok(status) if status.success() => fs::read_to_string(&tmp_path)
            .map(|text| text.replace("\r\n", "\n"))
            .map_err(|err| format!("failed to read edited draft: {err}")),
        Ok(status) => Err(format!("editor `{program}` exited with status {status}")),
        Err(err) => Err(format!("failed to launch `{program}`: {err}")),
    };

    let _ = fs::remove_file(&tmp_path);
    read_result
}

fn backend_error_to_form_error(err: BackendError) -> FormSubmitError {
    match err {
        BackendError::JiraValidation {
            error_messages,
            field_errors,
            ..
        } => FormSubmitError {
            messages: error_messages,
            field_errors,
        },
        other => FormSubmitError::general(other.to_string()),
    }
}

async fn fetch_attachment_bytes_cached(
    attachment: &Attachment,
    backend: &Arc<dyn JiraBackend>,
    disk_cache: &Arc<DiskCache>,
) -> std::result::Result<(Vec<u8>, std::path::PathBuf), String> {
    let att_id = attachment.id.clone();
    let cache_for_get = Arc::clone(disk_cache);
    let cached = tokio::task::spawn_blocking(move || cache_for_get.get(&att_id))
        .await
        .map_err(|err| format!("cache worker failed: {err}"))?
        .map_err(|err| err.to_string())?;

    if let Some((bytes, path)) = cached {
        tracing::debug!(attachment_id = %attachment.id, "attachment disk cache hit");
        return Ok((bytes, path));
    }

    tracing::debug!(attachment_id = %attachment.id, filename = %attachment.filename, "downloading attachment");
    let bytes = backend
        .attachment_bytes(attachment)
        .await
        .map_err(|e| e.to_string())?;

    let att_id_put = attachment.id.clone();
    let cache_for_put = Arc::clone(disk_cache);
    let bytes_for_put = bytes.clone();
    let path = tokio::task::spawn_blocking(move || cache_for_put.put(&att_id_put, &bytes_for_put))
        .await
        .map_err(|err| format!("cache write worker failed: {err}"))?
        .map_err(|err| err.to_string())?;

    Ok((bytes, path))
}

async fn load_and_decode_attachment(
    attachment: Attachment,
    backend: Arc<dyn JiraBackend>,
    disk_cache: Arc<DiskCache>,
) -> std::result::Result<DecodedImage, String> {
    let (bytes, cache_path) =
        fetch_attachment_bytes_cached(&attachment, &backend, &disk_cache).await?;

    tokio::task::spawn_blocking(move || {
        let (image, width, height) = decode_image_bytes(&bytes).map_err(|e| e.to_string())?;
        Ok(DecodedImage {
            image,
            width,
            height,
            cache_path,
        })
    })
    .await
    .map_err(|err| format!("decode worker failed: {err}"))?
}

async fn open_attachment_with_os(
    attachment: Attachment,
    backend: Arc<dyn JiraBackend>,
    disk_cache: Arc<DiskCache>,
) -> Toast {
    let fetched = fetch_attachment_bytes_cached(&attachment, &backend, &disk_cache).await;
    let (bytes, _) = match fetched {
        Ok(v) => v,
        Err(err) => {
            return Toast {
                message: format!("Failed to fetch {}: {err}", attachment.filename),
                level: ToastLevel::Error,
            };
        }
    };

    let filename = attachment.filename.clone();
    let att_id = attachment.id.clone();
    tokio::task::spawn_blocking(move || {
        let open_dir = std::env::temp_dir().join("jtui-open");
        if let Err(err) = fs::create_dir_all(&open_dir) {
            return Toast {
                message: format!("Failed to prepare temp dir for {filename}: {err}"),
                level: ToastLevel::Error,
            };
        }
        let base_name = filename
            .rsplit(['/', '\\'])
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("attachment");
        let launch_path = open_dir.join(format!("{}_{base_name}", sanitize_attachment_id(&att_id)));
        if let Err(err) = fs::write(&launch_path, &bytes) {
            return Toast {
                message: format!("Failed to stage {filename}: {err}"),
                level: ToastLevel::Error,
            };
        }
        match open_path_with_os(&launch_path) {
            Ok(()) => Toast {
                message: format!("Opened {filename} with OS application"),
                level: ToastLevel::Info,
            },
            Err(err) => Toast {
                message: format!("Failed to open {filename}: {err}"),
                level: ToastLevel::Error,
            },
        }
    })
    .await
    .unwrap_or_else(|err| Toast {
        message: format!("Open attachment task failed: {err}"),
        level: ToastLevel::Error,
    })
}

async fn save_attachment_to_downloads(
    attachment: Attachment,
    backend: Arc<dyn JiraBackend>,
    disk_cache: Arc<DiskCache>,
) -> Toast {
    let fetched = fetch_attachment_bytes_cached(&attachment, &backend, &disk_cache).await;
    let (bytes, _) = match fetched {
        Ok(v) => v,
        Err(err) => {
            return Toast {
                message: format!("Failed to download {}: {err}", attachment.filename),
                level: ToastLevel::Error,
            };
        }
    };

    let filename = attachment.filename.clone();
    tokio::task::spawn_blocking(
        move || match save_bytes_to_downloads(&filename, &bytes, None) {
            Ok(saved_path) => Toast {
                message: format!("Saved {filename} to {}", saved_path.display()),
                level: ToastLevel::Info,
            },
            Err(err) => Toast {
                message: format!("Failed to save {filename}: {err}"),
                level: ToastLevel::Error,
            },
        },
    )
    .await
    .unwrap_or_else(|err| Toast {
        message: format!("Save attachment task failed: {err}"),
        level: ToastLevel::Error,
    })
}

/// Validates `url` and opens it with the injected `opener`, returning user-facing [`Toast`] feedback.
///
/// Only `http://`, `https://`, and `mailto:` URLs without control characters are passed to `opener`.
pub fn open_url_in_browser_with<F>(url: &str, key: &str, opener: F) -> Toast
where
    F: FnOnce(&str) -> io::Result<()>,
{
    if let Err(reason) = validate_openable_url(url) {
        return Toast {
            message: reason,
            level: ToastLevel::Error,
        };
    }

    let safe_label = escape_control_chars(key);
    match opener(url) {
        Ok(()) => Toast {
            message: format!("Opened {safe_label} in browser"),
            level: ToastLevel::Info,
        },
        Err(err) => Toast {
            message: format!("Failed to open browser: {err}"),
            level: ToastLevel::Error,
        },
    }
}

fn spawn_os_browser(url: &str) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    let spawn_result = Command::new("open").arg(url).spawn();

    #[cfg(target_os = "linux")]
    let spawn_result = Command::new("xdg-open").arg(url).spawn();

    // Pass URL directly as a process argument to rundll32, never through `cmd /C`.
    #[cfg(target_os = "windows")]
    let spawn_result = Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn();

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    let spawn_result: io::Result<std::process::Child> = Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "unsupported platform for browser launch",
    ));

    spawn_result.map(|_| ())
}

fn open_url_in_browser(url: &str, key: &str) -> Toast {
    open_url_in_browser_with(url, key, spawn_os_browser)
}

fn copy_to_clipboard(label: &'static str, text: &str) -> Toast {
    let safe_display = escape_control_chars(text);
    match arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text.to_string())) {
        Ok(()) => Toast {
            message: format!("Copied {label}: {safe_display}"),
            level: ToastLevel::Info,
        },
        Err(err) => Toast {
            message: format!("Clipboard unavailable ({label}): {err}"),
            level: ToastLevel::Error,
        },
    }
}
