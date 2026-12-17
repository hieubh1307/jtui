//! Jira Data Center / Server wiki markup parser producing backend-neutral [`Doc`] trees.

use crate::domain::{BlockNode, Doc, Inline, ListItem, PanelKind, TableCell, TableRow, TextMarks};

/// Maximum recursion depth for nested `{quote}` / `{panel}` blocks.
const MAX_DEPTH: usize = 32;

/// Parses Jira wiki markup text into a backend-neutral [`Doc`].
///
/// Supports headings (`h1.`–`h6.`), bold/italic/mono/strike/underline, nested lists (`*`/`#`/`-`),
/// `{code}`/`{noformat}`, `{quote}`/`bq.`, `{panel}`/`{info}`/`{note}`/`{warning}`/`{tip}`,
/// tables (`||`/`|`), links (`[text|url]`, `[url]`), mentions (`[~user]`), images (`!img.png|...!`),
/// horizontal rules (`----`), and graceful fallback for unknown macros.
#[must_use]
pub fn parse_wiki(input: &str) -> Doc {
    parse_wiki_depth(input, 0)
}

fn parse_wiki_depth(input: &str, depth: usize) -> Doc {
    let lines: Vec<&str> = input.lines().collect();
    let mut blocks = Vec::new();
    let mut idx = 0_usize;

    while idx < lines.len() {
        let line = lines[idx];
        let trimmed = line.trim();

        if trimmed.is_empty() {
            idx += 1;
            continue;
        }

        // Horizontal rule: 4+ dashes on its own line.
        if is_rule_line(trimmed) {
            blocks.push(BlockNode::Rule);
            idx += 1;
            continue;
        }

        // Heading: h1. .. h6.
        if let Some((level, rest)) = parse_heading_line(trimmed) {
            blocks.push(BlockNode::Heading {
                level,
                content: parse_inline(rest),
            });
            idx += 1;
            continue;
        }

        // Single-line blockquote: `bq. text`
        if let Some(rest) = trimmed.strip_prefix("bq. ") {
            blocks.push(BlockNode::Quote(vec![BlockNode::Paragraph(parse_inline(
                rest.trim(),
            ))]));
            idx += 1;
            continue;
        }

        // Block macro: `{code...}`, `{noformat...}`, `{quote}`, `{panel...}`, `{info}`, etc.
        if let Some((macro_name, params, rest_after_open)) = parse_block_macro_open(trimmed) {
            let (block, next_idx) =
                consume_block_macro(&lines, idx, macro_name, params, rest_after_open, depth);
            blocks.push(block);
            idx = next_idx;
            continue;
        }

        // Table rows: consecutive lines starting with `||` or `|`.
        if is_table_line(trimmed) {
            let start = idx;
            while idx < lines.len() && is_table_line(lines[idx].trim()) {
                idx += 1;
            }
            let rows = parse_table_lines(&lines[start..idx]);
            if !rows.is_empty() {
                blocks.push(BlockNode::Table { rows });
            }
            continue;
        }

        // Lists: `*`, `#`, `-` with arbitrary nesting (`**`, `*#`, `##`, etc.).
        if parse_list_line(trimmed).is_some() {
            let start = idx;
            while idx < lines.len() && parse_list_line(lines[idx].trim()).is_some() {
                idx += 1;
            }
            let list_blocks = build_nested_lists(&lines[start..idx]);
            blocks.extend(list_blocks);
            continue;
        }

        // Standalone image line: `!file.png|thumbnail!`
        if let Some(img) = parse_standalone_image(trimmed) {
            blocks.push(img);
            idx += 1;
            continue;
        }

        // Paragraph: collect contiguous normal lines until a block boundary or blank line.
        let mut para_lines = Vec::new();
        while idx < lines.len() {
            let cur = lines[idx];
            let cur_trimmed = cur.trim();
            if cur_trimmed.is_empty()
                || is_rule_line(cur_trimmed)
                || parse_heading_line(cur_trimmed).is_some()
                || cur_trimmed.starts_with("bq. ")
                || parse_block_macro_open(cur_trimmed).is_some()
                || is_table_line(cur_trimmed)
                || parse_list_line(cur_trimmed).is_some()
                || parse_standalone_image(cur_trimmed).is_some()
            {
                break;
            }
            para_lines.push(cur_trimmed);
            idx += 1;
        }

        if !para_lines.is_empty() {
            let joined = para_lines.join("\n");
            emit_paragraph_with_images(&joined, &mut blocks);
        }
    }

    Doc::new(blocks)
}

fn is_rule_line(trimmed: &str) -> bool {
    trimmed.len() >= 4 && trimmed.bytes().all(|b| b == b'-')
}

fn parse_heading_line(trimmed: &str) -> Option<(u8, &str)> {
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 4
        && bytes[0] == b'h'
        && (b'1'..=b'6').contains(&bytes[1])
        && bytes[2] == b'.'
        && bytes[3].is_ascii_whitespace()
    {
        let level = bytes[1] - b'0';
        Some((level, trimmed[4..].trim()))
    } else {
        None
    }
}

fn is_table_line(trimmed: &str) -> bool {
    trimmed.starts_with('|') && trimmed.len() >= 2
}

fn parse_block_macro_open(trimmed: &str) -> Option<(&str, &str, &str)> {
    if !trimmed.starts_with('{') {
        return None;
    }
    let close = trimmed.find('}')?;
    let header = &trimmed[1..close];
    if header.is_empty() {
        return None;
    }
    let (name, params) = match header.split_once(':') {
        Some((n, p)) => (n.trim(), p.trim()),
        None => (header.trim(), ""),
    };
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    // `{color:...}` is an inline formatting macro, not a block macro.
    if name.eq_ignore_ascii_case("color") {
        return None;
    }
    let rest = &trimmed[close + 1..];
    Some((name, params, rest))
}

fn consume_block_macro(
    lines: &[&str],
    start_idx: usize,
    name: &str,
    params: &str,
    rest_after_open: &str,
    depth: usize,
) -> (BlockNode, usize) {
    let lower = name.to_ascii_lowercase();
    let close_tag = format!("{{{name}}}");
    let close_tag_lower = format!("{{{lower}}}");

    let mut body_lines: Vec<String> = Vec::new();
    let mut next_idx = start_idx + 1;

    // Single-line form: `{code}let x = 1;{code}`
    if let Some(pos) = find_close_tag(rest_after_open, &close_tag, &close_tag_lower) {
        let inner = &rest_after_open[..pos];
        if !inner.is_empty() {
            body_lines.push(inner.to_string());
        }
    } else {
        if !rest_after_open.is_empty() {
            body_lines.push(rest_after_open.to_string());
        }
        let mut found_close = false;
        while next_idx < lines.len() {
            let cur = lines[next_idx];
            if let Some(pos) = find_close_tag(cur, &close_tag, &close_tag_lower) {
                let before = &cur[..pos];
                if !before.is_empty() {
                    body_lines.push(before.to_string());
                }
                next_idx += 1;
                found_close = true;
                break;
            }
            body_lines.push(cur.to_string());
            next_idx += 1;
        }
        // Self-closing single-line unknown macro like `{toc}` (no closing tag anywhere):
        // do not swallow the rest of the document if it's not a known container macro.
        if !found_close
            && !matches!(
                lower.as_str(),
                "code" | "noformat" | "quote" | "panel" | "info" | "note" | "warning" | "tip"
            )
        {
            return (
                BlockNode::Unsupported {
                    name: name.to_string(),
                    text: rest_after_open.trim().to_string(),
                },
                start_idx + 1,
            );
        }
    }

    let body = body_lines.join("\n");
    let block = match lower.as_str() {
        "code" => BlockNode::Code {
            lang: extract_code_lang(params),
            text: body,
        },
        "noformat" => BlockNode::Code {
            lang: None,
            text: body,
        },
        "quote" => {
            let inner = if depth < MAX_DEPTH {
                parse_wiki_depth(&body, depth + 1).blocks
            } else {
                vec![BlockNode::Paragraph(vec![Inline::plain(body)])]
            };
            BlockNode::Quote(inner)
        }
        "panel" | "info" | "note" | "warning" | "tip" => {
            let kind = if lower == "panel" {
                PanelKind::Info
            } else {
                PanelKind::from_name(&lower)
            };
            let title = extract_macro_param(params, "title");
            let inner = if depth < MAX_DEPTH {
                parse_wiki_depth(&body, depth + 1).blocks
            } else {
                vec![BlockNode::Paragraph(vec![Inline::plain(body)])]
            };
            BlockNode::Panel {
                kind,
                title,
                blocks: inner,
            }
        }
        _ => BlockNode::Unsupported {
            name: name.to_string(),
            text: body.trim().to_string(),
        },
    };

    (block, next_idx)
}

fn find_close_tag(line: &str, exact: &str, lower: &str) -> Option<usize> {
    if let Some(idx) = line.find(exact) {
        return Some(idx);
    }
    if line.is_ascii() {
        return line.to_ascii_lowercase().find(lower);
    }
    None
}

fn extract_code_lang(params: &str) -> Option<String> {
    let trimmed = params.trim();
    if trimmed.is_empty() {
        return None;
    }
    if !trimmed.contains('=') && !trimmed.contains('|') {
        return Some(trimmed.to_string());
    }
    if let Some(lang) =
        extract_macro_param(trimmed, "language").or_else(|| extract_macro_param(trimmed, "lang"))
    {
        return Some(lang);
    }
    // First bare parameter before `|` may be the language, e.g. `{code:rust|title=main.rs}`.
    let first = trimmed.split('|').next().unwrap_or("").trim();
    if !first.is_empty() && !first.contains('=') {
        return Some(first.to_string());
    }
    None
}

fn extract_macro_param(params: &str, key: &str) -> Option<String> {
    for part in params.split('|') {
        if let Some((k, v)) = part.split_once('=')
            && k.trim().eq_ignore_ascii_case(key)
        {
            let val = v.trim().trim_matches('"');
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

/// Parses a list line prefix (`*`, `**`, `#`, `*#`, `-`) and returns `(marker_chars, content)`.
fn parse_list_line(trimmed: &str) -> Option<(Vec<char>, &str)> {
    let mut chars = trimmed.char_indices().peekable();
    let mut markers = Vec::new();
    let mut end_idx = 0_usize;

    while let Some(&(idx, ch)) = chars.peek() {
        if matches!(ch, '*' | '#' | '-') {
            markers.push(ch);
            end_idx = idx + ch.len_utf8();
            chars.next();
        } else {
            break;
        }
    }

    if markers.is_empty() {
        return None;
    }

    // Must be followed by at least one whitespace character so `*bold*` is not treated as a list.
    let rest = &trimmed[end_idx..];
    let after_ws = rest.strip_prefix(' ').or_else(|| rest.strip_prefix('\t'))?;
    Some((markers, after_ws.trim()))
}

fn build_nested_lists(lines: &[&str]) -> Vec<BlockNode> {
    let parsed: Vec<(Vec<char>, &str)> = lines
        .iter()
        .filter_map(|l| parse_list_line(l.trim()))
        .collect();
    let mut idx = 0_usize;
    let mut out = Vec::new();
    while idx < parsed.len() {
        let depth = parsed[idx].0.len();
        let ordered = parsed[idx].0.last() == Some(&'#');
        let list = parse_list_group(&parsed, &mut idx, depth, ordered);
        out.push(list);
    }
    out
}

fn parse_list_group(
    lines: &[(Vec<char>, &str)],
    idx: &mut usize,
    depth: usize,
    ordered: bool,
) -> BlockNode {
    let mut items = Vec::new();
    while *idx < lines.len() {
        let (ref markers, text) = lines[*idx];
        if markers.len() < depth {
            break;
        }
        if markers.len() == depth {
            let line_ordered = markers.last() == Some(&'#');
            if line_ordered != ordered && !items.is_empty() {
                break;
            }
            *idx += 1;
            let mut item_blocks = Vec::new();
            emit_paragraph_with_images(text, &mut item_blocks);

            // Attach deeper child list items to this list item.
            while *idx < lines.len() && lines[*idx].0.len() > depth {
                let child_depth = lines[*idx].0.len();
                let child_ordered = lines[*idx].0.last() == Some(&'#');
                let nested = parse_list_group(lines, idx, child_depth, child_ordered);
                item_blocks.push(nested);
            }

            items.push(ListItem {
                blocks: item_blocks,
                checked: None,
            });
        } else {
            // Deeper item with no preceding sibling at `depth`: attach to last or synthesize item.
            let child_depth = markers.len();
            let child_ordered = markers.last() == Some(&'#');
            let nested = parse_list_group(lines, idx, child_depth, child_ordered);
            if let Some(last) = items.last_mut() {
                last.blocks.push(nested);
            } else {
                items.push(ListItem {
                    blocks: vec![nested],
                    checked: None,
                });
            }
        }
    }

    BlockNode::List {
        ordered,
        start: 1,
        items,
    }
}

fn parse_table_lines(lines: &[&str]) -> Vec<TableRow> {
    let mut rows = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        let is_header = trimmed.starts_with("||");
        let raw_cells = if is_header {
            split_table_cells(trimmed, "||")
        } else {
            split_table_cells(trimmed, "|")
        };

        let cells: Vec<TableCell> = raw_cells
            .into_iter()
            .map(|raw| {
                let text = raw.trim();
                let blocks = if text.is_empty() {
                    Vec::new()
                } else {
                    vec![BlockNode::Paragraph(parse_inline(text))]
                };
                TableCell { is_header, blocks }
            })
            .collect();

        if !cells.is_empty() {
            rows.push(TableRow { cells });
        }
    }
    rows
}

/// Splits a Jira wiki table row while keeping `|` inside `[label|url]`, `!img|opts!`, and `{{...}}` intact.
fn split_table_cells<'a>(line: &'a str, sep: &str) -> Vec<&'a str> {
    let inner = line.strip_prefix(sep).unwrap_or(line);
    let inner = inner.strip_suffix(sep).unwrap_or(inner);
    if inner.is_empty() {
        return Vec::new();
    }

    let bytes = inner.as_bytes();
    let sep_bytes = sep.as_bytes();
    let mut cells = Vec::new();
    let mut start = 0_usize;
    let mut i = 0_usize;
    let mut in_bracket = false;
    let mut in_image = false;
    let mut in_mono = false;

    while i < bytes.len() {
        if !in_mono && bytes[i..].starts_with(b"{{") {
            in_mono = true;
            i += 2;
            continue;
        }
        if in_mono {
            if bytes[i..].starts_with(b"}}") {
                in_mono = false;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'[' && !in_image {
            in_bracket = true;
            i += 1;
            continue;
        }
        if bytes[i] == b']' && in_bracket {
            in_bracket = false;
            i += 1;
            continue;
        }
        if bytes[i] == b'!' && !in_bracket {
            in_image = !in_image;
            i += 1;
            continue;
        }

        if !in_bracket && !in_image && bytes[i..].starts_with(sep_bytes) {
            cells.push(&inner[start..i]);
            i += sep_bytes.len();
            start = i;
            continue;
        }

        i += 1;
    }

    cells.push(&inner[start..]);
    cells
}

fn parse_standalone_image(trimmed: &str) -> Option<BlockNode> {
    if !trimmed.starts_with('!') || !trimmed.ends_with('!') || trimmed.len() < 3 {
        return None;
    }
    let inner = &trimmed[1..trimmed.len() - 1];
    // Ensure there isn't another `!` inside (which would mean two tokens on the same line).
    if inner.contains('!') || inner.is_empty() || inner.starts_with(char::is_whitespace) {
        return None;
    }
    parse_image_token(inner)
}

fn parse_image_token(inner: &str) -> Option<BlockNode> {
    let (raw_name, opts) = match inner.split_once('|') {
        Some((name, rest)) => (name.trim(), Some(rest.trim())),
        None => (inner.trim(), None),
    };
    if raw_name.is_empty() || raw_name.contains(char::is_whitespace) {
        return None;
    }

    // Require either an image-like filename extension, URL, or explicit options so `!important!` isn't misread.
    let lower = raw_name.to_ascii_lowercase();
    let looks_like_media = opts.is_some()
        || lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".gif")
        || lower.ends_with(".webp")
        || lower.ends_with(".svg")
        || lower.ends_with(".bmp");
    if !looks_like_media {
        return None;
    }

    let mut alt = None;
    let mut width = None;
    let mut height = None;
    if let Some(opt_str) = opts {
        for part in opt_str.split(',') {
            if let Some((k, v)) = part.split_once('=') {
                let val = v.trim().trim_matches('"').trim_end_matches("px");
                match k.trim().to_ascii_lowercase().as_str() {
                    "width" => width = val.parse::<u32>().ok(),
                    "height" => height = val.parse::<u32>().ok(),
                    "alt" | "title" if !val.is_empty() => alt = Some(val.to_string()),
                    _ => {}
                }
            }
        }
    }

    Some(BlockNode::Image {
        filename: raw_name.to_string(),
        alt,
        width,
        height,
    })
}

/// Emits a paragraph and splits out embedded `!image.png|...!` tokens as [`BlockNode::Image`] blocks.
fn emit_paragraph_with_images(text: &str, out: &mut Vec<BlockNode>) {
    let mut cursor = 0_usize;
    let mut buf = String::new();

    while cursor < text.len() {
        let rest = &text[cursor..];
        if let Some(rel_bang) = rest.find('!') {
            let bang_pos = cursor + rel_bang;
            let after_bang = &text[bang_pos + 1..];
            if let Some(rel_end) = after_bang.find('!') {
                let candidate = &after_bang[..rel_end];
                if !candidate.contains('\n')
                    && let Some(img_block) = parse_image_token(candidate)
                {
                    buf.push_str(&text[cursor..bang_pos]);
                    flush_paragraph_buffer(&mut buf, out);
                    out.push(img_block);
                    cursor = bang_pos + 1 + rel_end + 1;
                    continue;
                }
            }
            buf.push_str(&text[cursor..=bang_pos]);
            cursor = bang_pos + 1;
        } else {
            buf.push_str(rest);
            break;
        }
    }

    flush_paragraph_buffer(&mut buf, out);
}

fn flush_paragraph_buffer(buf: &mut String, out: &mut Vec<BlockNode>) {
    let trimmed = buf.trim();
    if !trimmed.is_empty() {
        let mut inlines = Vec::new();
        for (i, line) in trimmed.lines().enumerate() {
            if i > 0 {
                inlines.push(Inline::HardBreak);
            }
            inlines.extend(parse_inline(line));
        }
        if !inlines.is_empty() {
            out.push(BlockNode::Paragraph(inlines));
        }
    }
    buf.clear();
}

/// Parses Jira wiki inline markup into a sequence of [`Inline`] nodes.
#[must_use]
pub fn parse_inline(input: &str) -> Vec<Inline> {
    parse_inline_with_marks(input, &TextMarks::default(), 0)
}

fn parse_inline_with_marks(input: &str, base_marks: &TextMarks, depth: usize) -> Vec<Inline> {
    if depth >= MAX_DEPTH {
        return if input.is_empty() {
            Vec::new()
        } else {
            vec![Inline::Text {
                text: input.to_string(),
                marks: base_marks.clone(),
            }]
        };
    }

    let mut out: Vec<Inline> = Vec::new();
    let mut text_buf = String::new();
    let mut i = 0_usize;

    while i < input.len() {
        let rest = &input[i..];

        // Explicit line break: `\\`
        if rest.starts_with("\\\\") {
            flush_text(&mut text_buf, base_marks, &mut out);
            out.push(Inline::HardBreak);
            i += 2;
            continue;
        }

        // Backslash escape for punctuation.
        if rest.starts_with('\\') && rest.len() > 1 {
            let mut chars = rest[1..].chars();
            if let Some(next_ch) = chars.next()
                && matches!(
                    next_ch,
                    '*' | '_' | '-' | '+' | '^' | '~' | '[' | ']' | '{' | '}' | '!' | '\\'
                )
            {
                text_buf.push(next_ch);
                i += 1 + next_ch.len_utf8();
                continue;
            }
        }

        // Inline monospace: `{{code}}`
        if let Some(after) = rest.strip_prefix("{{")
            && let Some(end) = after.find("}}")
        {
            flush_text(&mut text_buf, base_marks, &mut out);
            let mut marks = base_marks.clone();
            marks.code = true;
            out.push(Inline::Text {
                text: after[..end].to_string(),
                marks,
            });
            i += 2 + end + 2;
            continue;
        }

        // Inline color macro: `{color:#ff0000}text{color}`
        if let Some(after) = rest.strip_prefix("{color:")
            && let Some(brace_end) = after.find('}')
        {
            let color = after[..brace_end].trim();
            let after_open = &after[brace_end + 1..];
            if let Some(close_pos) = after_open.find("{color}") {
                flush_text(&mut text_buf, base_marks, &mut out);
                let mut marks = base_marks.clone();
                if !color.is_empty() {
                    marks.text_color = Some(color.to_string());
                }
                let inner = &after_open[..close_pos];
                out.extend(parse_inline_with_marks(inner, &marks, depth + 1));
                i += "{color:".len() + brace_end + 1 + close_pos + "{color}".len();
                continue;
            }
        }

        // Mentions & links in square brackets: `[~user]`, `[label|url]`, `[url]`
        if let Some(after) = rest.strip_prefix('[')
            && let Some(end) = after.find(']')
        {
            let inner = &after[..end];
            if let Some(user) = inner.strip_prefix('~')
                && !user.trim().is_empty()
            {
                flush_text(&mut text_buf, base_marks, &mut out);
                let uname = user.trim().to_string();
                out.push(Inline::Mention {
                    id: Some(uname.clone()),
                    display: uname,
                });
                i += 1 + end + 1;
                continue;
            }
            if let Some((label, rest_after_pipe)) = inner.split_once('|') {
                let label_trim = label.trim();
                let (url_trim, resolved_label) = match rest_after_pipe.split_once('|') {
                    Some((u, _extra)) => (u.trim(), label_trim),
                    None if matches!(
                        rest_after_pipe.trim().to_ascii_lowercase().as_str(),
                        "smart-link" | "smart-card" | "smart-embed"
                    ) && looks_like_url(label_trim) =>
                    {
                        (label_trim, label_trim)
                    }
                    None => (rest_after_pipe.trim(), label_trim),
                };
                if !url_trim.is_empty() {
                    flush_text(&mut text_buf, base_marks, &mut out);
                    out.push(Inline::Link {
                        text: if resolved_label.is_empty() {
                            url_trim.to_string()
                        } else {
                            resolved_label.to_string()
                        },
                        url: url_trim.to_string(),
                        marks: base_marks.clone(),
                    });
                    i += 1 + end + 1;
                    continue;
                }
            } else if looks_like_url(inner.trim()) {
                flush_text(&mut text_buf, base_marks, &mut out);
                let url = inner.trim().to_string();
                out.push(Inline::Link {
                    text: url.clone(),
                    url,
                    marks: base_marks.clone(),
                });
                i += 1 + end + 1;
                continue;
            }
        }

        // Bare URL: `https://...`, `http://...`, `mailto:...`
        if (rest.starts_with("https://")
            || rest.starts_with("http://")
            || rest.starts_with("mailto:"))
            && is_delimiter_open_boundary(input, i)
            && let Some(url_len) = crate::doc::links::scan_bare_url_end(rest)
        {
            let raw_url = &rest[..url_len];
            flush_text(&mut text_buf, base_marks, &mut out);
            out.push(Inline::Link {
                text: raw_url.to_string(),
                url: raw_url.to_string(),
                marks: base_marks.clone(),
            });
            i += raw_url.len();
            continue;
        }

        // Delimited emphasis: `*bold*`, `_italic_`, `-strike-`, `+underline+`, `^sup^`, `~sub~`
        let ch = rest.chars().next().expect("i < input.len()");
        if matches!(ch, '*' | '_' | '-' | '+' | '^' | '~')
            && is_delimiter_open_boundary(input, i)
            && let Some((inner, consumed)) = find_matching_delimiter(input, i, ch)
        {
            flush_text(&mut text_buf, base_marks, &mut out);
            let mut marks = base_marks.clone();
            match ch {
                '*' => marks.strong = true,
                '_' => marks.em = true,
                '-' => marks.strike = true,
                '+' => marks.underline = true,
                '^' => marks.sup = true,
                '~' => marks.sub = true,
                _ => {}
            }
            out.extend(parse_inline_with_marks(inner, &marks, depth + 1));
            i += consumed;
            continue;
        }

        text_buf.push(ch);
        i += ch.len_utf8();
    }

    flush_text(&mut text_buf, base_marks, &mut out);
    out
}

fn flush_text(buf: &mut String, marks: &TextMarks, out: &mut Vec<Inline>) {
    if !buf.is_empty() {
        out.push(Inline::Text {
            text: std::mem::take(buf),
            marks: marks.clone(),
        });
    }
}

fn looks_like_url(s: &str) -> bool {
    s.starts_with("http://") || s.starts_with("https://") || s.starts_with("mailto:")
}

fn is_delimiter_open_boundary(input: &str, idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let prev = input[..idx].chars().next_back();
    prev.is_none_or(|c| !c.is_alphanumeric())
}

fn is_delimiter_close_boundary(input: &str, after_idx: usize) -> bool {
    if after_idx >= input.len() {
        return true;
    }
    let next = input[after_idx..].chars().next();
    next.is_none_or(|c| !c.is_alphanumeric())
}

fn find_matching_delimiter(input: &str, open_idx: usize, delim: char) -> Option<(&str, usize)> {
    let delim_len = delim.len_utf8();
    let start = open_idx + delim_len;
    let rest = &input[start..];
    // Opening delimiter must not be immediately followed by whitespace or the same delimiter.
    let first = rest.chars().next()?;
    if first.is_whitespace() || first == delim {
        return None;
    }

    for (rel_pos, ch) in rest.char_indices() {
        if ch == delim {
            if rel_pos == 0 {
                return None;
            }
            let inner = &rest[..rel_pos];
            // Closing delimiter must not be immediately preceded by whitespace.
            if inner.chars().next_back().is_some_and(char::is_whitespace) {
                continue;
            }
            let after_close = start + rel_pos + delim_len;
            if is_delimiter_close_boundary(input, after_close) {
                return Some((inner, delim_len + rel_pos + delim_len));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wiki_blocks_lists_tables_macros_and_inlines() {
        let wiki = "\
h2. Root Cause & Repro

Check *bold*, _italic_, {{mono}}, -old-, and [~alice] with [Spec|https://docs.example.internal/ui].
Identifier my_var_name and kebab-case-id stay untouched.

* Outer item
** Nested bullet
*# Nested ordered 1
*# Nested ordered 2
* Second outer

{code:rust}
fn clamp(x: usize) -> usize { x.min(80) }
{code}

{quote}
Quoted context from [~bob]
{quote}

{panel:title=Staging Note}
Verify on mobile viewport!
{panel}

||Browser||Viewport||Notes||
|Chrome 131|1280x720|See [Docs|https://docs.example.internal] and [~lan]|
|Safari 18|390x844|Clipped on iOS|

----

!screenshot.png|width=1280,height=720!

{unknownmacro}fallback body{unknownmacro}
";

        let doc = parse_wiki(wiki);
        assert!(matches!(doc.blocks[0], BlockNode::Heading { level: 2, .. }));

        // Paragraph inline checks including untouched snake_case / kebab-case.
        if let BlockNode::Paragraph(inlines) = &doc.blocks[1] {
            assert!(inlines.iter().any(
                |i| matches!(i, Inline::Text { text, marks } if text == "bold" && marks.strong)
            ));
            assert!(inlines.iter().any(
                |i| matches!(i, Inline::Text { text, marks } if text == "italic" && marks.em)
            ));
            assert!(inlines.iter().any(
                |i| matches!(i, Inline::Text { text, marks } if text == "mono" && marks.code)
            ));
            assert!(inlines.iter().any(
                |i| matches!(i, Inline::Text { text, marks } if text == "old" && marks.strike)
            ));
            assert!(
                inlines
                    .iter()
                    .any(|i| matches!(i, Inline::Mention { display, .. } if display == "alice"))
            );
            assert!(inlines.iter().any(|i| matches!(i, Inline::Link { text, url, .. } if text == "Spec" && url == "https://docs.example.internal/ui")));
            let plain: String = inlines.iter().map(Inline::plain_text).collect();
            assert!(plain.contains("my_var_name"));
            assert!(plain.contains("kebab-case-id"));
        } else {
            panic!("expected paragraph at index 1");
        }

        // Nested list checks.
        if let BlockNode::List { ordered, items, .. } = &doc.blocks[2] {
            assert!(!ordered);
            assert_eq!(items.len(), 2);
            assert_eq!(items[0].blocks.len(), 3); // text + nested bullet + nested ordered
        } else {
            panic!("expected nested list at index 2");
        }

        assert!(matches!(doc.blocks[3], BlockNode::Code { lang: Some(ref l), .. } if l == "rust"));
        assert!(matches!(doc.blocks[4], BlockNode::Quote(_)));
        assert!(matches!(
            doc.blocks[5],
            BlockNode::Panel {
                title: Some(ref t),
                ..
            } if t == "Staging Note"
        ));

        // Table link splitting check (`[Docs|url]` inside cell must not break cell count!).
        if let BlockNode::Table { rows } = &doc.blocks[6] {
            assert_eq!(rows.len(), 3);
            assert_eq!(rows[0].cells.len(), 3);
            assert!(rows[0].cells[0].is_header);
            assert_eq!(rows[1].cells.len(), 3);
            assert!(!rows[1].cells[0].is_header);
        } else {
            panic!("expected table at index 6");
        }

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
                if name == "unknownmacro" && text == "fallback body"
        ));
    }
}
