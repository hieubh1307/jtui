//! In-memory decoded image store, encoded protocol caches, and encode target keys for TEA.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use ratatui_image::picker::{Picker, ProtocolType};

use crate::media::{
    DecodedImage, FixedImageProtocol, ImageProtocolConfig, InlineImageProtocol, PickerInit,
    fallback_halfblocks_picker, protocol_display_label,
};

/// Download and decode lifecycle for a single image attachment.
#[derive(Debug, Clone)]
pub enum ImageLoadState {
    /// Download (or cache read) + off-thread decode is currently in flight.
    Loading,
    /// Decoded into memory and backed by a local cache file.
    Ready(DecodedImage),
    /// Download or decode failed.
    Failed(String),
}

/// Cache key for a scrollable inline image protocol (`SlicedProtocol`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct InlineProtoKey {
    /// Attachment ID.
    pub attachment_id: String,
    /// Target cell width.
    pub width: u16,
    /// Target cell height.
    pub height: u16,
}

/// Cache key for an Attachments-tab thumbnail protocol (`Protocol`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ThumbProtoKey {
    /// Attachment ID.
    pub attachment_id: String,
    /// Target cell width.
    pub width: u16,
    /// Target cell height.
    pub height: u16,
}

/// Cache key for a full-screen Image Viewer protocol (`Protocol`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ViewerProtoKey {
    /// Attachment ID.
    pub attachment_id: String,
    /// Canvas cell width.
    pub width: u16,
    /// Canvas cell height.
    pub height: u16,
    /// Zoom percentage (`0` = Fit).
    pub zoom_pct: u16,
}

/// Target rendering slot for an off-thread protocol encoding effect.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum EncodeTarget {
    /// Scrollable inline image inside Overview or Comments.
    Inline(InlineProtoKey),
    /// Fixed thumbnail inside the Attachments tab preview pane.
    Thumbnail(ThumbProtoKey),
    /// Full-screen Image Viewer canvas at a specific zoom level.
    Viewer(ViewerProtoKey),
}

impl EncodeTarget {
    /// Returns the attachment ID referenced by this encode target.
    #[must_use]
    pub fn attachment_id(&self) -> &str {
        match self {
            Self::Inline(k) => &k.attachment_id,
            Self::Thumbnail(k) => &k.attachment_id,
            Self::Viewer(k) => &k.attachment_id,
        }
    }
}

/// Encoded terminal graphics protocol returned by an off-thread `spawn_blocking` encode job.
#[derive(Clone)]
pub enum EncodedImage {
    /// Scrollable sliced protocol for inline images.
    Inline(Arc<InlineImageProtocol>),
    /// Fixed-size protocol for thumbnails and the full-screen image viewer.
    Fixed(Arc<FixedImageProtocol>),
}

impl fmt::Debug for EncodedImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Inline(p) => f
                .debug_struct("EncodedImage::Inline")
                .field("size", &p.size())
                .finish(),
            Self::Fixed(p) => f
                .debug_struct("EncodedImage::Fixed")
                .field("size", &p.size())
                .finish(),
        }
    }
}

/// Media subsystem state stored inside [`crate::app::App`].
#[derive(Clone)]
pub struct MediaState {
    /// Active protocol picker (`None` when `image_protocol = "off"`).
    pub picker: Option<Picker>,
    /// User-configured protocol mode.
    pub configured_protocol: ImageProtocolConfig,
    /// Resolved protocol type (`None` when disabled).
    pub resolved_protocol: Option<ProtocolType>,
    /// Pending one-time tmux passthrough hint toast.
    pub tmux_fallback_hint: Option<String>,
    /// Whether the one-time tmux hint has already been surfaced.
    pub tmux_hint_shown: bool,
    /// Decoded image states keyed by `attachment.id`.
    pub images: HashMap<String, ImageLoadState>,
    /// Encoded inline image protocols keyed by `(attachment_id, w, h)`.
    pub inline_protocols: HashMap<InlineProtoKey, Arc<InlineImageProtocol>>,
    /// Encoded thumbnail image protocols keyed by `(attachment_id, w, h)`.
    pub thumb_protocols: HashMap<ThumbProtoKey, Arc<FixedImageProtocol>>,
    /// Encoded viewer image protocols keyed by `(attachment_id, w, h, zoom_pct)`.
    pub viewer_protocols: HashMap<ViewerProtoKey, Arc<FixedImageProtocol>>,
    /// Encode targets currently running in background tasks.
    pub in_flight_encodes: HashSet<EncodeTarget>,
}

impl fmt::Debug for MediaState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MediaState")
            .field("configured_protocol", &self.configured_protocol)
            .field("resolved_protocol", &self.resolved_protocol)
            .field("images_len", &self.images.len())
            .field("inline_protocols_len", &self.inline_protocols.len())
            .field("thumb_protocols_len", &self.thumb_protocols.len())
            .field("viewer_protocols_len", &self.viewer_protocols.len())
            .finish()
    }
}

impl MediaState {
    /// Builds a [`MediaState`] from a [`PickerInit`] result.
    #[must_use]
    pub fn from_picker_init(init: PickerInit) -> Self {
        Self {
            picker: init.picker,
            configured_protocol: init.configured,
            resolved_protocol: init.resolved,
            tmux_fallback_hint: init.tmux_fallback_hint,
            tmux_hint_shown: false,
            images: HashMap::new(),
            inline_protocols: HashMap::new(),
            thumb_protocols: HashMap::new(),
            viewer_protocols: HashMap::new(),
            in_flight_encodes: HashSet::new(),
        }
    }

    /// Creates a headless-safe [`MediaState`] from `ui.image_protocol` without querying stdio.
    #[must_use]
    pub fn from_config_headless(raw_protocol: &str) -> Self {
        let configured = ImageProtocolConfig::parse(raw_protocol);
        if configured == ImageProtocolConfig::Off {
            return Self::from_picker_init(PickerInit::disabled());
        }
        let mut picker = fallback_halfblocks_picker();
        if let Some(forced) = configured.explicit_protocol_type() {
            picker.set_protocol_type(forced);
        }
        let resolved = Some(picker.protocol_type());
        Self::from_picker_init(PickerInit {
            picker: Some(picker),
            configured,
            resolved,
            tmux_fallback_hint: None,
            fallback_warning: None,
        })
    }

    /// Replaces the picker configuration (called before entering alt screen in `run_tui`).
    pub fn apply_picker_init(&mut self, init: PickerInit) {
        self.picker = init.picker;
        self.configured_protocol = init.configured;
        self.resolved_protocol = init.resolved;
        self.tmux_fallback_hint = init.tmux_fallback_hint;
        self.tmux_hint_shown = false;
        self.inline_protocols.clear();
        self.thumb_protocols.clear();
        self.viewer_protocols.clear();
        self.in_flight_encodes.clear();
    }

    /// Consumes the one-time tmux passthrough hint toast, if pending.
    pub fn take_tmux_fallback_hint(&mut self) -> Option<String> {
        if self.tmux_hint_shown {
            return None;
        }
        let hint = self.tmux_fallback_hint.take()?;
        self.tmux_hint_shown = true;
        Some(hint)
    }

    /// Returns `true` when terminal image rendering is active (`image_protocol != "off"`).
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.picker.is_some() && self.configured_protocol != ImageProtocolConfig::Off
    }

    /// Returns `true` when images are enabled and rendered with Unicode half-blocks fallback.
    #[must_use]
    pub fn is_halfblocks(&self) -> bool {
        self.is_enabled() && self.resolved_protocol == Some(ProtocolType::Halfblocks)
    }

    /// Returns `true` when images are enabled and use a native terminal graphics protocol
    /// (`Kitty`, `Sixel`, or `iTerm2`) that paints outside regular text cells.
    #[must_use]
    pub fn uses_native_graphics(&self) -> bool {
        self.is_enabled()
            && matches!(
                self.resolved_protocol,
                Some(ProtocolType::Kitty | ProtocolType::Sixel | ProtocolType::Iterm2)
            )
    }

    /// Returns a human-readable protocol label (`Kitty`, `iTerm2`, `Sixel`, `Halfblocks`, `Off`).
    #[must_use]
    pub fn protocol_label(&self) -> &'static str {
        protocol_display_label(self.configured_protocol, self.resolved_protocol)
    }

    /// Clears all decoded images and encoded graphics caches when switching Jira profiles,
    /// while preserving the detected terminal graphics protocol picker.
    pub fn clear_for_profile_switch(&mut self) {
        self.images.clear();
        self.inline_protocols.clear();
        self.thumb_protocols.clear();
        self.viewer_protocols.clear();
        self.in_flight_encodes.clear();
    }

    /// Returns the load state for an attachment ID, if tracked.
    #[must_use]
    pub fn image_state(&self, attachment_id: &str) -> Option<&ImageLoadState> {
        self.images.get(attachment_id)
    }

    /// Returns decoded pixel dimensions `(width, height)` for an attachment if already loaded.
    #[must_use]
    pub fn image_dimensions(&self, attachment_id: &str) -> Option<(u32, u32)> {
        match self.images.get(attachment_id) {
            Some(ImageLoadState::Ready(img)) => Some((img.width, img.height)),
            _ => None,
        }
    }

    /// Looks up a pre-encoded inline [`InlineImageProtocol`] for the exact target cell box.
    #[must_use]
    pub fn inline_protocol(
        &self,
        attachment_id: &str,
        width: u16,
        height: u16,
    ) -> Option<&Arc<InlineImageProtocol>> {
        self.inline_protocols.get(&InlineProtoKey {
            attachment_id: attachment_id.to_string(),
            width,
            height,
        })
    }

    /// Looks up a pre-encoded thumbnail [`FixedImageProtocol`] for the exact target cell box.
    #[must_use]
    pub fn thumb_protocol(
        &self,
        attachment_id: &str,
        width: u16,
        height: u16,
    ) -> Option<&Arc<FixedImageProtocol>> {
        self.thumb_protocols.get(&ThumbProtoKey {
            attachment_id: attachment_id.to_string(),
            width,
            height,
        })
    }

    /// Looks up a pre-encoded viewer [`FixedImageProtocol`] for the exact target cell box and zoom level.
    #[must_use]
    pub fn viewer_protocol(
        &self,
        attachment_id: &str,
        width: u16,
        height: u16,
        zoom_pct: u16,
    ) -> Option<&Arc<FixedImageProtocol>> {
        self.viewer_protocols.get(&ViewerProtoKey {
            attachment_id: attachment_id.to_string(),
            width,
            height,
            zoom_pct,
        })
    }

    /// Stores a completed encode result and clears its in-flight marker.
    pub fn store_encoded(&mut self, target: EncodeTarget, encoded: EncodedImage) {
        self.in_flight_encodes.remove(&target);
        match (target, encoded) {
            (EncodeTarget::Inline(key), EncodedImage::Inline(proto)) => {
                self.inline_protocols.insert(key, proto);
            }
            (EncodeTarget::Thumbnail(key), EncodedImage::Fixed(proto)) => {
                self.thumb_protocols.insert(key, proto);
            }
            (EncodeTarget::Viewer(key), EncodedImage::Fixed(proto)) => {
                self.viewer_protocols.insert(key, proto);
            }
            _ => {}
        }
    }

    /// Clears all encoded protocol caches for a single attachment (e.g. on manual refresh).
    pub fn clear_encoded_for(&mut self, attachment_id: &str) {
        self.inline_protocols
            .retain(|k, _| k.attachment_id != attachment_id);
        self.thumb_protocols
            .retain(|k, _| k.attachment_id != attachment_id);
        self.viewer_protocols
            .retain(|k, _| k.attachment_id != attachment_id);
        self.in_flight_encodes
            .retain(|t| t.attachment_id() != attachment_id);
    }

    /// Clears all encoded inline image protocols (e.g. after resizing Overview panels).
    pub fn clear_inline_protocols(&mut self) {
        self.inline_protocols.clear();
        self.in_flight_encodes
            .retain(|t| !matches!(t, EncodeTarget::Inline(_)));
    }

    /// Clears all encoded protocol caches across every attachment (e.g. after switching theme).
    pub fn clear_all_encoded(&mut self) {
        self.inline_protocols.clear();
        self.thumb_protocols.clear();
        self.viewer_protocols.clear();
        self.in_flight_encodes.clear();
    }
}

/// Returns the Kitty Graphics Protocol escape sequence that deletes all visible placements and
/// transmitted image data so resized/moved images never leave stale pixels behind.
#[must_use]
pub const fn kitty_clear_sequence(is_tmux: bool) -> &'static [u8] {
    if is_tmux {
        b"\x1bPtmux;\x1b\x1b_Ga=d,d=A\x1b\x1b\\\x1b\\"
    } else {
        b"\x1b_Ga=d,d=A\x1b\\"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_native_graphics_and_builds_kitty_clear_sequences() {
        let kitty = MediaState::from_config_headless("kitty");
        let sixel = MediaState::from_config_headless("sixel");
        let iterm = MediaState::from_config_headless("iterm2");
        let halfblocks = MediaState::from_config_headless("halfblocks");
        let off = MediaState::from_config_headless("off");

        assert!(kitty.uses_native_graphics());
        assert!(sixel.uses_native_graphics());
        assert!(iterm.uses_native_graphics());
        assert!(!halfblocks.uses_native_graphics());
        assert!(!off.uses_native_graphics());

        assert_eq!(kitty_clear_sequence(false), b"\x1b_Ga=d,d=A\x1b\\");
        assert_eq!(
            kitty_clear_sequence(true),
            b"\x1bPtmux;\x1b\x1b_Ga=d,d=A\x1b\x1b\\\x1b\\"
        );
    }
}
