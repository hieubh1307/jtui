//! Pure hyperlink extraction, relative URL resolution, scheme validation, and control-char escaping
//! over the backend-neutral [`Doc`] rich-text AST.

use std::collections::HashSet;
use std::fmt::Write as _;

use reqwest::Url;

use crate::domain::{BlockNode, Comment, Doc, Inline};

/// Origin of an [`ExtractedLink`] within a Jira issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkSource {
    /// Link found in the issue description.
    Description,
    /// Link found in a loaded comment, with an optional short author handle (without `@`).
    Comment {
        /// Short handle or display name of the comment author, if available.
        author: Option<String>,
    },
}

impl LinkSource {
    /// Formats a human-readable origin label (`"Description"` or `"Comment · @alice"`).
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Description => "Description".to_string(),
            Self::Comment { author: Some(who) } if !who.trim().is_empty() => {
                format!("Comment · @{}", who.trim())
            }
            Self::Comment { .. } => "Comment".to_string(),
        }
    }
}

/// Single hyperlink extracted from an issue's description or comments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedLink {
    /// Display label for the link (falls back to the resolved URL when empty or bare).
    pub text: String,
    /// Resolved target URL (or raw untrusted URL when resolution/validation fails).
    pub url: String,
    /// Where the link first appeared in reading order.
    pub source: LinkSource,
    /// `true` when `url` is safe to open (`http`, `https`, or `mailto` with no control characters).
    pub openable: bool,
}

/// Extracts all hyperlinks from an issue's description and loaded comments in reading order,
/// deduplicated by resolved URL.
///
/// Relative and site-root links (e.g. `/browse/PROJ-123`) are resolved against `base_url` when
/// provided. Attachments (`BlockNode::Image`, wiki `^file` links) and mentions (`Inline::Mention`,
/// wiki `~user` links) are excluded. Disallowed schemes (such as `javascript:`, `file:`, `ftp:`,
/// `data:`) are still returned with `openable: false` so the UI can list them and refuse to open
/// them with an explanatory toast.
#[must_use]
pub fn extract_issue_links(
    description: Option<&Doc>,
    comments: &[Comment],
    base_url: Option<&str>,
) -> Vec<ExtractedLink> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<ExtractedLink> = Vec::new();

    if let Some(desc) = description {
        extract_doc_links_into(
            desc,
            &LinkSource::Description,
            base_url,
            &mut seen,
            &mut out,
        );
    }

    for comment in comments {
        let author = comment
            .author
            .as_ref()
            .map(|u| u.short_handle().trim().to_string())
            .filter(|s| !s.is_empty());
        let source = LinkSource::Comment { author };
        extract_doc_links_into(&comment.body, &source, base_url, &mut seen, &mut out);
    }

    out
}

/// Extracts all hyperlinks from a single [`Doc`] in reading order, deduplicated by resolved URL.
#[must_use]
pub fn extract_doc_links(
    doc: &Doc,
    source: LinkSource,
    base_url: Option<&str>,
) -> Vec<ExtractedLink> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    extract_doc_links_into(doc, &source, base_url, &mut seen, &mut out);
    out
}

fn extract_doc_links_into(
    doc: &Doc,
    source: &LinkSource,
    base_url: Option<&str>,
    seen: &mut HashSet<String>,
    out: &mut Vec<ExtractedLink>,
) {
    for block in &doc.blocks {
        extract_block_links(block, source, base_url, seen, out);
    }
}

fn extract_block_links(
    block: &BlockNode,
    source: &LinkSource,
    base_url: Option<&str>,
    seen: &mut HashSet<String>,
    out: &mut Vec<ExtractedLink>,
) {
    match block {
        BlockNode::Paragraph(inlines)
        | BlockNode::Heading {
            content: inlines, ..
        } => {
            extract_inline_links(inlines, source, base_url, seen, out);
        }
        BlockNode::List { items, .. } => {
            for item in items {
                for child in &item.blocks {
                    extract_block_links(child, source, base_url, seen, out);
                }
            }
        }
        BlockNode::Quote(blocks) | BlockNode::Panel { blocks, .. } => {
            for child in blocks {
                extract_block_links(child, source, base_url, seen, out);
            }
        }
        BlockNode::Table { rows } => {
            for row in rows {
                for cell in &row.cells {
                    for child in &cell.blocks {
                        extract_block_links(child, source, base_url, seen, out);
                    }
                }
            }
        }
        // Attachments (`Image`), fenced code blocks (`Code`), rules, and unsupported nodes are excluded.
        BlockNode::Code { .. }
        | BlockNode::Rule
        | BlockNode::Image { .. }
        | BlockNode::Unsupported { .. } => {}
    }
}

fn extract_inline_links(
    inlines: &[Inline],
    source: &LinkSource,
    base_url: Option<&str>,
    seen: &mut HashSet<String>,
    out: &mut Vec<ExtractedLink>,
) {
    let mut idx = 0_usize;
    while idx < inlines.len() {
        match &inlines[idx] {
            Inline::Link { text, url, .. } => {
                // Merge adjacent `Inline::Link` spans sharing the exact same href (common in ADF
                // when part of a link has bold/italic/code marks).
                let mut combined_text = text.clone();
                let mut next = idx + 1;
                while let Some(Inline::Link {
                    text: next_text,
                    url: next_url,
                    ..
                }) = inlines.get(next)
                {
                    if next_url == url {
                        combined_text.push_str(next_text);
                        next += 1;
                    } else {
                        break;
                    }
                }
                push_link(&combined_text, url, source, base_url, seen, out);
                idx = next;
            }
            Inline::Text { text, .. } => {
                for bare in extract_bare_urls(text) {
                    push_link(&bare, &bare, source, base_url, seen, out);
                }
                idx += 1;
            }
            // Mentions, emoji, status badges, dates, and hard breaks never emit links.
            Inline::Mention { .. }
            | Inline::Emoji { .. }
            | Inline::Status { .. }
            | Inline::Date { .. }
            | Inline::HardBreak => {
                idx += 1;
            }
        }
    }
}

fn push_link(
    raw_text: &str,
    raw_url: &str,
    source: &LinkSource,
    base_url: Option<&str>,
    seen: &mut HashSet<String>,
    out: &mut Vec<ExtractedLink>,
) {
    let trimmed_url = raw_url.trim_matches(' ');
    if trimmed_url.is_empty() {
        return;
    }
    // Exclude Jira wiki attachment links (`^file.pdf`) and mention links (`~user`).
    if trimmed_url.starts_with('^') || trimmed_url.starts_with('~') {
        return;
    }

    let resolved_url = resolve_link_url(trimmed_url, base_url);
    if !seen.insert(resolved_url.clone()) {
        return;
    }

    let openable = validate_openable_url(&resolved_url).is_ok();
    let trimmed_text = raw_text.trim_matches(' ');
    let display_text = if trimmed_text.is_empty() || trimmed_text == trimmed_url {
        resolved_url.clone()
    } else {
        trimmed_text.to_string()
    };

    out.push(ExtractedLink {
        text: display_text,
        url: resolved_url,
        source: source.clone(),
        openable,
    });
}

/// Resolves a link target against `base_url` when it is relative or site-root.
///
/// URLs that contain control characters are returned unchanged so control sequences are never
/// silently stripped before display escaping or open validation.
#[must_use]
pub fn resolve_link_url(raw_url: &str, base_url: Option<&str>) -> String {
    let trimmed = raw_url.trim_matches(' ');
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return trimmed.to_string();
    }
    if url_scheme(trimmed).is_some() {
        return trimmed.to_string();
    }
    let Some(base_raw) = base_url.map(str::trim).filter(|s| !s.is_empty()) else {
        return trimmed.to_string();
    };
    let normalized_base = if base_raw.ends_with('/') {
        base_raw.to_string()
    } else {
        format!("{base_raw}/")
    };
    let Ok(base) = Url::parse(&normalized_base) else {
        return trimmed.to_string();
    };
    match base.join(trimmed) {
        Ok(joined) => joined.into(),
        Err(_) => trimmed.to_string(),
    }
}

/// Extracts the lowercase RFC 3986 scheme prefix (`scheme:...`) from `raw`, if present.
#[must_use]
pub fn url_scheme(raw: &str) -> Option<String> {
    let colon = raw.find(':')?;
    let candidate = &raw[..colon];
    let mut chars = candidate.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    if chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        Some(candidate.to_ascii_lowercase())
    } else {
        None
    }
}

/// Validates that `url` is safe to pass to an external OS browser/mailer handler.
///
/// Allows only `http://`, `https://`, and `mailto:` URLs with no control characters.
pub fn validate_openable_url(url: &str) -> Result<(), String> {
    if url.is_empty() {
        return Err("Refused to open empty URL.".to_string());
    }
    if url.chars().any(char::is_control) {
        return Err(format!(
            "Refused to open URL containing control characters: {}",
            escape_control_chars(url)
        ));
    }
    match url_scheme(url).as_deref() {
        Some("http" | "https") => {
            let lower = url.to_ascii_lowercase();
            let after_prefix = if lower.starts_with("https://") {
                &url["https://".len()..]
            } else if lower.starts_with("http://") {
                &url["http://".len()..]
            } else {
                return Err(format!(
                    "Refused to open malformed HTTP URL: {}",
                    escape_control_chars(url)
                ));
            };
            if after_prefix.is_empty() || after_prefix.starts_with(['/', '\\']) {
                return Err(format!(
                    "Refused to open malformed HTTP URL: {}",
                    escape_control_chars(url)
                ));
            }
            match Url::parse(url) {
                Ok(parsed) if parsed.host_str().is_some_and(|h| !h.is_empty()) => Ok(()),
                _ => Err(format!(
                    "Refused to open invalid URL: {}",
                    escape_control_chars(url)
                )),
            }
        }
        Some("mailto") => {
            let target = &url["mailto:".len()..];
            if target.trim().is_empty()
                || target.chars().any(char::is_whitespace)
                || Url::parse(url).is_err()
            {
                return Err(format!(
                    "Refused to open invalid mailto URL: {}",
                    escape_control_chars(url)
                ));
            }
            Ok(())
        }
        Some(other) => Err(format!("Refused to open unsupported URL scheme `{other}:`")),
        None => Err(format!(
            "Refused to open URL without a supported scheme (http, https, mailto): {}",
            escape_control_chars(url)
        )),
    }
}

/// Escapes ASCII and Unicode control characters (`\x1b`, `\x07`, `\n`, `\r`, `\t`, `\0`, C1 controls)
/// so untrusted issue text can never inject terminal escape sequences or break picker rows.
#[must_use]
pub fn escape_control_chars(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            '\x1b' => out.push_str("\\x1b"),
            c if c.is_control() => {
                let code = u32::from(c);
                if code <= 0xFF {
                    let _ = write!(out, "\\x{code:02x}");
                } else {
                    let _ = write!(out, "\\u{{{code:04x}}}");
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// Scans plain text for bare URLs (`http://`, `https://`, `mailto:`, `ftp://`, `file://`),
/// stripping trailing sentence punctuation and unmatched closing brackets/parentheses.
#[must_use]
pub fn extract_bare_urls(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut idx = 0_usize;

    while idx < text.len() {
        let rest = &text[idx..];
        if is_url_open_boundary(text, idx)
            && let Some(len) = scan_bare_url_end(rest)
        {
            out.push(rest[..len].to_string());
            idx += len;
            continue;
        }
        let ch = rest.chars().next().expect("idx < text.len()");
        idx += ch.len_utf8();
    }

    out
}

/// If `rest` begins with a bare URL (`http://`, `https://`, `mailto:`, `ftp://`, `file://`),
/// returns its byte length after stripping trailing punctuation and unmatched closing delimiters.
#[must_use]
pub fn scan_bare_url_end(rest: &str) -> Option<usize> {
    let kind = detect_bare_url_prefix(rest)?;
    let raw_end = rest
        .find(|c: char| {
            c.is_whitespace()
                || c.is_control()
                || matches!(
                    c,
                    '<' | '>' | '"' | '\'' | '`' | '{' | '}' | '|' | '\\' | '^'
                )
        })
        .unwrap_or(rest.len());

    let mut candidate = &rest[..raw_end];
    loop {
        let before_len = candidate.len();
        candidate = candidate.trim_end_matches([
            '.', ',', ';', ':', '!', '?', '\u{2026}', '\u{2014}', '\u{2013}',
        ]);
        if let Some(stripped) = candidate.strip_suffix(')') {
            let opens = candidate.bytes().filter(|&b| b == b'(').count();
            let closes = candidate.bytes().filter(|&b| b == b')').count();
            if closes > opens {
                candidate = stripped;
            }
        }
        if let Some(stripped) = candidate.strip_suffix(']') {
            let opens = candidate.bytes().filter(|&b| b == b'[').count();
            let closes = candidate.bytes().filter(|&b| b == b']').count();
            if closes > opens {
                candidate = stripped;
            }
        }
        if candidate.len() == before_len {
            break;
        }
    }

    let valid = match kind {
        BareUrlKind::Http(prefix_len) | BareUrlKind::Ftp(prefix_len) => {
            let after = &candidate[prefix_len..];
            let host = after.split(['/', '?', '#']).next().unwrap_or_default();
            !host.is_empty() && !host.starts_with('.')
        }
        BareUrlKind::File(prefix_len) => !candidate[prefix_len..].is_empty(),
        BareUrlKind::Mailto(prefix_len) => {
            let after = &candidate[prefix_len..];
            let addr = after.split('?').next().unwrap_or_default();
            match addr.split_once('@') {
                Some((local, domain)) => !local.is_empty() && !domain.is_empty(),
                None => false,
            }
        }
    };

    valid.then_some(candidate.len())
}

#[derive(Debug, Clone, Copy)]
enum BareUrlKind {
    Http(usize),
    Ftp(usize),
    File(usize),
    Mailto(usize),
}

fn detect_bare_url_prefix(rest: &str) -> Option<BareUrlKind> {
    if starts_with_ignore_ascii_case(rest, "https://") {
        Some(BareUrlKind::Http("https://".len()))
    } else if starts_with_ignore_ascii_case(rest, "http://") {
        Some(BareUrlKind::Http("http://".len()))
    } else if starts_with_ignore_ascii_case(rest, "mailto:") {
        Some(BareUrlKind::Mailto("mailto:".len()))
    } else if starts_with_ignore_ascii_case(rest, "ftp://") {
        Some(BareUrlKind::Ftp("ftp://".len()))
    } else if starts_with_ignore_ascii_case(rest, "file://") {
        Some(BareUrlKind::File("file://".len()))
    } else {
        None
    }
}

fn starts_with_ignore_ascii_case(haystack: &str, prefix: &str) -> bool {
    haystack
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

fn is_url_open_boundary(input: &str, idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    input[..idx]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::adf::parse_adf;
    use crate::doc::wiki::parse_wiki;
    use crate::domain::User;
    use serde_json::json;

    #[test]
    fn bare_url_trims_trailing_punctuation_and_preserves_balanced_parens() {
        let text = "Check (https://en.wikipedia.org/wiki/Rust_(programming_language)). \
                    Also see https://docs.example.internal/guide, https://example.com/a?x=1! \
                    and mailto:alice@example.com; not foohttps://ignored.example.com.";
        let urls = extract_bare_urls(text);
        assert_eq!(
            urls,
            vec![
                "https://en.wikipedia.org/wiki/Rust_(programming_language)",
                "https://docs.example.internal/guide",
                "https://example.com/a?x=1",
                "mailto:alice@example.com",
            ]
        );
    }

    #[test]
    fn validates_allowed_and_disallowed_schemes_and_control_chars() {
        assert!(validate_openable_url("https://docs.example.internal/ui").is_ok());
        assert!(validate_openable_url("http://127.0.0.1:8080/health").is_ok());
        assert!(validate_openable_url("HTTPS://EXAMPLE.COM/Case").is_ok());
        assert!(validate_openable_url("mailto:alice@example.com").is_ok());
        assert!(validate_openable_url("mailto:alice@example.com?subject=Hi").is_ok());

        for bad in [
            "javascript:alert(1)",
            "JAVASCRIPT:void(0)",
            "file:///etc/passwd",
            "ftp://files.example.internal/a.zip",
            "data:text/html,<script>alert(1)</script>",
            "vbscript:msgbox(1)",
            "ssh://host.example.internal",
            "http://",
            "https:///missing-host",
            "mailto:",
            "https://example.com/a\x1b[31mb",
            "https://example.com/\nfoo",
            "java\tscript:alert(1)",
            "/browse/PROJ-1",
            "",
        ] {
            assert!(
                validate_openable_url(bad).is_err(),
                "expected scheme rejection for {bad:?}"
            );
        }
    }

    #[test]
    fn resolves_relative_and_site_root_urls_against_base_url() {
        assert_eq!(
            resolve_link_url("/browse/PROJ-1042", Some("https://site.atlassian.net")),
            "https://site.atlassian.net/browse/PROJ-1042"
        );
        assert_eq!(
            resolve_link_url(
                "browse/PROJ-1042",
                Some("https://jira.example.internal/jira")
            ),
            "https://jira.example.internal/jira/browse/PROJ-1042"
        );
        assert_eq!(
            resolve_link_url(
                "/wiki/spaces/ENG/pages/42",
                Some("https://site.atlassian.net/")
            ),
            "https://site.atlassian.net/wiki/spaces/ENG/pages/42"
        );
        // Control characters are never silently stripped during resolution.
        assert_eq!(
            resolve_link_url("java\tscript:alert(1)", Some("https://site.atlassian.net")),
            "java\tscript:alert(1)"
        );
    }

    #[test]
    fn escapes_control_characters_without_mutating_unicode() {
        assert_eq!(
            escape_control_chars("Hi \x1b[31mred\x07\n\r\t\0 Khách sạn"),
            "Hi \\x1b[31mred\\x07\\n\\r\\t\\0 Khách sạn"
        );
    }

    #[test]
    fn extracts_deduplicated_links_from_adf_and_comments_excluding_images_and_mentions() {
        let adf = json!({
            "version": 1,
            "type": "doc",
            "content": [
                {
                    "type": "paragraph",
                    "content": [
                        { "type": "text", "text": "Docs: " },
                        {
                            "type": "text",
                            "text": "UI ",
                            "marks": [{ "type": "link", "attrs": { "href": "https://docs.example.internal/ui" } }]
                        },
                        {
                            "type": "text",
                            "text": "Spec",
                            "marks": [{ "type": "strong" }, { "type": "link", "attrs": { "href": "https://docs.example.internal/ui" } }]
                        },
                        { "type": "text", "text": " and " },
                        { "type": "inlineCard", "attrs": { "url": "https://docs.example.internal/card" } },
                        { "type": "mention", "attrs": { "id": "acc-alice", "text": "@alice" } }
                    ]
                },
                {
                    "type": "mediaSingle",
                    "content": [
                        { "type": "media", "attrs": { "id": "uuid-1", "alt": "screenshot.png" } }
                    ]
                },
                {
                    "type": "panel",
                    "attrs": { "panelType": "info" },
                    "content": [
                        {
                            "type": "paragraph",
                            "content": [
                                {
                                    "type": "text",
                                    "text": "Ticket",
                                    "marks": [{ "type": "link", "attrs": { "href": "/browse/PROJ-1042" } }]
                                }
                            ]
                        }
                    ]
                }
            ]
        });

        let desc = parse_adf(&adf);
        let comments = vec![Comment {
            id: "c-1".to_string(),
            author: Some(User {
                id: "acc-alice".to_string(),
                display_name: "Alice Nguyen".to_string(),
                handle: Some("alice".to_string()),
                ..User::default()
            }),
            body: parse_wiki(
                "Duplicate https://docs.example.internal/ui and [Alert|javascript:alert(1)] plus [Report|^report.pdf].",
            ),
            raw_body: None,
            created: None,
            updated: None,
        }];

        let links = extract_issue_links(Some(&desc), &comments, Some("https://site.atlassian.net"));
        assert_eq!(links.len(), 4);
        assert_eq!(links[0].text, "UI Spec");
        assert_eq!(links[0].url, "https://docs.example.internal/ui");
        assert_eq!(links[0].source, LinkSource::Description);
        assert!(links[0].openable);

        assert_eq!(links[1].url, "https://docs.example.internal/card");
        assert!(links[1].openable);

        assert_eq!(links[2].text, "Ticket");
        assert_eq!(links[2].url, "https://site.atlassian.net/browse/PROJ-1042");
        assert!(links[2].openable);

        assert_eq!(links[3].text, "Alert");
        assert_eq!(links[3].url, "javascript:alert(1)");
        assert_eq!(links[3].source.label(), "Comment · @alice");
        assert!(!links[3].openable);
    }
}
