//! Entry point for the `jtui` binary.

use std::path::PathBuf;

use clap::Parser;
use color_eyre::Result;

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

fn main() -> Result<()> {
    color_eyre::install()?;
    let cli = Cli::parse();

    // TODO(M1): initialize logging, load config/profile, detect backend, and launch TEA loop.
    let _ = (&cli.config, &cli.profile, &cli.log_level);
    println!(
        "jtui is under construction (M0 skeleton). Run `cargo run --example image_demo` for the image spike."
    );

    Ok(())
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
