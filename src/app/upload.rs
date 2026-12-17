//! Local file upload overlay state and filesystem path completion (`u` on Attachments tab / `:upload`).

use std::fs;
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use directories::UserDirs;

use crate::app::keymap::has_non_text_modifier;

/// Maximum number of path completion candidates shown in the upload modal.
const MAX_PATH_CANDIDATES: usize = 50;

/// Origin of an attachment upload request (Attachments tab modal vs Composer `Ctrl+V` image paste).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadSource {
    /// Initiated from the Attachments tab `u` modal or `:upload` command.
    AttachmentTab,
    /// Initiated by pasting a clipboard image (`Ctrl+V`) inside the comment composer.
    Composer {
        /// Sequence number of the active [`crate::app::ComposerOverlay`].
        composer_seq: u64,
        /// Whether the temporary PNG file should be deleted after upload completes.
        delete_temp_after: bool,
    },
}

/// Single filesystem entry suggested by path completion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathCandidate {
    /// Display basename (with trailing `/` for directories).
    pub display: String,
    /// Full replacement string inserted into the path input on completion.
    pub insert_text: String,
    /// `true` when this entry is a directory.
    pub is_dir: bool,
    /// File size in bytes when known for regular files.
    pub size_bytes: Option<u64>,
}

/// Outcome returned by [`UploadAttachmentOverlay::handle_key`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadKeyOutcome {
    /// Key was consumed internally by the upload modal.
    Consumed,
    /// Close the upload modal (`Esc`).
    Close,
    /// Valid regular file selected for upload (`Enter`).
    Submit {
        /// Resolved local file path to upload.
        path: PathBuf,
        /// Clean file basename sent to Jira.
        filename: String,
        /// File size in bytes for progress toast formatting.
        size_bytes: u64,
    },
}

/// Modal state for uploading a local file attachment to a Jira issue (`u` / `:upload`).
#[derive(Debug, Clone)]
pub struct UploadAttachmentOverlay {
    /// Monotonic upload sequence number.
    pub seq: u64,
    /// Target Jira issue key (e.g. `PROJ-1042`).
    pub issue_key: String,
    /// Working directory used to resolve relative paths.
    pub base_dir: PathBuf,
    /// Current path text typed by the user.
    pub input: String,
    /// Matching filesystem completion candidates for `input`.
    pub candidates: Vec<PathCandidate>,
    /// Highlighted candidate row inside `candidates`.
    pub selected: usize,
    /// Tracks whether the user explicitly moved selection with arrows/Ctrl+J/K.
    selection_touched: bool,
    /// Optional inline validation or path error message.
    pub error: Option<String>,
}

impl UploadAttachmentOverlay {
    /// Opens a fresh upload modal anchored to the current working directory.
    #[must_use]
    pub fn new(seq: u64, issue_key: String, initial_input: String) -> Self {
        let base_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Self::with_base_dir(seq, issue_key, base_dir, initial_input)
    }

    /// Opens an upload modal anchored to an explicit `base_dir` (deterministic for tests).
    #[must_use]
    pub fn with_base_dir(
        seq: u64,
        issue_key: String,
        base_dir: PathBuf,
        initial_input: String,
    ) -> Self {
        let mut state = Self {
            seq,
            issue_key,
            base_dir,
            input: initial_input,
            candidates: Vec::new(),
            selected: 0,
            selection_touched: false,
            error: None,
        };
        state.refresh_candidates();
        state
    }

    /// Recomputes filesystem completion candidates for the current `input`.
    pub fn refresh_candidates(&mut self) {
        self.candidates = complete_path_candidates(&self.input, &self.base_dir);
        self.selection_touched = false;
        if self.candidates.is_empty() {
            self.selected = 0;
        } else {
            self.selected = self.selected.min(self.candidates.len() - 1);
        }
    }

    /// Moves the highlighted completion candidate by `delta`, clamped to bounds.
    pub fn move_selection(&mut self, delta: isize) {
        let len = self.candidates.len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        self.selected = (self.selected as isize + delta).clamp(0, (len - 1) as isize) as usize;
        self.selection_touched = true;
    }

    /// Applies shell-style `Tab` path completion (longest common prefix or highlighted entry).
    pub fn tab_complete(&mut self) -> bool {
        if self.candidates.is_empty() {
            return false;
        }
        self.error = None;

        if !self.selection_touched && self.candidates.len() > 1 {
            let lcp = longest_common_prefix(
                self.candidates
                    .iter()
                    .map(|c| c.insert_text.as_str())
                    .collect::<Vec<_>>()
                    .as_slice(),
            );
            if lcp.len() > self.input.len() {
                self.input = lcp;
                self.refresh_candidates();
                return true;
            }
        }

        if let Some(chosen) = self.candidates.get(self.selected).cloned() {
            self.input = chosen.insert_text;
            self.refresh_candidates();
            return true;
        }
        false
    }

    /// Handles a key event while the upload modal is focused.
    pub fn handle_key(&mut self, key: KeyEvent) -> UploadKeyOutcome {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

        match key.code {
            KeyCode::Esc => UploadKeyOutcome::Close,
            KeyCode::Up => {
                self.move_selection(-1);
                UploadKeyOutcome::Consumed
            }
            KeyCode::Down => {
                self.move_selection(1);
                UploadKeyOutcome::Consumed
            }
            KeyCode::Char('p' | 'k') if ctrl => {
                self.move_selection(-1);
                UploadKeyOutcome::Consumed
            }
            KeyCode::Char('n' | 'j') if ctrl => {
                self.move_selection(1);
                UploadKeyOutcome::Consumed
            }
            KeyCode::Tab => {
                self.tab_complete();
                UploadKeyOutcome::Consumed
            }
            KeyCode::Enter => self.handle_submit(),
            KeyCode::Backspace => {
                self.input.pop();
                self.error = None;
                self.refresh_candidates();
                UploadKeyOutcome::Consumed
            }
            KeyCode::Char('u') if ctrl => {
                self.input.clear();
                self.error = None;
                self.refresh_candidates();
                UploadKeyOutcome::Consumed
            }
            KeyCode::Char('w') if ctrl => {
                delete_last_path_segment(&mut self.input);
                self.error = None;
                self.refresh_candidates();
                UploadKeyOutcome::Consumed
            }
            KeyCode::Char(c) if !has_non_text_modifier(key.modifiers) => {
                self.input.push(c);
                self.error = None;
                self.refresh_candidates();
                UploadKeyOutcome::Consumed
            }
            _ => UploadKeyOutcome::Consumed,
        }
    }

    fn handle_submit(&mut self) -> UploadKeyOutcome {
        let trimmed = self.input.trim();
        if trimmed.is_empty() {
            if let Some(chosen) = self.candidates.get(self.selected).cloned() {
                self.input = chosen.insert_text;
                self.error = None;
                if chosen.is_dir {
                    self.refresh_candidates();
                    return UploadKeyOutcome::Consumed;
                }
                return self.validate_and_submit_current_input();
            }
            self.error = Some("Enter a local file path to upload.".to_string());
            return UploadKeyOutcome::Consumed;
        }

        // If the user explicitly moved selection onto a candidate, apply it on Enter.
        if self.selection_touched
            && let Some(chosen) = self.candidates.get(self.selected).cloned()
            && chosen.insert_text != self.input
        {
            self.input = chosen.insert_text;
            self.error = None;
            if chosen.is_dir {
                self.refresh_candidates();
                return UploadKeyOutcome::Consumed;
            }
            return self.validate_and_submit_current_input();
        }

        self.validate_and_submit_current_input()
    }

    fn validate_and_submit_current_input(&mut self) -> UploadKeyOutcome {
        let Some(resolved) = resolve_local_path(&self.input, &self.base_dir) else {
            self.error = Some("Enter a valid local file path.".to_string());
            return UploadKeyOutcome::Consumed;
        };

        match fs::metadata(&resolved) {
            Ok(meta) if meta.is_dir() => {
                let unquoted = unquote_input_path(&self.input);
                let mut dir_text = unquoted;
                if !dir_text.ends_with('/') && !dir_text.ends_with('\\') {
                    dir_text.push('/');
                }
                self.input = dir_text;
                self.error = None;
                self.refresh_candidates();
                UploadKeyOutcome::Consumed
            }
            Ok(meta) if meta.is_file() => {
                let filename = resolved
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("attachment")
                    .to_string();
                self.error = None;
                UploadKeyOutcome::Submit {
                    path: resolved,
                    filename,
                    size_bytes: meta.len(),
                }
            }
            Ok(_) => {
                self.error = Some(format!("Not a regular file: {}", resolved.display()));
                UploadKeyOutcome::Consumed
            }
            Err(_) => {
                self.error = Some(format!("File not found: {}", resolved.display()));
                UploadKeyOutcome::Consumed
            }
        }
    }
}

/// Resolves a user-entered file path (handling quotes, escaped spaces, `~`, and relative paths).
#[must_use]
pub fn resolve_local_path(raw: &str, base_dir: &Path) -> Option<PathBuf> {
    let cleaned = unquote_input_path(raw);
    if cleaned.is_empty() {
        return None;
    }

    if let Some(expanded) = expand_tilde(&cleaned) {
        return Some(expanded);
    }

    let path = PathBuf::from(&cleaned);
    if path.is_absolute() {
        Some(path)
    } else {
        Some(base_dir.join(path))
    }
}

/// Computes sorted filesystem path completion candidates for `raw_input` relative to `base_dir`.
#[must_use]
pub fn complete_path_candidates(raw_input: &str, base_dir: &Path) -> Vec<PathCandidate> {
    let cleaned = unquote_input_path(raw_input);

    if cleaned == "~" {
        if let Some(home) = home_dir() {
            return list_dir_candidates(&home, "~/", "");
        }
        return Vec::new();
    }

    let (dir_prefix, file_prefix) = match cleaned.rfind(['/', '\\']) {
        Some(pos) => (&cleaned[..=pos], &cleaned[pos + 1..]),
        None => ("", cleaned.as_str()),
    };

    let search_dir = if dir_prefix.is_empty() {
        base_dir.to_path_buf()
    } else if let Some(expanded) = expand_tilde(dir_prefix) {
        expanded
    } else {
        let p = PathBuf::from(dir_prefix);
        if p.is_absolute() { p } else { base_dir.join(p) }
    };

    list_dir_candidates(&search_dir, dir_prefix, file_prefix)
}

fn list_dir_candidates(
    search_dir: &Path,
    dir_prefix: &str,
    file_prefix: &str,
) -> Vec<PathCandidate> {
    let Ok(read_dir) = fs::read_dir(search_dir) else {
        return Vec::new();
    };

    let include_hidden = file_prefix.starts_with('.');
    let prefix_lower = file_prefix.to_ascii_lowercase();

    let mut prefix_matches = Vec::new();
    let mut substr_matches = Vec::new();

    for entry in read_dir.flatten() {
        let Some(name) = entry.file_name().to_str().map(ToString::to_string) else {
            continue;
        };
        if !include_hidden && name.starts_with('.') {
            continue;
        }

        let name_lower = name.to_ascii_lowercase();
        let is_prefix = prefix_lower.is_empty() || name_lower.starts_with(&prefix_lower);
        let is_substr = !is_prefix && name_lower.contains(&prefix_lower);
        if !is_prefix && !is_substr {
            continue;
        }

        let meta = fs::metadata(entry.path()).ok();
        let is_dir = meta.as_ref().is_some_and(fs::Metadata::is_dir);
        let size_bytes = if is_dir { None } else { meta.map(|m| m.len()) };
        let display = if is_dir {
            format!("{name}/")
        } else {
            name.clone()
        };
        let insert_text = format!("{dir_prefix}{display}");
        let candidate = PathCandidate {
            display,
            insert_text,
            is_dir,
            size_bytes,
        };

        if is_prefix {
            prefix_matches.push(candidate);
        } else {
            substr_matches.push(candidate);
        }
    }

    let mut results = if !prefix_matches.is_empty() {
        prefix_matches
    } else {
        substr_matches
    };

    results.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| {
                a.display
                    .to_ascii_lowercase()
                    .cmp(&b.display.to_ascii_lowercase())
            })
            .then_with(|| a.display.cmp(&b.display))
    });
    results.truncate(MAX_PATH_CANDIDATES);
    results
}

fn unquote_input_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('\'') && trimmed.ends_with('\''))
            || (trimmed.starts_with('"') && trimmed.ends_with('"')))
    {
        return trimmed[1..trimmed.len() - 1].to_string();
    }

    // Handle drag-and-drop backslash-escaped spaces on Unix shells (`my\ file.png`).
    #[cfg(unix)]
    if trimmed.contains("\\ ") {
        return trimmed.replace("\\ ", " ");
    }

    trimmed.to_string()
}

fn expand_tilde(raw: &str) -> Option<PathBuf> {
    if raw == "~" {
        return home_dir();
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return home_dir().map(|h| h.join(rest));
    }
    None
}

fn home_dir() -> Option<PathBuf> {
    if let Ok(home) = std::env::var("HOME") {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    UserDirs::new().map(|dirs| dirs.home_dir().to_path_buf())
}

fn longest_common_prefix(items: &[&str]) -> String {
    let Some(first) = items.first() else {
        return String::new();
    };
    let mut prefix: Vec<char> = first.chars().collect();
    for item in &items[1..] {
        let mut common = 0_usize;
        for (a, b) in prefix.iter().zip(item.chars()) {
            if *a == b {
                common += 1;
            } else {
                break;
            }
        }
        prefix.truncate(common);
        if prefix.is_empty() {
            break;
        }
    }
    prefix.into_iter().collect()
}

fn delete_last_path_segment(input: &mut String) {
    while input.ends_with('/') || input.ends_with('\\') {
        input.pop();
    }
    if let Some(pos) = input.rfind(['/', '\\']) {
        input.truncate(pos + 1);
    } else {
        input.clear();
    }
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn make_temp_tree() -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "jtui-upload-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(root.join("screenshots")).expect("create screenshots dir");
        fs::write(root.join("screenshots/login-error.png"), b"png-1").expect("write png 1");
        fs::write(root.join("screenshots/login-mobile.png"), b"png-2").expect("write png 2");
        fs::write(root.join("trace.har"), b"{}").expect("write har");
        fs::write(root.join(".hidden.log"), b"secret").expect("write hidden");
        root
    }

    #[test]
    fn lists_dirs_first_hides_dotfiles_and_tab_completes_lcp_and_subdir() {
        let root = make_temp_tree();
        let mut overlay = UploadAttachmentOverlay::with_base_dir(
            1,
            "PROJ-1042".to_string(),
            root.clone(),
            String::new(),
        );

        // Hidden file skipped; directory appears before regular file.
        assert_eq!(overlay.candidates.len(), 2);
        assert!(overlay.candidates[0].is_dir);
        assert_eq!(overlay.candidates[0].display, "screenshots/");
        assert_eq!(overlay.candidates[1].display, "trace.har");

        // Typing `scr` + Tab completes `screenshots/` and immediately lists its children.
        for ch in "scr".chars() {
            assert_eq!(
                overlay.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
                UploadKeyOutcome::Consumed
            );
        }
        assert_eq!(
            overlay.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
            UploadKeyOutcome::Consumed
        );
        assert_eq!(overlay.input, "screenshots/");
        assert_eq!(overlay.candidates.len(), 2);

        // Pressing Tab completes longest common prefix `screenshots/login-`.
        overlay.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(overlay.input, "screenshots/login-");

        // Down selects second file (`login-mobile.png`), Tab fills it, Enter submits.
        overlay.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        overlay.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(overlay.input, "screenshots/login-mobile.png");

        let outcome = overlay.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        match outcome {
            UploadKeyOutcome::Submit {
                path,
                filename,
                size_bytes,
            } => {
                assert_eq!(filename, "login-mobile.png");
                assert_eq!(size_bytes, 5);
                assert_eq!(path, root.join("screenshots/login-mobile.png"));
            }
            other => panic!("expected Submit, got {other:?}"),
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn enter_on_missing_file_shows_error_and_quotes_are_unwrapped() {
        let root = make_temp_tree();
        let mut overlay = UploadAttachmentOverlay::with_base_dir(
            1,
            "PROJ-1042".to_string(),
            root.clone(),
            "does-not-exist.png".to_string(),
        );
        assert_eq!(
            overlay.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            UploadKeyOutcome::Consumed
        );
        assert!(
            overlay
                .error
                .as_deref()
                .is_some_and(|e| e.contains("File not found"))
        );

        // Quoted drag-and-drop path submits cleanly.
        overlay.input = format!("'{}'", root.join("trace.har").display());
        let outcome = overlay.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(
            outcome,
            UploadKeyOutcome::Submit { ref filename, .. } if filename == "trace.har"
        ));

        let _ = fs::remove_dir_all(&root);
    }
}
