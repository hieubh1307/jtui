//! State model for the full-screen attachment Image Viewer screen (`Screen::ImageViewer`).

use crate::domain::Attachment;

/// Ordered zoom percentage steps used by `+` / `-` zoom actions.
pub const ZOOM_STEPS: &[u16] = &[50, 75, 100, 125, 150, 200, 300, 400];

/// Zoom mode for [`ImageViewerState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ZoomMode {
    /// Fit image proportionally inside the viewer canvas.
    #[default]
    Fit,
    /// Explicit zoom percentage relative to native image dimensions.
    Percent(u16),
}

impl ZoomMode {
    /// Steps zoom in to the next preset percentage.
    #[must_use]
    pub fn zoom_in(self) -> Self {
        match self {
            Self::Fit => Self::Percent(100),
            Self::Percent(current) => {
                let next = ZOOM_STEPS
                    .iter()
                    .copied()
                    .find(|&step| step > current)
                    .unwrap_or(*ZOOM_STEPS.last().unwrap_or(&400));
                Self::Percent(next)
            }
        }
    }

    /// Steps zoom out to the previous preset percentage (or returns to `Fit` below minimum).
    #[must_use]
    pub fn zoom_out(self) -> Self {
        match self {
            Self::Fit => Self::Percent(75),
            Self::Percent(current) => {
                let prev = ZOOM_STEPS
                    .iter()
                    .rev()
                    .copied()
                    .find(|&step| step < current);
                match prev {
                    Some(p) => Self::Percent(p),
                    None => Self::Fit,
                }
            }
        }
    }

    /// Toggles between `Fit` and `100%` native scale.
    #[must_use]
    pub const fn toggle_fit(self) -> Self {
        match self {
            Self::Fit => Self::Percent(100),
            Self::Percent(_) => Self::Fit,
        }
    }

    /// Returns the numeric zoom percentage (`0` represents [`Self::Fit`]).
    #[must_use]
    pub const fn as_pct(self) -> u16 {
        match self {
            Self::Fit => 0,
            Self::Percent(pct) => pct,
        }
    }

    /// Formats the zoom mode for the viewer header badge.
    #[must_use]
    pub fn label(self) -> String {
        match self {
            Self::Fit => "Fit".to_string(),
            Self::Percent(pct) => format!("{pct}%"),
        }
    }
}

/// State backing the full-screen attachment Image Viewer (`docs/design/mockup-B.txt` screen B5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageViewerState {
    /// Issue key owning these attachments.
    pub issue_key: String,
    /// All attachments on the issue (rendered in the bottom gallery strip).
    pub all_attachments: Vec<Attachment>,
    /// Indices into `all_attachments` that are raster images.
    pub image_indices: Vec<usize>,
    /// Current 0-based cursor inside `image_indices`.
    pub active_image_idx: usize,
    /// Active zoom mode (`Fit` or explicit percentage).
    pub zoom: ZoomMode,
}

impl ImageViewerState {
    /// Creates an [`ImageViewerState`] if the issue has at least one image attachment.
    #[must_use]
    pub fn new(
        issue_key: String,
        all_attachments: Vec<Attachment>,
        start_attachment_id: Option<&str>,
    ) -> Option<Self> {
        let image_indices: Vec<usize> = all_attachments
            .iter()
            .enumerate()
            .filter_map(|(idx, att)| att.is_image().then_some(idx))
            .collect();
        if image_indices.is_empty() {
            return None;
        }

        let active_image_idx = start_attachment_id
            .and_then(|target_id| {
                image_indices
                    .iter()
                    .position(|&att_idx| all_attachments[att_idx].id == target_id)
            })
            .unwrap_or(0);

        Some(Self {
            issue_key,
            all_attachments,
            image_indices,
            active_image_idx,
            zoom: ZoomMode::Fit,
        })
    }

    /// Returns the currently displayed image [`Attachment`].
    #[must_use]
    pub fn active_attachment(&self) -> Option<&Attachment> {
        let att_idx = *self.image_indices.get(self.active_image_idx)?;
        self.all_attachments.get(att_idx)
    }

    /// Returns the total number of navigable images in this gallery.
    #[must_use]
    pub fn image_count(&self) -> usize {
        self.image_indices.len()
    }

    /// Navigates to the previous image (clamped at index 0) and resets zoom to `Fit`.
    pub fn prev_image(&mut self) -> bool {
        if self.active_image_idx > 0 {
            self.active_image_idx -= 1;
            self.zoom = ZoomMode::Fit;
            true
        } else {
            false
        }
    }

    /// Navigates to the next image (clamped at the last image) and resets zoom to `Fit`.
    pub fn next_image(&mut self) -> bool {
        if self.active_image_idx + 1 < self.image_indices.len() {
            self.active_image_idx += 1;
            self.zoom = ZoomMode::Fit;
            true
        } else {
            false
        }
    }

    /// Returns the adjacent attachments (prev and next) for optional background prefetch.
    #[must_use]
    pub fn neighbor_attachments(&self) -> Vec<Attachment> {
        let mut out = Vec::new();
        if self.active_image_idx > 0
            && let Some(&idx) = self.image_indices.get(self.active_image_idx - 1)
            && let Some(att) = self.all_attachments.get(idx)
        {
            out.push(att.clone());
        }
        if let Some(&idx) = self.image_indices.get(self.active_image_idx + 1)
            && let Some(att) = self.all_attachments.get(idx)
        {
            out.push(att.clone());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_mode_steps_up_down_and_toggles_fit() {
        let z = ZoomMode::Fit;
        assert_eq!(z.label(), "Fit");
        let z = z.zoom_in();
        assert_eq!(z, ZoomMode::Percent(100));
        let z = z.zoom_in();
        assert_eq!(z, ZoomMode::Percent(125));
        let z = z.zoom_out();
        assert_eq!(z, ZoomMode::Percent(100));
        assert_eq!(z.toggle_fit(), ZoomMode::Fit);
        assert_eq!(ZoomMode::Percent(50).zoom_out(), ZoomMode::Fit);
    }
}
