//! Entry point for the `jtui` binary.

use std::io::{self, BufReader};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use clap::Parser;
use color_eyre::eyre::{Context, Result};

use jtui::app::runtime::{init_logging, run_tui_with_cache};
use jtui::app::{App, MINE_FILTER_NAME};
use jtui::backend::connect_profile_with_cache;
use jtui::cache::CacheStore;
use jtui::config::{Config, SavedFilter, default_config_path, run_first_run_setup};

/// Terminal UI client for Jira Cloud and Jira Data Center / Server.
#[derive(Debug, Parser)]
#[command(name = "jtui", version, about)]
struct Cli {
    /// Path to the configuration file (defaults to platform config dir).
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,

    /// Named profile from the configuration file to activate.
    #[arg(long, value_name = "NAME")]
    profile: Option<String>,

    /// Log level filter (e.g. `info`, `debug`, `jtui=trace`).
    #[arg(long, value_name = "LEVEL", default_value = "info")]
    log_level: String,
}

#[tokio::main]
async fn main() -> Result<()> {
    color_eyre::install()?;
    let cli = Cli::parse();

    let _log_guard = init_logging(&cli.log_level)?;

    let config_path = cli.config.unwrap_or_else(default_config_path);
    let config = if config_path.exists() {
        Config::load_from_path(&config_path)?
    } else {
        let stdin = io::stdin();
        let mut reader = BufReader::new(stdin.lock());
        let mut stdout = io::stdout().lock();
        run_first_run_setup(&mut reader, &mut stdout, &config_path)?
    };

    let (profile_name, profile) = config.resolve_profile(cli.profile.as_deref())?;
    let profile_name = profile_name.to_string();
    let profile_clone = profile.clone();

    let token = profile_clone
        .resolve_token()
        .with_context(|| format!("failed to load credentials for profile `{profile_name}`"))?;

    let cache = match CacheStore::open_for_profile(&profile_name, &profile_clone.base_url) {
        Ok(store) => {
            tracing::info!(
                profile = %profile_name,
                path = ?store.path(),
                "opened per-profile SQLite cache"
            );
            Some(Arc::new(store))
        }
        Err(err) => {
            tracing::warn!(
                profile = %profile_name,
                error = %err,
                "failed to open local SQLite cache; continuing without disk cache"
            );
            None
        }
    };

    let cached_deployment = cache
        .as_ref()
        .and_then(|store| store.get_deployment_type().ok().flatten());

    let (backend, offline_reason) =
        connect_profile_with_cache(&profile_clone, token, cached_deployment)
            .await
            .with_context(|| {
                format!(
                    "failed to connect to Jira at `{}` for profile `{profile_name}`",
                    profile_clone.base_url
                )
            })?;

    if offline_reason.is_none()
        && let Some(store) = &cache
    {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        if let Err(err) = store.save_deployment_type(backend.deployment_type(), now) {
            tracing::warn!(error = %err, "failed to persist deployment_type in SQLite cache");
        }
    }

    tracing::info!(
        profile = %profile_name,
        deployment = ?backend.deployment_type(),
        base_url = %backend.base_url(),
        offline = offline_reason.is_some(),
        "initialized Jira backend"
    );

    let mut app = App::new(
        config,
        profile_name,
        &profile_clone,
        backend.deployment_type(),
    );
    app.config_path = Some(config_path);

    if let Some(store) = &cache {
        let mut hydration_filters = app.list.filters.clone();
        hydration_filters.push(SavedFilter {
            name: MINE_FILTER_NAME.to_string(),
            jql: app.list.mine_filter_jql.clone(),
        });
        match store.load_hydration(&hydration_filters, &app.list.active_jql) {
            Ok(hydration) => {
                app.hydrate_from_cache(hydration);
            }
            Err(err) => {
                tracing::warn!(error = %err, "failed to hydrate startup cache");
            }
        }
    }

    if let Some(reason) = offline_reason {
        app.mark_offline(reason);
    }

    if !app.startup_warnings.is_empty() {
        for warn in &app.startup_warnings {
            eprintln!("jtui warning: {warn}");
        }
    }

    run_tui_with_cache(app, backend, cache).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parses_default_flags() {
        let cli = Cli::parse_from(["jtui"]);
        assert!(cli.config.is_none());
        assert!(cli.profile.is_none());
        assert_eq!(cli.log_level, "info");
    }

    #[test]
    fn cli_parses_explicit_flags() {
        let cli = Cli::parse_from([
            "jtui",
            "--config",
            "/tmp/jtui.toml",
            "--profile",
            "work",
            "--log-level",
            "debug",
        ]);
        assert_eq!(cli.config, Some(PathBuf::from("/tmp/jtui.toml")));
        assert_eq!(cli.profile.as_deref(), Some("work"));
        assert_eq!(cli.log_level, "debug");
    }
}
