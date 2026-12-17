//! Mapping from rich-text image references (ADF `media` and DC wiki `!name!`) to [`Attachment`]s.

use std::collections::HashMap;

use crate::domain::Attachment;

/// Maps rich-text image references to issue [`Attachment`] entries.
///
/// Jira Cloud ADF `media.attrs.id` is a Media-Services UUID rather than the REST attachment ID,
/// so resolution prefers `filename` matching (exact, case-insensitive, basename) before checking
/// direct attachment ID and finally falling back to image appearance order (PLAN §4).
#[derive(Debug, Clone, Default)]
pub struct AttachmentIndex {
    attachments: Vec<Attachment>,
    by_filename: HashMap<String, usize>,
    by_filename_lower: HashMap<String, usize>,
    by_id: HashMap<String, usize>,
    image_indices: Vec<usize>,
}

impl AttachmentIndex {
    /// Builds an [`AttachmentIndex`] from an issue's attachments slice.
    #[must_use]
    pub fn from_attachments(attachments: &[Attachment]) -> Self {
        let mut by_filename = HashMap::with_capacity(attachments.len());
        let mut by_filename_lower = HashMap::with_capacity(attachments.len());
        let mut by_id = HashMap::with_capacity(attachments.len());
        let mut image_indices = Vec::new();

        for (idx, att) in attachments.iter().enumerate() {
            let trimmed = att.filename.trim();
            if !trimmed.is_empty() {
                by_filename.entry(trimmed.to_string()).or_insert(idx);
                by_filename_lower
                    .entry(trimmed.to_ascii_lowercase())
                    .or_insert(idx);
            }
            let id_trimmed = att.id.trim();
            if !id_trimmed.is_empty() {
                by_id.entry(id_trimmed.to_string()).or_insert(idx);
            }
            if att.is_image() {
                image_indices.push(idx);
            }
        }

        Self {
            attachments: attachments.to_vec(),
            by_filename,
            by_filename_lower,
            by_id,
            image_indices,
        }
    }

    /// Resolves a rich-text image reference to its index in the issue's attachments list.
    ///
    /// Resolution order:
    /// 1. Exact filename match (`attrs.alt`, `__fileName`, or wiki `!name.png!`).
    /// 2. Case-insensitive filename match.
    /// 3. Basename match (after stripping URL query/fragment or path segments).
    /// 4. Direct attachment ID match.
    /// 5. Fallback by `appearance_order` among image attachments on the issue.
    #[must_use]
    pub fn resolve_index(&self, filename_or_id: &str, appearance_order: usize) -> Option<usize> {
        let raw = filename_or_id.trim();
        if !raw.is_empty() {
            if let Some(&idx) = self.by_filename.get(raw) {
                return Some(idx);
            }
            let lower = raw.to_ascii_lowercase();
            if let Some(&idx) = self.by_filename_lower.get(&lower) {
                return Some(idx);
            }

            if let Some(base) = extract_basename(raw) {
                if let Some(&idx) = self.by_filename.get(base) {
                    return Some(idx);
                }
                let base_lower = base.to_ascii_lowercase();
                if let Some(&idx) = self.by_filename_lower.get(&base_lower) {
                    return Some(idx);
                }
            }

            if let Some(&idx) = self.by_id.get(raw) {
                return Some(idx);
            }
        }

        self.image_indices.get(appearance_order).copied()
    }

    /// Resolves a rich-text image reference to the matching [`Attachment`].
    #[must_use]
    pub fn resolve(&self, filename_or_id: &str, appearance_order: usize) -> Option<&Attachment> {
        let idx = self.resolve_index(filename_or_id, appearance_order)?;
        self.attachments.get(idx)
    }

    /// Returns all attachments indexed here.
    #[must_use]
    pub fn attachments(&self) -> &[Attachment] {
        &self.attachments
    }

    /// Returns only the image attachments in original issue order.
    #[must_use]
    pub fn image_attachments(&self) -> Vec<&Attachment> {
        self.image_indices
            .iter()
            .filter_map(|&idx| self.attachments.get(idx))
            .collect()
    }

    /// Returns the number of image attachments on the issue.
    #[must_use]
    pub fn image_count(&self) -> usize {
        self.image_indices.len()
    }

    /// Returns the 1-based position `(pos, total)` of `attachment_id` among image attachments.
    #[must_use]
    pub fn image_ordinal(&self, attachment_id: &str) -> Option<(usize, usize)> {
        let total = self.image_indices.len();
        let pos = self.image_indices.iter().position(|&idx| {
            self.attachments
                .get(idx)
                .is_some_and(|a| a.id == attachment_id)
        })?;
        Some((pos + 1, total))
    }

    /// Returns the 0-based index in [`Self::image_attachments`] for a given `attachment_id`.
    #[must_use]
    pub fn image_slot_index(&self, attachment_id: &str) -> Option<usize> {
        self.image_indices.iter().position(|&idx| {
            self.attachments
                .get(idx)
                .is_some_and(|a| a.id == attachment_id)
        })
    }
}

fn extract_basename(raw: &str) -> Option<&str> {
    let without_frag = raw.split('#').next().unwrap_or(raw);
    let without_query = without_frag.split('?').next().unwrap_or(without_frag);
    let base = without_query.rsplit(['/', '\\']).next()?;
    let trimmed = base.trim();
    if trimmed.is_empty() || trimmed == raw {
        None
    } else {
        Some(trimmed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::adf::parse_adf;
    use crate::doc::wiki::parse_wiki;
    use crate::domain::BlockNode;
    use serde_json::json;

    fn sample_attachments() -> Vec<Attachment> {
        vec![
            Attachment {
                id: "att-101".to_string(),
                filename: "screenshot.png".to_string(),
                mime_type: "image/png".to_string(),
                size_bytes: 253_952,
                content_url:
                    "https://example-site.atlassian.net/rest/api/3/attachment/content/att-101"
                        .to_string(),
                author: None,
                created: None,
            },
            Attachment {
                id: "att-103".to_string(),
                filename: "api-trace.har".to_string(),
                mime_type: "application/json".to_string(),
                size_bytes: 86_016,
                content_url:
                    "https://example-site.atlassian.net/rest/api/3/attachment/content/att-103"
                        .to_string(),
                author: None,
                created: None,
            },
            Attachment {
                id: "att-102".to_string(),
                filename: "mobile-overflow.png".to_string(),
                mime_type: "image/png".to_string(),
                size_bytes: 196_608,
                content_url:
                    "https://example-site.atlassian.net/rest/api/3/attachment/content/att-102"
                        .to_string(),
                author: None,
                created: None,
            },
        ]
    }

    #[test]
    fn maps_adf_media_alt_and_uuid_fallback_by_appearance_order() {
        let doc = parse_adf(&json!({
            "version": 1,
            "type": "doc",
            "content": [
                {
                    "type": "mediaSingle",
                    "content": [{
                        "type": "media",
                        "attrs": {
                            "id": "media-uuid-aaaa",
                            "alt": "mobile-overflow.png",
                            "width": 750,
                            "height": 1334
                        }
                    }]
                },
                {
                    "type": "mediaSingle",
                    "content": [{
                        "type": "media",
                        "attrs": {
                            "id": "media-uuid-bbbb-no-alt"
                        }
                    }]
                }
            ]
        }));

        let index = AttachmentIndex::from_attachments(&sample_attachments());
        let images: Vec<&str> = doc
            .blocks
            .iter()
            .filter_map(|b| match b {
                BlockNode::Image { filename, .. } => Some(filename.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            images,
            vec!["mobile-overflow.png", "media-uuid-bbbb-no-alt"]
        );

        // First ADF image resolves by attrs.alt -> att-102.
        let first = index
            .resolve(images[0], 0)
            .expect("alt filename should resolve");
        assert_eq!(first.id, "att-102");
        assert_eq!(index.image_ordinal(&first.id), Some((2, 2)));

        // Second ADF image has only a Media-Services UUID -> falls back to appearance order #1 (2nd image = att-102).
        let second = index
            .resolve(images[1], 1)
            .expect("UUID fallback should map by image appearance order");
        assert_eq!(second.id, "att-102");

        // Appearance order 0 maps to 1st image (att-101), skipping non-image .har.
        let fallback_zero = index
            .resolve("unmatched-media-uuid", 0)
            .expect("appearance 0 maps to first image");
        assert_eq!(fallback_zero.id, "att-101");
        assert_eq!(index.image_ordinal(&fallback_zero.id), Some((1, 2)));
    }

    #[test]
    fn maps_dc_wiki_bang_images_case_insensitively_and_via_basename() {
        let doc = parse_wiki(
            "See capture:\n!SCREENSHOT.PNG|thumbnail!\n!https://jira.example.internal/secure/attachment/att-102/mobile-overflow.png?v=1!",
        );
        let index = AttachmentIndex::from_attachments(&sample_attachments());

        let images: Vec<&str> = doc
            .blocks
            .iter()
            .filter_map(|b| match b {
                BlockNode::Image { filename, .. } => Some(filename.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(images.len(), 2);

        let first = index
            .resolve(images[0], 0)
            .expect("case-insensitive wiki match");
        assert_eq!(first.id, "att-101");

        let second = index
            .resolve(images[1], 1)
            .expect("basename match strips URL and query");
        assert_eq!(second.id, "att-102");
    }
}
