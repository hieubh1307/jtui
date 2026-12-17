//! Resizable split-panel state, ratio/column clamping, visibility toggles, and scroll remapping.

use ratatui::text::Line;

use crate::cache::PersistedPanelLayout;
use crate::config::{DEFAULT_DETAIL_SPLIT, DEFAULT_LIST_SPLIT, MAX_PANEL_SPLIT, MIN_PANEL_SPLIT};
use crate::ui::detail::clamp_scroll;
use crate::ui::detail::inline_media::OVERVIEW_TWO_COL_MIN_WIDTH;

/// Percentage step applied per `<` / `>` panel resize keypress.
pub const PANEL_SPLIT_STEP: u16 = 5;

/// Minimum usable width (in terminal columns) enforced for each side of a split layout.
pub const MIN_PANEL_WIDTH: u16 = 28;

/// Minimum total area width required to render two usable side-by-side panels.
pub const MIN_TWO_COL_WIDTH: u16 = MIN_PANEL_WIDTH * 2;

/// Screen whose split-panel layout is being queried or modified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelTarget {
    /// Issue list (`table | preview`).
    List,
    /// Issue detail Overview tab (`description | attachments + links`).
    Detail,
}

impl PanelTarget {
    /// Short human-readable label for the right-hand pane of this target.
    #[must_use]
    pub const fn right_panel_label(self) -> &'static str {
        match self {
            Self::List => "Preview",
            Self::Detail => "Sidebar",
        }
    }
}

/// Visibility mode for a screen's right-hand panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PanelVisibility {
    /// Automatically show when terminal width reaches the screen's default threshold.
    #[default]
    Auto,
    /// Explicitly shown via `z` / `:panels toggle` whenever both panels fit (`>= 56` cols).
    Shown,
    /// Explicitly hidden via `z` / `:panels toggle` so the left panel uses the full width.
    Hidden,
}

impl PanelVisibility {
    /// Converts a persisted SQLite `Option<bool>` into a [`PanelVisibility`].
    #[must_use]
    pub const fn from_persisted(value: Option<bool>) -> Self {
        match value {
            None => Self::Auto,
            Some(true) => Self::Shown,
            Some(false) => Self::Hidden,
        }
    }

    /// Converts this visibility mode into the SQLite `Option<bool>` representation.
    #[must_use]
    pub const fn to_persisted(self) -> Option<bool> {
        match self {
            Self::Auto => None,
            Self::Shown => Some(true),
            Self::Hidden => Some(false),
        }
    }
}

/// Reason a split-capable screen is currently rendering in single-column mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SingleColumnReason {
    /// Terminal is too narrow to fit two [`MIN_PANEL_WIDTH`]-column panels side by side.
    TooNarrow {
        /// Minimum column count required to split.
        min_cols: u16,
    },
    /// Terminal can fit both panels, but is below the automatic split threshold while in `Auto` mode.
    BelowAutoThreshold,
    /// User explicitly hid the right-hand panel via `z` / `:panels toggle`.
    HiddenByUser,
}

/// Resolved horizontal layout for a split-capable screen at a specific width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelLayoutResolution {
    /// Two side-by-side panels with guaranteed `>= MIN_PANEL_WIDTH` columns each.
    Split {
        /// Left panel width in columns.
        left_width: u16,
        /// Right panel width in columns.
        right_width: u16,
        /// Effective left-panel percentage after clamping to `[30, 85]` and minimum widths.
        effective_pct: u16,
    },
    /// Single-column mode where the left panel uses the entire available width.
    SingleColumn(SingleColumnReason),
}

/// Outcome of a user panel resize, reset, or visibility toggle command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelActionOutcome {
    /// Whether the persisted panel state was updated.
    pub mutated: bool,
    /// Whether the visible rendered geometry actually changed.
    pub layout_changed: bool,
    /// Short user-facing toast message describing the result or why it was blocked.
    pub toast: String,
}

/// Per-screen split proportions and visibility state kept in [`crate::app::App`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PanelState {
    /// Validated default left-panel percentage for List (`[ui].list_split`, clamped `30..=85`).
    pub default_list_split: u16,
    /// Validated default left-panel percentage for Detail Overview (`[ui].detail_split`, clamped `30..=85`).
    pub default_detail_split: u16,
    /// User-adjusted List left-panel percentage, or `None` to track `default_list_split`.
    pub list_split_override: Option<u16>,
    /// User-adjusted Detail Overview left-panel percentage, or `None` to track `default_detail_split`.
    pub detail_split_override: Option<u16>,
    /// Visibility override for the List preview pane.
    pub list_visibility: PanelVisibility,
    /// Visibility override for the Detail Overview right sidebar.
    pub detail_visibility: PanelVisibility,
}

impl Default for PanelState {
    fn default() -> Self {
        Self::from_defaults(DEFAULT_LIST_SPLIT, DEFAULT_DETAIL_SPLIT)
    }
}

impl PanelState {
    /// Creates a [`PanelState`] from validated config defaults.
    #[must_use]
    pub fn from_defaults(default_list_split: u16, default_detail_split: u16) -> Self {
        Self {
            default_list_split: default_list_split.clamp(MIN_PANEL_SPLIT, MAX_PANEL_SPLIT),
            default_detail_split: default_detail_split.clamp(MIN_PANEL_SPLIT, MAX_PANEL_SPLIT),
            list_split_override: None,
            detail_split_override: None,
            list_visibility: PanelVisibility::Auto,
            detail_visibility: PanelVisibility::Auto,
        }
    }

    /// Applies persisted SQLite ratios and visibility overrides on startup hydration.
    pub fn apply_persisted(&mut self, persisted: PersistedPanelLayout) {
        self.list_split_override = persisted
            .list_split
            .map(|v| v.clamp(MIN_PANEL_SPLIT, MAX_PANEL_SPLIT));
        self.detail_split_override = persisted
            .detail_split
            .map(|v| v.clamp(MIN_PANEL_SPLIT, MAX_PANEL_SPLIT));
        self.list_visibility = PanelVisibility::from_persisted(persisted.list_visible);
        self.detail_visibility = PanelVisibility::from_persisted(persisted.detail_visible);
    }

    /// Builds a [`PersistedPanelLayout`] snapshot for saving to SQLite.
    #[must_use]
    pub const fn persisted_snapshot(&self) -> PersistedPanelLayout {
        PersistedPanelLayout {
            list_split: self.list_split_override,
            detail_split: self.detail_split_override,
            list_visible: self.list_visibility.to_persisted(),
            detail_visible: self.detail_visibility.to_persisted(),
        }
    }

    /// Returns the configured default left-panel ratio for `target`.
    #[must_use]
    pub const fn default_ratio(&self, target: PanelTarget) -> u16 {
        match target {
            PanelTarget::List => self.default_list_split,
            PanelTarget::Detail => self.default_detail_split,
        }
    }

    /// Returns the active (stored or default) left-panel ratio for `target`.
    #[must_use]
    pub const fn ratio(&self, target: PanelTarget) -> u16 {
        match target {
            PanelTarget::List => match self.list_split_override {
                Some(v) => v,
                None => self.default_list_split,
            },
            PanelTarget::Detail => match self.detail_split_override {
                Some(v) => v,
                None => self.default_detail_split,
            },
        }
    }

    /// Returns the visibility mode for `target`.
    #[must_use]
    pub const fn visibility(&self, target: PanelTarget) -> PanelVisibility {
        match target {
            PanelTarget::List => self.list_visibility,
            PanelTarget::Detail => self.detail_visibility,
        }
    }

    /// Resolves whether `target` renders split or single-column at `area_width`.
    #[must_use]
    pub fn resolve(
        &self,
        target: PanelTarget,
        area_width: u16,
        list_preview_min_width: u16,
    ) -> PanelLayoutResolution {
        if area_width < MIN_TWO_COL_WIDTH {
            return PanelLayoutResolution::SingleColumn(SingleColumnReason::TooNarrow {
                min_cols: MIN_TWO_COL_WIDTH,
            });
        }

        let auto_min_width = auto_threshold(target, list_preview_min_width);
        let visible = match self.visibility(target) {
            PanelVisibility::Hidden => {
                return PanelLayoutResolution::SingleColumn(SingleColumnReason::HiddenByUser);
            }
            PanelVisibility::Shown => true,
            PanelVisibility::Auto => area_width >= auto_min_width,
        };

        if !visible {
            return PanelLayoutResolution::SingleColumn(SingleColumnReason::BelowAutoThreshold);
        }

        match compute_split_widths(area_width, self.ratio(target)) {
            Some((left_width, right_width, effective_pct)) => PanelLayoutResolution::Split {
                left_width,
                right_width,
                effective_pct,
            },
            None => PanelLayoutResolution::SingleColumn(SingleColumnReason::TooNarrow {
                min_cols: MIN_TWO_COL_WIDTH,
            }),
        }
    }

    /// Returns `(left_width, right_width)` for List when preview is visible at `area_width`.
    #[must_use]
    pub fn list_split_widths(
        &self,
        area_width: u16,
        list_preview_min_width: u16,
    ) -> Option<(u16, u16)> {
        match self.resolve(PanelTarget::List, area_width, list_preview_min_width) {
            PanelLayoutResolution::Split {
                left_width,
                right_width,
                ..
            } => Some((left_width, right_width)),
            PanelLayoutResolution::SingleColumn(_) => None,
        }
    }

    /// Returns `(left_width, right_width)` for Detail Overview when two-column at `area_width`.
    #[must_use]
    pub fn detail_split_widths(&self, area_width: u16) -> Option<(u16, u16)> {
        match self.resolve(PanelTarget::Detail, area_width, 0) {
            PanelLayoutResolution::Split {
                left_width,
                right_width,
                ..
            } => Some((left_width, right_width)),
            PanelLayoutResolution::SingleColumn(_) => None,
        }
    }

    /// Widens or narrows the left panel of `target` by `delta` percentage points (typically `±5`).
    pub fn adjust_ratio(
        &mut self,
        target: PanelTarget,
        delta: i16,
        area_width: u16,
        list_preview_min_width: u16,
    ) -> PanelActionOutcome {
        let current_eff = match self.resolve(target, area_width, list_preview_min_width) {
            PanelLayoutResolution::Split { effective_pct, .. } => effective_pct,
            PanelLayoutResolution::SingleColumn(reason) => {
                return PanelActionOutcome {
                    mutated: false,
                    layout_changed: false,
                    toast: single_column_toast(target, reason),
                };
            }
        };

        let raw_next = (i32::from(current_eff) + i32::from(delta)).clamp(0, 100) as u16;
        let next_pct = clamp_pct_for_width(raw_next, area_width).unwrap_or(current_eff);
        let prev_stored = self.ratio(target);
        self.set_override(target, Some(next_pct));

        PanelActionOutcome {
            mutated: prev_stored != next_pct || self.ratio_override(target).is_some(),
            layout_changed: next_pct != current_eff,
            toast: format_ratio_toast(next_pct),
        }
    }

    /// Sets the left panel of `target` to `requested_pct` (clamped to `[30, 85]` and min panel width).
    pub fn set_ratio(
        &mut self,
        target: PanelTarget,
        requested_pct: u16,
        area_width: u16,
        list_preview_min_width: u16,
    ) -> PanelActionOutcome {
        let current_eff = match self.resolve(target, area_width, list_preview_min_width) {
            PanelLayoutResolution::Split { effective_pct, .. } => effective_pct,
            PanelLayoutResolution::SingleColumn(reason) => {
                return PanelActionOutcome {
                    mutated: false,
                    layout_changed: false,
                    toast: single_column_toast(target, reason),
                };
            }
        };

        let next_pct = clamp_pct_for_width(requested_pct, area_width).unwrap_or(current_eff);
        self.set_override(target, Some(next_pct));

        PanelActionOutcome {
            mutated: true,
            layout_changed: next_pct != current_eff,
            toast: format_ratio_toast(next_pct),
        }
    }

    /// Resets the left panel ratio of `target` back to its configured default (`=` / `:panels reset`).
    pub fn reset_ratio(
        &mut self,
        target: PanelTarget,
        area_width: u16,
        list_preview_min_width: u16,
    ) -> PanelActionOutcome {
        let current_eff = match self.resolve(target, area_width, list_preview_min_width) {
            PanelLayoutResolution::Split { effective_pct, .. } => effective_pct,
            PanelLayoutResolution::SingleColumn(reason) => {
                return PanelActionOutcome {
                    mutated: false,
                    layout_changed: false,
                    toast: single_column_toast(target, reason),
                };
            }
        };

        let had_override = self.ratio_override(target).is_some();
        self.set_override(target, None);
        let default_pct = self.default_ratio(target);
        let next_eff = clamp_pct_for_width(default_pct, area_width).unwrap_or(default_pct);

        PanelActionOutcome {
            mutated: had_override,
            layout_changed: next_eff != current_eff,
            toast: format_ratio_toast(next_eff),
        }
    }

    /// Toggles the right-hand panel visibility for `target` (`z` / `:panels toggle`).
    pub fn toggle_right_panel(
        &mut self,
        target: PanelTarget,
        area_width: u16,
        list_preview_min_width: u16,
    ) -> PanelActionOutcome {
        match self.resolve(target, area_width, list_preview_min_width) {
            PanelLayoutResolution::Split { .. } => {
                self.set_visibility(target, PanelVisibility::Hidden);
                PanelActionOutcome {
                    mutated: true,
                    layout_changed: true,
                    toast: format!("{} hidden (z to show)", target.right_panel_label()),
                }
            }
            PanelLayoutResolution::SingleColumn(SingleColumnReason::TooNarrow { min_cols }) => {
                PanelActionOutcome {
                    mutated: false,
                    layout_changed: false,
                    toast: format!(
                        "Terminal too narrow for split panels (need ≥ {min_cols} cols)."
                    ),
                }
            }
            PanelLayoutResolution::SingleColumn(
                SingleColumnReason::BelowAutoThreshold | SingleColumnReason::HiddenByUser,
            ) => {
                let threshold = auto_threshold(target, list_preview_min_width);
                let next_vis = if area_width >= threshold {
                    PanelVisibility::Auto
                } else {
                    PanelVisibility::Shown
                };
                self.set_visibility(target, next_vis);
                let eff_pct = clamp_pct_for_width(self.ratio(target), area_width)
                    .unwrap_or(self.ratio(target));
                PanelActionOutcome {
                    mutated: true,
                    layout_changed: true,
                    toast: format!(
                        "{} shown ({eff_pct} / {})",
                        target.right_panel_label(),
                        100_u16.saturating_sub(eff_pct)
                    ),
                }
            }
        }
    }

    const fn ratio_override(&self, target: PanelTarget) -> Option<u16> {
        match target {
            PanelTarget::List => self.list_split_override,
            PanelTarget::Detail => self.detail_split_override,
        }
    }

    fn set_override(&mut self, target: PanelTarget, value: Option<u16>) {
        match target {
            PanelTarget::List => self.list_split_override = value,
            PanelTarget::Detail => self.detail_split_override = value,
        }
    }

    fn set_visibility(&mut self, target: PanelTarget, visibility: PanelVisibility) {
        match target {
            PanelTarget::List => self.list_visibility = visibility,
            PanelTarget::Detail => self.detail_visibility = visibility,
        }
    }
}

/// Computes the rounded left-panel column width for `left_pct` of `total_width`.
#[must_use]
pub const fn rounded_left_cols(total_width: u16, left_pct: u16) -> u16 {
    ((total_width as u32 * left_pct as u32 + 50) / 100) as u16
}

/// Returns the inclusive `(min_pct, max_pct)` range within `30..=85` that keeps both panels
/// at least [`MIN_PANEL_WIDTH`] columns wide, or `None` when `total_width < MIN_TWO_COL_WIDTH`.
#[must_use]
pub fn effective_pct_bounds(total_width: u16) -> Option<(u16, u16)> {
    if total_width < MIN_TWO_COL_WIDTH {
        return None;
    }

    let mut min_p = None;
    let mut max_p = None;
    for p in MIN_PANEL_SPLIT..=MAX_PANEL_SPLIT {
        let left = rounded_left_cols(total_width, p);
        let right = total_width.saturating_sub(left);
        if left >= MIN_PANEL_WIDTH && right >= MIN_PANEL_WIDTH {
            if min_p.is_none() {
                min_p = Some(p);
            }
            max_p = Some(p);
        }
    }

    min_p.zip(max_p)
}

/// Clamps `raw_pct` to `[30, 85]` and the usable minimum-column bounds for `total_width`.
#[must_use]
pub fn clamp_pct_for_width(raw_pct: u16, total_width: u16) -> Option<u16> {
    let (min_p, max_p) = effective_pct_bounds(total_width)?;
    Some(raw_pct.clamp(min_p, max_p))
}

/// Computes `(left_width, right_width, effective_pct)` guaranteeing both panels are at least
/// [`MIN_PANEL_WIDTH`] columns wide and `left_width + right_width == total_width`.
#[must_use]
pub fn compute_split_widths(total_width: u16, requested_pct: u16) -> Option<(u16, u16, u16)> {
    let effective_pct = clamp_pct_for_width(requested_pct, total_width)?;
    let max_left = total_width.saturating_sub(MIN_PANEL_WIDTH);
    let left_width = rounded_left_cols(total_width, effective_pct).clamp(MIN_PANEL_WIDTH, max_left);
    let right_width = total_width.saturating_sub(left_width);
    Some((left_width, right_width, effective_pct))
}

/// Formats the standard panel split toast (e.g. `"Panels 70 / 30"`).
#[must_use]
pub fn format_ratio_toast(left_pct: u16) -> String {
    format!("Panels {left_pct} / {}", 100_u16.saturating_sub(left_pct))
}

/// Remaps a vertical line scroll offset when rich-text content re-wraps at a new panel width,
/// keeping the viewport anchored near the same text content.
#[must_use]
pub fn remap_scroll_for_resize(
    old_scroll: usize,
    old_lines: &[Line<'_>],
    old_viewport_height: usize,
    new_lines: &[Line<'_>],
    new_viewport_height: usize,
) -> usize {
    if old_scroll == 0 {
        return 0;
    }
    if old_scroll == usize::MAX {
        return usize::MAX;
    }
    if old_lines.is_empty() || new_lines.is_empty() {
        return 0;
    }

    let clamped_old = clamp_scroll(old_scroll, old_lines.len(), old_viewport_height);
    if clamped_old == 0 {
        return 0;
    }

    let old_line_weight = line_content_weight(&old_lines[clamped_old]);
    let target_weight: usize = old_lines[..clamped_old]
        .iter()
        .map(line_content_weight)
        .sum();

    if target_weight == 0 {
        let proportional = (clamped_old.saturating_mul(new_lines.len())) / old_lines.len().max(1);
        return clamp_scroll(proportional, new_lines.len(), new_viewport_height);
    }

    let mut accum = 0_usize;
    for (idx, line) in new_lines.iter().enumerate() {
        let w = line_content_weight(line);
        if old_line_weight == 0 {
            if accum >= target_weight {
                return clamp_scroll(idx, new_lines.len(), new_viewport_height);
            }
        } else if accum.saturating_add(w) > target_weight {
            return clamp_scroll(idx, new_lines.len(), new_viewport_height);
        }
        accum = accum.saturating_add(w);
    }

    new_lines.len().saturating_sub(new_viewport_height)
}

fn auto_threshold(target: PanelTarget, list_preview_min_width: u16) -> u16 {
    match target {
        PanelTarget::List => list_preview_min_width.max(MIN_TWO_COL_WIDTH),
        PanelTarget::Detail => OVERVIEW_TWO_COL_MIN_WIDTH.max(MIN_TWO_COL_WIDTH),
    }
}

fn single_column_toast(target: PanelTarget, reason: SingleColumnReason) -> String {
    match reason {
        SingleColumnReason::TooNarrow { min_cols } => {
            format!("Terminal too narrow for split panels (need ≥ {min_cols} cols).")
        }
        SingleColumnReason::BelowAutoThreshold => match target {
            PanelTarget::List => {
                "Single-column: terminal is narrow (press z to show preview).".to_string()
            }
            PanelTarget::Detail => {
                "Single-column: terminal is narrow (press z to show sidebar).".to_string()
            }
        },
        SingleColumnReason::HiddenByUser => {
            format!(
                "{} is hidden (press z to show).",
                target.right_panel_label()
            )
        }
    }
}

/// Counts non-whitespace, non-border text characters on a rendered line so horizontal rules
/// and borders do not skew content-position matching across re-wraps.
fn line_content_weight(line: &Line<'_>) -> usize {
    line.spans
        .iter()
        .flat_map(|s| s.content.chars())
        .filter(|ch| !ch.is_whitespace() && !is_box_or_rule_char(*ch))
        .count()
}

const fn is_box_or_rule_char(ch: char) -> bool {
    matches!(
        ch,
        '─' | '│'
            | '┌'
            | '┐'
            | '└'
            | '┘'
            | '╭'
            | '╮'
            | '╰'
            | '╯'
            | '├'
            | '┤'
            | '┬'
            | '┴'
            | '┼'
            | '▎'
            | '·'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_bounds_enforce_percent_range_and_min_panel_width() {
        assert_eq!(effective_pct_bounds(55), None);
        assert_eq!(effective_pct_bounds(56), Some((50, 50)));
        assert_eq!(effective_pct_bounds(80), Some((35, 65)));
        assert_eq!(effective_pct_bounds(100), Some((30, 72)));
        assert_eq!(effective_pct_bounds(140), Some((30, 80)));
        assert_eq!(effective_pct_bounds(180), Some((30, 84)));
        assert_eq!(effective_pct_bounds(200), Some((30, 85)));

        for width in MIN_TWO_COL_WIDTH..=240 {
            let (min_p, max_p) = effective_pct_bounds(width).expect("valid bounds");
            assert!(min_p >= MIN_PANEL_SPLIT);
            assert!(max_p <= MAX_PANEL_SPLIT);
            assert!(min_p <= max_p);
            for p in [min_p, max_p, 50, 58, 65] {
                let (l, r, eff) = compute_split_widths(width, p).expect("split fits");
                assert_eq!(l + r, width);
                assert!(
                    l >= MIN_PANEL_WIDTH,
                    "left {l} < 28 at width {width}, p={p}"
                );
                assert!(
                    r >= MIN_PANEL_WIDTH,
                    "right {r} < 28 at width {width}, p={p}"
                );
                assert!((MIN_PANEL_SPLIT..=MAX_PANEL_SPLIT).contains(&eff));
            }
        }
    }

    #[test]
    fn default_split_widths_match_expected_proportions() {
        // List 58/42 at 165 cols -> 96 / 69, at 180 cols -> 104 / 76.
        assert_eq!(compute_split_widths(165, 58), Some((96, 69, 58)));
        assert_eq!(compute_split_widths(180, 58), Some((104, 76, 58)));
        // Detail 65/35 at 140 cols -> 91 / 49, at 180 cols -> 117 / 63.
        assert_eq!(compute_split_widths(140, 65), Some((91, 49, 65)));
        assert_eq!(compute_split_widths(180, 65), Some((117, 63, 65)));
    }

    #[test]
    fn list_and_detail_keep_independent_ratios_and_visibility() {
        let mut panels = PanelState::default();

        let r1 = panels.adjust_ratio(PanelTarget::List, 5, 180, 160);
        assert!(r1.mutated && r1.layout_changed);
        assert_eq!(r1.toast, "Panels 63 / 37");
        assert_eq!(panels.ratio(PanelTarget::List), 63);
        assert_eq!(panels.ratio(PanelTarget::Detail), 65);

        let r2 = panels.adjust_ratio(PanelTarget::Detail, -5, 140, 160);
        assert!(r2.mutated && r2.layout_changed);
        assert_eq!(r2.toast, "Panels 60 / 40");
        assert_eq!(panels.ratio(PanelTarget::List), 63);
        assert_eq!(panels.ratio(PanelTarget::Detail), 60);

        let t = panels.toggle_right_panel(PanelTarget::List, 180, 160);
        assert!(t.mutated && t.layout_changed);
        assert_eq!(panels.list_visibility, PanelVisibility::Hidden);
        assert_eq!(panels.detail_visibility, PanelVisibility::Auto);
    }

    #[test]
    fn toggle_shows_preview_below_preview_min_width_when_both_panels_fit() {
        let mut panels = PanelState::default();
        assert!(panels.list_split_widths(100, 160).is_none());

        // Attempting resize while single-column gives a helpful toast instead of doing nothing.
        let blocked = panels.adjust_ratio(PanelTarget::List, 5, 100, 160);
        assert!(!blocked.mutated);
        assert!(blocked.toast.contains("narrow"));
        assert!(blocked.toast.contains("z"));

        // Pressing z at 100 cols (< 160, >= 56) shows preview!
        let shown = panels.toggle_right_panel(PanelTarget::List, 100, 160);
        assert!(shown.mutated && shown.layout_changed);
        assert_eq!(panels.list_visibility, PanelVisibility::Shown);
        assert_eq!(panels.list_split_widths(100, 160), Some((58, 42)));

        // At 50 cols (< 56), cannot split even with z.
        let too_narrow = panels.toggle_right_panel(PanelTarget::List, 50, 160);
        assert!(!too_narrow.mutated);
        assert!(too_narrow.toast.contains("too narrow"));
    }

    #[test]
    fn reset_returns_to_configured_defaults_without_hiding_explicitly_shown_panel() {
        let mut panels = PanelState::from_defaults(62, 70);
        // Show preview below preview_min_width, adjust ratio, then reset.
        let _ = panels.toggle_right_panel(PanelTarget::List, 100, 160);
        let _ = panels.adjust_ratio(PanelTarget::List, 10, 100, 160);
        assert_eq!(panels.ratio(PanelTarget::List), 72);

        let reset = panels.reset_ratio(PanelTarget::List, 100, 160);
        assert!(reset.mutated && reset.layout_changed);
        assert_eq!(reset.toast, "Panels 62 / 38");
        assert_eq!(panels.list_split_override, None);
        assert_eq!(panels.list_visibility, PanelVisibility::Shown);
    }

    #[test]
    fn scroll_remap_keeps_viewport_on_same_heading_after_rewrap() {
        let old_lines = vec![
            Line::raw("Alpha beta gamma delta epsilon"),
            Line::raw("zeta eta theta iota kappa"),
            Line::raw("lambda mu nu xi omicron"),
            Line::raw(""),
            Line::raw("──────────────────────────────"),
            Line::raw("## Target Section Heading"),
            Line::raw("Body text below the target heading"),
            Line::raw("more body text on another line"),
        ];
        // Wider panel merges the first 3 lines into 1 and lengthens the rule.
        let new_lines = vec![
            Line::raw(
                "Alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron",
            ),
            Line::raw(""),
            Line::raw("──────────────────────────────────────────────────────────────────────"),
            Line::raw("## Target Section Heading"),
            Line::raw("Body text below the target heading more body text on another line"),
        ];

        let remapped = remap_scroll_for_resize(5, &old_lines, 3, &new_lines, 3);
        // Target Section Heading moved from line 5 -> line 3 (clamped to max_scroll = 5 - 3 = 2 or exact 3 if vp=2).
        let remapped_exact = remap_scroll_for_resize(5, &old_lines, 2, &new_lines, 2);
        assert_eq!(remapped_exact, 3);
        assert_eq!(remapped, 2);
        assert_eq!(remap_scroll_for_resize(0, &old_lines, 3, &new_lines, 3), 0);
        assert_eq!(
            remap_scroll_for_resize(usize::MAX, &old_lines, 3, &new_lines, 3),
            usize::MAX
        );
    }

    #[test]
    fn narrow_step_moves_immediately_from_width_clamped_effective_ratio() {
        let mut panels = PanelState {
            // Stored 85% from a 200-col monitor clamps to 80% on a 140-col screen (right = 28 cols).
            detail_split_override: Some(85),
            ..PanelState::default()
        };
        assert_eq!(panels.detail_split_widths(140), Some((112, 28)));

        // Pressing `<` once steps from effective 80% -> 75% instead of 85% -> 80%.
        let outcome = panels.adjust_ratio(PanelTarget::Detail, -5, 140, 160);
        assert!(outcome.mutated && outcome.layout_changed);
        assert_eq!(outcome.toast, "Panels 75 / 25");
        assert_eq!(panels.detail_split_override, Some(75));
    }
}
