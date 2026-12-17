//! Composer converting Markdown (`pulldown-cmark`) + mention tokens (`@[Display Name](id)`)
//! into Jira Cloud ADF JSON or Jira Data Center / Server wiki markup.

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, LinkType, Options, Parser, Tag, TagEnd};
use serde_json::{Map, Value, json};

use crate::doc::{adf, wiki};
use crate::domain::{BlockNode, ComposedBody, DeploymentType, Doc, Inline, ListItem, TextMarks};

/// Parses Markdown (including `@[Display Name](id)` mention tokens) into a backend-neutral [`Doc`].
#[must_use]
pub fn markdown_to_doc(markdown: &str) -> Doc {
    let options = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let raw_events: Vec<Event<'_>> = Parser::new_ext(markdown, options).collect();
    let events = coalesce_text_events(raw_events);

    let mut builder = DocBuilder::default();
    let mut idx = 0_usize;

    while idx < events.len() {
        match &events[idx] {
            Event::Text(text) => {
                if builder.in_code_block() {
                    builder.push_code_text(text);
                    idx += 1;
                    continue;
                }

                // Detect `@[Display Name](id)` which CommonMark parses as text ending with `@`
                // immediately followed by an inline link `Tag::Link { dest_url: id }`.
                if let Some((prefix, id, next_idx, display)) =
                    try_consume_mention(&events, idx, text)
                {
                    if !prefix.is_empty() {
                        builder.push_text(prefix);
                    }
                    builder.push_mention(id, display);
                    idx = next_idx;
                    continue;
                }

                builder.push_text(text);
                idx += 1;
            }
            Event::Code(code) => {
                builder.push_inline_code(code);
                idx += 1;
            }
            Event::SoftBreak => {
                if builder.in_code_block() {
                    builder.push_code_text("\n");
                } else {
                    builder.push_text(" ");
                }
                idx += 1;
            }
            Event::HardBreak => {
                if builder.in_code_block() {
                    builder.push_code_text("\n");
                } else {
                    builder.push_hard_break();
                }
                idx += 1;
            }
            Event::Rule => {
                builder.push_block(BlockNode::Rule);
                idx += 1;
            }
            Event::TaskListMarker(checked) => {
                builder.set_current_item_checked(*checked);
                idx += 1;
            }
            Event::Start(tag) => {
                builder.start_tag(tag);
                idx += 1;
            }
            Event::End(tag_end) => {
                builder.end_tag(*tag_end);
                idx += 1;
            }
            Event::Html(raw) | Event::InlineHtml(raw) => {
                if builder.in_code_block() {
                    builder.push_code_text(raw);
                } else {
                    builder.push_text(raw);
                }
                idx += 1;
            }
            Event::FootnoteReference(name) => {
                builder.push_text(&format!("[^{name}]"));
                idx += 1;
            }
            Event::InlineMath(math) | Event::DisplayMath(math) => {
                builder.push_inline_code(math);
                idx += 1;
            }
        }
    }

    Doc::new(builder.finish())
}

/// Converts Markdown (with `@[Display Name](id)` mentions) into a Jira Cloud ADF JSON document.
#[must_use]
pub fn markdown_to_adf(markdown: &str) -> Value {
    let doc = markdown_to_doc(markdown);
    doc_to_adf(&doc)
}

/// Converts Markdown (with `@[Display Name](id)` mentions) into Jira Data Center / Server wiki markup.
#[must_use]
pub fn markdown_to_wiki(markdown: &str) -> String {
    let doc = markdown_to_doc(markdown);
    doc_to_wiki(&doc)
}

/// Composes Markdown into a backend-ready [`ComposedBody`] for the target [`DeploymentType`].
///
/// Returns `None` when the trimmed Markdown input is empty.
#[must_use]
pub fn compose_body(markdown: &str, deployment: DeploymentType) -> Option<ComposedBody> {
    let trimmed = markdown.trim();
    if trimmed.is_empty() {
        return None;
    }
    let payload = if deployment.is_cloud() {
        markdown_to_adf(trimmed)
    } else {
        Value::String(markdown_to_wiki(trimmed))
    };
    Some(ComposedBody {
        markdown: trimmed.to_string(),
        payload,
    })
}

/// Composes Markdown for `deployment` and parses it back into a [`Doc`] for live preview rendering.
///
/// Cloud previews round-trip through ADF (`markdown -> ADF JSON -> parse_adf`) and Data Center
/// previews round-trip through wiki markup (`markdown -> wiki -> parse_wiki`).
#[must_use]
pub fn preview_doc(markdown: &str, deployment: DeploymentType) -> Doc {
    let trimmed = markdown.trim();
    if trimmed.is_empty() {
        return Doc::default();
    }
    if deployment.is_cloud() {
        let adf_json = markdown_to_adf(trimmed);
        adf::parse_adf(&adf_json)
    } else {
        let wiki_text = markdown_to_wiki(trimmed);
        wiki::parse_wiki(&wiki_text)
    }
}

/// Converts a backend-neutral [`Doc`] into a Jira Cloud Atlassian Document Format (ADF) JSON value.
#[must_use]
pub fn doc_to_adf(doc: &Doc) -> Value {
    let content: Vec<Value> = doc.blocks.iter().filter_map(block_to_adf).collect();
    json!({
        "type": "doc",
        "version": 1,
        "content": content,
    })
}

/// Converts a backend-neutral [`Doc`] into Jira Data Center / Server wiki markup.
#[must_use]
pub fn doc_to_wiki(doc: &Doc) -> String {
    let parts: Vec<String> = doc
        .blocks
        .iter()
        .map(|block| block_to_wiki(block, ""))
        .filter(|s| !s.is_empty())
        .collect();
    parts.join("\n\n")
}

/// Renders a parsed [`Doc`] back into editable Markdown (useful when editing an existing comment).
#[must_use]
pub fn doc_to_markdown(doc: &Doc) -> String {
    let parts: Vec<String> = doc
        .blocks
        .iter()
        .map(|block| block_to_markdown(block, 0))
        .filter(|s| !s.is_empty())
        .collect();
    parts.join("\n\n")
}

fn coalesce_text_events<'a>(raw: Vec<Event<'a>>) -> Vec<Event<'a>> {
    let mut out: Vec<Event<'a>> = Vec::with_capacity(raw.len());
    for ev in raw {
        match (out.last_mut(), ev) {
            (Some(Event::Text(prev)), Event::Text(next)) => {
                let mut combined = String::with_capacity(prev.len() + next.len());
                combined.push_str(prev);
                combined.push_str(&next);
                *prev = combined.into();
            }
            (_, other) => out.push(other),
        }
    }
    out
}

fn try_consume_mention<'a>(
    events: &[Event<'_>],
    idx: usize,
    text: &'a str,
) -> Option<(&'a str, String, usize, String)> {
    let before_at = text.strip_suffix('@')?;
    // Avoid treating `word@[label](target)` as a mention when attached to a word token.
    if before_at.chars().last().is_some_and(char::is_alphanumeric) {
        return None;
    }

    let Event::Start(Tag::Link {
        link_type: LinkType::Inline,
        dest_url,
        title,
        ..
    }) = events.get(idx + 1)?
    else {
        return None;
    };

    let id = dest_url.trim();
    if id.is_empty()
        || !title.is_empty()
        || id.contains("://")
        || id.starts_with("mailto:")
        || id.starts_with('#')
    {
        return None;
    }

    let mut display = String::new();
    let mut scan = idx + 2;
    while scan < events.len() {
        match &events[scan] {
            Event::End(TagEnd::Link) => {
                let clean_display = display.trim().trim_start_matches('@').to_string();
                let final_display = if clean_display.is_empty() {
                    id.to_string()
                } else {
                    clean_display
                };
                return Some((before_at, id.to_string(), scan + 1, final_display));
            }
            Event::Text(t) | Event::Code(t) => display.push_str(t),
            Event::SoftBreak | Event::HardBreak => display.push(' '),
            _ => {}
        }
        scan += 1;
    }
    None
}

enum Container {
    Document(Vec<BlockNode>),
    Paragraph {
        inlines: Vec<Inline>,
        emitted_image: bool,
    },
    Heading {
        level: u8,
        inlines: Vec<Inline>,
    },
    BlockQuote(Vec<BlockNode>),
    List {
        ordered: bool,
        start: u32,
        items: Vec<ListItem>,
    },
    ListItem {
        blocks: Vec<BlockNode>,
        tight_inlines: Vec<Inline>,
        checked: Option<bool>,
    },
    CodeBlock {
        lang: Option<String>,
        text: String,
    },
}

struct ActiveLink {
    url: String,
    text: String,
    marks: TextMarks,
}

struct ActiveImage {
    dest_url: String,
    alt: String,
}

struct DocBuilder {
    containers: Vec<Container>,
    marks: TextMarks,
    strong_depth: usize,
    em_depth: usize,
    strike_depth: usize,
    active_link: Option<ActiveLink>,
    active_image: Option<ActiveImage>,
}

impl Default for DocBuilder {
    fn default() -> Self {
        Self {
            containers: vec![Container::Document(Vec::new())],
            marks: TextMarks::default(),
            strong_depth: 0,
            em_depth: 0,
            strike_depth: 0,
            active_link: None,
            active_image: None,
        }
    }
}

impl DocBuilder {
    fn in_code_block(&self) -> bool {
        matches!(self.containers.last(), Some(Container::CodeBlock { .. }))
    }

    fn sync_marks(&mut self) {
        self.marks.strong = self.strong_depth > 0;
        self.marks.em = self.em_depth > 0;
        self.marks.strike = self.strike_depth > 0;
    }

    fn push_code_text(&mut self, text: &str) {
        if let Some(Container::CodeBlock { text: buf, .. }) = self.containers.last_mut() {
            buf.push_str(text);
        }
    }

    fn push_inline(&mut self, inline: Inline) {
        if let Some(img) = self.active_image.as_mut() {
            img.alt.push_str(&inline.plain_text());
            return;
        }
        if let Some(link) = self.active_link.as_mut() {
            link.text.push_str(&inline.plain_text());
            return;
        }
        match self.containers.last_mut() {
            Some(Container::Paragraph { inlines, .. })
            | Some(Container::Heading { inlines, .. })
            | Some(Container::ListItem {
                tight_inlines: inlines,
                ..
            }) => {
                push_merged_inline(inlines, inline);
            }
            Some(Container::Document(blocks)) | Some(Container::BlockQuote(blocks)) => {
                blocks.push(BlockNode::Paragraph(vec![inline]));
            }
            Some(Container::List { items, .. }) => {
                items.push(ListItem {
                    blocks: vec![BlockNode::Paragraph(vec![inline])],
                    checked: None,
                });
            }
            Some(Container::CodeBlock { text, .. }) => {
                text.push_str(&inline.plain_text());
            }
            None => {}
        }
    }

    fn push_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some(img) = self.active_image.as_mut() {
            img.alt.push_str(text);
            return;
        }
        if let Some(link) = self.active_link.as_mut() {
            link.text.push_str(text);
            return;
        }
        self.push_inline(Inline::Text {
            text: text.to_string(),
            marks: self.marks.clone(),
        });
    }

    fn push_inline_code(&mut self, code: &str) {
        if code.is_empty() {
            return;
        }
        if let Some(img) = self.active_image.as_mut() {
            img.alt.push_str(code);
            return;
        }
        if let Some(link) = self.active_link.as_mut() {
            link.text.push_str(code);
            return;
        }
        let mut marks = self.marks.clone();
        marks.code = true;
        self.push_inline(Inline::Text {
            text: code.to_string(),
            marks,
        });
    }

    fn push_mention(&mut self, id: String, display: String) {
        self.push_inline(Inline::Mention {
            id: Some(id),
            display,
        });
    }

    fn push_hard_break(&mut self) {
        self.push_inline(Inline::HardBreak);
    }

    fn set_current_item_checked(&mut self, checked: bool) {
        for container in self.containers.iter_mut().rev() {
            if let Container::ListItem { checked: slot, .. } = container {
                *slot = Some(checked);
                break;
            }
        }
    }

    fn flush_tight_inlines_if_in_list_item(&mut self) {
        if let Some(Container::ListItem {
            blocks,
            tight_inlines,
            ..
        }) = self.containers.last_mut()
            && !tight_inlines.is_empty()
        {
            let inlines = std::mem::take(tight_inlines);
            blocks.push(BlockNode::Paragraph(inlines));
        }
    }

    fn push_block(&mut self, block: BlockNode) {
        self.flush_tight_inlines_if_in_list_item();
        match self.containers.last_mut() {
            Some(Container::Document(blocks))
            | Some(Container::BlockQuote(blocks))
            | Some(Container::ListItem { blocks, .. }) => blocks.push(block),
            Some(Container::List { items, .. }) => items.push(ListItem {
                blocks: vec![block],
                checked: None,
            }),
            _ => {
                if let Some(Container::Document(blocks)) = self.containers.first_mut() {
                    blocks.push(block);
                }
            }
        }
    }

    fn start_tag(&mut self, tag: &Tag<'_>) {
        match tag {
            Tag::Paragraph => {
                self.flush_tight_inlines_if_in_list_item();
                self.containers.push(Container::Paragraph {
                    inlines: Vec::new(),
                    emitted_image: false,
                });
            }
            Tag::Heading { level, .. } => {
                self.flush_tight_inlines_if_in_list_item();
                self.containers.push(Container::Heading {
                    level: heading_level_u8(*level),
                    inlines: Vec::new(),
                });
            }
            Tag::BlockQuote(_) => {
                self.flush_tight_inlines_if_in_list_item();
                self.containers.push(Container::BlockQuote(Vec::new()));
            }
            Tag::List(first_number) => {
                self.flush_tight_inlines_if_in_list_item();
                let (ordered, start) = match first_number {
                    Some(n) => (true, (*n).clamp(1, u64::from(u32::MAX)) as u32),
                    None => (false, 1),
                };
                self.containers.push(Container::List {
                    ordered,
                    start,
                    items: Vec::new(),
                });
            }
            Tag::Item => {
                self.containers.push(Container::ListItem {
                    blocks: Vec::new(),
                    tight_inlines: Vec::new(),
                    checked: None,
                });
            }
            Tag::CodeBlock(kind) => {
                self.flush_tight_inlines_if_in_list_item();
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => info
                        .split_whitespace()
                        .next()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string),
                    CodeBlockKind::Indented => None,
                };
                self.containers.push(Container::CodeBlock {
                    lang,
                    text: String::new(),
                });
            }
            Tag::Strong => {
                self.strong_depth += 1;
                self.sync_marks();
            }
            Tag::Emphasis => {
                self.em_depth += 1;
                self.sync_marks();
            }
            Tag::Strikethrough => {
                self.strike_depth += 1;
                self.sync_marks();
            }
            Tag::Link { dest_url, .. } => {
                self.active_link = Some(ActiveLink {
                    url: dest_url.to_string(),
                    text: String::new(),
                    marks: self.marks.clone(),
                });
            }
            Tag::Image { dest_url, .. } => {
                self.active_image = Some(ActiveImage {
                    dest_url: dest_url.to_string(),
                    alt: String::new(),
                });
            }
            _ => {}
        }
    }

    fn end_tag(&mut self, tag_end: TagEnd) {
        match tag_end {
            TagEnd::Paragraph => {
                if let Some(Container::Paragraph {
                    inlines,
                    emitted_image,
                }) = self.containers.pop()
                    && (!emitted_image || has_non_whitespace_inlines(&inlines))
                {
                    self.push_block(BlockNode::Paragraph(inlines));
                }
            }
            TagEnd::Heading(_) => {
                if let Some(Container::Heading { level, inlines }) = self.containers.pop() {
                    self.push_block(BlockNode::Heading {
                        level,
                        content: inlines,
                    });
                }
            }
            TagEnd::BlockQuote(_) => {
                if let Some(Container::BlockQuote(blocks)) = self.containers.pop() {
                    self.push_block(BlockNode::Quote(blocks));
                }
            }
            TagEnd::List(_) => {
                if let Some(Container::List {
                    ordered,
                    start,
                    items,
                }) = self.containers.pop()
                {
                    self.push_block(BlockNode::List {
                        ordered,
                        start,
                        items,
                    });
                }
            }
            TagEnd::Item => {
                if let Some(Container::ListItem {
                    mut blocks,
                    tight_inlines,
                    checked,
                }) = self.containers.pop()
                {
                    if !tight_inlines.is_empty() {
                        blocks.push(BlockNode::Paragraph(tight_inlines));
                    }
                    let item = ListItem { blocks, checked };
                    if let Some(Container::List { items, .. }) = self.containers.last_mut() {
                        items.push(item);
                    }
                }
            }
            TagEnd::CodeBlock => {
                if let Some(Container::CodeBlock { lang, mut text }) = self.containers.pop() {
                    if text.ends_with('\n') {
                        text.pop();
                        if text.ends_with('\r') {
                            text.pop();
                        }
                    }
                    self.push_block(BlockNode::Code { lang, text });
                }
            }
            TagEnd::Strong => {
                self.strong_depth = self.strong_depth.saturating_sub(1);
                self.sync_marks();
            }
            TagEnd::Emphasis => {
                self.em_depth = self.em_depth.saturating_sub(1);
                self.sync_marks();
            }
            TagEnd::Strikethrough => {
                self.strike_depth = self.strike_depth.saturating_sub(1);
                self.sync_marks();
            }
            TagEnd::Link => {
                if let Some(link) = self.active_link.take() {
                    let label = if link.text.is_empty() {
                        link.url.clone()
                    } else {
                        link.text
                    };
                    self.push_inline(Inline::Link {
                        text: label,
                        url: link.url,
                        marks: link.marks,
                    });
                }
            }
            TagEnd::Image => {
                if let Some(image) = self.active_image.take() {
                    let filename = image.dest_url.trim().to_string();
                    let alt_clean = image.alt.trim().to_string();
                    let alt = (!alt_clean.is_empty()).then_some(alt_clean);
                    let effective_name = if filename.is_empty() {
                        alt.clone().unwrap_or_else(|| "image.png".to_string())
                    } else {
                        filename
                    };
                    let image_block = BlockNode::Image {
                        filename: effective_name,
                        alt,
                        width: None,
                        height: None,
                    };
                    if let Some(Container::Paragraph {
                        inlines,
                        emitted_image: _,
                    }) = self.containers.pop()
                    {
                        if has_non_whitespace_inlines(&inlines) {
                            self.push_block(BlockNode::Paragraph(inlines));
                        }
                        self.push_block(image_block);
                        self.containers.push(Container::Paragraph {
                            inlines: Vec::new(),
                            emitted_image: true,
                        });
                    } else if let Some(link) = self.active_link.as_mut() {
                        link.text.push_str(&image_block.plain_text());
                    } else {
                        self.push_block(image_block);
                    }
                }
            }
            _ => {}
        }
    }

    fn finish(mut self) -> Vec<BlockNode> {
        while self.containers.len() > 1 {
            match self.containers.pop() {
                Some(Container::Paragraph {
                    inlines,
                    emitted_image,
                }) => {
                    if !emitted_image || has_non_whitespace_inlines(&inlines) {
                        self.push_block(BlockNode::Paragraph(inlines));
                    }
                }
                Some(Container::Heading { level, inlines }) => {
                    self.push_block(BlockNode::Heading {
                        level,
                        content: inlines,
                    });
                }
                Some(Container::BlockQuote(blocks)) => {
                    self.push_block(BlockNode::Quote(blocks));
                }
                Some(Container::List {
                    ordered,
                    start,
                    items,
                }) => {
                    self.push_block(BlockNode::List {
                        ordered,
                        start,
                        items,
                    });
                }
                Some(Container::ListItem {
                    mut blocks,
                    tight_inlines,
                    checked,
                }) => {
                    if !tight_inlines.is_empty() {
                        blocks.push(BlockNode::Paragraph(tight_inlines));
                    }
                    if let Some(Container::List { items, .. }) = self.containers.last_mut() {
                        items.push(ListItem { blocks, checked });
                    }
                }
                Some(Container::CodeBlock { lang, text }) => {
                    self.push_block(BlockNode::Code { lang, text });
                }
                Some(Container::Document(blocks)) => return blocks,
                None => break,
            }
        }
        match self.containers.pop() {
            Some(Container::Document(blocks)) => blocks,
            _ => Vec::new(),
        }
    }
}

fn has_non_whitespace_inlines(inlines: &[Inline]) -> bool {
    inlines.iter().any(|inline| match inline {
        Inline::Text { text, .. } => !text.trim().is_empty(),
        _ => true,
    })
}

fn push_merged_inline(inlines: &mut Vec<Inline>, next: Inline) {
    if let (
        Some(Inline::Text {
            text: prev_text,
            marks: prev_marks,
        }),
        Inline::Text {
            text: next_text,
            marks: next_marks,
        },
    ) = (inlines.last_mut(), &next)
        && prev_marks == next_marks
    {
        prev_text.push_str(next_text);
        return;
    }
    inlines.push(next);
}

const fn heading_level_u8(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn block_to_adf(block: &BlockNode) -> Option<Value> {
    match block {
        BlockNode::Paragraph(inlines) => {
            let content = inlines_to_adf(inlines);
            Some(json!({
                "type": "paragraph",
                "content": content,
            }))
        }
        BlockNode::Heading { level, content } => {
            let adf_content = inlines_to_adf(content);
            Some(json!({
                "type": "heading",
                "attrs": { "level": (*level).clamp(1, 6) },
                "content": adf_content,
            }))
        }
        BlockNode::List {
            ordered,
            start,
            items,
        } => {
            let adf_items: Vec<Value> = items.iter().map(list_item_to_adf).collect();
            if *ordered {
                let mut obj = Map::new();
                obj.insert("type".to_string(), Value::String("orderedList".to_string()));
                if *start != 1 {
                    obj.insert("attrs".to_string(), json!({ "order": start }));
                }
                obj.insert("content".to_string(), Value::Array(adf_items));
                Some(Value::Object(obj))
            } else {
                Some(json!({
                    "type": "bulletList",
                    "content": adf_items,
                }))
            }
        }
        BlockNode::Code { lang, text } => {
            let mut obj = Map::new();
            obj.insert("type".to_string(), Value::String("codeBlock".to_string()));
            if let Some(lang) = lang.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                obj.insert("attrs".to_string(), json!({ "language": lang }));
            }
            let content = if text.is_empty() {
                Vec::new()
            } else {
                vec![json!({
                    "type": "text",
                    "text": text,
                })]
            };
            obj.insert("content".to_string(), Value::Array(content));
            Some(Value::Object(obj))
        }
        BlockNode::Quote(blocks) => {
            let content: Vec<Value> = blocks.iter().filter_map(block_to_adf).collect();
            let content = if content.is_empty() {
                vec![json!({ "type": "paragraph", "content": [] })]
            } else {
                content
            };
            Some(json!({
                "type": "blockquote",
                "content": content,
            }))
        }
        BlockNode::Panel { kind, blocks, .. } => {
            let panel_type = match kind {
                crate::domain::PanelKind::Info => "info",
                crate::domain::PanelKind::Note => "note",
                crate::domain::PanelKind::Warning => "warning",
                crate::domain::PanelKind::Error => "error",
                crate::domain::PanelKind::Success => "success",
                crate::domain::PanelKind::Custom(_) => "info",
            };
            let content: Vec<Value> = blocks.iter().filter_map(block_to_adf).collect();
            Some(json!({
                "type": "panel",
                "attrs": { "panelType": panel_type },
                "content": content,
            }))
        }
        BlockNode::Rule => Some(json!({ "type": "rule" })),
        // Jira Cloud's ADF `mediaSingle`/`media` node requires an internal Atlassian
        // Media-Services UUID (`attrs.id`) + `collection`, which Jira Cloud's public REST
        // attachment upload API (`POST /rest/api/3/issue/{key}/attachments`) does not return
        // (it only exposes the numeric attachment ID and `content` URL). Sending a numeric ID
        // in ADF `media` fails validation or renders broken media, so Cloud emits a clean
        // `!name.png!`-equivalent text reference (`[Attachment: name.png]`) while the file
        // itself is attached to the issue.
        BlockNode::Image { filename, alt, .. } => {
            let trimmed = filename.trim();
            if trimmed.is_empty() {
                return None;
            }
            if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                let label = alt
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(trimmed);
                return Some(json!({
                    "type": "paragraph",
                    "content": [{
                        "type": "text",
                        "text": label,
                        "marks": [{ "type": "link", "attrs": { "href": trimmed } }]
                    }]
                }));
            }
            let mut content = vec![
                json!({ "type": "text", "text": "[Attachment: " }),
                json!({
                    "type": "text",
                    "text": trimmed,
                    "marks": [{ "type": "code" }]
                }),
            ];
            if let Some(caption) = alt
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(trimmed))
            {
                content.push(json!({ "type": "text", "text": format!(" — {caption}]") }));
            } else {
                content.push(json!({ "type": "text", "text": "]" }));
            }
            Some(json!({
                "type": "paragraph",
                "content": content,
            }))
        }
        BlockNode::Table { .. } | BlockNode::Unsupported { .. } => {
            let plain = block.plain_text();
            if plain.is_empty() {
                None
            } else {
                Some(json!({
                    "type": "paragraph",
                    "content": [{ "type": "text", "text": plain }],
                }))
            }
        }
    }
}

fn list_item_to_adf(item: &ListItem) -> Value {
    let mut content: Vec<Value> = item.blocks.iter().filter_map(block_to_adf).collect();
    if let Some(checked) = item.checked {
        let prefix = if checked { "[x] " } else { "[ ] " };
        if let Some(first_para) = content.first_mut().and_then(Value::as_object_mut)
            && first_para.get("type").and_then(Value::as_str) == Some("paragraph")
            && let Some(arr) = first_para.get_mut("content").and_then(Value::as_array_mut)
        {
            arr.insert(0, json!({ "type": "text", "text": prefix }));
        } else {
            content.insert(
                0,
                json!({
                    "type": "paragraph",
                    "content": [{ "type": "text", "text": prefix.trim_end() }],
                }),
            );
        }
    }
    if content.is_empty() {
        content.push(json!({ "type": "paragraph", "content": [] }));
    }
    json!({
        "type": "listItem",
        "content": content,
    })
}

fn inlines_to_adf(inlines: &[Inline]) -> Vec<Value> {
    let mut out = Vec::with_capacity(inlines.len());
    for inline in inlines {
        match inline {
            Inline::Text { text, marks } => {
                if text.is_empty() {
                    continue;
                }
                let adf_marks = marks_to_adf(marks, None);
                out.push(adf_text_node(text, adf_marks));
            }
            Inline::Mention { id, display } => {
                let mention_id = id.as_deref().unwrap_or(display.as_str());
                let clean_display = display.trim_start_matches('@');
                let text = format!("@{clean_display}");
                out.push(json!({
                    "type": "mention",
                    "attrs": {
                        "id": mention_id,
                        "text": text,
                    }
                }));
            }
            Inline::Link { text, url, marks } => {
                let label = if text.is_empty() { url } else { text };
                let adf_marks = marks_to_adf(marks, Some(url.as_str()));
                out.push(adf_text_node(label, adf_marks));
            }
            Inline::Emoji { short_name, text } => {
                let mut attrs = Map::new();
                attrs.insert("shortName".to_string(), Value::String(short_name.clone()));
                if let Some(unicode) = text {
                    attrs.insert("text".to_string(), Value::String(unicode.clone()));
                }
                out.push(json!({
                    "type": "emoji",
                    "attrs": Value::Object(attrs),
                }));
            }
            Inline::Status { text, color } => {
                out.push(json!({
                    "type": "status",
                    "attrs": {
                        "text": text,
                        "color": color.as_deref().unwrap_or("neutral"),
                    }
                }));
            }
            Inline::Date { timestamp } => {
                out.push(json!({
                    "type": "date",
                    "attrs": { "timestamp": timestamp }
                }));
            }
            Inline::HardBreak => {
                out.push(json!({ "type": "hardBreak" }));
            }
        }
    }
    out
}

fn adf_text_node(text: &str, marks: Vec<Value>) -> Value {
    let mut obj = Map::new();
    obj.insert("type".to_string(), Value::String("text".to_string()));
    obj.insert("text".to_string(), Value::String(text.to_string()));
    if !marks.is_empty() {
        obj.insert("marks".to_string(), Value::Array(marks));
    }
    Value::Object(obj)
}

fn marks_to_adf(marks: &TextMarks, link_href: Option<&str>) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(href) = link_href.filter(|h| !h.is_empty()) {
        out.push(json!({
            "type": "link",
            "attrs": { "href": href }
        }));
    }
    if marks.code {
        // Jira ADF schema forbids combining `code` mark with strong/em/strike/underline.
        out.push(json!({ "type": "code" }));
        return out;
    }
    if marks.strong {
        out.push(json!({ "type": "strong" }));
    }
    if marks.em {
        out.push(json!({ "type": "em" }));
    }
    if marks.strike {
        out.push(json!({ "type": "strike" }));
    }
    if marks.underline {
        out.push(json!({ "type": "underline" }));
    }
    if marks.sup {
        out.push(json!({ "type": "subsup", "attrs": { "type": "sup" } }));
    } else if marks.sub {
        out.push(json!({ "type": "subsup", "attrs": { "type": "sub" } }));
    }
    if let Some(color) = marks.text_color.as_deref().filter(|c| !c.is_empty()) {
        out.push(json!({ "type": "textColor", "attrs": { "color": color } }));
    }
    out
}

fn block_to_wiki(block: &BlockNode, list_prefix: &str) -> String {
    match block {
        BlockNode::Paragraph(inlines) => inlines_to_wiki(inlines, true),
        BlockNode::Heading { level, content } => {
            let lvl = (*level).clamp(1, 6);
            format!("h{lvl}. {}", inlines_to_wiki(content, false))
        }
        BlockNode::List { ordered, items, .. } => {
            let marker = if *ordered { '#' } else { '*' };
            let next_prefix = format!("{list_prefix}{marker}");
            let mut lines = Vec::new();
            for item in items {
                emit_wiki_list_item(item, &next_prefix, &mut lines);
            }
            lines.join("\n")
        }
        BlockNode::Code { lang, text } => match lang.as_deref().map(str::trim) {
            Some(l) if !l.is_empty() => format!("{{code:{l}}}\n{text}\n{{code}}"),
            _ => format!("{{code}}\n{text}\n{{code}}"),
        },
        BlockNode::Quote(blocks) => {
            let inner: Vec<String> = blocks
                .iter()
                .map(|b| block_to_wiki(b, ""))
                .filter(|s| !s.is_empty())
                .collect();
            format!("{{quote}}\n{}\n{{quote}}", inner.join("\n\n"))
        }
        BlockNode::Panel {
            kind,
            title,
            blocks,
        } => {
            let inner: Vec<String> = blocks
                .iter()
                .map(|b| block_to_wiki(b, ""))
                .filter(|s| !s.is_empty())
                .collect();
            let tag = match kind {
                crate::domain::PanelKind::Info => "info",
                crate::domain::PanelKind::Note => "note",
                crate::domain::PanelKind::Warning => "warning",
                crate::domain::PanelKind::Error => "panel",
                crate::domain::PanelKind::Success => "tip",
                crate::domain::PanelKind::Custom(_) => "panel",
            };
            let header = match title.as_deref().filter(|t| !t.is_empty()) {
                Some(t) => format!("{{{tag}:title={t}}}"),
                None => format!("{{{tag}}}"),
            };
            format!("{header}\n{}\n{{{tag}}}", inner.join("\n\n"))
        }
        BlockNode::Rule => "----".to_string(),
        BlockNode::Image { filename, .. } => {
            let trimmed = filename.trim();
            if trimmed.is_empty() {
                String::new()
            } else {
                format!("!{trimmed}|thumbnail!")
            }
        }
        BlockNode::Table { .. } | BlockNode::Unsupported { .. } => block.plain_text(),
    }
}

fn emit_wiki_list_item(item: &ListItem, prefix: &str, out: &mut Vec<String>) {
    let checkbox = match item.checked {
        Some(true) => "[x] ",
        Some(false) => "[ ] ",
        None => "",
    };

    let mut emitted_first = false;
    for block in &item.blocks {
        match block {
            BlockNode::Paragraph(inlines) => {
                let text = inlines_to_wiki(inlines, false);
                if !emitted_first {
                    out.push(format!("{prefix} {checkbox}{text}"));
                    emitted_first = true;
                } else {
                    out.push(format!("{prefix} {text}"));
                }
            }
            BlockNode::List { ordered, items, .. } => {
                if !emitted_first {
                    out.push(format!("{prefix} {checkbox}").trim_end().to_string());
                    emitted_first = true;
                }
                let marker = if *ordered { '#' } else { '*' };
                let nested_prefix = format!("{prefix}{marker}");
                for sub in items {
                    emit_wiki_list_item(sub, &nested_prefix, out);
                }
            }
            other => {
                let rendered = block_to_wiki(other, "");
                if !emitted_first {
                    out.push(format!("{prefix} {checkbox}{rendered}"));
                    emitted_first = true;
                } else {
                    out.push(rendered);
                }
            }
        }
    }

    if !emitted_first {
        out.push(format!("{prefix} {checkbox}").trim_end().to_string());
    }
}

fn inlines_to_wiki(inlines: &[Inline], allow_newline_break: bool) -> String {
    let mut out = String::new();
    for inline in inlines {
        match inline {
            Inline::Text { text, marks } => {
                out.push_str(&format_wiki_text(text, marks));
            }
            Inline::Mention { id, display } => {
                let handle = id
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(display.as_str())
                    .trim_start_matches('@');
                out.push_str(&format!("[~{handle}]"));
            }
            Inline::Link { text, url, marks } => {
                let formatted = if text.is_empty() || text == url {
                    format!("[{url}]")
                } else {
                    let styled_label = format_wiki_text(text, marks);
                    format!("[{styled_label}|{url}]")
                };
                out.push_str(&formatted);
            }
            Inline::Emoji { short_name, text } => {
                out.push_str(text.as_deref().unwrap_or(short_name));
            }
            Inline::Status { text, .. } => {
                out.push_str(&format!("[{text}]"));
            }
            Inline::Date { timestamp } => out.push_str(timestamp),
            Inline::HardBreak => {
                if allow_newline_break {
                    out.push('\n');
                } else {
                    out.push_str("\\\\");
                }
            }
        }
    }
    out
}

fn format_wiki_text(text: &str, marks: &TextMarks) -> String {
    if text.is_empty() {
        return String::new();
    }
    if marks.code {
        return format!("{{{{{text}}}}}");
    }

    let mut wrapped = text.to_string();
    if marks.strike {
        wrapped = wrap_preserving_edge_spaces(&wrapped, "-", "-");
    }
    if marks.em {
        wrapped = wrap_preserving_edge_spaces(&wrapped, "_", "_");
    }
    if marks.strong {
        wrapped = wrap_preserving_edge_spaces(&wrapped, "*", "*");
    }
    if marks.underline {
        wrapped = wrap_preserving_edge_spaces(&wrapped, "+", "+");
    }
    wrapped
}

fn wrap_preserving_edge_spaces(text: &str, open: &str, close: &str) -> String {
    let trimmed_start = text.trim_start();
    let lead_len = text.len() - trimmed_start.len();
    let core = trimmed_start.trim_end();
    if core.is_empty() {
        return text.to_string();
    }
    let trail_len = trimmed_start.len() - core.len();
    let lead = &text[..lead_len];
    let trail = &text[text.len() - trail_len..];
    format!("{lead}{open}{core}{close}{trail}")
}

fn block_to_markdown(block: &BlockNode, indent: usize) -> String {
    let pad = "  ".repeat(indent);
    match block {
        BlockNode::Paragraph(inlines) => inlines_to_markdown(inlines),
        BlockNode::Heading { level, content } => {
            let hashes = "#".repeat(usize::from((*level).clamp(1, 6)));
            format!("{hashes} {}", inlines_to_markdown(content))
        }
        BlockNode::List {
            ordered,
            start,
            items,
        } => {
            let mut lines = Vec::new();
            for (idx, item) in items.iter().enumerate() {
                let marker = if *ordered {
                    format!("{}.", start.saturating_add(idx as u32))
                } else {
                    "-".to_string()
                };
                let checkbox = match item.checked {
                    Some(true) => "[x] ",
                    Some(false) => "[ ] ",
                    None => "",
                };
                let mut first = true;
                for sub in &item.blocks {
                    match sub {
                        BlockNode::List { .. } => {
                            if first {
                                lines.push(format!("{pad}{marker} {checkbox}").trim_end().into());
                                first = false;
                            }
                            lines.push(block_to_markdown(sub, indent + 1));
                        }
                        other => {
                            let body = block_to_markdown(other, indent);
                            if first {
                                lines.push(format!("{pad}{marker} {checkbox}{body}"));
                                first = false;
                            } else {
                                lines.push(format!("{pad}  {body}"));
                            }
                        }
                    }
                }
                if first {
                    lines.push(format!("{pad}{marker} {checkbox}").trim_end().into());
                }
            }
            lines.join("\n")
        }
        BlockNode::Code { lang, text } => {
            let lang_str = lang.as_deref().unwrap_or("");
            format!("```{lang_str}\n{text}\n```")
        }
        BlockNode::Quote(blocks) => {
            let inner: Vec<String> = blocks
                .iter()
                .map(|b| block_to_markdown(b, 0))
                .filter(|s| !s.is_empty())
                .collect();
            inner
                .join("\n\n")
                .lines()
                .map(|l| {
                    if l.is_empty() {
                        ">".to_string()
                    } else {
                        format!("> {l}")
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        BlockNode::Rule => "---".to_string(),
        BlockNode::Image { filename, alt, .. } => {
            let label = alt
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(filename.as_str());
            format!("![{label}]({filename})")
        }
        other => other.plain_text(),
    }
}

fn inlines_to_markdown(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for inline in inlines {
        match inline {
            Inline::Text { text, marks } => {
                if marks.code {
                    out.push('`');
                    out.push_str(text);
                    out.push('`');
                } else {
                    let mut s = text.clone();
                    if marks.strike {
                        s = wrap_preserving_edge_spaces(&s, "~~", "~~");
                    }
                    if marks.em {
                        s = wrap_preserving_edge_spaces(&s, "*", "*");
                    }
                    if marks.strong {
                        s = wrap_preserving_edge_spaces(&s, "**", "**");
                    }
                    out.push_str(&s);
                }
            }
            Inline::Mention { id, display } => {
                let clean = display.trim_start_matches('@');
                if let Some(id) = id.as_deref().filter(|s| !s.is_empty()) {
                    out.push_str(&format!("@[{clean}]({id})"));
                } else {
                    out.push_str(&format!("@{clean}"));
                }
            }
            Inline::Link { text, url, .. } => {
                if text.is_empty() || text == url {
                    out.push_str(url);
                } else {
                    out.push_str(&format!("[{text}]({url})"));
                }
            }
            Inline::Emoji { short_name, text } => {
                out.push_str(text.as_deref().unwrap_or(short_name));
            }
            Inline::Status { text, .. } => out.push_str(&format!("[{text}]")),
            Inline::Date { timestamp } => out.push_str(timestamp),
            Inline::HardBreak => out.push_str("  \n"),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mentions_and_preserves_code_literals() {
        let md = "Pinging @[Lan Tran](5b10ac8d82e05b22cc7d4ef7) and **@[Alice Nguyen](acc-alice)**.\n\nKeep `@[Literal](not-mention)` and email alice@example.com untouched.";
        let adf = markdown_to_adf(md);
        let parsed = adf::parse_adf(&adf);
        assert_eq!(parsed.blocks.len(), 2);

        let wiki = markdown_to_wiki(md);
        assert!(wiki.contains("[~5b10ac8d82e05b22cc7d4ef7]"));
        assert!(wiki.contains("[~acc-alice]"));
        assert!(wiki.contains("{{@[Literal](not-mention)}}"));
        assert!(wiki.contains("alice@example.com"));
    }

    #[test]
    fn composes_lists_code_fences_links_and_quotes() {
        let md = "\
### Staging Verification

- Verified `table-grid` on **Chrome 131** & *Safari 18* with ~~old~~ fix
  - Nested bullet item
- See [Release Notes](https://docs.example.internal/releases)

1. Run `cargo test`
2. Ping @[Lan Tran](lan)

```rust
fn check() -> bool {
    true
}
```

> Confirmed on staging.
> Ready for QA sign-off.
";

        let adf = markdown_to_adf(md);
        assert_eq!(adf["type"], "doc");
        assert_eq!(adf["version"], 1);
        let content = adf["content"].as_array().expect("content array");
        assert_eq!(content[0]["type"], "heading");
        assert_eq!(content[0]["attrs"]["level"], 3);
        assert_eq!(content[1]["type"], "bulletList");
        assert_eq!(content[2]["type"], "orderedList");
        assert_eq!(content[3]["type"], "codeBlock");
        assert_eq!(content[3]["attrs"]["language"], "rust");
        assert_eq!(content[4]["type"], "blockquote");

        let wiki = markdown_to_wiki(md);
        assert!(wiki.contains("h3. Staging Verification"));
        assert!(wiki.contains("** Nested bullet item"));
        assert!(wiki.contains("[Release Notes|https://docs.example.internal/releases]"));
        assert!(wiki.contains("# Ping [~lan]"));
        assert!(wiki.contains("{code:rust}\nfn check() -> bool {\n    true\n}\n{code}"));
        assert!(wiki.contains("{quote}\nConfirmed on staging. Ready for QA sign-off.\n{quote}"));
    }

    #[test]
    fn empty_markdown_returns_none_body() {
        assert!(compose_body("   \n\t ", DeploymentType::Cloud).is_none());
        assert!(compose_body("", DeploymentType::DataCenter).is_none());
    }

    #[test]
    fn preview_round_trips_cloud_and_dc() {
        let md = "Hello **world** @[Lan Tran](lan) with `code`";
        let cloud_doc = preview_doc(md, DeploymentType::Cloud);
        assert!(cloud_doc.plain_text().contains("@Lan Tran"));
        let dc_doc = preview_doc(md, DeploymentType::DataCenter);
        assert!(dc_doc.plain_text().contains("@lan"));
    }

    #[test]
    fn doc_to_markdown_round_trips_mentions() {
        let md = "Verified fix with @[Lan Tran](acc-lan) and **bold** text.";
        let doc = preview_doc(md, DeploymentType::Cloud);
        let back = doc_to_markdown(&doc);
        assert!(back.contains("@[Lan Tran](acc-lan)"));
        assert!(back.contains("**bold**"));
    }

    #[test]
    fn composes_markdown_image_reference_for_cloud_and_dc() {
        let md = "Captured screenshot:\n\n![pasted-20261217-120758.png](pasted-20261217-120758.png)\n\nPlease review.";

        // Data Center emits native Jira wiki inline image markup (`!name.png|thumbnail!`).
        let wiki = markdown_to_wiki(md);
        assert!(wiki.contains("!pasted-20261217-120758.png|thumbnail!"));
        let dc_preview = preview_doc(md, DeploymentType::DataCenter);
        assert!(dc_preview.blocks.iter().any(|b| matches!(
            b,
            BlockNode::Image { filename, .. } if filename == "pasted-20261217-120758.png"
        )));

        // Cloud emits a clean ADF paragraph text reference because REST v3 does not expose Media UUIDs.
        let adf = markdown_to_adf(md);
        let content = adf["content"].as_array().expect("content array");
        assert_eq!(content.len(), 3);
        let img_para = &content[1];
        assert_eq!(img_para["type"], "paragraph");
        let cloud_preview = preview_doc(md, DeploymentType::Cloud);
        assert!(
            cloud_preview
                .plain_text()
                .contains("[Attachment: pasted-20261217-120758.png]")
        );
    }
}
