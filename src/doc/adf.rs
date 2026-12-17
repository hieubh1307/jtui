//! Atlassian Document Format (ADF JSON) parser producing backend-neutral [`Doc`] trees.

use serde_json::Value;

use crate::domain::{BlockNode, Doc, Inline, ListItem, PanelKind, TableCell, TableRow, TextMarks};

/// Maximum recursion depth to protect against hostile or cyclic-like deeply nested JSON.
const MAX_DEPTH: usize = 64;

/// Parses an ADF JSON [`Value`] into a backend-neutral [`Doc`].
///
/// Never panics on malformed, truncated, or arbitrary JSON values. Unknown node types
/// degrade gracefully to [`BlockNode::Unsupported`] while preserving child plain text.
#[must_use]
pub fn parse_adf(value: &Value) -> Doc {
    match value {
        Value::Null => Doc::default(),
        Value::String(text) => parse_plain_string(text),
        Value::Array(items) => {
            let mut blocks = Vec::new();
            for item in items {
                parse_block_into(item, 0, &mut blocks);
            }
            Doc::new(blocks)
        }
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some("doc") {
                let mut blocks = Vec::new();
                if let Some(content) = map.get("content").and_then(Value::as_array) {
                    for child in content {
                        parse_block_into(child, 1, &mut blocks);
                    }
                }
                Doc::new(blocks)
            } else {
                let mut blocks = Vec::new();
                parse_block_into(value, 0, &mut blocks);
                Doc::new(blocks)
            }
        }
        other => Doc::new(vec![BlockNode::Unsupported {
            name: json_kind_name(other).to_string(),
            text: scalar_to_text(other),
        }]),
    }
}

fn parse_plain_string(text: &str) -> Doc {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Doc::default();
    }
    let blocks = trimmed
        .split("\n\n")
        .filter_map(|para| {
            let cleaned = para.trim();
            if cleaned.is_empty() {
                None
            } else {
                let mut inlines = Vec::new();
                for (idx, line) in cleaned.lines().enumerate() {
                    if idx > 0 {
                        inlines.push(Inline::HardBreak);
                    }
                    inlines.push(Inline::plain(line));
                }
                Some(BlockNode::Paragraph(inlines))
            }
        })
        .collect();
    Doc::new(blocks)
}

fn parse_block_into(node: &Value, depth: usize, out: &mut Vec<BlockNode>) {
    if depth >= MAX_DEPTH {
        let text = extract_plain_text(node, 0);
        if !text.is_empty() {
            out.push(BlockNode::Paragraph(vec![Inline::plain(text)]));
        }
        return;
    }

    let Some(obj) = node.as_object() else {
        if !node.is_null() {
            let text = scalar_to_text(node);
            if !text.is_empty() {
                out.push(BlockNode::Unsupported {
                    name: json_kind_name(node).to_string(),
                    text,
                });
            }
        }
        return;
    };

    let node_type = obj.get("type").and_then(Value::as_str).unwrap_or("unknown");
    let attrs = obj.get("attrs").and_then(Value::as_object);
    let content = obj
        .get("content")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    match node_type {
        "doc" => {
            for child in content {
                parse_block_into(child, depth + 1, out);
            }
        }
        "paragraph" => {
            let inlines = parse_inlines(content, depth + 1);
            out.push(BlockNode::Paragraph(inlines));
        }
        "heading" => {
            let level = attrs
                .and_then(|a| a.get("level"))
                .and_then(value_as_u32)
                .map_or(1, |n| n.clamp(1, 6) as u8);
            let inlines = parse_inlines(content, depth + 1);
            out.push(BlockNode::Heading {
                level,
                content: inlines,
            });
        }
        "bulletList" => {
            let items = parse_list_items(content, depth + 1, false);
            out.push(BlockNode::List {
                ordered: false,
                start: 1,
                items,
            });
        }
        "orderedList" => {
            let start = attrs
                .and_then(|a| a.get("order"))
                .and_then(value_as_u32)
                .unwrap_or(1);
            let items = parse_list_items(content, depth + 1, false);
            out.push(BlockNode::List {
                ordered: true,
                start,
                items,
            });
        }
        "taskList" | "decisionList" => {
            let is_task = node_type == "taskList";
            let items = parse_list_items(content, depth + 1, is_task);
            out.push(BlockNode::List {
                ordered: false,
                start: 1,
                items,
            });
        }
        "codeBlock" => {
            let lang = attrs
                .and_then(|a| a.get("language"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            let text = collect_code_text(content);
            out.push(BlockNode::Code { lang, text });
        }
        "blockquote" => {
            let mut inner = Vec::new();
            for child in content {
                parse_block_into(child, depth + 1, &mut inner);
            }
            out.push(BlockNode::Quote(inner));
        }
        "panel" => {
            let kind_str = attrs
                .and_then(|a| a.get("panelType"))
                .and_then(Value::as_str)
                .unwrap_or("info");
            let mut inner = Vec::new();
            for child in content {
                parse_block_into(child, depth + 1, &mut inner);
            }
            out.push(BlockNode::Panel {
                kind: PanelKind::from_name(kind_str),
                title: None,
                blocks: inner,
            });
        }
        "expand" | "nestedExpand" => {
            let title = attrs
                .and_then(|a| a.get("title"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            let mut inner = Vec::new();
            for child in content {
                parse_block_into(child, depth + 1, &mut inner);
            }
            out.push(BlockNode::Panel {
                kind: PanelKind::Custom("expand".to_string()),
                title,
                blocks: inner,
            });
        }
        "table" => {
            let rows = parse_table_rows(content, depth + 1);
            out.push(BlockNode::Table { rows });
        }
        "rule" => {
            out.push(BlockNode::Rule);
        }
        "mediaSingle" | "mediaGroup" => {
            parse_media_container(content, depth + 1, out);
        }
        "media" => {
            out.push(parse_media_node(attrs));
        }
        "blockCard" | "embedCard" => {
            let url = attrs
                .and_then(|a| {
                    a.get("url").or_else(|| {
                        a.get("data")
                            .and_then(Value::as_object)
                            .and_then(|d| d.get("url"))
                    })
                })
                .and_then(Value::as_str)
                .filter(|u| !u.is_empty());
            if let Some(url) = url {
                let label = attrs
                    .and_then(|a| a.get("data").and_then(Value::as_object))
                    .and_then(|d| d.get("name"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(url);
                out.push(BlockNode::Paragraph(vec![Inline::Link {
                    text: label.to_string(),
                    url: url.to_string(),
                    marks: TextMarks::default(),
                }]));
            } else {
                out.push(BlockNode::Unsupported {
                    name: node_type.to_string(),
                    text: extract_plain_text(node, 0),
                });
            }
        }
        "text" | "mention" | "inlineCard" | "emoji" | "status" | "date" | "hardBreak"
        | "mediaInline" => {
            // Bare inline node placed at block level: wrap into a paragraph rather than failing.
            let inlines = parse_inlines(std::slice::from_ref(node), depth + 1);
            if !inlines.is_empty() {
                out.push(BlockNode::Paragraph(inlines));
            }
        }
        other => {
            let text = extract_plain_text(node, 0);
            out.push(BlockNode::Unsupported {
                name: other.to_string(),
                text,
            });
        }
    }
}

fn parse_list_items(content: &[Value], depth: usize, is_task_list: bool) -> Vec<ListItem> {
    let mut items = Vec::new();
    for child in content {
        let Some(obj) = child.as_object() else {
            continue;
        };
        let child_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
        let child_content = obj
            .get("content")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        match child_type {
            "listItem" => {
                let mut blocks = Vec::new();
                for sub in child_content {
                    parse_block_into(sub, depth + 1, &mut blocks);
                }
                items.push(ListItem {
                    blocks,
                    checked: None,
                });
            }
            "taskItem" | "decisionItem" => {
                let checked = if child_type == "taskItem" || is_task_list {
                    let state = obj
                        .get("attrs")
                        .and_then(Value::as_object)
                        .and_then(|a| a.get("state"))
                        .and_then(Value::as_str)
                        .unwrap_or("TODO");
                    Some(state.eq_ignore_ascii_case("DONE"))
                } else {
                    None
                };
                let inlines = parse_inlines(child_content, depth + 1);
                let blocks = if inlines.is_empty() {
                    Vec::new()
                } else {
                    vec![BlockNode::Paragraph(inlines)]
                };
                items.push(ListItem { blocks, checked });
            }
            // ADF allows a nested `taskList` directly inside `taskList` content.
            "taskList" | "bulletList" | "orderedList" => {
                let mut nested = Vec::new();
                parse_block_into(child, depth + 1, &mut nested);
                if let Some(last) = items.last_mut() {
                    last.blocks.extend(nested);
                } else {
                    items.push(ListItem {
                        blocks: nested,
                        checked: None,
                    });
                }
            }
            _ => {
                let mut blocks = Vec::new();
                parse_block_into(child, depth + 1, &mut blocks);
                if !blocks.is_empty() {
                    items.push(ListItem {
                        blocks,
                        checked: None,
                    });
                }
            }
        }
    }
    items
}

fn parse_table_rows(content: &[Value], depth: usize) -> Vec<TableRow> {
    let mut rows = Vec::new();
    for row_val in content {
        let Some(row_obj) = row_val.as_object() else {
            continue;
        };
        let row_content = row_obj
            .get("content")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let mut cells = Vec::new();
        for cell_val in row_content {
            let Some(cell_obj) = cell_val.as_object() else {
                continue;
            };
            let cell_type = cell_obj.get("type").and_then(Value::as_str).unwrap_or("");
            let is_header = cell_type == "tableHeader";
            let cell_content = cell_obj
                .get("content")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let mut blocks = Vec::new();
            for sub in cell_content {
                parse_block_into(sub, depth + 1, &mut blocks);
            }
            cells.push(TableCell { is_header, blocks });
        }
        if !cells.is_empty() {
            rows.push(TableRow { cells });
        }
    }
    rows
}

fn parse_media_container(content: &[Value], depth: usize, out: &mut Vec<BlockNode>) {
    let mut caption_text: Option<String> = None;
    let start_idx = out.len();

    for child in content {
        let Some(obj) = child.as_object() else {
            continue;
        };
        let child_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
        match child_type {
            "media" => {
                let attrs = obj.get("attrs").and_then(Value::as_object);
                out.push(parse_media_node(attrs));
            }
            "caption" => {
                let caption_content = obj
                    .get("content")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let inlines = parse_inlines(caption_content, depth + 1);
                let text: String = inlines.iter().map(Inline::plain_text).collect();
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    caption_text = Some(trimmed.to_string());
                }
            }
            _ => parse_block_into(child, depth + 1, out),
        }
    }

    if let Some(caption) = caption_text {
        if let Some(BlockNode::Image { alt, .. }) = out.get_mut(start_idx)
            && alt.is_none()
        {
            *alt = Some(caption);
        } else {
            out.push(BlockNode::Paragraph(vec![Inline::Text {
                text: caption,
                marks: TextMarks {
                    em: true,
                    ..TextMarks::default()
                },
            }]));
        }
    }
}

fn parse_media_node(attrs: Option<&serde_json::Map<String, Value>>) -> BlockNode {
    let alt = attrs
        .and_then(|a| a.get("alt"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let file_name_attr = attrs
        .and_then(|a| a.get("__fileName"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let id_attr = attrs
        .and_then(|a| a.get("id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    // ADF media.attrs.id is a Media-Services UUID; prefer attrs.alt / __fileName.
    let filename = alt
        .clone()
        .or(file_name_attr)
        .or(id_attr)
        .unwrap_or_else(|| "image".to_string());

    let width = attrs.and_then(|a| a.get("width")).and_then(value_as_u32);
    let height = attrs.and_then(|a| a.get("height")).and_then(value_as_u32);

    BlockNode::Image {
        filename,
        alt,
        width,
        height,
    }
}

fn parse_inlines(content: &[Value], depth: usize) -> Vec<Inline> {
    if depth >= MAX_DEPTH {
        return Vec::new();
    }
    let mut out = Vec::new();
    for node in content {
        let Some(obj) = node.as_object() else {
            if let Some(text) = node.as_str()
                && !text.is_empty()
            {
                out.push(Inline::plain(text));
            }
            continue;
        };

        let node_type = obj.get("type").and_then(Value::as_str).unwrap_or("unknown");
        let attrs = obj.get("attrs").and_then(Value::as_object);

        match node_type {
            "text" => {
                let text = obj
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let (marks, link_href) = parse_marks(obj.get("marks").and_then(Value::as_array));
                if let Some(url) = link_href {
                    out.push(Inline::Link { text, url, marks });
                } else if !text.is_empty() {
                    out.push(Inline::Text { text, marks });
                }
            }
            "mention" => {
                let id = attrs
                    .and_then(|a| a.get("id"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);
                let raw_display = attrs
                    .and_then(|a| a.get("text"))
                    .and_then(Value::as_str)
                    .or(id.as_deref())
                    .unwrap_or("user");
                let display = raw_display.trim().trim_start_matches('@').to_string();
                out.push(Inline::Mention {
                    id,
                    display: if display.is_empty() {
                        "user".to_string()
                    } else {
                        display
                    },
                });
            }
            "inlineCard" => {
                let url = attrs
                    .and_then(|a| {
                        a.get("url").or_else(|| {
                            a.get("data")
                                .and_then(Value::as_object)
                                .and_then(|d| d.get("url"))
                        })
                    })
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if !url.is_empty() {
                    let label = attrs
                        .and_then(|a| a.get("data").and_then(Value::as_object))
                        .and_then(|d| d.get("name"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&url)
                        .to_string();
                    out.push(Inline::Link {
                        text: label,
                        url,
                        marks: TextMarks::default(),
                    });
                }
            }
            "emoji" => {
                let short_name = attrs
                    .and_then(|a| a.get("shortName"))
                    .and_then(Value::as_str)
                    .unwrap_or(":emoji:")
                    .to_string();
                let text = attrs
                    .and_then(|a| a.get("text"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);
                out.push(Inline::Emoji { short_name, text });
            }
            "status" => {
                let text = attrs
                    .and_then(|a| a.get("text"))
                    .and_then(Value::as_str)
                    .unwrap_or("STATUS")
                    .to_string();
                let color = attrs
                    .and_then(|a| a.get("color"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);
                out.push(Inline::Status { text, color });
            }
            "date" => {
                let raw = attrs
                    .and_then(|a| a.get("timestamp"))
                    .map(scalar_to_text)
                    .unwrap_or_default();
                let formatted = format_adf_date(&raw);
                out.push(Inline::Date {
                    timestamp: formatted,
                });
            }
            "hardBreak" => {
                out.push(Inline::HardBreak);
            }
            "mediaInline" => {
                let filename = attrs
                    .and_then(|a| {
                        a.get("alt")
                            .or_else(|| a.get("__fileName"))
                            .or_else(|| a.get("id"))
                    })
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("attachment");
                out.push(Inline::Text {
                    text: format!("[image: {filename}]"),
                    marks: TextMarks {
                        code: true,
                        ..TextMarks::default()
                    },
                });
            }
            other => {
                let child_text = extract_plain_text(node, 0);
                let text = if child_text.trim().is_empty() {
                    format!("[unsupported: {other}]")
                } else {
                    format!("{child_text} [unsupported: {other}]")
                };
                out.push(Inline::plain(text));
            }
        }
    }
    out
}

fn parse_marks(raw_marks: Option<&Vec<Value>>) -> (TextMarks, Option<String>) {
    let mut marks = TextMarks::default();
    let mut link_href: Option<String> = None;

    let Some(list) = raw_marks else {
        return (marks, link_href);
    };

    for mark in list {
        let Some(obj) = mark.as_object() else {
            continue;
        };
        let mark_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
        let attrs = obj.get("attrs").and_then(Value::as_object);
        match mark_type {
            "strong" => marks.strong = true,
            "em" => marks.em = true,
            "code" => marks.code = true,
            "strike" => marks.strike = true,
            "underline" => marks.underline = true,
            "subsup" => match attrs.and_then(|a| a.get("type")).and_then(Value::as_str) {
                Some("sup") => marks.sup = true,
                Some("sub") => marks.sub = true,
                _ => {}
            },
            "textColor" => {
                marks.text_color = attrs
                    .and_then(|a| a.get("color"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);
            }
            "link" => {
                link_href = attrs
                    .and_then(|a| a.get("href"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);
            }
            _ => {}
        }
    }

    (marks, link_href)
}

fn collect_code_text(content: &[Value]) -> String {
    let mut out = String::new();
    for node in content {
        if let Some(obj) = node.as_object() {
            if let Some(text) = obj.get("text").and_then(Value::as_str) {
                out.push_str(text);
            } else if obj.get("type").and_then(Value::as_str) == Some("hardBreak") {
                out.push('\n');
            }
        }
    }
    out
}

fn extract_plain_text(node: &Value, depth: usize) -> String {
    if depth >= MAX_DEPTH {
        return String::new();
    }
    match node {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Array(arr) => arr
            .iter()
            .map(|v| extract_plain_text(v, depth + 1))
            .filter(|s| !s.trim().is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        Value::Object(map) => {
            let mut parts = Vec::new();
            if let Some(text) = map.get("text").and_then(Value::as_str)
                && !text.is_empty()
            {
                parts.push(text.to_string());
            }
            if let Some(attrs) = map.get("attrs").and_then(Value::as_object) {
                for key in ["text", "title", "alt", "url"] {
                    if let Some(s) = attrs.get(key).and_then(Value::as_str)
                        && !s.trim().is_empty()
                    {
                        parts.push(s.trim().to_string());
                    }
                }
            }
            if let Some(content) = map.get("content").and_then(Value::as_array) {
                for child in content {
                    let sub = extract_plain_text(child, depth + 1);
                    if !sub.trim().is_empty() {
                        parts.push(sub);
                    }
                }
            }
            parts.join(" ")
        }
    }
}

fn value_as_u32(val: &Value) -> Option<u32> {
    if let Some(n) = val.as_u64() {
        u32::try_from(n).ok()
    } else if let Some(f) = val.as_f64() {
        if f.is_finite() && f >= 0.0 && f <= f64::from(u32::MAX) {
            Some(f as u32)
        } else {
            None
        }
    } else if let Some(s) = val.as_str() {
        s.trim().parse::<u32>().ok()
    } else {
        None
    }
}

fn scalar_to_text(val: &Value) -> String {
    match val {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(_) | Value::Object(_) => extract_plain_text(val, 0),
    }
}

fn json_kind_name(val: &Value) -> &'static str {
    match val {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Formats an ADF `date.attrs.timestamp` (usually epoch milliseconds) into `YYYY-MM-DD`.
pub(crate) fn format_adf_date(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Ok(ms) = trimmed.parse::<i64>() {
        // Heuristic: timestamps > 1e11 are milliseconds (ADF standard), smaller are seconds.
        let secs = if ms.abs() >= 100_000_000_000 {
            ms.div_euclid(1000)
        } else {
            ms
        };
        let days = secs.div_euclid(86_400);
        let (year, month, day) = civil_from_days(days);
        return format!("{year:04}-{month:02}-{day:02}");
    }
    trimmed.to_string()
}

/// Howard Hinnant's civil-from-days algorithm: converts days since 1970-01-01 to `(year, month, day)`.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn parses_all_plan_adf_nodes_and_marks() {
        let adf = json!({
            "version": 1,
            "type": "doc",
            "content": [
                {
                    "type": "heading",
                    "attrs": { "level": 2 },
                    "content": [{ "type": "text", "text": "Root Cause & Repro" }]
                },
                {
                    "type": "paragraph",
                    "content": [
                        { "type": "text", "text": "Bold", "marks": [{ "type": "strong" }] },
                        { "type": "text", "text": " + " },
                        { "type": "text", "text": "code", "marks": [{ "type": "code" }] },
                        { "type": "text", "text": " " },
                        { "type": "mention", "attrs": { "id": "acc-alice", "text": "@alice" } },
                        { "type": "text", "text": " " },
                        { "type": "emoji", "attrs": { "shortName": ":rocket:", "text": "🚀" } },
                        { "type": "text", "text": " " },
                        { "type": "status", "attrs": { "text": "READY", "color": "green" } },
                        { "type": "text", "text": " " },
                        { "type": "date", "attrs": { "timestamp": "1734393600000" } },
                        { "type": "hardBreak" },
                        {
                            "type": "text",
                            "text": "Table spec",
                            "marks": [{ "type": "link", "attrs": { "href": "https://docs.example.internal/ui" } }]
                        }
                    ]
                },
                {
                    "type": "bulletList",
                    "content": [{
                        "type": "listItem",
                        "content": [
                            { "type": "paragraph", "content": [{ "type": "text", "text": "Outer" }] },
                            {
                                "type": "orderedList",
                                "attrs": { "order": 1 },
                                "content": [{
                                    "type": "listItem",
                                    "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Nested 1" }] }]
                                }]
                            }
                        ]
                    }]
                },
                {
                    "type": "codeBlock",
                    "attrs": { "language": "css" },
                    "content": [{ "type": "text", "text": ".cell { min-width: 0; }" }]
                },
                {
                    "type": "blockquote",
                    "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Quoted line" }] }]
                },
                {
                    "type": "panel",
                    "attrs": { "panelType": "warning" },
                    "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Check Safari" }] }]
                },
                {
                    "type": "table",
                    "content": [
                        {
                            "type": "tableRow",
                            "content": [
                                { "type": "tableHeader", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Browser" }] }] },
                                { "type": "tableHeader", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Status" }] }] }
                            ]
                        },
                        {
                            "type": "tableRow",
                            "content": [
                                { "type": "tableCell", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Chrome" }] }] },
                                { "type": "tableCell", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Overlap" }] }] }
                            ]
                        }
                    ]
                },
                { "type": "rule" },
                {
                    "type": "mediaSingle",
                    "content": [{
                        "type": "media",
                        "attrs": { "id": "uuid-media-1", "alt": "screenshot.png", "width": 1280, "height": 720 }
                    }]
                },
                {
                    "type": "futureWidget",
                    "content": [{ "type": "text", "text": "Widget fallback text" }]
                }
            ]
        });

        let doc = parse_adf(&adf);
        assert_eq!(doc.blocks.len(), 10);
        assert!(matches!(doc.blocks[0], BlockNode::Heading { level: 2, .. }));
        assert!(matches!(
            doc.blocks[2],
            BlockNode::List { ordered: false, .. }
        ));
        assert!(matches!(doc.blocks[3], BlockNode::Code { lang: Some(ref l), .. } if l == "css"));
        assert!(matches!(doc.blocks[4], BlockNode::Quote(_)));
        assert!(matches!(
            doc.blocks[5],
            BlockNode::Panel {
                kind: PanelKind::Warning,
                ..
            }
        ));
        assert!(matches!(doc.blocks[6], BlockNode::Table { ref rows } if rows.len() == 2));
        assert!(matches!(doc.blocks[7], BlockNode::Rule));
        assert!(matches!(
            doc.blocks[8],
            BlockNode::Image {
                ref filename,
                width: Some(1280),
                height: Some(720),
                ..
            } if filename == "screenshot.png"
        ));
        assert!(matches!(
            doc.blocks[9],
            BlockNode::Unsupported { ref name, ref text }
                if name == "futureWidget" && text.contains("Widget fallback text")
        ));

        if let BlockNode::Paragraph(inlines) = &doc.blocks[1] {
            assert!(
                inlines
                    .iter()
                    .any(|i| matches!(i, Inline::Mention { display, .. } if display == "alice"))
            );
            assert!(
                inlines
                    .iter()
                    .any(|i| matches!(i, Inline::Date { timestamp } if timestamp == "2024-12-17"))
            );
            assert!(
                inlines
                    .iter()
                    .any(|i| matches!(i, Inline::Status { text, .. } if text == "READY"))
            );
            assert!(
                inlines
                    .iter()
                    .any(|i| matches!(i, Inline::Emoji { text: Some(t), .. } if t == "🚀"))
            );
            assert!(inlines.iter().any(|i| matches!(i, Inline::Link { url, .. } if url == "https://docs.example.internal/ui")));
        } else {
            panic!("expected paragraph at index 1");
        }
    }

    #[test]
    fn handles_deeply_nested_and_garbage_json_without_panicking() {
        // 150-level nested blockquote should stop at MAX_DEPTH safely.
        let mut deep =
            json!({ "type": "paragraph", "content": [{ "type": "text", "text": "leaf" }] });
        for _ in 0..150 {
            deep = json!({ "type": "blockquote", "content": [deep] });
        }
        let doc = parse_adf(&deep);
        assert!(!doc.blocks.is_empty());

        for garbage in [
            Value::Null,
            json!(42),
            json!(true),
            json!("plain fallback"),
            json!([1, null, { "type": 123, "content": "not-an-array" }]),
            json!({ "type": "table", "content": ["bad-row"] }),
        ] {
            let _ = parse_adf(&garbage);
        }
    }
}
