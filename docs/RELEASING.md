# Releasing & Packaging `jtui`

`jtui` supports three distribution channels:

1. **GitHub Releases + shell installer** via [`cargo-dist`](https://opensource.axo.dev/cargo-dist/) for:
   - macOS Apple Silicon (`aarch64-apple-darwin`)
   - macOS Intel (`x86_64-apple-darwin`)
   - Linux x86_64 (`x86_64-unknown-linux-gnu`)
   - Linux ARM64 (`aarch64-unknown-linux-gnu`)
2. **Homebrew tap** (`<org>/homebrew-tap` → `brew install <org>/tap/jtui`), updated automatically by CI from `cargo-dist`.
3. **crates.io** (`cargo install jtui --locked`).

`rusqlite` is built with the `bundled` feature, `reqwest` uses `rustls`, and `ratatui-image` disables `chafa-dyn`, so release binaries require no external `libsqlite3`, `OpenSSL`, or `libchafa` system packages.

---

## One-time repository setup

### 1. Replace the placeholder GitHub owner (`your-org`)

Before your first release, replace `your-org` with your real GitHub user or organization name in:

- `Cargo.toml` (`repository`, `homepage`)
- `dist-workspace.toml` (`tap`)
- `.github/workflows/release.yml` (`HOMEBREW_TAP_REPO`)
- `packaging/homebrew/Formula/jtui.rb` (`homepage`, `url`)
- `README.md` (install commands)
- `CHANGELOG.md` (comparison links, if desired)

If you have `cargo-dist` installed locally (`cargo install cargo-dist`), you can validate the config and optionally regenerate `.github/workflows/release.yml`:

```sh
dist plan
# Optional: regenerate release.yml directly from dist-workspace.toml
dist generate
```

### 2. Create the external `homebrew-tap` repository

The Homebrew tap lives in a separate GitHub repository named `<org>/homebrew-tap` (it is **not** created inside this repo):

1. Create a public GitHub repository named `homebrew-tap` under `<org>`.
2. Initialize it with a `Formula/` directory (you can seed `Formula/jtui.rb` from [packaging/homebrew/Formula/jtui.rb](../packaging/homebrew/Formula/jtui.rb) if you want an initial file before the first automated release).
3. Create a GitHub Fine-Grained Personal Access Token scoped **only** to `<org>/homebrew-tap` with **Contents: Read and write** permission.
4. In the main `jtui` repository, go to **Settings → Secrets and variables → Actions** and add a repository secret named `HOMEBREW_TAP_TOKEN` with that token value.

---

## Cutting a release

1. Verify all local checks pass cleanly:

   ```sh
   cargo fmt --all -- --check
   cargo clippy --all-targets --all-features -- -D warnings
   cargo test --all --locked
   cargo build --release --locked
   cargo package --locked
   ```

2. Update the version in `Cargo.toml` (and refresh `Cargo.lock` with `cargo check`), and move entries in `CHANGELOG.md` from `[Unreleased]` into the new version heading (`## [X.Y.Z] - YYYY-MM-DD`).

3. Commit the release prep, create an annotated SemVer tag, and push it:

   ```sh
   git tag -a v0.1.0 -m "Release v0.1.0"
   git push origin main --follow-tags
   ```

4. `.github/workflows/release.yml` automatically:
   - Runs `dist plan --tag=v0.1.0`
   - Builds `.tar.xz` archives + SHA256 checksums for all 4 macOS/Linux targets (with GitHub build provenance attestations)
   - Generates `jtui-installer.sh` and `jtui.rb`
   - Uploads artifacts to a draft GitHub Release
   - Pushes `Formula/jtui.rb` to `<org>/homebrew-tap`
   - Publishes the GitHub Release

5. Publish to crates.io (optional, for `cargo install jtui`):

   ```sh
   cargo publish --dry-run
   cargo publish
   ```

---

## Manual Homebrew formula fallback

If you ever need to update `<org>/homebrew-tap` manually without CI:

1. Copy `packaging/homebrew/Formula/jtui.rb` into `<org>/homebrew-tap/Formula/jtui.rb`.
2. Update `version` and fill in the four `sha256` values from the GitHub Release's `*.sha256` files (or `sha256.sum`).
3. Verify locally on macOS or Linux:

   ```sh
   brew audit --strict --formula Formula/jtui.rb
   brew install --build-from-bottle ./Formula/jtui.rb # or: brew install <org>/tap/jtui
   brew test jtui
   ```

---

## Manual terminal matrix check (pre-release)

Before announcing a release, smoke-test the built binary against the terminal matrix from `docs/PLAN.md` §9:

- [ ] iTerm2 (native iTerm2 image protocol)
- [ ] Kitty / Ghostty (native Kitty graphics protocol)
- [ ] WezTerm (auto-detected graphics protocol)
- [ ] macOS Terminal.app (Unicode half-blocks fallback)
- [ ] `tmux` (both default fallback hint and `set -g allow-passthrough on`)
