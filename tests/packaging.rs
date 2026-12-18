//! Verification tests for P1f packaging artifacts (`Cargo.toml`, `dist-workspace.toml`,
//! GitHub Actions CI & release workflows, Homebrew tap formula template, `CHANGELOG.md`,
//! and `README.md`).

use std::fs;
use std::path::Path;

fn is_packaged_crate_tarball() -> bool {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(".cargo_vcs_info.json")
        .exists()
}

fn repo_file(rel: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
    fs::read_to_string(&path).unwrap_or_else(|err| panic!("failed to read `{rel}`: {err}"))
}

#[test]
fn cargo_manifest_has_publish_metadata_and_dist_profile() {
    let raw = repo_file("Cargo.toml");
    let manifest: toml::Value = toml::from_str(&raw).expect("Cargo.toml should be valid TOML");

    let pkg = manifest
        .get("package")
        .and_then(toml::Value::as_table)
        .expect("[package] table must exist");
    for key in [
        "name",
        "version",
        "description",
        "license",
        "readme",
        "repository",
        "homepage",
    ] {
        let val = pkg
            .get(key)
            .and_then(toml::Value::as_str)
            .unwrap_or_else(|| panic!("[package].{key} must be a non-empty string"));
        assert!(!val.trim().is_empty(), "[package].{key} must not be empty");
    }

    let keywords = pkg
        .get("keywords")
        .and_then(toml::Value::as_array)
        .expect("[package].keywords must be an array");
    assert!(!keywords.is_empty());

    let dist_profile = manifest
        .get("profile")
        .and_then(|p| p.get("dist"))
        .and_then(toml::Value::as_table)
        .expect("[profile.dist] must exist for cargo-dist");
    assert_eq!(
        dist_profile.get("inherits").and_then(toml::Value::as_str),
        Some("release")
    );
    assert_eq!(
        dist_profile.get("lto").and_then(toml::Value::as_str),
        Some("thin")
    );
}

#[test]
fn dist_workspace_configures_required_targets_and_homebrew_tap() {
    if is_packaged_crate_tarball() {
        return;
    }
    let raw = repo_file("dist-workspace.toml");
    let parsed: toml::Value =
        toml::from_str(&raw).expect("dist-workspace.toml should be valid TOML");

    let dist = parsed
        .get("dist")
        .and_then(toml::Value::as_table)
        .expect("[dist] table must exist");

    assert_eq!(dist.get("ci").and_then(toml::Value::as_str), Some("github"));
    assert_eq!(
        dist.get("formula").and_then(toml::Value::as_str),
        Some("jtui")
    );
    assert!(
        dist.get("tap")
            .and_then(toml::Value::as_str)
            .is_some_and(|tap| tap.ends_with("/homebrew-tap")),
        "[dist].tap must point to a homebrew-tap repo"
    );

    let targets: Vec<&str> = dist
        .get("targets")
        .and_then(toml::Value::as_array)
        .expect("[dist].targets must be an array")
        .iter()
        .filter_map(toml::Value::as_str)
        .collect();
    for expected in [
        "aarch64-apple-darwin",
        "x86_64-apple-darwin",
        "x86_64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
    ] {
        assert!(
            targets.contains(&expected),
            "dist-workspace.toml missing required target `{expected}`"
        );
    }

    let installers: Vec<&str> = dist
        .get("installers")
        .and_then(toml::Value::as_array)
        .expect("[dist].installers must be an array")
        .iter()
        .filter_map(toml::Value::as_str)
        .collect();
    assert!(installers.contains(&"shell"));
    assert!(installers.contains(&"homebrew"));

    let publish_jobs: Vec<&str> = dist
        .get("publish-jobs")
        .and_then(toml::Value::as_array)
        .expect("[dist].publish-jobs must be an array")
        .iter()
        .filter_map(toml::Value::as_str)
        .collect();
    // Homebrew tap publishing may be switched off until the tap repo and its token exist;
    // the formula is still built as a release artifact. Only known publish jobs are allowed.
    assert!(
        publish_jobs.iter().all(|job| *job == "homebrew"),
        "unexpected [dist].publish-jobs entry: {publish_jobs:?}"
    );
}

#[test]
fn github_actions_ci_and_release_workflows_cover_checks_and_release_flow() {
    if is_packaged_crate_tarball() {
        return;
    }
    let ci = repo_file(".github/workflows/ci.yml");
    assert!(ci.contains("pull_request:"));
    assert!(ci.contains("cargo fmt --all -- --check"));
    assert!(ci.contains("cargo clippy --all-targets --all-features"));
    assert!(ci.contains("-D warnings"));
    assert!(ci.contains("cargo test --all"));

    let release = repo_file(".github/workflows/release.yml");
    assert!(release.contains("tags:"));
    assert!(release.contains("dist plan"));
    assert!(release.contains("dist build"));
    assert!(release.contains("dist host"));

    // When Homebrew publishing is enabled in dist-workspace.toml, the generated workflow must push the
    // formula to the tap with its dedicated token.
    let dist: toml::Value = toml::from_str(&repo_file("dist-workspace.toml"))
        .expect("dist-workspace.toml should be valid TOML");
    let homebrew_publishing = dist
        .get("dist")
        .and_then(|d| d.get("publish-jobs"))
        .and_then(toml::Value::as_array)
        .is_some_and(|jobs| jobs.iter().any(|j| j.as_str() == Some("homebrew")));
    if homebrew_publishing {
        assert!(release.contains("HOMEBREW_TAP_TOKEN"));
        assert!(release.contains("publish-homebrew-formula"));
    }
}

#[test]
fn homebrew_formula_template_matches_crate_version_and_targets() {
    if is_packaged_crate_tarball() {
        return;
    }
    let version = env!("CARGO_PKG_VERSION");
    let formula = repo_file("packaging/homebrew/Formula/jtui.rb");

    assert!(formula.contains("class Jtui < Formula"));
    assert!(
        formula.contains(&format!("version \"{version}\"")),
        "Homebrew formula version should match Cargo.toml ({version})"
    );
    for archive in [
        "jtui-aarch64-apple-darwin.tar.xz",
        "jtui-x86_64-apple-darwin.tar.xz",
        "jtui-aarch64-unknown-linux-gnu.tar.xz",
        "jtui-x86_64-unknown-linux-gnu.tar.xz",
    ] {
        assert!(
            formula.contains(archive),
            "Homebrew formula missing target archive `{archive}`"
        );
    }
    assert!(formula.contains("bin.install \"jtui\""));
    assert!(formula.contains("test do"));
    assert!(formula.contains("--version"));
}

#[test]
fn changelog_and_readme_document_release_and_install_channels() {
    let version = env!("CARGO_PKG_VERSION");
    let changelog = repo_file("CHANGELOG.md");
    assert!(changelog.contains("## [Unreleased]"));
    assert!(
        changelog.contains(&format!("## [{version}]")),
        "CHANGELOG.md should contain a section for version {version}"
    );

    let readme = repo_file("README.md");
    assert!(readme.contains("## Install"));
    assert!(readme.contains("brew install"));
    assert!(readme.contains("cargo install"));
    assert!(readme.contains("jtui-installer.sh"));
    assert!(readme.contains("CHANGELOG.md"));
    assert!(readme.contains("docs/RELEASING.md"));
}
