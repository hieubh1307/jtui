//! Lossless rich-text editing sessions for Jira Cloud (ADF JSON) and Data Center (wiki markup).
//!
//! - **Data Center / Server**: edits the raw wiki markup directly with zero Markdown conversion.
//! - **Jira Cloud**: projects top-level ADF blocks into editable Markdown plus short readable
//!   placeholder tokens for content Markdown cannot faithfully represent (tables, panels, media,
//!   expands, layouts, embeds, task lists, unknown nodes, inline status/date/emoji/cards/unsupported
//!   marks). Untouched top-level blocks are written back as their exact original JSON values,
//!   placeholders are restored verbatim even when moved or when surrounding text changes, user-typed
//!   look-alikes remain literal text, and deleting placeholders requires explicit confirmation.

use std::collections::{BTreeMap, BTreeSet};

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, LinkType, Options, Parser, Tag, TagEnd};
use serde_json::{Map, Value, json};
use unicode_segmentation::UnicodeSegmentation;

use crate::doc::{DocError, adf, wiki};
use crate::domain::{DeploymentType, Doc, TextMarks};

/// Outcome of compiling an edited draft back into a Jira payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SavePlan {
    /// Draft matches the initial editor text; callers must not send a PUT request.
    Unchanged,
    /// One or more preserved placeholders were deleted by the user; confirm before saving.
    NeedsDeleteConfirmation {
        /// Human-readable summary of removed elements (e.g. `"removes 1 table, 2 images"`).
        summary: String,
        /// Total count of deleted placeholders.
        deleted_count: usize,
        /// Backend-ready payload to submit if the user confirms.
        payload: Value,
    },
    /// Draft is ready to save immediately without extra confirmation.
    Ready(Value),
}

/// Scope of a preserved ADF placeholder token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceholderScope {
    /// Top-level ADF block node (table, panel, mediaSingle, expand, layout, unknown block, etc.).
    Block,
    /// Inline ADF node inside a paragraph or heading (status, date, emoji, inlineCard, styled text, etc.).
    Inline,
}

/// Semantic category of a preserved ADF placeholder used for labels and deletion summaries.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum PlaceholderKind {
    /// ADF `table` node.
    Table,
    /// ADF `panel` node.
    Panel,
    /// ADF image / media node (`mediaSingle`, `mediaGroup`, `media`, `mediaInline`).
    Image,
    /// ADF `expand` / `nestedExpand` node.
    Expand,
    /// ADF `layoutSection` node.
    Layout,
    /// ADF `blockCard` / `embedCard` node.
    Embed,
    /// ADF `taskList` / `decisionList` node.
    TaskList,
    /// ADF `status` inline node.
    Status,
    /// ADF `date` inline node.
    Date,
    /// ADF `emoji` inline node.
    Emoji,
    /// ADF `inlineCard` node.
    Card,
    /// ADF `mention` node with non-round-trippable attributes.
    Mention,
    /// ADF `text` node with unsupported marks (color, underline, sub/sup, annotation, etc.).
    FormattedText,
    /// Any other unknown or unrepresentable ADF node.
    EmbeddedNode,
}

impl PlaceholderKind {
    const fn token_tag(&self) -> &'static str {
        match self {
            Self::Table => "table",
            Self::Panel => "panel",
            Self::Image => "image",
            Self::Expand => "expand",
            Self::Layout => "layout",
            Self::Embed => "embed",
            Self::TaskList => "tasks",
            Self::Status => "status",
            Self::Date => "date",
            Self::Emoji => "emoji",
            Self::Card => "card",
            Self::Mention => "mention",
            Self::FormattedText => "styled",
            Self::EmbeddedNode => "node",
        }
    }

    const fn singular_plural(&self) -> (&'static str, &'static str) {
        match self {
            Self::Table => ("table", "tables"),
            Self::Panel => ("panel", "panels"),
            Self::Image => ("image", "images"),
            Self::Expand => ("expand", "expands"),
            Self::Layout => ("layout", "layouts"),
            Self::Embed => ("embed", "embeds"),
            Self::TaskList => ("task list", "task lists"),
            Self::Status => ("status", "statuses"),
            Self::Date => ("date", "dates"),
            Self::Emoji => ("emoji", "emojis"),
            Self::Card => ("card", "cards"),
            Self::Mention => ("mention", "mentions"),
            Self::FormattedText => ("formatted span", "formatted spans"),
            Self::EmbeddedNode => ("embedded node", "embedded nodes"),
        }
    }
}

/// Metadata and exact original JSON stored for a single placeholder token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceholderEntry {
    /// Session-local 1-based placeholder identifier.
    pub id: usize,
    /// Exact readable token string inserted into the editor (e.g. `{{table#1: 3x4}}`).
    pub token: String,
    /// Semantic kind for human-readable deletion confirmation summaries.
    pub kind: PlaceholderKind,
    /// Whether this placeholder represents a block-level or inline-level ADF node.
    pub scope: PlaceholderScope,
    /// Exact original ADF JSON value restored verbatim on save.
    pub original_json: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProjectedBlock {
    original_json: Value,
    markdown: String,
    placeholder_ids: Vec<usize>,
}

/// Lossless editing session backing a Jira Cloud ADF or Data Center wiki description/comment edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RichTextEditSession {
    mode: EditSessionMode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum EditSessionMode {
    CloudAdf(Box<AdfEditSession>),
    DcWiki(WikiEditSession),
}

/// Lossless Jira Data Center / Server raw wiki editing session.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WikiEditSession {
    original_raw: Value,
    initial_text: String,
}

/// Lossless Jira Cloud ADF editing session tracking original blocks and placeholder tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AdfEditSession {
    original_raw: Value,
    root_template: Map<String, Value>,
    projected_blocks: Vec<ProjectedBlock>,
    placeholders: BTreeMap<usize, PlaceholderEntry>,
    initial_text: String,
}

impl RichTextEditSession {
    /// Creates a lossless editing session from a raw Jira JSON value (`description` or comment `body`).
    pub fn from_raw(raw: Value, deployment: DeploymentType) -> Result<Self, DocError> {
        if deployment.is_cloud() {
            let adf = AdfEditSession::from_raw(raw)?;
            Ok(Self {
                mode: EditSessionMode::CloudAdf(Box::new(adf)),
            })
        } else {
            let wiki = WikiEditSession::from_raw(raw)?;
            Ok(Self {
                mode: EditSessionMode::DcWiki(wiki),
            })
        }
    }

    /// Returns the initial editable text to load into the composer (Markdown+tokens for Cloud, raw wiki for DC).
    #[must_use]
    pub fn initial_text(&self) -> &str {
        match &self.mode {
            EditSessionMode::CloudAdf(s) => &s.initial_text,
            EditSessionMode::DcWiki(s) => &s.initial_text,
        }
    }

    /// Returns the exact original raw JSON value fetched from Jira when the edit session began.
    #[must_use]
    pub fn original_raw(&self) -> &Value {
        match &self.mode {
            EditSessionMode::CloudAdf(s) => &s.original_raw,
            EditSessionMode::DcWiki(s) => &s.original_raw,
        }
    }

    /// Returns `true` when editing raw Jira Data Center / Server wiki markup directly.
    #[must_use]
    pub const fn is_raw_wiki(&self) -> bool {
        matches!(self.mode, EditSessionMode::DcWiki(_))
    }

    /// Returns `true` when editing a Jira Cloud ADF document losslessly.
    #[must_use]
    pub const fn is_cloud_adf(&self) -> bool {
        matches!(self.mode, EditSessionMode::CloudAdf(_))
    }

    /// Returns the number of preserved placeholder tokens registered in this session.
    #[must_use]
    pub fn placeholder_count(&self) -> usize {
        match &self.mode {
            EditSessionMode::CloudAdf(s) => s.placeholders.len(),
            EditSessionMode::DcWiki(_) => 0,
        }
    }

    /// Returns the list of preserved placeholder entries (empty for Data Center wiki sessions).
    #[must_use]
    pub fn placeholders(&self) -> Vec<&PlaceholderEntry> {
        match &self.mode {
            EditSessionMode::CloudAdf(s) => s.placeholders.values().collect(),
            EditSessionMode::DcWiki(_) => Vec::new(),
        }
    }

    /// Compiles `edited_text` back into a lossless Jira payload, checking for no-op edits,
    /// deleted placeholders, and content-preservation invariants.
    pub fn prepare_save(&self, edited_text: &str, allow_empty: bool) -> Result<SavePlan, DocError> {
        match &self.mode {
            EditSessionMode::CloudAdf(s) => s.prepare_save(edited_text, allow_empty),
            EditSessionMode::DcWiki(s) => s.prepare_save(edited_text, allow_empty),
        }
    }

    /// Produces a live [`Doc`] preview of `edited_text` using the lossless reconstructed ADF or raw wiki.
    #[must_use]
    pub fn preview_doc(&self, edited_text: &str) -> Doc {
        match &self.mode {
            EditSessionMode::CloudAdf(s) => match s.prepare_save(edited_text, true) {
                Ok(SavePlan::Unchanged) => adf::parse_adf(&s.original_raw),
                Ok(
                    SavePlan::Ready(val) | SavePlan::NeedsDeleteConfirmation { payload: val, .. },
                ) => adf::parse_adf(&val),
                Err(_) => adf::parse_adf(&s.original_raw),
            },
            EditSessionMode::DcWiki(_) => wiki::parse_wiki(edited_text),
        }
    }
}

impl WikiEditSession {
    fn from_raw(raw: Value) -> Result<Self, DocError> {
        let initial_text = match &raw {
            Value::Null => String::new(),
            Value::String(s) => s.replace("\r\n", "\n"),
            other => {
                return Err(DocError::UnsupportedDocument(format!(
                    "expected Jira wiki string or null, got {}",
                    json_kind(other)
                )));
            }
        };
        Ok(Self {
            original_raw: raw,
            initial_text,
        })
    }

    fn prepare_save(&self, edited_text: &str, allow_empty: bool) -> Result<SavePlan, DocError> {
        let normalized = edited_text.replace("\r\n", "\n");
        if normalized == self.initial_text {
            return Ok(SavePlan::Unchanged);
        }
        if normalized.trim().is_empty() {
            if !allow_empty {
                return Err(DocError::EmptyContent);
            }
            return Ok(SavePlan::Ready(Value::Null));
        }
        Ok(SavePlan::Ready(Value::String(normalized)))
    }
}

impl AdfEditSession {
    fn from_raw(raw: Value) -> Result<Self, DocError> {
        let (root_template, raw_blocks) = match &raw {
            Value::Null => {
                let mut map = Map::new();
                map.insert("type".to_string(), Value::String("doc".to_string()));
                map.insert("version".to_string(), json!(1));
                map.insert("content".to_string(), Value::Array(Vec::new()));
                (map, Vec::new())
            }
            Value::Object(map) => {
                if map.get("type").and_then(Value::as_str) != Some("doc") {
                    return Err(DocError::UnsupportedDocument(
                        "Cloud field value is not an ADF `doc` object".to_string(),
                    ));
                }
                let content = match map.get("content") {
                    None => Vec::new(),
                    Some(Value::Array(arr)) => arr.clone(),
                    Some(other) => {
                        return Err(DocError::UnsupportedDocument(format!(
                            "ADF `doc.content` must be an array, got {}",
                            json_kind(other)
                        )));
                    }
                };
                let mut template = map.clone();
                template.insert("content".to_string(), Value::Array(Vec::new()));
                (template, content)
            }
            other => {
                return Err(DocError::UnsupportedDocument(format!(
                    "expected ADF JSON object or null, got {}",
                    json_kind(other)
                )));
            }
        };

        let mut corpus = String::new();
        collect_json_strings(&raw, &mut corpus);

        let mut allocator = PlaceholderAllocator::new(corpus);
        let mut projected_blocks: Vec<ProjectedBlock> = raw_blocks
            .iter()
            .map(|node| project_top_level_block(node, &mut allocator))
            .collect();

        // Multi-block adjacency verification: ensure joining all projected blocks with `\n\n`
        // parses back into the exact same N top-level slices (preventing adjacent lists or
        // similar constructs from silently merging across block boundaries).
        let max_passes = projected_blocks.len().saturating_add(2);
        for _ in 0..max_passes {
            if projected_blocks.is_empty() {
                break;
            }
            let joined = join_projected(&projected_blocks);
            let parsed = parse_top_level_blocks(&joined);
            if parsed.len() == projected_blocks.len()
                && parsed
                    .iter()
                    .zip(projected_blocks.iter())
                    .all(|(p, orig)| p.slice == orig.markdown)
            {
                break;
            }
            // Find the first index whose boundary diverged and turn the colliding block into
            // a standalone block placeholder (which never merges with neighbours).
            let mismatch_idx = parsed
                .iter()
                .zip(projected_blocks.iter())
                .position(|(p, orig)| p.slice != orig.markdown)
                .unwrap_or_else(|| parsed.len().min(projected_blocks.len().saturating_sub(1)));

            let target_idx = if mismatch_idx + 1 < projected_blocks.len()
                && !is_block_placeholder_only(&projected_blocks[mismatch_idx + 1], &allocator)
                && parsed.len() < projected_blocks.len()
            {
                mismatch_idx + 1
            } else {
                mismatch_idx
            };

            demote_block_to_placeholder(&mut projected_blocks[target_idx], &mut allocator);
        }

        let initial_text = join_projected(&projected_blocks);

        // Final sanity invariant: the initial text MUST round-trip to exact original blocks.
        if !projected_blocks.is_empty() {
            let parsed = parse_top_level_blocks(&initial_text);
            if parsed.len() != projected_blocks.len()
                || parsed
                    .iter()
                    .zip(projected_blocks.iter())
                    .any(|(p, orig)| p.slice != orig.markdown)
            {
                // Demote any remaining editable blocks to block placeholders so we never lose data.
                for block in &mut projected_blocks {
                    if !is_block_placeholder_only(block, &allocator) {
                        demote_block_to_placeholder(block, &mut allocator);
                    }
                }
            }
        }

        let final_initial = join_projected(&projected_blocks);
        Ok(Self {
            original_raw: raw,
            root_template,
            projected_blocks,
            placeholders: allocator.entries,
            initial_text: final_initial,
        })
    }

    fn prepare_save(&self, edited_text: &str, allow_empty: bool) -> Result<SavePlan, DocError> {
        let normalized = edited_text.replace("\r\n", "\n");
        if normalized == self.initial_text {
            return Ok(SavePlan::Unchanged);
        }

        // Determine which registered placeholders still appear outside code spans/fences.
        let present_ids = find_present_placeholder_ids(&normalized, &self.placeholders);
        let deleted_ids: Vec<usize> = self
            .placeholders
            .keys()
            .copied()
            .filter(|id| !present_ids.contains(id))
            .collect();

        let parsed_blocks = parse_top_level_blocks(&normalized);
        let mut original_claimed = vec![false; self.projected_blocks.len()];
        let mut placeholder_restored: BTreeSet<usize> = BTreeSet::new();
        let mut compiled_slots: Vec<Option<Vec<Value>>> = vec![None; parsed_blocks.len()];

        // Pass 1: Match unchanged top-level blocks verbatim (preferring same index first).
        for (j, parsed) in parsed_blocks.iter().enumerate() {
            let matched = if j < self.projected_blocks.len()
                && !original_claimed[j]
                && self.projected_blocks[j].markdown == parsed.slice
            {
                Some(j)
            } else {
                self.projected_blocks
                    .iter()
                    .enumerate()
                    .find(|(i, orig)| !original_claimed[*i] && orig.markdown == parsed.slice)
                    .map(|(i, _)| i)
            };

            if let Some(orig_idx) = matched {
                original_claimed[orig_idx] = true;
                for &pid in &self.projected_blocks[orig_idx].placeholder_ids {
                    placeholder_restored.insert(pid);
                }
                compiled_slots[j] =
                    Some(vec![self.projected_blocks[orig_idx].original_json.clone()]);
            }
        }

        // Pass 2: Compile modified or newly added top-level Markdown blocks, restoring any
        // unclaimed placeholders verbatim and keeping user-typed look-alikes as literal text.
        for (j, parsed) in parsed_blocks.iter().enumerate() {
            if compiled_slots[j].is_some() {
                continue;
            }
            let blocks = compile_markdown_with_placeholders(
                parsed.slice,
                &self.placeholders,
                &mut placeholder_restored,
            );
            compiled_slots[j] = Some(blocks);
        }

        // Strict preservation invariant: every non-deleted placeholder MUST have been restored.
        let unpreserved: Vec<&PlaceholderEntry> = self
            .placeholders
            .iter()
            .filter(|(id, _)| !deleted_ids.contains(id) && !placeholder_restored.contains(id))
            .map(|(_, entry)| entry)
            .collect();
        if !unpreserved.is_empty() {
            let summary = format_placeholder_counts(unpreserved.iter().map(|e| &e.kind));
            return Err(DocError::UnpreservableContent(format!(
                "could not preserve {summary} at its current position (keep tokens outside links/code, or press o to edit in browser)"
            )));
        }

        let final_content: Vec<Value> = compiled_slots.into_iter().flatten().flatten().collect();

        if final_content.is_empty() && !allow_empty {
            return Err(DocError::EmptyContent);
        }

        let payload = if final_content.is_empty() {
            Value::Null
        } else {
            let mut root = self.root_template.clone();
            root.insert("content".to_string(), Value::Array(final_content));
            Value::Object(root)
        };

        if !deleted_ids.is_empty() {
            let summary = format_removed_summary(
                deleted_ids
                    .iter()
                    .filter_map(|id| self.placeholders.get(id))
                    .map(|e| &e.kind),
            );
            return Ok(SavePlan::NeedsDeleteConfirmation {
                summary,
                deleted_count: deleted_ids.len(),
                payload,
            });
        }

        Ok(SavePlan::Ready(payload))
    }
}

/// Formats a human-readable removal summary such as `"removes 1 table, 2 images"`.
#[must_use]
pub fn format_removed_summary<'a>(kinds: impl IntoIterator<Item = &'a PlaceholderKind>) -> String {
    format!("removes {}", format_placeholder_counts(kinds))
}

fn format_placeholder_counts<'a>(kinds: impl IntoIterator<Item = &'a PlaceholderKind>) -> String {
    let mut counts: BTreeMap<&PlaceholderKind, usize> = BTreeMap::new();
    for kind in kinds {
        *counts.entry(kind).or_insert(0) += 1;
    }
    let parts: Vec<String> = counts
        .into_iter()
        .map(|(kind, count)| {
            let (singular, plural) = kind.singular_plural();
            let noun = if count == 1 { singular } else { plural };
            format!("{count} {noun}")
        })
        .collect();
    if parts.is_empty() {
        "embedded content".to_string()
    } else {
        parts.join(", ")
    }
}

struct PlaceholderAllocator {
    next_id: usize,
    entries: BTreeMap<usize, PlaceholderEntry>,
    corpus: String,
}

impl PlaceholderAllocator {
    fn new(corpus: String) -> Self {
        Self {
            next_id: 1,
            entries: BTreeMap::new(),
            corpus,
        }
    }

    fn snapshot(&self) -> (usize, Vec<usize>) {
        (self.next_id, self.entries.keys().copied().collect())
    }

    fn rollback(&mut self, snap: (usize, Vec<usize>)) {
        let (prev_next, prev_keys) = snap;
        let keep: BTreeSet<usize> = prev_keys.into_iter().collect();
        self.entries.retain(|k, _| keep.contains(k));
        self.next_id = prev_next;
    }

    fn remove_ids(&mut self, ids: &[usize]) {
        for id in ids {
            self.entries.remove(id);
        }
    }

    fn register(
        &mut self,
        kind: PlaceholderKind,
        scope: PlaceholderScope,
        raw_label: &str,
        original_json: Value,
    ) -> (usize, String) {
        let id = self.next_id;
        self.next_id += 1;

        let clean_label = sanitize_placeholder_label(raw_label);
        let tag = kind.token_tag();
        let mut suffix = String::new();
        let token = loop {
            let candidate = if clean_label.is_empty() {
                format!("{{{{{tag}#{id}{suffix}}}}}")
            } else {
                format!("{{{{{tag}#{id}{suffix}: {clean_label}}}}}")
            };
            if !self.corpus.contains(&candidate)
                && !self.entries.values().any(|e| e.token == candidate)
            {
                break candidate;
            }
            suffix.push('x');
        };

        self.entries.insert(
            id,
            PlaceholderEntry {
                id,
                token: token.clone(),
                kind,
                scope,
                original_json,
            },
        );
        (id, token)
    }
}

fn is_block_placeholder_only(block: &ProjectedBlock, allocator: &PlaceholderAllocator) -> bool {
    block.placeholder_ids.len() == 1
        && allocator
            .entries
            .get(&block.placeholder_ids[0])
            .is_some_and(|e| e.scope == PlaceholderScope::Block && e.token == block.markdown)
}

fn demote_block_to_placeholder(block: &mut ProjectedBlock, allocator: &mut PlaceholderAllocator) {
    allocator.remove_ids(&block.placeholder_ids);
    let (kind, label) = classify_block_placeholder(&block.original_json);
    let (id, token) = allocator.register(
        kind,
        PlaceholderScope::Block,
        &label,
        block.original_json.clone(),
    );
    block.markdown = token;
    block.placeholder_ids = vec![id];
}

fn join_projected(blocks: &[ProjectedBlock]) -> String {
    blocks
        .iter()
        .map(|b| b.markdown.as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn collect_json_strings(val: &Value, out: &mut String) {
    match val {
        Value::String(s) => {
            out.push_str(s);
            out.push('\n');
        }
        Value::Array(arr) => {
            for item in arr {
                collect_json_strings(item, out);
            }
        }
        Value::Object(map) => {
            for v in map.values() {
                collect_json_strings(v, out);
            }
        }
        _ => {}
    }
}

fn sanitize_placeholder_label(raw: &str) -> String {
    let mut cleaned = String::new();
    let mut prev_space = false;
    for ch in raw.chars() {
        if ch.is_control() {
            if !prev_space && !cleaned.is_empty() {
                cleaned.push(' ');
                prev_space = true;
            }
            continue;
        }
        match ch {
            '*' | '~' | '`' | '[' | ']' | '(' | ')' | '<' | '>' | '\\' | '{' | '}' | '|' | '!'
            | '#' | '"' | '\'' => {}
            '_' => {
                cleaned.push('-');
                prev_space = false;
            }
            c if c.is_whitespace() => {
                if !prev_space && !cleaned.is_empty() {
                    cleaned.push(' ');
                    prev_space = true;
                }
            }
            other => {
                cleaned.push(other);
                prev_space = false;
            }
        }
    }
    let trimmed = cleaned.trim();
    let mut out = String::new();
    for (idx, g) in trimmed.graphemes(true).enumerate() {
        if idx >= 28 {
            out.push('…');
            break;
        }
        out.push_str(g);
    }
    out
}

fn project_top_level_block(node: &Value, allocator: &mut PlaceholderAllocator) -> ProjectedBlock {
    let Some(obj) = node.as_object() else {
        let (kind, label) = classify_block_placeholder(node);
        let (id, token) = allocator.register(kind, PlaceholderScope::Block, &label, node.clone());
        return ProjectedBlock {
            original_json: node.clone(),
            markdown: token,
            placeholder_ids: vec![id],
        };
    };

    let node_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
    let expected_kind = match node_type {
        "paragraph" => Some(TopBlockKind::Paragraph),
        "heading" => Some(TopBlockKind::Heading),
        "bulletList" | "orderedList" => Some(TopBlockKind::List),
        "codeBlock" => Some(TopBlockKind::CodeBlock),
        "blockquote" => Some(TopBlockKind::BlockQuote),
        "rule" => Some(TopBlockKind::Rule),
        _ => None,
    };

    if let Some(expected) = expected_kind {
        let snap = allocator.snapshot();
        let mut inline_ids = Vec::new();
        if let Some(candidate) = project_editable_block(obj, 0, allocator, &mut inline_ids) {
            let trimmed = candidate.trim();
            if !trimmed.is_empty() && trimmed == candidate {
                let parsed = parse_top_level_blocks(&candidate);
                if parsed.len() == 1 && parsed[0].slice == candidate && parsed[0].kind == expected {
                    return ProjectedBlock {
                        original_json: node.clone(),
                        markdown: candidate,
                        placeholder_ids: inline_ids,
                    };
                }
            }
        }
        allocator.rollback(snap);
    }

    let (kind, label) = classify_block_placeholder(node);
    let (id, token) = allocator.register(kind, PlaceholderScope::Block, &label, node.clone());
    ProjectedBlock {
        original_json: node.clone(),
        markdown: token,
        placeholder_ids: vec![id],
    }
}

fn project_editable_block(
    obj: &Map<String, Value>,
    depth: usize,
    allocator: &mut PlaceholderAllocator,
    inline_ids: &mut Vec<usize>,
) -> Option<String> {
    if depth > 32 {
        return None;
    }
    let node_type = obj.get("type").and_then(Value::as_str)?;
    let content = obj
        .get("content")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    match node_type {
        "paragraph" => {
            if content.is_empty() {
                return None;
            }
            let text = project_inlines(content, allocator, inline_ids)?;
            if text.trim().is_empty() {
                return None;
            }
            Some(text)
        }
        "heading" => {
            let level = obj
                .get("attrs")
                .and_then(Value::as_object)
                .and_then(|a| a.get("level"))
                .and_then(Value::as_u64)?;
            if !(1..=6).contains(&level) || content.is_empty() {
                return None;
            }
            let text = project_inlines(content, allocator, inline_ids)?;
            if text.trim().is_empty() || text.contains('\n') {
                return None;
            }
            Some(format!("{} {text}", "#".repeat(level as usize)))
        }
        "codeBlock" => {
            let lang = obj
                .get("attrs")
                .and_then(Value::as_object)
                .and_then(|a| a.get("language"))
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if lang.chars().any(|c| c.is_whitespace() || c == '`') {
                return None;
            }
            let mut code = String::new();
            for child in content {
                let child_obj = child.as_object()?;
                match child_obj.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        if child_obj.contains_key("marks") {
                            return None;
                        }
                        code.push_str(child_obj.get("text").and_then(Value::as_str)?);
                    }
                    Some("hardBreak") => code.push('\n'),
                    _ => return None,
                }
            }
            let fence_len = max_backtick_run(&code).max(2) + 1;
            let fence = "`".repeat(fence_len);
            if code.is_empty() {
                Some(format!("{fence}{lang}\n{fence}"))
            } else {
                Some(format!("{fence}{lang}\n{code}\n{fence}"))
            }
        }
        "rule" => Some("---".to_string()),
        "blockquote" => {
            if content.is_empty() {
                return None;
            }
            let mut inner_parts = Vec::with_capacity(content.len());
            for child in content {
                let child_obj = child.as_object()?;
                let part = project_editable_block(child_obj, depth + 1, allocator, inline_ids)?;
                inner_parts.push(part);
            }
            let joined = inner_parts.join("\n\n");
            let quoted = joined
                .lines()
                .map(|l| {
                    if l.is_empty() {
                        ">".to_string()
                    } else {
                        format!("> {l}")
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            Some(quoted)
        }
        "bulletList" | "orderedList" => {
            let ordered = node_type == "orderedList";
            let start = if ordered {
                obj.get("attrs")
                    .and_then(Value::as_object)
                    .and_then(|a| a.get("order"))
                    .and_then(Value::as_u64)
                    .unwrap_or(1)
            } else {
                1
            };
            project_list_lines(
                content,
                ordered,
                start,
                "",
                depth + 1,
                allocator,
                inline_ids,
            )
        }
        _ => None,
    }
}

fn project_list_lines(
    items: &[Value],
    ordered: bool,
    start: u64,
    indent: &str,
    depth: usize,
    allocator: &mut PlaceholderAllocator,
    inline_ids: &mut Vec<usize>,
) -> Option<String> {
    if items.is_empty() || depth > 32 {
        return None;
    }
    let mut lines = Vec::new();
    for (idx, item_val) in items.iter().enumerate() {
        let item_obj = item_val.as_object()?;
        if item_obj.get("type").and_then(Value::as_str) != Some("listItem") {
            return None;
        }
        let item_content = item_obj.get("content").and_then(Value::as_array)?;
        if item_content.is_empty() {
            return None;
        }
        let marker = if ordered {
            format!("{}. ", start.saturating_add(idx as u64))
        } else {
            "- ".to_string()
        };
        let child_indent = format!("{indent}{}", " ".repeat(marker.len()));

        let mut first = true;
        for sub in item_content {
            let sub_obj = sub.as_object()?;
            match sub_obj.get("type").and_then(Value::as_str) {
                Some("paragraph") => {
                    let sub_content = sub_obj.get("content").and_then(Value::as_array)?;
                    let text = project_inlines(sub_content, allocator, inline_ids)?;
                    if text.trim().is_empty() || text.contains('\n') {
                        return None;
                    }
                    if first {
                        lines.push(format!("{indent}{marker}{text}"));
                        first = false;
                    } else {
                        lines.push(format!("{child_indent}{text}"));
                    }
                }
                Some("bulletList") => {
                    if first {
                        return None;
                    }
                    let nested = sub_obj.get("content").and_then(Value::as_array)?;
                    let sub_str = project_list_lines(
                        nested,
                        false,
                        1,
                        &child_indent,
                        depth + 1,
                        allocator,
                        inline_ids,
                    )?;
                    lines.push(sub_str);
                }
                Some("orderedList") => {
                    if first {
                        return None;
                    }
                    let nested = sub_obj.get("content").and_then(Value::as_array)?;
                    let sub_start = sub_obj
                        .get("attrs")
                        .and_then(Value::as_object)
                        .and_then(|a| a.get("order"))
                        .and_then(Value::as_u64)
                        .unwrap_or(1);
                    let sub_str = project_list_lines(
                        nested,
                        true,
                        sub_start,
                        &child_indent,
                        depth + 1,
                        allocator,
                        inline_ids,
                    )?;
                    lines.push(sub_str);
                }
                _ => return None,
            }
        }
    }
    Some(lines.join("\n"))
}

fn project_inlines(
    nodes: &[Value],
    allocator: &mut PlaceholderAllocator,
    inline_ids: &mut Vec<usize>,
) -> Option<String> {
    let mut out = String::new();
    for node in nodes {
        let Some(obj) = node.as_object() else {
            let (id, token) = allocator.register(
                PlaceholderKind::EmbeddedNode,
                PlaceholderScope::Inline,
                json_kind(node),
                node.clone(),
            );
            inline_ids.push(id);
            out.push_str(&token);
            continue;
        };

        let node_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
        match node_type {
            "text" => {
                if let Some(rendered) = try_project_text_inline(obj) {
                    out.push_str(&rendered);
                } else {
                    let preview = obj.get("text").and_then(Value::as_str).unwrap_or("text");
                    let (id, token) = allocator.register(
                        PlaceholderKind::FormattedText,
                        PlaceholderScope::Inline,
                        preview,
                        node.clone(),
                    );
                    inline_ids.push(id);
                    out.push_str(&token);
                }
            }
            "mention" => {
                let prev_is_alnum = out.chars().last().is_some_and(char::is_alphanumeric);
                if !prev_is_alnum && let Some(md_mention) = try_project_mention_inline(obj) {
                    out.push_str(&md_mention);
                } else {
                    let label = obj
                        .get("attrs")
                        .and_then(Value::as_object)
                        .and_then(|a| a.get("text").or_else(|| a.get("id")))
                        .and_then(Value::as_str)
                        .unwrap_or("@user");
                    let (id, token) = allocator.register(
                        PlaceholderKind::Mention,
                        PlaceholderScope::Inline,
                        label,
                        node.clone(),
                    );
                    inline_ids.push(id);
                    out.push_str(&token);
                }
            }
            "emoji" => {
                let attrs = obj.get("attrs").and_then(Value::as_object);
                let label = attrs
                    .and_then(|a| {
                        a.get("text")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                    })
                    .or_else(|| attrs.and_then(|a| a.get("shortName").and_then(Value::as_str)))
                    .unwrap_or("emoji");
                let (id, token) = allocator.register(
                    PlaceholderKind::Emoji,
                    PlaceholderScope::Inline,
                    label,
                    node.clone(),
                );
                inline_ids.push(id);
                out.push_str(&token);
            }
            "status" => {
                let label = obj
                    .get("attrs")
                    .and_then(Value::as_object)
                    .and_then(|a| a.get("text"))
                    .and_then(Value::as_str)
                    .unwrap_or("STATUS");
                let (id, token) = allocator.register(
                    PlaceholderKind::Status,
                    PlaceholderScope::Inline,
                    label,
                    node.clone(),
                );
                inline_ids.push(id);
                out.push_str(&token);
            }
            "date" => {
                let raw_ts = obj
                    .get("attrs")
                    .and_then(Value::as_object)
                    .and_then(|a| a.get("timestamp"))
                    .map(|v| match v {
                        Value::String(s) => s.clone(),
                        Value::Number(n) => n.to_string(),
                        _ => String::new(),
                    })
                    .unwrap_or_default();
                let formatted = adf::format_adf_date(&raw_ts);
                let (id, token) = allocator.register(
                    PlaceholderKind::Date,
                    PlaceholderScope::Inline,
                    &formatted,
                    node.clone(),
                );
                inline_ids.push(id);
                out.push_str(&token);
            }
            "inlineCard" => {
                let label = card_label(obj.get("attrs").and_then(Value::as_object));
                let (id, token) = allocator.register(
                    PlaceholderKind::Card,
                    PlaceholderScope::Inline,
                    &label,
                    node.clone(),
                );
                inline_ids.push(id);
                out.push_str(&token);
            }
            "mediaInline" => {
                let attrs = obj.get("attrs").and_then(Value::as_object);
                let label = media_label(attrs);
                let (id, token) = allocator.register(
                    PlaceholderKind::Image,
                    PlaceholderScope::Inline,
                    &label,
                    node.clone(),
                );
                inline_ids.push(id);
                out.push_str(&token);
            }
            "hardBreak" => {
                if obj.len() == 1 {
                    out.push_str("  \n");
                } else {
                    let (id, token) = allocator.register(
                        PlaceholderKind::EmbeddedNode,
                        PlaceholderScope::Inline,
                        "hardBreak",
                        node.clone(),
                    );
                    inline_ids.push(id);
                    out.push_str(&token);
                }
            }
            other => {
                let label = if other.is_empty() { "inline" } else { other };
                let (id, token) = allocator.register(
                    PlaceholderKind::EmbeddedNode,
                    PlaceholderScope::Inline,
                    label,
                    node.clone(),
                );
                inline_ids.push(id);
                out.push_str(&token);
            }
        }
    }
    Some(out)
}

fn try_project_text_inline(obj: &Map<String, Value>) -> Option<String> {
    // Only allow `type`, `text`, and optional `marks` keys.
    for key in obj.keys() {
        if !matches!(key.as_str(), "type" | "text" | "marks") {
            return None;
        }
    }
    let text = obj.get("text").and_then(Value::as_str)?;
    if text.contains('\n') || text.contains('\r') {
        return None;
    }

    let raw_marks = match obj.get("marks") {
        None => &[][..],
        Some(Value::Array(arr)) => arr.as_slice(),
        Some(_) => return None,
    };

    if raw_marks.is_empty() {
        return Some(text.to_string());
    }

    let mut strong = false;
    let mut em = false;
    let mut strike = false;
    let mut code = false;
    let mut link_href: Option<&str> = None;

    for mark in raw_marks {
        let mobj = mark.as_object()?;
        let mtype = mobj.get("type").and_then(Value::as_str)?;
        match mtype {
            "strong" if mobj.len() == 1 => strong = true,
            "em" if mobj.len() == 1 => em = true,
            "strike" if mobj.len() == 1 => strike = true,
            "code" if mobj.len() == 1 => code = true,
            "link" => {
                for k in mobj.keys() {
                    if !matches!(k.as_str(), "type" | "attrs") {
                        return None;
                    }
                }
                let attrs = mobj.get("attrs")?.as_object()?;
                if attrs.len() != 1 {
                    return None;
                }
                let href = attrs.get("href")?.as_str()?;
                if href.is_empty()
                    || href
                        .chars()
                        .any(|c| c.is_whitespace() || matches!(c, '(' | ')' | '<' | '>'))
                {
                    return None;
                }
                link_href = Some(href);
            }
            _ => return None,
        }
    }

    if code {
        // ADF forbids combining code with emphasis/strong/strike.
        if strong || em || strike || text.contains('`') || text.is_empty() {
            return None;
        }
        if let Some(href) = link_href {
            if text.contains('[') || text.contains(']') {
                return None;
            }
            return Some(format!("[`{text}`]({href})"));
        }
        return Some(format!("`{text}`"));
    }

    if let Some(href) = link_href {
        if strong || em || strike {
            // Links with combined styling marks don't cleanly round-trip through compose's ActiveLink.
            return None;
        }
        if text.is_empty()
            || text
                .chars()
                .any(|c| matches!(c, '[' | ']' | '*' | '_' | '~' | '`' | '\\'))
        {
            return None;
        }
        return Some(format!("[{text}]({href})"));
    }

    if text.trim().is_empty()
        || text
            .chars()
            .any(|c| matches!(c, '*' | '_' | '~' | '`' | '[' | ']' | '\\'))
    {
        return None;
    }

    let mut wrapped = text.to_string();
    if strike {
        wrapped = wrap_edge_spaces(&wrapped, "~~", "~~");
    }
    if em {
        wrapped = wrap_edge_spaces(&wrapped, "*", "*");
    }
    if strong {
        wrapped = wrap_edge_spaces(&wrapped, "**", "**");
    }
    Some(wrapped)
}

fn try_project_mention_inline(obj: &Map<String, Value>) -> Option<String> {
    for key in obj.keys() {
        if !matches!(key.as_str(), "type" | "attrs") {
            return None;
        }
    }
    let attrs = obj.get("attrs")?.as_object()?;
    for key in attrs.keys() {
        if !matches!(key.as_str(), "id" | "text") {
            return None;
        }
    }
    let id = attrs.get("id")?.as_str()?;
    let raw_text = attrs.get("text")?.as_str()?;
    let display = raw_text.strip_prefix('@')?;
    if id.is_empty()
        || display.is_empty()
        || id.contains("://")
        || id.starts_with("mailto:")
        || id.starts_with('#')
        || id
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '<' | '>'))
        || display.chars().any(|c| {
            matches!(
                c,
                '[' | ']' | '(' | ')' | '*' | '_' | '~' | '`' | '\\' | '\n' | '\r'
            )
        })
    {
        return None;
    }
    Some(format!("@[{display}]({id})"))
}

fn wrap_edge_spaces(text: &str, open: &str, close: &str) -> String {
    let trimmed_start = text.trim_start();
    let lead_len = text.len() - trimmed_start.len();
    let core = trimmed_start.trim_end();
    if core.is_empty() {
        return text.to_string();
    }
    let trail_len = trimmed_start.len() - core.len();
    format!(
        "{}{open}{core}{close}{}",
        &text[..lead_len],
        &text[text.len() - trail_len..]
    )
}

fn classify_block_placeholder(node: &Value) -> (PlaceholderKind, String) {
    let Some(obj) = node.as_object() else {
        return (PlaceholderKind::EmbeddedNode, json_kind(node).to_string());
    };
    let node_type = obj.get("type").and_then(Value::as_str).unwrap_or("node");
    let attrs = obj.get("attrs").and_then(Value::as_object);
    let content = obj
        .get("content")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    match node_type {
        "table" => {
            let rows = content.len();
            let cols = content
                .first()
                .and_then(|r| r.get("content"))
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let label = if rows > 0 && cols > 0 {
                format!("{rows}x{cols}")
            } else {
                "table".to_string()
            };
            (PlaceholderKind::Table, label)
        }
        "panel" => {
            let panel_type = attrs
                .and_then(|a| a.get("panelType"))
                .and_then(Value::as_str)
                .unwrap_or("info");
            (PlaceholderKind::Panel, panel_type.to_string())
        }
        "mediaSingle" | "mediaGroup" => {
            let label = content
                .iter()
                .find_map(|child| {
                    let cobj = child.as_object()?;
                    if cobj.get("type").and_then(Value::as_str) == Some("media") {
                        Some(media_label(cobj.get("attrs").and_then(Value::as_object)))
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| "media".to_string());
            (PlaceholderKind::Image, label)
        }
        "media" => (PlaceholderKind::Image, media_label(attrs)),
        "expand" | "nestedExpand" => {
            let title = attrs
                .and_then(|a| a.get("title"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("section");
            (PlaceholderKind::Expand, title.to_string())
        }
        "layoutSection" => (PlaceholderKind::Layout, format!("{} cols", content.len())),
        "blockCard" | "embedCard" => (PlaceholderKind::Embed, card_label(attrs)),
        "taskList" | "decisionList" => (
            PlaceholderKind::TaskList,
            format!("{} items", content.len()),
        ),
        other => (PlaceholderKind::EmbeddedNode, other.to_string()),
    }
}

fn media_label(attrs: Option<&Map<String, Value>>) -> String {
    attrs
        .and_then(|a| {
            a.get("alt")
                .or_else(|| a.get("__fileName"))
                .or_else(|| a.get("id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("media")
        .to_string()
}

fn card_label(attrs: Option<&Map<String, Value>>) -> String {
    let Some(attrs) = attrs else {
        return "card".to_string();
    };
    if let Some(name) = attrs
        .get("data")
        .and_then(Value::as_object)
        .and_then(|d| d.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return name.to_string();
    }
    if let Some(url) = attrs
        .get("url")
        .or_else(|| {
            attrs
                .get("data")
                .and_then(Value::as_object)
                .and_then(|d| d.get("url"))
        })
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return url
            .rsplit('/')
            .find(|seg| !seg.is_empty())
            .unwrap_or(url)
            .to_string();
    }
    "card".to_string()
}

fn max_backtick_run(text: &str) -> usize {
    let mut best = 0;
    let mut current = 0;
    for ch in text.chars() {
        if ch == '`' {
            current += 1;
            best = best.max(current);
        } else {
            current = 0;
        }
    }
    best
}

fn json_kind(val: &Value) -> &'static str {
    match val {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TopBlockKind {
    Paragraph,
    Heading,
    List,
    CodeBlock,
    BlockQuote,
    Rule,
    Other,
}

#[derive(Debug, Clone)]
struct ParsedTopBlock<'a> {
    kind: TopBlockKind,
    slice: &'a str,
}

fn parse_top_level_blocks(markdown: &str) -> Vec<ParsedTopBlock<'_>> {
    let options = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut blocks = Vec::new();
    let mut depth: usize = 0;
    let mut current_start: usize = 0;
    let mut current_kind = TopBlockKind::Other;

    for (ev, range) in Parser::new_ext(markdown, options).into_offset_iter() {
        match ev {
            Event::Start(tag) => {
                if depth == 0 {
                    current_start = range.start;
                    current_kind = match tag {
                        Tag::Paragraph => TopBlockKind::Paragraph,
                        Tag::Heading { .. } => TopBlockKind::Heading,
                        Tag::List(_) => TopBlockKind::List,
                        Tag::CodeBlock(_) => TopBlockKind::CodeBlock,
                        Tag::BlockQuote(_) => TopBlockKind::BlockQuote,
                        _ => TopBlockKind::Other,
                    };
                }
                depth += 1;
            }
            Event::End(_) => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    let end = range.end.min(markdown.len());
                    let start = current_start.min(end);
                    let slice = markdown[start..end].trim();
                    if !slice.is_empty() {
                        blocks.push(ParsedTopBlock {
                            kind: current_kind,
                            slice,
                        });
                    }
                }
            }
            Event::Rule if depth == 0 => {
                let end = range.end.min(markdown.len());
                let start = range.start.min(end);
                let slice = markdown[start..end].trim();
                if !slice.is_empty() {
                    blocks.push(ParsedTopBlock {
                        kind: TopBlockKind::Rule,
                        slice,
                    });
                }
            }
            Event::Html(_) if depth == 0 => {
                let end = range.end.min(markdown.len());
                let start = range.start.min(end);
                let slice = markdown[start..end].trim();
                if !slice.is_empty() {
                    blocks.push(ParsedTopBlock {
                        kind: TopBlockKind::Other,
                        slice,
                    });
                }
            }
            _ => {}
        }
    }

    blocks
}

fn find_present_placeholder_ids(
    markdown: &str,
    placeholders: &BTreeMap<usize, PlaceholderEntry>,
) -> BTreeSet<usize> {
    let mut present = BTreeSet::new();
    if placeholders.is_empty() {
        return present;
    }

    let options = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let events = coalesce_events(Parser::new_ext(markdown, options).collect());
    let mut in_code_block = false;

    for ev in &events {
        match ev {
            Event::Start(Tag::CodeBlock(_)) => in_code_block = true,
            Event::End(TagEnd::CodeBlock) => in_code_block = false,
            Event::Text(text) if !in_code_block => {
                for (&id, entry) in placeholders {
                    if !present.contains(&id) && text.contains(&entry.token) {
                        present.insert(id);
                    }
                }
            }
            _ => {}
        }
    }
    present
}

fn coalesce_events<'a>(raw: Vec<Event<'a>>) -> Vec<Event<'a>> {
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

/// Compiles a single Markdown slice into one or more ADF JSON block values, restoring any
/// unclaimed registered placeholders verbatim and leaving look-alikes as literal text.
fn compile_markdown_with_placeholders(
    markdown: &str,
    placeholders: &BTreeMap<usize, PlaceholderEntry>,
    restored: &mut BTreeSet<usize>,
) -> Vec<Value> {
    let options = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let events = coalesce_events(Parser::new_ext(markdown, options).collect());

    let mut builder = AdfPlaceholderBuilder::new(placeholders, restored);
    let mut idx = 0_usize;

    while idx < events.len() {
        match &events[idx] {
            Event::Text(text) => {
                if builder.in_code_block() {
                    builder.push_code_text(text);
                    idx += 1;
                    continue;
                }
                if let Some((prefix, id, next_idx, display)) =
                    try_consume_mention(&events, idx, text)
                {
                    if !prefix.is_empty() {
                        builder.push_text_with_placeholders(prefix);
                    }
                    builder.push_mention(id, display);
                    idx = next_idx;
                    continue;
                }
                builder.push_text_with_placeholders(text);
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
                    builder.push_plain_text(" ");
                }
                idx += 1;
            }
            Event::HardBreak => {
                if builder.in_code_block() {
                    builder.push_code_text("\n");
                } else {
                    builder.push_raw_inline(json!({ "type": "hardBreak" }));
                }
                idx += 1;
            }
            Event::Rule => {
                builder.push_block(json!({ "type": "rule" }));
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
                    builder.push_plain_text(raw);
                }
                idx += 1;
            }
            Event::FootnoteReference(name) => {
                builder.push_plain_text(&format!("[^{name}]"));
                idx += 1;
            }
            Event::InlineMath(math) | Event::DisplayMath(math) => {
                builder.push_inline_code(math);
                idx += 1;
            }
        }
    }

    builder.finish()
}

fn try_consume_mention<'a>(
    events: &[Event<'_>],
    idx: usize,
    text: &'a str,
) -> Option<(&'a str, String, usize, String)> {
    let before_at = text.strip_suffix('@')?;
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

enum AdfContainer {
    Document(Vec<Value>),
    Paragraph {
        inlines: Vec<Value>,
        emitted_split_block: bool,
    },
    Heading {
        level: u8,
        inlines: Vec<Value>,
    },
    BlockQuote(Vec<Value>),
    List {
        ordered: bool,
        start: u32,
        items: Vec<Value>,
    },
    ListItem {
        blocks: Vec<Value>,
        tight_inlines: Vec<Value>,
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
    has_code: bool,
}

struct ActiveImage {
    dest_url: String,
    alt: String,
}

struct AdfPlaceholderBuilder<'a> {
    placeholders: &'a BTreeMap<usize, PlaceholderEntry>,
    restored: &'a mut BTreeSet<usize>,
    containers: Vec<AdfContainer>,
    marks: TextMarks,
    strong_depth: usize,
    em_depth: usize,
    strike_depth: usize,
    active_link: Option<ActiveLink>,
    active_image: Option<ActiveImage>,
}

impl<'a> AdfPlaceholderBuilder<'a> {
    fn new(
        placeholders: &'a BTreeMap<usize, PlaceholderEntry>,
        restored: &'a mut BTreeSet<usize>,
    ) -> Self {
        Self {
            placeholders,
            restored,
            containers: vec![AdfContainer::Document(Vec::new())],
            marks: TextMarks::default(),
            strong_depth: 0,
            em_depth: 0,
            strike_depth: 0,
            active_link: None,
            active_image: None,
        }
    }

    fn in_code_block(&self) -> bool {
        matches!(self.containers.last(), Some(AdfContainer::CodeBlock { .. }))
    }

    fn sync_marks(&mut self) {
        self.marks.strong = self.strong_depth > 0;
        self.marks.em = self.em_depth > 0;
        self.marks.strike = self.strike_depth > 0;
    }

    fn push_code_text(&mut self, text: &str) {
        if let Some(AdfContainer::CodeBlock { text: buf, .. }) = self.containers.last_mut() {
            buf.push_str(text);
        }
    }

    fn push_text_with_placeholders(&mut self, mut text: &str) {
        if text.is_empty() {
            return;
        }
        if self.active_image.is_some() || self.active_link.is_some() || self.placeholders.is_empty()
        {
            self.push_plain_text(text);
            return;
        }

        while !text.is_empty() {
            let next_match = self
                .placeholders
                .values()
                .filter(|entry| !self.restored.contains(&entry.id))
                .filter_map(|entry| text.find(&entry.token).map(|pos| (pos, entry)))
                .min_by_key(|(pos, entry)| (*pos, entry.id));

            let Some((pos, entry)) = next_match else {
                self.push_plain_text(text);
                break;
            };

            let before = &text[..pos];
            let after = &text[pos + entry.token.len()..];
            let entry_id = entry.id;
            let entry_scope = entry.scope;
            let entry_json = entry.original_json.clone();

            self.restored.insert(entry_id);

            match entry_scope {
                PlaceholderScope::Inline => {
                    if !before.is_empty() {
                        self.push_plain_text(before);
                    }
                    self.push_raw_inline(entry_json);
                    text = after;
                }
                PlaceholderScope::Block => {
                    let clean_before = before.strip_suffix(' ').unwrap_or(before);
                    if !clean_before.is_empty() {
                        self.push_plain_text(clean_before);
                    }
                    self.emit_split_block(entry_json);
                    text = after.strip_prefix(' ').unwrap_or(after);
                }
            }
        }
    }

    fn emit_split_block(&mut self, block_json: Value) {
        if let Some(AdfContainer::Paragraph {
            inlines,
            emitted_split_block: _,
        }) = self.containers.pop()
        {
            if has_non_whitespace_adf_inlines(&inlines) {
                self.push_block(json!({
                    "type": "paragraph",
                    "content": inlines,
                }));
            }
            self.push_block(block_json);
            self.containers.push(AdfContainer::Paragraph {
                inlines: Vec::new(),
                emitted_split_block: true,
            });
        } else {
            self.push_block(block_json);
        }
    }

    fn push_plain_text(&mut self, text: &str) {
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
        let marks = marks_to_adf(&self.marks, None);
        self.push_raw_inline(adf_text_node(text, marks));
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
            link.has_code = true;
            return;
        }
        let mut marks = self.marks.clone();
        marks.code = true;
        let adf_marks = marks_to_adf(&marks, None);
        self.push_raw_inline(adf_text_node(code, adf_marks));
    }

    fn push_mention(&mut self, id: String, display: String) {
        let clean = display.trim_start_matches('@');
        self.push_raw_inline(json!({
            "type": "mention",
            "attrs": {
                "id": id,
                "text": format!("@{clean}"),
            }
        }));
    }

    fn push_raw_inline(&mut self, inline: Value) {
        match self.containers.last_mut() {
            Some(AdfContainer::Paragraph { inlines, .. })
            | Some(AdfContainer::Heading { inlines, .. })
            | Some(AdfContainer::ListItem {
                tight_inlines: inlines,
                ..
            }) => {
                push_merged_adf_inline(inlines, inline);
            }
            Some(AdfContainer::Document(blocks)) | Some(AdfContainer::BlockQuote(blocks)) => {
                blocks.push(json!({
                    "type": "paragraph",
                    "content": [inline],
                }));
            }
            Some(AdfContainer::List { items, .. }) => {
                items.push(json!({
                    "type": "listItem",
                    "content": [{
                        "type": "paragraph",
                        "content": [inline],
                    }],
                }));
            }
            Some(AdfContainer::CodeBlock { text, .. }) => {
                if let Some(s) = inline.get("text").and_then(Value::as_str) {
                    text.push_str(s);
                }
            }
            None => {}
        }
    }

    fn set_current_item_checked(&mut self, checked: bool) {
        for container in self.containers.iter_mut().rev() {
            if let AdfContainer::ListItem { checked: slot, .. } = container {
                *slot = Some(checked);
                break;
            }
        }
    }

    fn flush_tight_inlines_if_in_list_item(&mut self) {
        if let Some(AdfContainer::ListItem {
            blocks,
            tight_inlines,
            ..
        }) = self.containers.last_mut()
            && !tight_inlines.is_empty()
        {
            let inlines = std::mem::take(tight_inlines);
            blocks.push(json!({
                "type": "paragraph",
                "content": inlines,
            }));
        }
    }

    fn push_block(&mut self, block: Value) {
        self.flush_tight_inlines_if_in_list_item();
        match self.containers.last_mut() {
            Some(AdfContainer::Document(blocks))
            | Some(AdfContainer::BlockQuote(blocks))
            | Some(AdfContainer::ListItem { blocks, .. }) => blocks.push(block),
            Some(AdfContainer::List { items, .. }) => {
                items.push(json!({
                    "type": "listItem",
                    "content": [block],
                }));
            }
            _ => {
                if let Some(AdfContainer::Document(blocks)) = self.containers.first_mut() {
                    blocks.push(block);
                }
            }
        }
    }

    fn start_tag(&mut self, tag: &Tag<'_>) {
        match tag {
            Tag::Paragraph => {
                self.flush_tight_inlines_if_in_list_item();
                self.containers.push(AdfContainer::Paragraph {
                    inlines: Vec::new(),
                    emitted_split_block: false,
                });
            }
            Tag::Heading { level, .. } => {
                self.flush_tight_inlines_if_in_list_item();
                self.containers.push(AdfContainer::Heading {
                    level: heading_level_u8(*level),
                    inlines: Vec::new(),
                });
            }
            Tag::BlockQuote(_) => {
                self.flush_tight_inlines_if_in_list_item();
                self.containers.push(AdfContainer::BlockQuote(Vec::new()));
            }
            Tag::List(first_number) => {
                self.flush_tight_inlines_if_in_list_item();
                let (ordered, start) = match first_number {
                    Some(n) => (true, (*n).clamp(1, u64::from(u32::MAX)) as u32),
                    None => (false, 1),
                };
                self.containers.push(AdfContainer::List {
                    ordered,
                    start,
                    items: Vec::new(),
                });
            }
            Tag::Item => {
                self.containers.push(AdfContainer::ListItem {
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
                self.containers.push(AdfContainer::CodeBlock {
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
                    has_code: false,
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
                if let Some(AdfContainer::Paragraph {
                    inlines,
                    emitted_split_block,
                }) = self.containers.pop()
                    && (!emitted_split_block || has_non_whitespace_adf_inlines(&inlines))
                {
                    self.push_block(json!({
                        "type": "paragraph",
                        "content": inlines,
                    }));
                }
            }
            TagEnd::Heading(_) => {
                if let Some(AdfContainer::Heading { level, inlines }) = self.containers.pop() {
                    self.push_block(json!({
                        "type": "heading",
                        "attrs": { "level": level.clamp(1, 6) },
                        "content": inlines,
                    }));
                }
            }
            TagEnd::BlockQuote(_) => {
                if let Some(AdfContainer::BlockQuote(mut blocks)) = self.containers.pop() {
                    if blocks.is_empty() {
                        blocks.push(json!({ "type": "paragraph", "content": [] }));
                    }
                    self.push_block(json!({
                        "type": "blockquote",
                        "content": blocks,
                    }));
                }
            }
            TagEnd::List(_) => {
                if let Some(AdfContainer::List {
                    ordered,
                    start,
                    items,
                }) = self.containers.pop()
                {
                    let list_val = if ordered {
                        let mut obj = Map::new();
                        obj.insert("type".to_string(), Value::String("orderedList".to_string()));
                        if start != 1 {
                            obj.insert("attrs".to_string(), json!({ "order": start }));
                        }
                        obj.insert("content".to_string(), Value::Array(items));
                        Value::Object(obj)
                    } else {
                        json!({
                            "type": "bulletList",
                            "content": items,
                        })
                    };
                    self.push_block(list_val);
                }
            }
            TagEnd::Item => {
                if let Some(AdfContainer::ListItem {
                    mut blocks,
                    tight_inlines,
                    checked,
                }) = self.containers.pop()
                {
                    if !tight_inlines.is_empty() {
                        blocks.push(json!({
                            "type": "paragraph",
                            "content": tight_inlines,
                        }));
                    }
                    if let Some(done) = checked {
                        let prefix = if done { "[x] " } else { "[ ] " };
                        if let Some(first_para) = blocks.first_mut().and_then(Value::as_object_mut)
                            && first_para.get("type").and_then(Value::as_str) == Some("paragraph")
                            && let Some(arr) =
                                first_para.get_mut("content").and_then(Value::as_array_mut)
                        {
                            arr.insert(0, json!({ "type": "text", "text": prefix }));
                        } else {
                            blocks.insert(
                                0,
                                json!({
                                    "type": "paragraph",
                                    "content": [{ "type": "text", "text": prefix.trim_end() }],
                                }),
                            );
                        }
                    }
                    if blocks.is_empty() {
                        blocks.push(json!({ "type": "paragraph", "content": [] }));
                    }
                    if let Some(AdfContainer::List { items, .. }) = self.containers.last_mut() {
                        items.push(json!({
                            "type": "listItem",
                            "content": blocks,
                        }));
                    }
                }
            }
            TagEnd::CodeBlock => {
                if let Some(AdfContainer::CodeBlock { lang, mut text }) = self.containers.pop() {
                    if text.ends_with('\n') {
                        text.pop();
                        if text.ends_with('\r') {
                            text.pop();
                        }
                    }
                    let mut obj = Map::new();
                    obj.insert("type".to_string(), Value::String("codeBlock".to_string()));
                    if let Some(l) = lang.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                        obj.insert("attrs".to_string(), json!({ "language": l }));
                    }
                    let content = if text.is_empty() {
                        Vec::new()
                    } else {
                        vec![json!({ "type": "text", "text": text })]
                    };
                    obj.insert("content".to_string(), Value::Array(content));
                    self.push_block(Value::Object(obj));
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
                if let Some(mut link) = self.active_link.take() {
                    let label = if link.text.is_empty() {
                        link.url.clone()
                    } else {
                        link.text
                    };
                    if link.has_code {
                        link.marks.code = true;
                    }
                    let adf_marks = marks_to_adf(&link.marks, Some(&link.url));
                    self.push_raw_inline(adf_text_node(&label, adf_marks));
                }
            }
            TagEnd::Image => {
                if let Some(image) = self.active_image.take() {
                    let filename = image.dest_url.trim().to_string();
                    let alt_clean = image.alt.trim().to_string();
                    let effective = if filename.is_empty() {
                        if alt_clean.is_empty() {
                            "image.png".to_string()
                        } else {
                            alt_clean.clone()
                        }
                    } else {
                        filename
                    };
                    let block = if effective.starts_with("http://")
                        || effective.starts_with("https://")
                    {
                        let label = if alt_clean.is_empty() {
                            effective.as_str()
                        } else {
                            alt_clean.as_str()
                        };
                        json!({
                            "type": "paragraph",
                            "content": [{
                                "type": "text",
                                "text": label,
                                "marks": [{ "type": "link", "attrs": { "href": effective } }]
                            }]
                        })
                    } else {
                        let mut content = vec![
                            json!({ "type": "text", "text": "[Attachment: " }),
                            json!({
                                "type": "text",
                                "text": effective,
                                "marks": [{ "type": "code" }]
                            }),
                        ];
                        if !alt_clean.is_empty() && !alt_clean.eq_ignore_ascii_case(&effective) {
                            content.push(
                                json!({ "type": "text", "text": format!(" — {alt_clean}]") }),
                            );
                        } else {
                            content.push(json!({ "type": "text", "text": "]" }));
                        }
                        json!({
                            "type": "paragraph",
                            "content": content,
                        })
                    };
                    self.emit_split_block(block);
                }
            }
            _ => {}
        }
    }

    fn finish(mut self) -> Vec<Value> {
        while self.containers.len() > 1 {
            match self.containers.pop() {
                Some(AdfContainer::Paragraph {
                    inlines,
                    emitted_split_block,
                }) => {
                    if !emitted_split_block || has_non_whitespace_adf_inlines(&inlines) {
                        self.push_block(json!({
                            "type": "paragraph",
                            "content": inlines,
                        }));
                    }
                }
                Some(AdfContainer::Heading { level, inlines }) => {
                    self.push_block(json!({
                        "type": "heading",
                        "attrs": { "level": level.clamp(1, 6) },
                        "content": inlines,
                    }));
                }
                Some(AdfContainer::BlockQuote(blocks)) => {
                    self.push_block(json!({
                        "type": "blockquote",
                        "content": blocks,
                    }));
                }
                Some(AdfContainer::List {
                    ordered,
                    start,
                    items,
                }) => {
                    let list_val = if ordered {
                        let mut obj = Map::new();
                        obj.insert("type".to_string(), Value::String("orderedList".to_string()));
                        if start != 1 {
                            obj.insert("attrs".to_string(), json!({ "order": start }));
                        }
                        obj.insert("content".to_string(), Value::Array(items));
                        Value::Object(obj)
                    } else {
                        json!({
                            "type": "bulletList",
                            "content": items,
                        })
                    };
                    self.push_block(list_val);
                }
                Some(AdfContainer::ListItem {
                    mut blocks,
                    tight_inlines,
                    ..
                }) => {
                    if !tight_inlines.is_empty() {
                        blocks.push(json!({
                            "type": "paragraph",
                            "content": tight_inlines,
                        }));
                    }
                    if let Some(AdfContainer::List { items, .. }) = self.containers.last_mut() {
                        items.push(json!({
                            "type": "listItem",
                            "content": blocks,
                        }));
                    }
                }
                Some(AdfContainer::CodeBlock { lang, text }) => {
                    let mut obj = Map::new();
                    obj.insert("type".to_string(), Value::String("codeBlock".to_string()));
                    if let Some(l) = lang {
                        obj.insert("attrs".to_string(), json!({ "language": l }));
                    }
                    let content = if text.is_empty() {
                        Vec::new()
                    } else {
                        vec![json!({ "type": "text", "text": text })]
                    };
                    obj.insert("content".to_string(), Value::Array(content));
                    self.push_block(Value::Object(obj));
                }
                Some(AdfContainer::Document(blocks)) => return blocks,
                None => break,
            }
        }
        match self.containers.pop() {
            Some(AdfContainer::Document(blocks)) => blocks,
            _ => Vec::new(),
        }
    }
}

fn has_non_whitespace_adf_inlines(inlines: &[Value]) -> bool {
    inlines.iter().any(|val| {
        if val.get("type").and_then(Value::as_str) == Some("text") {
            val.get("text")
                .and_then(Value::as_str)
                .is_some_and(|t| !t.trim().is_empty())
        } else {
            true
        }
    })
}

fn push_merged_adf_inline(inlines: &mut Vec<Value>, next: Value) {
    if next.get("type").and_then(Value::as_str) == Some("text")
        && let Some(prev) = inlines.last_mut()
        && prev.get("type").and_then(Value::as_str) == Some("text")
        && prev.get("marks") == next.get("marks")
        && let (Some(prev_text), Some(next_text)) = (
            prev.get("text").and_then(Value::as_str),
            next.get("text").and_then(Value::as_str),
        )
    {
        let mut combined = String::with_capacity(prev_text.len() + next_text.len());
        combined.push_str(prev_text);
        combined.push_str(next_text);
        if let Some(obj) = prev.as_object_mut() {
            obj.insert("text".to_string(), Value::String(combined));
            return;
        }
    }
    inlines.push(next);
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
    out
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

#[cfg(test)]
mod tests {
    use super::*;

    const CLOUD_ISSUE_JSON: &str = include_str!("../../tests/fixtures/cloud/issue_detail.json");
    const DC_ISSUE_JSON: &str = include_str!("../../tests/fixtures/dc/issue_detail.json");

    fn cloud_description_fixture() -> Value {
        let root: Value = serde_json::from_str(CLOUD_ISSUE_JSON).expect("cloud fixture");
        root["fields"]["description"].clone()
    }

    fn dc_description_fixture() -> Value {
        let root: Value = serde_json::from_str(DC_ISSUE_JSON).expect("dc fixture");
        root["fields"]["description"].clone()
    }

    #[test]
    fn cloud_fixture_unchanged_produces_no_put_and_append_preserves_every_other_node() {
        let orig = cloud_description_fixture();
        let orig_blocks = orig["content"].as_array().expect("orig content").clone();
        let session = RichTextEditSession::from_raw(orig.clone(), DeploymentType::Cloud)
            .expect("session builds");

        // Unchanged -> SavePlan::Unchanged (no PUT).
        assert_eq!(
            session
                .prepare_save(session.initial_text(), true)
                .expect("prepare"),
            SavePlan::Unchanged
        );

        // Append a new paragraph with one word at the end -> every original block is byte-for-byte equal!
        let edited = format!("{}\n\nZZZ", session.initial_text());
        let saved = match session.prepare_save(&edited, true).expect("save") {
            SavePlan::Ready(val) => val,
            other => panic!("expected Ready, got {other:?}"),
        };
        let saved_blocks = saved["content"].as_array().expect("saved content");
        assert_eq!(saved_blocks.len(), orig_blocks.len() + 1);
        for (idx, orig_block) in orig_blocks.iter().enumerate() {
            assert_eq!(
                &saved_blocks[idx], orig_block,
                "original block {idx} must be byte-for-byte equal"
            );
        }
        assert_eq!(
            saved_blocks.last().unwrap(),
            &json!({
                "type": "paragraph",
                "content": [{ "type": "text", "text": "ZZZ" }]
            })
        );

        // Appending " ZZZ" directly on the last line after the customEmbeddedDiagram placeholder
        // also preserves customEmbeddedDiagram verbatim and emits ZZZ in a new paragraph.
        let edited_inline = format!("{} ZZZ", session.initial_text());
        let saved_inline = match session.prepare_save(&edited_inline, true).expect("save") {
            SavePlan::Ready(val) => val,
            other => panic!("expected Ready, got {other:?}"),
        };
        let saved_inline_blocks = saved_inline["content"].as_array().expect("content");
        assert_eq!(saved_inline_blocks.len(), orig_blocks.len() + 1);
        for (idx, orig_block) in orig_blocks.iter().enumerate() {
            assert_eq!(&saved_inline_blocks[idx], orig_block);
        }
        assert_eq!(
            saved_inline_blocks.last().unwrap(),
            &json!({
                "type": "paragraph",
                "content": [{ "type": "text", "text": "ZZZ" }]
            })
        );
    }

    #[test]
    fn cloud_fixture_edit_next_to_emoji_date_status_and_mention_preserves_all_nodes() {
        let orig = cloud_description_fixture();
        let orig_blocks = orig["content"].as_array().expect("orig content");
        let session = RichTextEditSession::from_raw(orig.clone(), DeploymentType::Cloud)
            .expect("session builds");

        let edited = session
            .initial_text()
            .replace("Root Cause & Repro ", "Root Cause & Repro (Updated) ")
            .replace("Target milestone: ", "Target Q4 milestone: ")
            .replace(" — cc ", " — please verify ");

        let saved = match session.prepare_save(&edited, true).expect("save") {
            SavePlan::Ready(val) => val,
            other => panic!("expected Ready, got {other:?}"),
        };
        let saved_blocks = saved["content"].as_array().expect("saved content");
        assert_eq!(saved_blocks.len(), orig_blocks.len());

        // Heading emoji preserved verbatim.
        assert_eq!(saved_blocks[0]["content"][1], orig_blocks[0]["content"][1]);
        assert_eq!(
            saved_blocks[0]["content"][0]["text"],
            "Root Cause & Repro (Updated) "
        );

        // Date and status in paragraph 1 preserved verbatim.
        assert_eq!(saved_blocks[1]["content"][5], orig_blocks[1]["content"][5]);
        assert_eq!(saved_blocks[1]["content"][7], orig_blocks[1]["content"][7]);

        // Mentions in bulletList preserved verbatim.
        let list_para = &saved_blocks[2]["content"][1]["content"][0]["content"];
        assert!(list_para.as_array().unwrap().iter().any(|n| {
            n == &json!({ "type": "mention", "attrs": { "id": "5b10a2844c20165700ede21g", "text": "@alice" } })
        }));
        assert!(list_para.as_array().unwrap().iter().any(|n| {
            n == &json!({ "type": "mention", "attrs": { "id": "5b10ac8d82e05b22cc7d4ef9", "text": "@lan" } })
        }));

        // All untouched blocks (codeBlock, table, panel, blockquote, rule, mediaSingle, customEmbeddedDiagram) byte-for-byte equal!
        for idx in 3..orig_blocks.len() {
            assert_eq!(saved_blocks[idx], orig_blocks[idx]);
        }
    }

    #[test]
    fn moving_deleting_and_typing_lookalike_placeholders() {
        let orig = cloud_description_fixture();
        let orig_blocks = orig["content"].as_array().expect("orig content");
        let session = RichTextEditSession::from_raw(orig.clone(), DeploymentType::Cloud)
            .expect("session builds");

        let table_entry = session
            .placeholders()
            .into_iter()
            .find(|p| p.kind == PlaceholderKind::Table)
            .expect("table placeholder")
            .clone();
        let image_entry = session
            .placeholders()
            .into_iter()
            .find(|p| p.kind == PlaceholderKind::Image)
            .expect("image placeholder")
            .clone();

        // 1. Move table placeholder to the very top of the document.
        let without_table = session
            .initial_text()
            .replace(&format!("\n\n{}", table_entry.token), "");
        let moved = format!("{}\n\n{without_table}", table_entry.token);
        let saved_moved = match session.prepare_save(&moved, true).expect("moved save") {
            SavePlan::Ready(val) => val,
            other => panic!("expected Ready, got {other:?}"),
        };
        assert_eq!(saved_moved["content"][0], orig_blocks[4]);

        // 2. Delete table and image placeholders -> asks for confirmation naming removed items.
        let deleted_text = session
            .initial_text()
            .replace(&format!("\n\n{}", table_entry.token), "")
            .replace(&format!("\n\n{}", image_entry.token), "");
        match session
            .prepare_save(&deleted_text, true)
            .expect("delete confirm")
        {
            SavePlan::NeedsDeleteConfirmation {
                summary,
                deleted_count,
                payload,
            } => {
                assert_eq!(deleted_count, 2);
                assert_eq!(summary, "removes 1 table, 1 image");
                assert_eq!(
                    payload["content"].as_array().unwrap().len(),
                    orig_blocks.len() - 2
                );
            }
            other => panic!("expected NeedsDeleteConfirmation, got {other:?}"),
        }

        // 3. User-typed token look-alikes (fake ID or duplicate of existing token) stay as literal text!
        let lookalike = format!(
            "{}\n\nLookalike {{{{table#99: 2x2}}}} and duplicate {}",
            session.initial_text(),
            table_entry.token
        );
        let saved_lookalike = match session
            .prepare_save(&lookalike, true)
            .expect("lookalike save")
        {
            SavePlan::Ready(val) => val,
            other => panic!("expected Ready, got {other:?}"),
        };
        let last_block = saved_lookalike["content"]
            .as_array()
            .unwrap()
            .last()
            .unwrap();
        let expected_literal = format!(
            "Lookalike {{{{table#99: 2x2}}}} and duplicate {}",
            table_entry.token
        );
        assert_eq!(
            last_block,
            &json!({
                "type": "paragraph",
                "content": [{ "type": "text", "text": expected_literal }]
            })
        );
    }

    #[test]
    fn dc_fixture_edits_raw_wiki_without_conversion() {
        let orig = dc_description_fixture();
        let session = RichTextEditSession::from_raw(orig.clone(), DeploymentType::DataCenter)
            .expect("dc session");
        assert!(session.is_raw_wiki());
        assert_eq!(session.initial_text(), orig.as_str().unwrap());
        assert_eq!(
            session
                .prepare_save(session.initial_text(), true)
                .expect("unchanged"),
            SavePlan::Unchanged
        );

        let edited = format!("{}\n\nAppended note.", session.initial_text());
        match session.prepare_save(&edited, true).expect("save") {
            SavePlan::Ready(Value::String(s)) => {
                assert_eq!(s, edited);
                assert!(s.contains("{chart}Latency histogram p99=420ms{chart}"));
                assert!(s.contains("!queue-timeline.png|width=1024,height=512!"));
            }
            other => panic!("expected Ready(String), got {other:?}"),
        }
    }

    #[test]
    fn unsupported_root_refuses_to_open_or_save_lossily() {
        let bad = json!({ "type": "notADoc", "content": [] });
        assert!(matches!(
            RichTextEditSession::from_raw(bad, DeploymentType::Cloud),
            Err(DocError::UnsupportedDocument(_))
        ));

        let bad_dc = json!({ "unexpected": 123 });
        assert!(matches!(
            RichTextEditSession::from_raw(bad_dc, DeploymentType::DataCenter),
            Err(DocError::UnsupportedDocument(_))
        ));
    }

    #[test]
    fn randomized_adf_documents_never_lose_a_node_on_unchanged_or_append() {
        // Deterministic LCG PRNG for reproducible fuzz-style coverage.
        let mut seed: u64 = 0x5EED_F1C2_1234_ABCD;
        let mut next_u64 = || -> u64 {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            seed
        };

        for case in 0..120 {
            let block_count = (next_u64() % 10) as usize + 1;
            let mut content = Vec::with_capacity(block_count);
            for b in 0..block_count {
                let kind = next_u64() % 14;
                let block = match kind {
                    0 => json!({
                        "type": "paragraph",
                        "content": [{ "type": "text", "text": format!("Paragraph {case}-{b} Tiếng Việt 日本語 🚀") }]
                    }),
                    1 => json!({ "type": "paragraph", "content": [] }),
                    2 => json!({
                        "type": "paragraph",
                        "content": [
                            { "type": "text", "text": "Prefix " },
                            { "type": "status", "attrs": { "text": "WIP", "color": "blue", "localId": format!("s-{b}") } },
                            { "type": "text", "text": " " },
                            { "type": "date", "attrs": { "timestamp": "1766016000000" } },
                            { "type": "text", "text": " " },
                            { "type": "emoji", "attrs": { "shortName": ":fire:", "text": "🔥" } }
                        ]
                    }),
                    3 => json!({
                        "type": "heading",
                        "attrs": { "level": (next_u64() % 6) + 1, "localId": format!("h-{b}") },
                        "content": [{ "type": "text", "text": format!("Heading {b}") }]
                    }),
                    4 => json!({
                        "type": "bulletList",
                        "content": [{
                            "type": "listItem",
                            "content": [{
                                "type": "paragraph",
                                "content": [{ "type": "text", "text": format!("Item {b}") }]
                            }]
                        }]
                    }),
                    5 => json!({
                        "type": "table",
                        "attrs": { "isNumberColumnEnabled": false, "layout": "default" },
                        "content": [{
                            "type": "tableRow",
                            "content": [{
                                "type": "tableCell",
                                "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Cell" }] }]
                            }]
                        }]
                    }),
                    6 => json!({
                        "type": "panel",
                        "attrs": { "panelType": "note" },
                        "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Note" }] }]
                    }),
                    7 => json!({
                        "type": "mediaSingle",
                        "attrs": { "layout": "center" },
                        "content": [{ "type": "media", "attrs": { "id": format!("uuid-{b}"), "type": "file", "alt": format!("img_{b}.png") } }]
                    }),
                    8 => json!({
                        "type": "expand",
                        "attrs": { "title": "More info" },
                        "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Hidden" }] }]
                    }),
                    9 => json!({
                        "type": "customUnknownBlock",
                        "attrs": { "widget": b, "opaque": [1, 2, 3] },
                        "content": [{ "type": "text", "text": "Opaque widget" }]
                    }),
                    10 => json!({
                        "type": "paragraph",
                        "content": [{
                            "type": "text",
                            "text": "Colored & underlined",
                            "marks": [
                                { "type": "underline" },
                                { "type": "textColor", "attrs": { "color": "#ff5630" } }
                            ]
                        }]
                    }),
                    11 => json!({
                        "type": "paragraph",
                        "content": [{ "type": "text", "text": "# Looks like heading or {{table#1: fake}}" }]
                    }),
                    12 => json!({
                        "type": "codeBlock",
                        "attrs": { "language": "rust" },
                        "content": [{ "type": "text", "text": "let x = ```nested```;" }]
                    }),
                    _ => json!({
                        "type": "layoutSection",
                        "content": [{
                            "type": "layoutColumn",
                            "attrs": { "width": 50 },
                            "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Col" }] }]
                        }]
                    }),
                };
                content.push(block);
            }

            let doc = json!({
                "type": "doc",
                "version": 1,
                "content": content,
            });
            let orig_blocks = doc["content"].as_array().unwrap().clone();
            let session = RichTextEditSession::from_raw(doc, DeploymentType::Cloud)
                .expect("valid randomized ADF doc");

            // Unchanged -> Unchanged.
            assert_eq!(
                session.prepare_save(session.initial_text(), true).unwrap(),
                SavePlan::Unchanged,
                "case {case}: unchanged must not save"
            );

            // Append-only -> every original block preserved byte-for-byte!
            let appended = format!("{}\n\nAppended tail {case}", session.initial_text());
            let saved = match session.prepare_save(&appended, true).unwrap() {
                SavePlan::Ready(val) => val,
                other => panic!("case {case}: expected Ready, got {other:?}"),
            };
            let saved_blocks = saved["content"].as_array().unwrap();
            assert_eq!(
                saved_blocks.len(),
                orig_blocks.len() + 1,
                "case {case}: block count mismatch"
            );
            for (idx, orig_block) in orig_blocks.iter().enumerate() {
                assert_eq!(
                    &saved_blocks[idx], orig_block,
                    "case {case}, block {idx}: node was altered or lost"
                );
            }
        }
    }
}
