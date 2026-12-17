//! State model and helpers for stacked issue detail screens.

use crate::cache::{DetailChangeHighlight, LastSeenRecord, detect_detail_changes};
use crate::domain::{Comment, Issue, IssueStub, PageCursor};

/// Active tab inside a [`DetailState`] screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DetailTab {
    /// Rich description, metadata, recent comments, and side summaries.
    #[default]
    Overview,
    /// Full paginated comments timeline.
    Comments,
    /// Issue attachments list.
    Attachments,
    /// Parent, subtasks, and linked issues list (press `Enter` to push onto stack).
    Links,
}

impl DetailTab {
    /// Returns the 0-based tab index (`0..=3`).
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Overview => 0,
            Self::Comments => 1,
            Self::Attachments => 2,
            Self::Links => 3,
        }
    }

    /// Maps a 0-based tab index (`0..=3`) to a [`DetailTab`].
    #[must_use]
    pub const fn from_index(idx: usize) -> Option<Self> {
        match idx {
            0 => Some(Self::Overview),
            1 => Some(Self::Comments),
            2 => Some(Self::Attachments),
            3 => Some(Self::Links),
            _ => None,
        }
    }

    /// Advances to the next tab, wrapping from `Links` back to `Overview`.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Overview => Self::Comments,
            Self::Comments => Self::Attachments,
            Self::Attachments => Self::Links,
            Self::Links => Self::Overview,
        }
    }

    /// Moves to the previous tab, wrapping from `Overview` back to `Links`.
    #[must_use]
    pub const fn prev(self) -> Self {
        match self {
            Self::Overview => Self::Links,
            Self::Comments => Self::Overview,
            Self::Attachments => Self::Comments,
            Self::Links => Self::Attachments,
        }
    }

    /// Returns the uppercase tab name displayed in the footer page badge.
    #[must_use]
    pub const fn badge_label(self) -> &'static str {
        match self {
            Self::Overview => "OVERVIEW",
            Self::Comments => "COMMENTS",
            Self::Attachments => "ATTACHMENTS",
            Self::Links => "LINKS",
        }
    }
}

/// Navigable row displayed on the Detail Links & Subtasks tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkNavItem {
    /// Human-readable relation label (e.g. `"Parent"`, `"Subtask"`, `"Blocks"`).
    pub relation: String,
    /// Target issue summary stub.
    pub target: IssueStub,
}

/// State backing a single stacked issue detail screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailState {
    /// Issue key (e.g. `PROJ-1042`).
    pub key: String,
    /// Active detail tab.
    pub tab: DetailTab,
    /// Loaded issue payload (may start seeded from the list row before full fetch completes).
    pub issue: Option<Issue>,
    /// True once a full `backend.issue(key)` response has been applied.
    pub full_loaded: bool,
    /// True when currently displaying disk-cached issue data awaiting a background network refresh.
    pub from_cache: bool,
    /// True while `backend.issue(key)` is in flight.
    pub loading: bool,
    /// Last issue fetch error message, if any.
    pub error: Option<String>,
    /// Baseline `last_seen` snapshot captured before opening this detail screen (for diff highlights).
    pub previous_seen: Option<LastSeenRecord>,
    /// Loaded comments for the Comments tab.
    pub comments: Vec<Comment>,
    /// Optional total comment count reported by Jira.
    pub comments_total: Option<u32>,
    /// Next-page cursor for loading additional comments.
    pub comments_next: Option<PageCursor>,
    /// True while fetching comments from `backend.comments(...)`.
    pub comments_loading: bool,
    /// Last comments fetch error message, if any.
    pub comments_error: Option<String>,
    /// Vertical line scroll offset on the Overview tab (`usize::MAX` snaps to bottom).
    pub overview_scroll: usize,
    /// Vertical line scroll offset on the Comments tab (`usize::MAX` snaps to bottom).
    pub comments_scroll: usize,
    /// Selected row index on the Attachments tab.
    pub attachment_selected: usize,
    /// Selected row index on the Links & Subtasks tab.
    pub link_selected: usize,
    /// Monotonic fetch sequence number for discarding stale async responses.
    pub seq: u64,
}

impl DetailState {
    /// Creates a new detail screen state, optionally seeded with cached or list-summary data.
    #[must_use]
    pub fn new(key: String, seed: Option<Issue>, full_loaded: bool, seq: u64) -> Self {
        Self::new_with_cache(key, seed, full_loaded, false, None, None, seq)
    }

    /// Creates a new detail screen state with explicit cache-refresh and `previous_seen` baseline.
    #[must_use]
    pub fn new_with_cache(
        key: String,
        seed: Option<Issue>,
        full_loaded: bool,
        from_cache: bool,
        cached_comments: Option<(Vec<Comment>, Option<u32>)>,
        previous_seen: Option<LastSeenRecord>,
        seq: u64,
    ) -> Self {
        let (comments, comments_total) = match cached_comments {
            Some((c, total)) if !c.is_empty() => {
                let seed_total = seed.as_ref().map(|i| i.comment_count as u32);
                let best_total = total
                    .into_iter()
                    .chain(seed_total)
                    .chain(std::iter::once(c.len() as u32))
                    .max();
                (c, best_total)
            }
            _ => {
                let c = seed
                    .as_ref()
                    .map(|i| i.comments.clone())
                    .unwrap_or_default();
                let total = seed.as_ref().map(|i| i.comment_count as u32);
                (c, total)
            }
        };
        Self {
            key,
            tab: DetailTab::Overview,
            issue: seed,
            full_loaded,
            from_cache,
            loading: !full_loaded || from_cache,
            error: None,
            previous_seen,
            comments,
            comments_total,
            comments_next: None,
            comments_loading: false,
            comments_error: None,
            overview_scroll: 0,
            comments_scroll: 0,
            attachment_selected: 0,
            link_selected: 0,
            seq,
        }
    }

    /// Computes change highlights (changed status and new comments) relative to `previous_seen`.
    #[must_use]
    pub fn change_highlight(&self) -> DetailChangeHighlight {
        match &self.issue {
            Some(issue) => detect_detail_changes(
                issue,
                self.effective_comments(),
                self.previous_seen.as_ref(),
            ),
            None => DetailChangeHighlight::default(),
        }
    }

    /// Applies a freshly loaded full [`Issue`] payload to this detail screen.
    pub fn apply_loaded_issue(&mut self, issue: Issue) {
        self.loading = false;
        self.full_loaded = true;
        self.from_cache = false;
        self.error = None;
        self.comments_error = None;
        if !issue.comments.is_empty() || self.comments.is_empty() || issue.comment_count == 0 {
            self.comments = issue.comments.clone();
        }
        let total = issue.comment_count.max(self.comments.len()) as u32;
        self.comments_total = Some(total);
        if (self.comments.len() as u32) < total && self.comments_next.is_none() {
            self.comments_next = Some(PageCursor::Offset {
                start_at: self.comments.len() as u32,
                max_results: 50,
            });
        }
        self.issue = Some(issue);
        self.clamp_selections();
    }

    /// Clamps attachment and link cursors to the currently loaded issue's lengths.
    pub fn clamp_selections(&mut self) {
        let att_len = self.issue.as_ref().map_or(0, |i| i.attachments.len());
        if att_len == 0 {
            self.attachment_selected = 0;
        } else {
            self.attachment_selected = self.attachment_selected.min(att_len - 1);
        }

        let links_len = self.navigable_links().len();
        if links_len == 0 {
            self.link_selected = 0;
        } else {
            self.link_selected = self.link_selected.min(links_len - 1);
        }
    }

    /// Returns all navigable related issues (parent, subtasks, and issue links) in display order.
    #[must_use]
    pub fn navigable_links(&self) -> Vec<LinkNavItem> {
        let Some(issue) = &self.issue else {
            return Vec::new();
        };
        let mut items = Vec::new();
        if let Some(parent) = &issue.parent {
            items.push(LinkNavItem {
                relation: "Parent".to_string(),
                target: parent.clone(),
            });
        }
        for sub in &issue.subtasks {
            items.push(LinkNavItem {
                relation: "Subtask".to_string(),
                target: sub.clone(),
            });
        }
        for link in &issue.links {
            items.push(LinkNavItem {
                relation: link.relation.clone(),
                target: link.target.clone(),
            });
        }
        items
    }

    /// Returns the currently selected navigable link item on the Links tab, if any.
    #[must_use]
    pub fn selected_link(&self) -> Option<LinkNavItem> {
        let items = self.navigable_links();
        items.get(self.link_selected).cloned()
    }

    /// Returns the comments slice to display (preferring paginated comments over seed).
    #[must_use]
    pub fn effective_comments(&self) -> &[Comment] {
        if !self.comments.is_empty() {
            &self.comments
        } else if let Some(issue) = &self.issue {
            &issue.comments
        } else {
            &[]
        }
    }

    /// Returns the best known total comment count for tab badges.
    #[must_use]
    pub fn effective_comment_count(&self) -> usize {
        let loaded = self.effective_comments().len();
        let total = self
            .comments_total
            .map(|t| t as usize)
            .or_else(|| self.issue.as_ref().map(|i| i.comment_count))
            .unwrap_or(0);
        loaded.max(total)
    }

    /// Returns the attachment count for tab badges.
    #[must_use]
    pub fn attachment_count(&self) -> usize {
        self.issue
            .as_ref()
            .map_or(0, |i| i.attachments.len().max(i.attachment_count))
    }

    /// Returns the total count of parent + subtasks + linked issues for tab badges.
    #[must_use]
    pub fn links_count(&self) -> usize {
        self.navigable_links().len()
    }
}
