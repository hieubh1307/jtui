//! Issue list workflow status filter: JQL combination, escaping, fuzzy matching, and picker state.

use std::collections::BTreeSet;

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config as MatcherConfig, Matcher, Utf32Str};

use crate::app::input::TextInput;
use crate::domain::{Issue, StatusCategory, WorkflowStatus, deduplicate_and_sort_statuses};

/// Escapes backslashes and double quotes in `raw` for safe inclusion in a JQL double-quoted literal.
#[must_use]
pub fn escape_jql_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            other => out.push(other),
        }
    }
    out
}

/// Splits a JQL query into `(predicate, optional_order_by)` outside quoted strings and parentheses.
///
/// Recognizes case-insensitive top-level `ORDER BY` clauses while ignoring `ORDER BY` appearing
/// inside single- or double-quoted strings (including escaped quotes/backslashes) or inside
/// identifiers such as `order_by` or `reorder`.
#[must_use]
pub fn split_jql_order_by(jql: &str) -> (&str, Option<&str>) {
    let trimmed = jql.trim();
    if trimmed.is_empty() {
        return ("", None);
    }

    let mut chars = trimmed.char_indices().peekable();
    let mut in_quote: Option<char> = None;
    let mut paren_depth: usize = 0;
    let mut prev_ch: Option<char> = None;

    while let Some((idx, ch)) = chars.next() {
        if let Some(q) = in_quote {
            if ch == '\\' {
                // Skip the escaped character inside the string literal.
                let _ = chars.next();
            } else if ch == q {
                in_quote = None;
            }
            prev_ch = Some(ch);
            continue;
        }

        match ch {
            '"' | '\'' => {
                in_quote = Some(ch);
            }
            '(' => {
                paren_depth = paren_depth.saturating_add(1);
            }
            ')' => {
                paren_depth = paren_depth.saturating_sub(1);
            }
            _ if paren_depth == 0
                && prev_ch.is_none_or(|p| !is_jql_ident_char(p))
                && starts_with_order_by(&trimmed[idx..]) =>
            {
                let predicate = trimmed[..idx].trim();
                let order_by = trimmed[idx..].trim();
                return (predicate, Some(order_by));
            }
            _ => {}
        }
        prev_ch = Some(ch);
    }

    (trimmed, None)
}

/// Combines `base_jql` with a server-side `status in (...)` clause while preserving any `ORDER BY`.
///
/// - When `statuses` is empty, returns `base_jql` unchanged.
/// - Wraps non-empty predicates in parentheses: `(<predicate>) AND status in ("A", "B") <ORDER BY ...>`.
/// - Handles empty queries and `ORDER BY`-only queries without emitting a dangling `AND`.
#[must_use]
pub fn combine_jql_with_statuses(base_jql: &str, statuses: &[String]) -> String {
    let clean_statuses: Vec<&str> = statuses
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if clean_statuses.is_empty() {
        return base_jql.to_string();
    }

    let quoted: Vec<String> = clean_statuses
        .iter()
        .map(|s| format!("\"{}\"", escape_jql_string(s)))
        .collect();
    let status_clause = format!("status in ({})", quoted.join(", "));

    let (predicate, order_by) = split_jql_order_by(base_jql);
    match (predicate.is_empty(), order_by) {
        (true, None) => status_clause,
        (true, Some(order)) => format!("{status_clause} {order}"),
        (false, None) => format!("({predicate}) AND {status_clause}"),
        (false, Some(order)) => format!("({predicate}) AND {status_clause} {order}"),
    }
}

/// Returns `true` when `base_jql`'s predicate (excluding `ORDER BY` and quoted strings) references
/// `resolution`, `status`, or `statusCategory`, which can cause empty results when combined with a
/// conflicting status filter (e.g. `resolution = Unresolved` combined with `Done`).
#[must_use]
pub fn base_query_restricts_status_or_resolution(base_jql: &str) -> bool {
    let (predicate, _) = split_jql_order_by(base_jql);
    if predicate.is_empty() {
        return false;
    }

    let mut chars = predicate.char_indices().peekable();
    let mut in_quote: Option<char> = None;

    while let Some((start, ch)) = chars.next() {
        if let Some(q) = in_quote {
            if ch == '\\' {
                let _ = chars.next();
            } else if ch == q {
                in_quote = None;
            }
            continue;
        }

        if ch == '"' || ch == '\'' {
            in_quote = Some(ch);
            continue;
        }

        if is_jql_ident_char(ch) {
            let mut end = start + ch.len_utf8();
            while let Some(&(next_idx, next_ch)) = chars.peek() {
                if is_jql_ident_char(next_ch) {
                    end = next_idx + next_ch.len_utf8();
                    let _ = chars.next();
                } else {
                    break;
                }
            }
            let token = &predicate[start..end];
            if token.eq_ignore_ascii_case("resolution")
                || token.eq_ignore_ascii_case("status")
                || token.eq_ignore_ascii_case("statuscategory")
            {
                return true;
            }
        }
    }

    false
}

/// Extracts deduplicated, category-ordered workflow statuses from a slice of loaded issues.
///
/// Used as an offline/error fallback when Jira's status endpoints cannot be reached.
#[must_use]
pub fn collect_statuses_from_issues(issues: &[Issue]) -> Vec<WorkflowStatus> {
    deduplicate_and_sort_statuses(issues.iter().filter_map(|issue| {
        let name = issue.status.trim();
        if name.is_empty() {
            return None;
        }
        Some(WorkflowStatus {
            id: issue.status_id.clone(),
            name: name.to_string(),
            category: issue.status_category,
        })
    }))
}

/// Ensures any currently active status filter entries are represented in `statuses`.
#[must_use]
pub fn merge_active_status_names(
    mut statuses: Vec<WorkflowStatus>,
    active_names: &[String],
) -> Vec<WorkflowStatus> {
    for name in active_names {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !statuses
            .iter()
            .any(|s| s.name.eq_ignore_ascii_case(trimmed))
        {
            statuses.push(WorkflowStatus {
                id: None,
                name: trimmed.to_string(),
                category: StatusCategory::from_jira(None, trimmed),
            });
        }
    }
    deduplicate_and_sort_statuses(statuses)
}

/// Multi-select fuzzy-filterable picker state for workflow statuses (`s` / `:status`).
#[derive(Debug, Clone, Default)]
pub struct StatusPickerState {
    /// Active fuzzy filter text typed by the user.
    pub query: TextInput,
    /// Indices into `StatusPickerOverlay::statuses` matching `query`.
    pub filtered_indices: Vec<usize>,
    /// Highlighted row index inside `filtered_indices`.
    pub selected: usize,
    /// Checked status indices inside `StatusPickerOverlay::statuses`.
    pub checked: BTreeSet<usize>,
    /// Optional fallback notice when displaying statuses extracted from loaded issues.
    pub fallback_notice: Option<String>,
}

impl StatusPickerState {
    /// Initializes a multi-select status picker pre-checking `active_statuses`.
    #[must_use]
    pub fn new(
        statuses: &[WorkflowStatus],
        active_statuses: &[String],
        initial_query: String,
        fallback_notice: Option<String>,
    ) -> Self {
        let mut checked = BTreeSet::new();
        for active in active_statuses {
            if let Some(idx) = statuses
                .iter()
                .position(|s| s.name.eq_ignore_ascii_case(active.trim()))
            {
                checked.insert(idx);
            }
        }
        let mut state = Self {
            query: TextInput::new(initial_query),
            filtered_indices: Vec::new(),
            selected: 0,
            checked,
            fallback_notice,
        };
        state.recompute_fuzzy(statuses);
        state
    }

    /// Recomputes `filtered_indices` against `query` using `nucleo-matcher`.
    pub fn recompute_fuzzy(&mut self, statuses: &[WorkflowStatus]) {
        self.filtered_indices = match_statuses(statuses, self.query.as_str());
        if self.filtered_indices.is_empty() {
            self.selected = 0;
        } else {
            self.selected = self.selected.min(self.filtered_indices.len() - 1);
        }
    }

    /// Moves the highlighted selection by `delta` rows, clamped to valid bounds.
    pub fn move_selection(&mut self, delta: isize) {
        let len = self.filtered_indices.len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        self.selected = (self.selected as isize + delta).clamp(0, (len - 1) as isize) as usize;
    }

    /// Toggles the checked state of the currently highlighted status (`Space`).
    pub fn toggle_selected(&mut self) -> bool {
        let Some(&status_idx) = self.filtered_indices.get(self.selected) else {
            return false;
        };
        if !self.checked.remove(&status_idx) {
            self.checked.insert(status_idx);
        }
        true
    }

    /// Clears all checked statuses (`Ctrl+X`).
    pub fn clear_all(&mut self) {
        self.checked.clear();
    }

    /// Returns the checked status names in deterministic category/name order.
    #[must_use]
    pub fn checked_names(&self, statuses: &[WorkflowStatus]) -> Vec<String> {
        self.checked
            .iter()
            .filter_map(|&idx| statuses.get(idx).map(|s| s.name.clone()))
            .collect()
    }
}

/// Active step inside the workflow status filter modal overlay.
#[derive(Debug, Clone)]
pub enum StatusPickerStep {
    /// Fetching available workflow statuses from Jira.
    Loading,
    /// Failed to fetch statuses and no loaded issues were available for fallback (`r` retry, `Esc` cancel).
    LoadError(String),
    /// Multi-select fuzzy picker over available statuses.
    Pick(StatusPickerState),
}

/// Complete state for the workflow status filter picker modal (`s` / `:status`).
#[derive(Debug, Clone)]
pub struct StatusPickerOverlay {
    /// Monotonic sequence number for discarding stale async status responses.
    pub seq: u64,
    /// Optional project key used for `/project/{key}/statuses` (displayed in header/loading state).
    pub project_key: Option<String>,
    /// Optional single-status fuzzy query from `:status <name>` awaiting initial load.
    pub pending_match: Option<String>,
    /// Deduplicated, category-sorted statuses available for selection.
    pub statuses: Vec<WorkflowStatus>,
    /// Active modal step.
    pub step: StatusPickerStep,
}

impl StatusPickerOverlay {
    /// Creates a new status picker overlay in [`StatusPickerStep::Loading`].
    #[must_use]
    pub fn loading(seq: u64, project_key: Option<String>, pending_match: Option<String>) -> Self {
        Self {
            seq,
            project_key,
            pending_match,
            statuses: Vec::new(),
            step: StatusPickerStep::Loading,
        }
    }

    /// Creates a new status picker overlay immediately ready in [`StatusPickerStep::Pick`].
    #[must_use]
    pub fn ready(
        seq: u64,
        project_key: Option<String>,
        statuses: Vec<WorkflowStatus>,
        active_statuses: &[String],
        fallback_notice: Option<String>,
    ) -> Self {
        let statuses = merge_active_status_names(statuses, active_statuses);
        let picker =
            StatusPickerState::new(&statuses, active_statuses, String::new(), fallback_notice);
        Self {
            seq,
            project_key,
            pending_match: None,
            statuses,
            step: StatusPickerStep::Pick(picker),
        }
    }
}

/// Returns indices into `statuses` matching `raw_query` ordered by fuzzy relevance.
///
/// When `raw_query` is empty, returns all indices in their category-grouped order.
#[must_use]
pub fn match_statuses(statuses: &[WorkflowStatus], raw_query: &str) -> Vec<usize> {
    let query = raw_query.trim();
    if query.is_empty() {
        return (0..statuses.len()).collect();
    }

    let mut matcher = Matcher::new(MatcherConfig::DEFAULT);
    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
    let mut buf = Vec::new();
    let mut scored: Vec<(u32, usize)> = statuses
        .iter()
        .enumerate()
        .filter_map(|(idx, status)| {
            let haystack = format!("{} {}", status.name, status.category.group_label());
            let score = pattern.score(Utf32Str::new(&haystack, &mut buf), &mut matcher)?;
            Some((score, idx))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, idx)| idx).collect()
}

/// Resolves the best single status index for `:status <name>` using exact, substring, or fuzzy match.
#[must_use]
pub fn resolve_status_fuzzy_match(statuses: &[WorkflowStatus], query: &str) -> Option<usize> {
    let needle = query.trim();
    if needle.is_empty() {
        return None;
    }

    // 1. Exact case-insensitive name match wins unconditionally.
    if let Some(exact) = statuses
        .iter()
        .position(|s| s.name.eq_ignore_ascii_case(needle))
    {
        return Some(exact);
    }

    // 2. Prefix match on status name when unique.
    let lower = needle.to_ascii_lowercase();
    let prefix_matches: Vec<usize> = statuses
        .iter()
        .enumerate()
        .filter_map(|(idx, s)| {
            s.name
                .to_ascii_lowercase()
                .starts_with(&lower)
                .then_some(idx)
        })
        .collect();
    if prefix_matches.len() == 1 {
        return prefix_matches.first().copied();
    }

    // 3. Best fuzzy match ranked on status name first, then name + category.
    let mut matcher = Matcher::new(MatcherConfig::DEFAULT);
    let pattern = Pattern::parse(needle, CaseMatching::Smart, Normalization::Smart);
    let mut buf = Vec::new();
    let mut name_scored: Vec<(u32, usize)> = statuses
        .iter()
        .enumerate()
        .filter_map(|(idx, status)| {
            let score = pattern.score(Utf32Str::new(&status.name, &mut buf), &mut matcher)?;
            Some((score, idx))
        })
        .collect();
    if !name_scored.is_empty() {
        name_scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        return name_scored.first().map(|&(_, idx)| idx);
    }

    match_statuses(statuses, needle).first().copied()
}

const fn is_jql_ident_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

fn starts_with_order_by(rest: &str) -> bool {
    let Some(order_word) = rest.get(..5) else {
        return false;
    };
    if !order_word.eq_ignore_ascii_case("order") {
        return false;
    }
    let after_order = &rest[5..];
    let mut chars = after_order.chars();
    if !chars.next().is_some_and(char::is_whitespace) {
        return false;
    }
    let after_ws = after_order.trim_start();
    let Some(by_word) = after_ws.get(..2) else {
        return false;
    };
    if !by_word.eq_ignore_ascii_case("by") {
        return false;
    }
    let after_by = &after_ws[2..];
    after_by
        .chars()
        .next()
        .is_none_or(|c| !is_jql_ident_char(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combines_jql_table_cases() {
        let cases: &[(&str, &[&str], &str)] = &[
            // Empty statuses leaves base untouched.
            (
                "assignee = currentUser() ORDER BY updated DESC",
                &[],
                "assignee = currentUser() ORDER BY updated DESC",
            ),
            // Empty query.
            ("", &["In Progress"], r#"status in ("In Progress")"#),
            ("   ", &["To Do", "Done"], r#"status in ("To Do", "Done")"#),
            // ORDER BY only (upper and lower case).
            (
                "ORDER BY updated DESC",
                &["In Progress", "Code Review"],
                r#"status in ("In Progress", "Code Review") ORDER BY updated DESC"#,
            ),
            (
                "order by created asc",
                &["Done"],
                r#"status in ("Done") order by created asc"#,
            ),
            // Standard query with ORDER BY.
            (
                "assignee = currentUser() AND resolution = Unresolved ORDER BY updated DESC",
                &["In Progress", "Review"],
                r#"(assignee = currentUser() AND resolution = Unresolved) AND status in ("In Progress", "Review") ORDER BY updated DESC"#,
            ),
            // Lowercase order by with extra whitespace/tabs.
            (
                "project = PROJ order   by priority DESC, updated DESC",
                &["Open"],
                r#"(project = PROJ) AND status in ("Open") order   by priority DESC, updated DESC"#,
            ),
            // Predicate without ORDER BY (including OR needing parens).
            (
                "assignee = currentUser() OR reporter = currentUser()",
                &["Done"],
                r#"(assignee = currentUser() OR reporter = currentUser()) AND status in ("Done")"#,
            ),
            // ORDER BY inside double-quoted string without real ORDER BY.
            (
                r#"summary ~ "sort order by date""#,
                &["In Progress"],
                r#"(summary ~ "sort order by date") AND status in ("In Progress")"#,
            ),
            // ORDER BY inside double-quoted string WITH real trailing ORDER BY.
            (
                r#"summary ~ "ORDER BY date" ORDER BY updated DESC"#,
                &["Done"],
                r#"(summary ~ "ORDER BY date") AND status in ("Done") ORDER BY updated DESC"#,
            ),
            // ORDER BY inside single-quoted string.
            (
                "summary ~ 'order by name' order by key asc",
                &["To Do"],
                r#"(summary ~ 'order by name') AND status in ("To Do") order by key asc"#,
            ),
            // Escaped quote inside double-quoted string containing ORDER BY.
            (
                r#"summary ~ "say \"ORDER BY\" now""#,
                &["Review"],
                r#"(summary ~ "say \"ORDER BY\" now") AND status in ("Review")"#,
            ),
            // Escaped backslash right before closing quote followed by real ORDER BY.
            (
                r#"summary ~ "dir\\" ORDER BY updated DESC"#,
                &["Done"],
                r#"(summary ~ "dir\\") AND status in ("Done") ORDER BY updated DESC"#,
            ),
            // Identifiers that resemble ORDER BY must not split.
            (
                "reorder by = 1 AND order_by = 2",
                &["Open"],
                r#"(reorder by = 1 AND order_by = 2) AND status in ("Open")"#,
            ),
            // Multi-byte UTF-8 (Vietnamese/emoji) before ORDER BY.
            (
                r#"summary ~ "Sửa lỗi cà phê 🚀" order by updated DESC"#,
                &["In Progress"],
                r#"(summary ~ "Sửa lỗi cà phê 🚀") AND status in ("In Progress") order by updated DESC"#,
            ),
            // Escaping quotes and backslashes in status names.
            (
                "project = PROJ ORDER BY updated DESC",
                &[r#"QA "Fast""#, r#"Dev\Stage"#, r#"A\"B"#],
                r#"(project = PROJ) AND status in ("QA \"Fast\"", "Dev\\Stage", "A\\\"B") ORDER BY updated DESC"#,
            ),
        ];

        for (base, statuses, expected) in cases {
            let owned: Vec<String> = statuses.iter().map(|s| (*s).to_string()).collect();
            assert_eq!(
                combine_jql_with_statuses(base, &owned),
                *expected,
                "failed for base={base:?}, statuses={statuses:?}"
            );
        }
    }

    #[test]
    fn detects_base_query_status_or_resolution_restrictions() {
        assert!(base_query_restricts_status_or_resolution(
            "assignee = currentUser() AND resolution = Unresolved ORDER BY updated DESC"
        ));
        assert!(base_query_restricts_status_or_resolution(
            r#"project = PROJ AND statusCategory = "In Progress" ORDER BY updated DESC"#
        ));
        assert!(base_query_restricts_status_or_resolution(
            "status != Done ORDER BY updated DESC"
        ));
        // Mine filter has no status/resolution clause.
        assert!(!base_query_restricts_status_or_resolution(
            "project = PROJ AND assignee = currentUser() ORDER BY updated DESC"
        ));
        // Quoted word "resolution" or "status" does not count.
        assert!(!base_query_restricts_status_or_resolution(
            r#"summary ~ "resolution status" ORDER BY updated DESC"#
        ));
        // ORDER BY status / resolution is sorting, not restricting.
        assert!(!base_query_restricts_status_or_resolution(
            "project = PROJ ORDER BY status ASC, resolution DESC"
        ));
        // Substring of another identifier does not count.
        assert!(!base_query_restricts_status_or_resolution(
            "my_status_note ~ \"foo\" ORDER BY updated DESC"
        ));
    }

    #[test]
    fn fuzzy_matches_and_resolves_single_status() {
        let statuses = deduplicate_and_sort_statuses([
            WorkflowStatus {
                id: Some("1".into()),
                name: "To Do".into(),
                category: StatusCategory::ToDo,
            },
            WorkflowStatus {
                id: Some("2".into()),
                name: "In Progress".into(),
                category: StatusCategory::InProgress,
            },
            WorkflowStatus {
                id: Some("3".into()),
                name: "Ready for staging".into(),
                category: StatusCategory::Review,
            },
            WorkflowStatus {
                id: Some("4".into()),
                name: "Done".into(),
                category: StatusCategory::Done,
            },
            WorkflowStatus {
                id: Some("5".into()),
                name: "Done - Archived".into(),
                category: StatusCategory::Done,
            },
        ]);

        // Exact match wins over prefix-overlapping "Done - Archived".
        let done_idx = resolve_status_fuzzy_match(&statuses, "done").expect("matches Done");
        assert_eq!(statuses[done_idx].name, "Done");

        // Fuzzy subsequence match.
        let stage_idx = resolve_status_fuzzy_match(&statuses, "stg").expect("matches staging");
        assert_eq!(statuses[stage_idx].name, "Ready for staging");

        let prog_idx = resolve_status_fuzzy_match(&statuses, "inpr").expect("matches In Progress");
        assert_eq!(statuses[prog_idx].name, "In Progress");

        assert_eq!(resolve_status_fuzzy_match(&statuses, "zzzzzz"), None);
    }
}
