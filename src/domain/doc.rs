//! Backend-neutral rich-text document AST (`Doc`, `BlockNode`, `Inline`) shared by ADF and wiki parsers.

use serde::{Deserialize, Serialize};

/// Backend-neutral rich-text document tree.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Doc {
    /// Top-level block nodes in display order.
    pub blocks: Vec<BlockNode>,
}

impl Doc {
    /// Creates a new document from a sequence of top-level blocks.
    #[must_use]
    pub const fn new(blocks: Vec<BlockNode>) -> Self {
        Self { blocks }
    }

    /// Returns `true` when the document has no block nodes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// Extracts concatenated plain text across all blocks for fallbacks and search.
    #[must_use]
    pub fn plain_text(&self) -> String {
        let mut parts = Vec::new();
        for block in &self.blocks {
            let text = block.plain_text();
            if !text.trim().is_empty() {
                parts.push(text);
            }
        }
        parts.join("\n")
    }
}

/// Inline text formatting marks.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TextMarks {
    /// Bold / strong emphasis.
    pub strong: bool,
    /// Italic / emphasis.
    pub em: bool,
    /// Inline monospace code.
    pub code: bool,
    /// Strikethrough text.
    pub strike: bool,
    /// Underlined text.
    pub underline: bool,
    /// Superscript text.
    pub sup: bool,
    /// Subscript text.
    pub sub: bool,
    /// Optional hex/named text colour hint.
    pub text_color: Option<String>,
}

/// Inline rich-text element inside paragraphs, headings, and cells.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Inline {
    /// Styled text span.
    Text {
        /// Raw text content.
        text: String,
        /// Applied inline formatting marks.
        marks: TextMarks,
    },
    /// User mention (`@display`).
    Mention {
        /// Optional backend account ID or username.
        id: Option<String>,
        /// Human-readable display name (without leading `@`).
        display: String,
    },
    /// Hyperlink with label and target URL.
    Link {
        /// Display label for the link.
        text: String,
        /// Target URL.
        url: String,
        /// Applied inline marks.
        marks: TextMarks,
    },
    /// Shortcode or Unicode emoji.
    Emoji {
        /// Shortcode such as `:tada:`.
        short_name: String,
        /// Optional Unicode fallback glyph such as `"🎉"`.
        text: Option<String>,
    },
    /// Inline status lozenge.
    Status {
        /// Status badge label.
        text: String,
        /// Optional semantic colour (`"neutral"`, `"blue"`, `"green"`, `"yellow"`, `"red"`, `"purple"`).
        color: Option<String>,
    },
    /// Formatted calendar date token.
    Date {
        /// Formatted ISO date or raw timestamp string.
        timestamp: String,
    },
    /// Explicit inline line break.
    HardBreak,
}

impl Inline {
    /// Creates an unstyled plain text inline node.
    #[must_use]
    pub fn plain(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            marks: TextMarks::default(),
        }
    }

    /// Extracts plain-text representation of this inline element.
    #[must_use]
    pub fn plain_text(&self) -> String {
        match self {
            Self::Text { text, .. } => text.clone(),
            Self::Mention { display, .. } => format!("@{display}"),
            Self::Link { text, url, .. } => {
                if text.is_empty() {
                    url.clone()
                } else {
                    text.clone()
                }
            }
            Self::Emoji { short_name, text } => text
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(short_name)
                .to_string(),
            Self::Status { text, .. } => format!("[{text}]"),
            Self::Date { timestamp } => timestamp.clone(),
            Self::HardBreak => "\n".to_string(),
        }
    }
}

/// Semantic panel / callout kind for ADF panels and Jira wiki macros.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PanelKind {
    /// Informational callout (`info`).
    #[default]
    Info,
    /// Note / purple callout (`note`).
    Note,
    /// Warning / caution callout (`warning`).
    Warning,
    /// Error / danger callout (`error`).
    Error,
    /// Success / tip callout (`success`, `tip`).
    Success,
    /// Custom or expand panel kind.
    Custom(String),
}

impl PanelKind {
    /// Parses a panel type string from ADF `panelType` or Jira wiki macro names.
    #[must_use]
    pub fn from_name(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "info" => Self::Info,
            "note" => Self::Note,
            "warning" | "warn" => Self::Warning,
            "error" | "danger" => Self::Error,
            "success" | "tip" => Self::Success,
            other => Self::Custom(other.to_string()),
        }
    }

    /// Returns a concise uppercase badge label for rendering.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Info => "INFO".to_string(),
            Self::Note => "NOTE".to_string(),
            Self::Warning => "WARNING".to_string(),
            Self::Error => "ERROR".to_string(),
            Self::Success => "SUCCESS".to_string(),
            Self::Custom(name) => name.to_ascii_uppercase(),
        }
    }
}

/// Single list item containing nested block nodes (paragraphs, nested lists, code, etc.).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ListItem {
    /// Block children inside this list item.
    pub blocks: Vec<BlockNode>,
    /// Optional checkbox state for task lists (`Some(true)` = done, `Some(false)` = todo).
    pub checked: Option<bool>,
}

/// Single cell inside a [`TableRow`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TableCell {
    /// Whether this cell is a header cell (`tableHeader` / `||...||`).
    pub is_header: bool,
    /// Block content inside the cell.
    pub blocks: Vec<BlockNode>,
}

/// Row of cells inside a [`BlockNode::Table`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TableRow {
    /// Ordered cells in this row.
    pub cells: Vec<TableCell>,
}

/// Top-level or nested rich-text block node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlockNode {
    /// Paragraph of inline runs.
    Paragraph(Vec<Inline>),
    /// Section heading (`level` in `1..=6`).
    Heading {
        /// Heading level (`1..=6`).
        level: u8,
        /// Inline content of the heading.
        content: Vec<Inline>,
    },
    /// Ordered, unordered, or task list (supports arbitrary nesting).
    List {
        /// `true` for numbered lists, `false` for bullet/task lists.
        ordered: bool,
        /// Starting number for ordered lists (defaults to `1`).
        start: u32,
        /// List items in order.
        items: Vec<ListItem>,
    },
    /// Fenced or preformatted code block.
    Code {
        /// Optional syntax/language hint (e.g. `"rust"`, `"css"`).
        lang: Option<String>,
        /// Raw code body.
        text: String,
    },
    /// Quoted block containing nested blocks.
    Quote(Vec<BlockNode>),
    /// Callout or expand panel containing nested blocks.
    Panel {
        /// Semantic callout kind.
        kind: PanelKind,
        /// Optional explicit panel title.
        title: Option<String>,
        /// Nested block content.
        blocks: Vec<BlockNode>,
    },
    /// Structured table with header and data rows.
    Table {
        /// Rows in top-to-bottom order.
        rows: Vec<TableRow>,
    },
    /// Horizontal divider rule.
    Rule,
    /// Embedded or attached image reference resolved via attachment filename.
    Image {
        /// Attachment filename (or fallback identifier).
        filename: String,
        /// Optional alt caption text.
        alt: Option<String>,
        /// Optional intrinsic width in pixels.
        width: Option<u32>,
        /// Optional intrinsic height in pixels.
        height: Option<u32>,
    },
    /// Graceful fallback for unknown ADF nodes or Jira wiki macros.
    Unsupported {
        /// Original node or macro name.
        name: String,
        /// Extracted child plain text, if any.
        text: String,
    },
}

impl BlockNode {
    /// Extracts plain text from this block node recursively.
    #[must_use]
    pub fn plain_text(&self) -> String {
        match self {
            Self::Paragraph(inlines)
            | Self::Heading {
                content: inlines, ..
            } => inlines.iter().map(Inline::plain_text).collect(),
            Self::List { items, .. } => items
                .iter()
                .map(|item| {
                    item.blocks
                        .iter()
                        .map(Self::plain_text)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect::<Vec<_>>()
                .join("\n"),
            Self::Code { text, .. } => text.clone(),
            Self::Quote(blocks) | Self::Panel { blocks, .. } => blocks
                .iter()
                .map(Self::plain_text)
                .collect::<Vec<_>>()
                .join("\n"),
            Self::Table { rows } => rows
                .iter()
                .map(|row| {
                    row.cells
                        .iter()
                        .map(|cell| {
                            cell.blocks
                                .iter()
                                .map(Self::plain_text)
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .collect::<Vec<_>>()
                        .join(" | ")
                })
                .collect::<Vec<_>>()
                .join("\n"),
            Self::Rule => "---".to_string(),
            Self::Image {
                filename,
                width,
                height,
                ..
            } => match (width, height) {
                (Some(w), Some(h)) => format!("[image: {filename} {w}x{h}]"),
                _ => format!("[image: {filename}]"),
            },
            Self::Unsupported { name, text } => {
                if text.trim().is_empty() {
                    format!("[unsupported: {name}]")
                } else {
                    format!("{text} [unsupported: {name}]")
                }
            }
        }
    }
}
