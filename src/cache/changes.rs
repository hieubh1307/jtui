//! Pure "changed since last seen" detection logic for list dots and detail change highlights.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::domain::{Comment, Issue, parse_jira_timestamp_unix};

/// Snapshot of an issue's state at the moment the user last opened/viewed it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LastSeenRecord {
    /// Jira issue key (e.g. `PROJ-1042`).
    pub issue_key: String,
    /// Unix timestamp (seconds) when the user last viewed this issue.
    pub seen_at: i64,
    /// Jira `updated` ISO-8601 timestamp observed at last view.
    pub last_updated: Option<String>,
    /// Workflow status name observed at last view.
    pub last_status: Option<String>,
    /// Total comment count observed at last view.
    pub last_comment_count: usize,
    /// Comment IDs already viewed by the user (in display order).
    pub seen_comment_ids: Vec<String>,
}

impl LastSeenRecord {
    /// Builds a [`LastSeenRecord`] from a loaded issue and its visible comments.
    #[must_use]
    pub fn from_issue(issue: &Issue, comments: &[Comment], seen_at: i64) -> Self {
        let effective_comments = if comments.is_empty() {
            issue.comments.as_slice()
        } else {
            comments
        };
        let mut seen_comment_ids = Vec::with_capacity(effective_comments.len());
        let mut dedup = HashSet::new();
        for comment in effective_comments {
            if !comment.id.is_empty() && dedup.insert(comment.id.clone()) {
                seen_comment_ids.push(comment.id.clone());
            }
        }
        let last_comment_count = issue.comment_count.max(effective_comments.len());
        let last_status = (!issue.status.trim().is_empty()).then(|| issue.status.clone());
        Self {
            issue_key: issue.key.clone(),
            seen_at,
            last_updated: issue.updated.clone(),
            last_status,
            last_comment_count,
            seen_comment_ids,
        }
    }

    /// Merges newly loaded comments into this record without losing previously seen comment IDs.
    pub fn merge_comments(&mut self, comments: &[Comment], total: Option<usize>, seen_at: i64) {
        self.seen_at = self.seen_at.max(seen_at);
        let mut known: HashSet<String> = self.seen_comment_ids.iter().cloned().collect();
        for comment in comments {
            if !comment.id.is_empty() && known.insert(comment.id.clone()) {
                self.seen_comment_ids.push(comment.id.clone());
            }
        }
        let observed = self.seen_comment_ids.len().max(comments.len());
        let next_total = total.unwrap_or(0).max(observed);
        self.last_comment_count = self.last_comment_count.max(next_total);
    }

    /// Preserves previously recorded `seen_comment_ids` when updating from a payload whose comments
    /// were not yet loaded (e.g. a summary row with `comment_count > 0`).
    pub fn merge_previous(&mut self, previous: &Self) {
        if self.seen_comment_ids.is_empty() && !previous.seen_comment_ids.is_empty() {
            self.seen_comment_ids = previous.seen_comment_ids.clone();
        }
    }
}

/// Diff highlights computed for an issue relative to its previous [`LastSeenRecord`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DetailChangeHighlight {
    /// Previous workflow status before this open, when the status changed.
    pub previous_status: Option<String>,
    /// Comment IDs added since the user last opened this issue.
    pub new_comment_ids: HashSet<String>,
    /// Total count of new comments since last open (including unloaded paginated comments).
    pub new_comment_count: usize,
    /// `true` when Jira's `updated` timestamp moved forward since last open.
    pub updated_changed: bool,
}

impl DetailChangeHighlight {
    /// Returns `true` when any tracked aspect of the issue changed since last seen.
    #[must_use]
    pub fn has_changes(&self) -> bool {
        self.previous_status.is_some() || self.new_comment_count > 0 || self.updated_changed
    }

    /// Returns `true` if `comment_id` is highlighted as a new comment since last open.
    #[must_use]
    pub fn is_new_comment(&self, comment_id: &str) -> bool {
        !comment_id.is_empty() && self.new_comment_ids.contains(comment_id)
    }

    /// Formats a compact human-readable summary of what changed since last open.
    #[must_use]
    pub fn summary_label(&self, current_status: &str) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(prev) = &self.previous_status {
            if !current_status.trim().is_empty() {
                parts.push(format!("Status: {prev} → {current_status}"));
            } else {
                parts.push(format!("Status changed from {prev}"));
            }
        }
        if self.new_comment_count > 0 {
            let noun = if self.new_comment_count == 1 {
                "comment"
            } else {
                "comments"
            };
            parts.push(format!("+{} new {noun}", self.new_comment_count));
        }
        if parts.is_empty() && self.updated_changed {
            parts.push("Updated since last seen".to_string());
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

/// Returns `true` when `current` is strictly newer than `seen` (comparing Unix timestamps when parseable).
#[must_use]
pub fn is_timestamp_newer(current: Option<&str>, seen: Option<&str>) -> bool {
    let Some(cur) = current.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let Some(prev) = seen.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    if cur == prev {
        return false;
    }
    match (
        parse_jira_timestamp_unix(cur),
        parse_jira_timestamp_unix(prev),
    ) {
        (Some(cur_ts), Some(prev_ts)) => cur_ts > prev_ts,
        _ => cur != prev,
    }
}

/// Returns `true` when an issue's workflow status differs from the last-seen status (case-insensitive).
#[must_use]
pub fn is_status_changed(current_status: &str, seen_status: Option<&str>) -> bool {
    let cur = current_status.trim();
    if cur.is_empty() {
        return false;
    }
    let Some(prev) = seen_status.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    !cur.eq_ignore_ascii_case(prev)
}

/// Returns `true` when `issue` has changed in any tracked way since `seen`.
#[must_use]
pub fn is_issue_changed_since_seen(issue: &Issue, seen: &LastSeenRecord) -> bool {
    if is_timestamp_newer(issue.updated.as_deref(), seen.last_updated.as_deref()) {
        return true;
    }
    if is_status_changed(&issue.status, seen.last_status.as_deref()) {
        return true;
    }
    let observed_comments = issue.comment_count.max(issue.comments.len());
    if observed_comments > seen.last_comment_count {
        return true;
    }
    if !seen.seen_comment_ids.is_empty() {
        let known: HashSet<&str> = seen.seen_comment_ids.iter().map(String::as_str).collect();
        if issue
            .comments
            .iter()
            .any(|c| !c.id.is_empty() && !known.contains(c.id.as_str()))
        {
            return true;
        }
    }
    false
}

/// Computes detail-screen change highlights comparing `issue` and `comments` against `previous_seen`.
///
/// Returns an empty highlight when `previous_seen` is `None` (first time opening an issue).
#[must_use]
pub fn detect_detail_changes(
    issue: &Issue,
    comments: &[Comment],
    previous_seen: Option<&LastSeenRecord>,
) -> DetailChangeHighlight {
    let Some(seen) = previous_seen else {
        return DetailChangeHighlight::default();
    };

    let previous_status = if is_status_changed(&issue.status, seen.last_status.as_deref()) {
        seen.last_status.clone()
    } else {
        None
    };

    let effective_comments = if comments.is_empty() {
        issue.comments.as_slice()
    } else {
        comments
    };

    let mut new_comment_ids = HashSet::new();
    if !seen.seen_comment_ids.is_empty() {
        let known: HashSet<&str> = seen.seen_comment_ids.iter().map(String::as_str).collect();
        for comment in effective_comments {
            if !comment.id.is_empty() && !known.contains(comment.id.as_str()) {
                new_comment_ids.insert(comment.id.clone());
            }
        }
    } else if seen.last_comment_count == 0 {
        for comment in effective_comments {
            if !comment.id.is_empty() {
                new_comment_ids.insert(comment.id.clone());
            }
        }
    } else {
        // Fallback for migrated v1 records without `seen_comment_ids`:
        // prefer timestamps newer than `last_updated` (or `seen_at`), then trailing count diff.
        let cutoff_ts = seen
            .last_updated
            .as_deref()
            .and_then(parse_jira_timestamp_unix)
            .unwrap_or(seen.seen_at);
        for comment in effective_comments {
            let comment_ts = comment
                .created
                .as_deref()
                .or(comment.updated.as_deref())
                .and_then(parse_jira_timestamp_unix);
            if let Some(ts) = comment_ts
                && ts > cutoff_ts
                && !comment.id.is_empty()
            {
                new_comment_ids.insert(comment.id.clone());
            }
        }
        if new_comment_ids.is_empty() && effective_comments.len() > seen.last_comment_count {
            for comment in &effective_comments[seen.last_comment_count..] {
                if !comment.id.is_empty() {
                    new_comment_ids.insert(comment.id.clone());
                }
            }
        }
    }

    let total_comments = issue.comment_count.max(effective_comments.len());
    let count_delta = total_comments.saturating_sub(seen.last_comment_count);
    let new_comment_count = new_comment_ids.len().max(count_delta);
    let updated_changed =
        is_timestamp_newer(issue.updated.as_deref(), seen.last_updated.as_deref());

    DetailChangeHighlight {
        previous_status,
        new_comment_ids,
        new_comment_count,
        updated_changed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{BlockNode, Doc, Inline};

    fn make_comment(id: &str, created: &str) -> Comment {
        Comment {
            id: id.to_string(),
            author: None,
            body: Doc::new(vec![BlockNode::Paragraph(vec![Inline::plain("note")])]),
            raw_body: None,
            created: Some(created.to_string()),
            updated: None,
        }
    }

    fn make_issue(status: &str, updated: &str, comments: Vec<Comment>) -> Issue {
        Issue {
            key: "PROJ-1042".to_string(),
            summary: "Fix table alignment".to_string(),
            status: status.to_string(),
            updated: Some(updated.to_string()),
            comment_count: comments.len(),
            comments,
            ..Issue::default()
        }
    }

    #[test]
    fn timestamp_comparison_handles_timezones_and_equality() {
        assert!(!is_timestamp_newer(
            Some("2026-12-17T10:00:00.000+0700"),
            Some("2026-12-17T03:00:00Z")
        ));
        assert!(is_timestamp_newer(
            Some("2026-12-17T10:05:00.000+0700"),
            Some("2026-12-17T03:00:00Z")
        ));
        assert!(!is_timestamp_newer(
            Some("2026-12-17T09:59:00.000+0700"),
            Some("2026-12-17T10:00:00.000+0700")
        ));
    }

    #[test]
    fn detects_status_change_and_new_comments_by_id() {
        let c1 = make_comment("c-1", "2026-12-17T08:00:00Z");
        let c2 = make_comment("c-2", "2026-12-17T09:00:00Z");
        let c3 = make_comment("c-3", "2026-12-17T10:00:00Z");

        let before = make_issue(
            "In Progress",
            "2026-12-17T09:00:00Z",
            vec![c1.clone(), c2.clone()],
        );
        let seen = LastSeenRecord::from_issue(&before, &before.comments, 1_700_000_000);
        assert!(!is_issue_changed_since_seen(&before, &seen));

        let after = make_issue("In Review", "2026-12-17T10:00:00Z", vec![c1, c2, c3]);
        assert!(is_issue_changed_since_seen(&after, &seen));

        let diff = detect_detail_changes(&after, &after.comments, Some(&seen));
        assert!(diff.has_changes());
        assert_eq!(diff.previous_status.as_deref(), Some("In Progress"));
        assert_eq!(diff.new_comment_count, 1);
        assert!(!diff.is_new_comment("c-1"));
        assert!(!diff.is_new_comment("c-2"));
        assert!(diff.is_new_comment("c-3"));
        assert_eq!(
            diff.summary_label(&after.status).as_deref(),
            Some("Status: In Progress → In Review · +1 new comment")
        );
    }

    #[test]
    fn v1_migrated_record_without_comment_ids_falls_back_to_timestamps() {
        let c1 = make_comment("c-1", "2026-12-17T08:00:00Z");
        let c2 = make_comment("c-2", "2026-12-17T10:30:00Z");
        let issue = make_issue("In Progress", "2026-12-17T10:30:00Z", vec![c1, c2]);

        let legacy_seen = LastSeenRecord {
            issue_key: "PROJ-1042".to_string(),
            seen_at: 1_700_000_000,
            last_updated: Some("2026-12-17T09:00:00Z".to_string()),
            last_status: Some("In Progress".to_string()),
            last_comment_count: 1,
            seen_comment_ids: Vec::new(),
        };

        let diff = detect_detail_changes(&issue, &issue.comments, Some(&legacy_seen));
        assert!(diff.has_changes());
        assert!(diff.previous_status.is_none());
        assert_eq!(diff.new_comment_count, 1);
        assert!(!diff.is_new_comment("c-1"));
        assert!(diff.is_new_comment("c-2"));
    }

    #[test]
    fn first_open_without_last_seen_produces_no_highlights() {
        let issue = make_issue("To Do", "2026-12-17T09:00:00Z", Vec::new());
        let diff = detect_detail_changes(&issue, &[], None);
        assert!(!diff.has_changes());
        assert!(diff.summary_label(&issue.status).is_none());
    }
}
