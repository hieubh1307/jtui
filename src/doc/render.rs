//! Width-aware rich-text [`Doc`] renderer producing [`RenderedBlock`]s and styled ratatui [`Line`]s.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::domain::{BlockNode, Doc, Inline, ListItem, PanelKind, TableCell, TableRow, TextMarks};
use crate::ui::layout::truncate_to_width;
use crate::ui::theme::Theme;

/// Minimum sensible layout width used to clamp degenerate tiny viewports.
const MIN_RENDER_WIDTH: usize = 8;

/// A laid-out visual block produced from a [`Doc`] at a specific terminal column width.
#[derive(Debug, Clone)]
pub enum RenderedBlock {
    /// Pre-wrapped styled text lines (paragraphs, headings, lists, code, quotes, panels, unsupported).
    Text(Vec<Line<'static>>),
    /// Fixed-height image block (renders as a bordered placeholder in M2; real inline image in M3).
    Image {
        /// Attachment filename used for `AttachmentIndex` resolution.
        filename: String,
        /// Optional alt caption text.
        alt: Option<String>,
        /// Optional intrinsic pixel width.
        width: Option<u32>,
        /// Optional intrinsic pixel height.
        height: Option<u32>,
        /// Reserved height in terminal rows.
        height_rows: u16,
        /// Pre-rendered placeholder lines fitting the target width.
        placeholder: Vec<Line<'static>>,
    },
    /// Rendered table lines with aligned column dividers and wrapped cells.
    Table(Vec<Line<'static>>),
    /// Horizontal divider rule.
    Rule(Line<'static>),
}

impl RenderedBlock {
    /// Returns the number of terminal lines occupied by this block.
    #[must_use]
    pub fn line_count(&self) -> usize {
        match self {
            Self::Text(lines) | Self::Table(lines) => lines.len(),
            Self::Image {
                placeholder,
                height_rows,
                ..
            } => placeholder.len().max(usize::from(*height_rows)),
            Self::Rule(_) => 1,
        }
    }
}

/// Renders a backend-neutral [`Doc`] into width-fitted [`RenderedBlock`]s.
#[must_use]
pub fn render_doc(doc: &Doc, width: u16, theme: &Theme) -> Vec<RenderedBlock> {
    let cols = usize::from(width).max(MIN_RENDER_WIDTH);
    let mut out = Vec::new();
    for block in &doc.blocks {
        render_block(block, cols, 0, theme, &mut out);
    }
    out
}

/// Flattens a slice of [`RenderedBlock`]s into scrollable ratatui [`Line`]s with block spacing.
#[must_use]
pub fn flatten_blocks(blocks: &[RenderedBlock]) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for (idx, block) in blocks.iter().enumerate() {
        if idx > 0 {
            lines.push(Line::raw(""));
        }
        match block {
            RenderedBlock::Text(block_lines) | RenderedBlock::Table(block_lines) => {
                lines.extend(block_lines.iter().cloned());
            }
            RenderedBlock::Image { placeholder, .. } => {
                lines.extend(placeholder.iter().cloned());
            }
            RenderedBlock::Rule(rule_line) => {
                lines.push(rule_line.clone());
            }
        }
    }
    lines
}

/// Renders a [`Doc`] directly into plain UTF-8 lines at `width` (useful for snapshot tests).
#[must_use]
pub fn render_doc_plain(doc: &Doc, width: u16) -> String {
    let theme = Theme::dark();
    let blocks = render_doc(doc, width, &theme);
    let lines = flatten_blocks(&blocks);
    lines
        .iter()
        .map(line_plain_text)
        .map(|s| s.trim_end().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Concatenates the text content of a ratatui [`Line`].
#[must_use]
pub fn line_plain_text(line: &Line<'_>) -> String {
    line.spans
        .iter()
        .map(|s| s.content.as_ref())
        .collect::<String>()
}

fn render_block(
    block: &BlockNode,
    width: usize,
    list_depth: usize,
    theme: &Theme,
    out: &mut Vec<RenderedBlock>,
) {
    match block {
        BlockNode::Paragraph(inlines) => {
            let lines = render_inlines_wrapped(inlines, &[], &[], width, theme.text, theme);
            if !lines.is_empty() {
                out.push(RenderedBlock::Text(lines));
            }
        }
        BlockNode::Heading { level, content } => {
            let hashes = "#".repeat(usize::from((*level).clamp(1, 6)));
            let style = match level {
                1 | 2 => theme.accent,
                3 => theme.text.add_modifier(Modifier::BOLD),
                _ => theme.table_header,
            };
            let prefix = vec![Span::styled(format!("{hashes} "), style)];
            let cont = vec![Span::raw(" ".repeat(hashes.len() + 1))];
            let lines = render_inlines_wrapped(content, &prefix, &cont, width, style, theme);
            if !lines.is_empty() {
                out.push(RenderedBlock::Text(lines));
            }
        }
        BlockNode::List {
            ordered,
            start,
            items,
        } => {
            let lines = render_list_lines(*ordered, *start, items, width, list_depth, theme);
            if !lines.is_empty() {
                out.push(RenderedBlock::Text(lines));
            }
        }
        BlockNode::Code { lang, text } => {
            let lines = render_code_block(lang.as_deref(), text, width, theme);
            out.push(RenderedBlock::Text(lines));
        }
        BlockNode::Quote(children) => {
            let lines = render_quote_lines(children, width, theme);
            if !lines.is_empty() {
                out.push(RenderedBlock::Text(lines));
            }
        }
        BlockNode::Panel {
            kind,
            title,
            blocks,
        } => {
            let lines = render_panel_lines(kind, title.as_deref(), blocks, width, theme);
            out.push(RenderedBlock::Text(lines));
        }
        BlockNode::Table { rows } => {
            let lines = render_table_lines(rows, width, theme);
            if !lines.is_empty() {
                out.push(RenderedBlock::Table(lines));
            }
        }
        BlockNode::Rule => {
            out.push(RenderedBlock::Rule(Line::from(Span::styled(
                "─".repeat(width),
                theme.border,
            ))));
        }
        BlockNode::Image {
            filename,
            alt,
            width: img_w,
            height: img_h,
        } => {
            let placeholder = render_image_placeholder(filename, *img_w, *img_h, width, theme);
            let height_rows = placeholder.len() as u16;
            out.push(RenderedBlock::Image {
                filename: filename.clone(),
                alt: alt.clone(),
                width: *img_w,
                height: *img_h,
                height_rows,
                placeholder,
            });
        }
        BlockNode::Unsupported { name, text } => {
            let mut spans = Vec::new();
            if !text.trim().is_empty() {
                spans.push(Span::styled(format!("{} ", text.trim()), theme.text));
            }
            spans.push(Span::styled(format!("[unsupported: {name}]"), theme.muted));
            let lines = wrap_styled_spans(&spans, &[], &[], width);
            out.push(RenderedBlock::Text(lines));
        }
    }
}

fn render_list_lines(
    ordered: bool,
    start: u32,
    items: &[ListItem],
    width: usize,
    depth: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let indent_str = "  ".repeat(depth);

    for (idx, item) in items.iter().enumerate() {
        let marker = if let Some(checked) = item.checked {
            if checked {
                "[x] ".to_string()
            } else {
                "[ ] ".to_string()
            }
        } else if ordered {
            format!("{}. ", start.saturating_add(idx as u32))
        } else {
            match depth {
                0 => "• ".to_string(),
                1 => "◦ ".to_string(),
                _ => "▪ ".to_string(),
            }
        };

        let marker_style = match item.checked {
            Some(true) => theme.success,
            Some(false) => theme.muted,
            None => theme.accent,
        };

        let marker_w = UnicodeWidthStr::width(marker.as_str());
        let first_prefix = vec![
            Span::raw(indent_str.clone()),
            Span::styled(marker, marker_style),
        ];
        let cont_indent = format!("{indent_str}{}", " ".repeat(marker_w));
        let cont_prefix = vec![Span::raw(cont_indent.clone())];

        if item.blocks.is_empty() {
            lines.push(Line::from(first_prefix));
            continue;
        }

        let mut used_marker = false;
        for child in &item.blocks {
            match child {
                BlockNode::Paragraph(inlines) if !used_marker => {
                    let wrapped = render_inlines_wrapped(
                        inlines,
                        &first_prefix,
                        &cont_prefix,
                        width,
                        theme.text,
                        theme,
                    );
                    lines.extend(wrapped);
                    used_marker = true;
                }
                BlockNode::List {
                    ordered: sub_ordered,
                    start: sub_start,
                    items: sub_items,
                } => {
                    if !used_marker {
                        lines.push(Line::from(first_prefix.clone()));
                        used_marker = true;
                    }
                    lines.extend(render_list_lines(
                        *sub_ordered,
                        *sub_start,
                        sub_items,
                        width,
                        depth + 1,
                        theme,
                    ));
                }
                other => {
                    let child_indent_w = UnicodeWidthStr::width(cont_indent.as_str());
                    let inner_w = width.saturating_sub(child_indent_w).max(MIN_RENDER_WIDTH);
                    let mut sub_blocks = Vec::new();
                    render_block(other, inner_w, depth + 1, theme, &mut sub_blocks);
                    let sub_lines = flatten_blocks(&sub_blocks);
                    for (line_i, line) in sub_lines.into_iter().enumerate() {
                        let mut spans = if !used_marker && line_i == 0 {
                            used_marker = true;
                            first_prefix.clone()
                        } else {
                            cont_prefix.clone()
                        };
                        spans.extend(line.spans);
                        lines.push(Line::from(spans));
                    }
                }
            }
        }
    }

    lines
}

fn render_code_block(
    lang: Option<&str>,
    text: &str,
    width: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let bar_style = theme.border;
    let code_style = theme.code;

    if let Some(lang) = lang.filter(|s| !s.is_empty()) {
        lines.push(Line::from(vec![
            Span::styled("│ ", bar_style),
            Span::styled(
                truncate_to_width(lang, width.saturating_sub(2)),
                theme.muted,
            ),
        ]));
    }

    let inner_w = width.saturating_sub(2).max(1);
    let raw_lines: Vec<&str> = if text.is_empty() {
        vec![""]
    } else {
        text.lines().collect()
    };

    for raw in raw_lines {
        // Expand tabs to 4 spaces so terminal widths are deterministic.
        let expanded = raw.replace('\t', "    ");
        if expanded.is_empty() {
            lines.push(Line::from(Span::styled("│", bar_style)));
            continue;
        }
        let chunks = hard_wrap_text(&expanded, inner_w);
        for chunk in chunks {
            lines.push(Line::from(vec![
                Span::styled("│ ", bar_style),
                Span::styled(chunk, code_style),
            ]));
        }
    }

    lines
}

fn render_quote_lines(children: &[BlockNode], width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let inner_w = width.saturating_sub(2).max(MIN_RENDER_WIDTH);
    let mut sub_blocks = Vec::new();
    for child in children {
        render_block(child, inner_w, 0, theme, &mut sub_blocks);
    }
    let sub_lines = flatten_blocks(&sub_blocks);
    let bar_style = theme.quote_bar;

    sub_lines
        .into_iter()
        .map(|line| {
            let mut spans = vec![Span::styled("▎ ", bar_style)];
            spans.extend(line.spans.into_iter().map(|s| {
                let is_plain_text = s.style.fg.is_none()
                    || s.style.fg == Some(Color::Reset)
                    || s.style.fg == theme.text.fg;
                let style = if is_plain_text {
                    s.style.add_modifier(Modifier::ITALIC)
                } else {
                    s.style
                };
                Span::styled(s.content, style)
            }));
            Line::from(spans)
        })
        .collect()
}

fn render_panel_lines(
    kind: &PanelKind,
    title: Option<&str>,
    children: &[BlockNode],
    width: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let border_style = theme.panel_border_style(kind);
    let title_style = border_style.add_modifier(Modifier::BOLD);

    let header_label = match title {
        Some(t) if !t.is_empty() => format!(" {}: {t} ", kind.label()),
        _ => format!(" {} ", kind.label()),
    };

    let inner_w = width.saturating_sub(4).max(1);
    let top_label_max = width.saturating_sub(4);
    let clipped_label = truncate_to_width(&header_label, top_label_max);
    let label_w = UnicodeWidthStr::width(clipped_label.as_str());
    let dashes_after = width.saturating_sub(3 + label_w);

    let mut lines = Vec::new();
    lines.push(Line::from(vec![
        Span::styled("╭─", border_style),
        Span::styled(clipped_label, title_style),
        Span::styled("─".repeat(dashes_after), border_style),
        Span::styled("╮", border_style),
    ]));

    let mut sub_blocks = Vec::new();
    for child in children {
        render_block(child, inner_w, 0, theme, &mut sub_blocks);
    }
    let body_lines = flatten_blocks(&sub_blocks);
    if body_lines.is_empty() {
        lines.push(Line::from(vec![
            Span::styled("│ ", border_style),
            Span::raw(" ".repeat(inner_w)),
            Span::styled(" │", border_style),
        ]));
    } else {
        for line in body_lines {
            let line_w = line_display_width(&line);
            let pad = inner_w.saturating_sub(line_w);
            let mut spans = vec![Span::styled("│ ", border_style)];
            spans.extend(line.spans);
            if pad > 0 {
                spans.push(Span::raw(" ".repeat(pad)));
            }
            spans.push(Span::styled(" │", border_style));
            lines.push(Line::from(spans));
        }
    }

    lines.push(Line::from(Span::styled(
        format!("╰{}╯", "─".repeat(width.saturating_sub(2))),
        border_style,
    )));
    lines
}

fn render_image_placeholder(
    filename: &str,
    img_w: Option<u32>,
    img_h: Option<u32>,
    width: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let label = match (img_w, img_h) {
        (Some(w), Some(h)) => format!("[image: {filename} {w}x{h}]"),
        _ => format!("[image: {filename}]"),
    };
    let box_w = width.clamp(MIN_RENDER_WIDTH, 68);
    let inner_w = box_w.saturating_sub(4).max(1);
    let text = truncate_to_width(&label, inner_w);
    let pad = inner_w.saturating_sub(UnicodeWidthStr::width(text.as_str()));

    vec![
        Line::from(Span::styled(
            format!("┌{}┐", "─".repeat(box_w.saturating_sub(2))),
            theme.border,
        )),
        Line::from(vec![
            Span::styled("│ ", theme.border),
            Span::styled(text, theme.info),
            Span::raw(" ".repeat(pad)),
            Span::styled(" │", theme.border),
        ]),
        Line::from(Span::styled(
            format!("└{}┘", "─".repeat(box_w.saturating_sub(2))),
            theme.border,
        )),
    ]
}

fn render_table_lines(rows: &[TableRow], width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let ncols = rows.iter().map(|r| r.cells.len()).max().unwrap_or(0);
    if ncols == 0 {
        return Vec::new();
    }

    // Separator `" │ "` takes 3 columns between adjacent columns.
    let sep_overhead = (ncols - 1) * 3;
    if width <= sep_overhead + ncols {
        // Extremely narrow viewport: stack each row cleanly rather than collapsing to 0-width cols.
        return render_stacked_table(rows, width, theme);
    }

    let available = width - sep_overhead;
    let col_widths = compute_table_column_widths(rows, ncols, available);

    let mut out = Vec::new();
    for (row_idx, row) in rows.iter().enumerate() {
        let is_header_row = !row.cells.is_empty() && row.cells.iter().all(|c| c.is_header);
        let base_style = if is_header_row {
            theme.table_header
        } else {
            theme.text
        };

        let mut rendered_cols: Vec<Vec<Line<'static>>> = Vec::with_capacity(ncols);
        let mut max_lines = 1_usize;

        for (col_idx, &col_w) in col_widths.iter().enumerate() {
            let cell_lines = match row.cells.get(col_idx) {
                Some(cell) => render_cell_lines(cell, col_w, base_style, theme),
                None => vec![Line::raw("")],
            };
            max_lines = max_lines.max(cell_lines.len());
            rendered_cols.push(cell_lines);
        }

        for line_i in 0..max_lines {
            let mut row_spans: Vec<Span<'static>> = Vec::new();
            for (col_idx, &col_w) in col_widths.iter().enumerate() {
                if col_idx > 0 {
                    row_spans.push(Span::styled(" │ ", theme.border));
                }
                if let Some(cell_line) = rendered_cols[col_idx].get(line_i) {
                    let used = line_display_width(cell_line);
                    row_spans.extend(cell_line.spans.iter().cloned());
                    if used < col_w {
                        row_spans.push(Span::raw(" ".repeat(col_w - used)));
                    }
                } else {
                    row_spans.push(Span::raw(" ".repeat(col_w)));
                }
            }
            out.push(Line::from(row_spans));
        }

        // Draw divider right beneath header row(s).
        if is_header_row && row_idx + 1 < rows.len() {
            let divider: String = col_widths
                .iter()
                .map(|&w| "─".repeat(w))
                .collect::<Vec<_>>()
                .join("─┼─");
            out.push(Line::from(Span::styled(divider, theme.border)));
        }
    }

    out
}

fn render_stacked_table(rows: &[TableRow], width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for (idx, row) in rows.iter().enumerate() {
        if idx > 0 {
            out.push(Line::from(Span::styled("─".repeat(width), theme.border)));
        }
        for cell in &row.cells {
            let style = if cell.is_header {
                theme.table_header
            } else {
                theme.text
            };
            out.extend(render_cell_lines(cell, width, style, theme));
        }
    }
    out
}

fn compute_table_column_widths(rows: &[TableRow], ncols: usize, available: usize) -> Vec<usize> {
    let mut natural = vec![1_usize; ncols];
    for row in rows {
        for (col_idx, cell) in row.cells.iter().enumerate().take(ncols) {
            let text: String = cell
                .blocks
                .iter()
                .map(BlockNode::plain_text)
                .collect::<Vec<_>>()
                .join(" ");
            let longest_line = text.lines().map(UnicodeWidthStr::width).max().unwrap_or(0);
            natural[col_idx] = natural[col_idx].max(longest_line).max(1);
        }
    }

    let sum_natural: usize = natural.iter().sum();
    if sum_natural <= available {
        return natural;
    }

    // Fit proportionally into `available`, guaranteeing every column gets at least `min_col`.
    let min_col = (available / ncols).clamp(1, 6);
    let mut widths = vec![min_col; ncols];
    let mut remaining = available.saturating_sub(min_col * ncols);

    // Distribute remaining space proportional to how much each column exceeds `min_col`.
    let excesses: Vec<usize> = natural.iter().map(|&n| n.saturating_sub(min_col)).collect();
    let total_excess: usize = excesses.iter().sum();

    if total_excess > 0 && remaining > 0 {
        for (col_idx, &excess) in excesses.iter().enumerate() {
            let share = (remaining * excess) / total_excess;
            let capped = share.min(excess);
            widths[col_idx] += capped;
        }
        let allocated: usize = widths.iter().sum();
        remaining = available.saturating_sub(allocated);
    }

    // Give leftover rounding cells to the widest still-truncated columns.
    while remaining > 0 {
        let mut best: Option<(usize, usize)> = None;
        for col_idx in 0..ncols {
            let deficit = natural[col_idx].saturating_sub(widths[col_idx]);
            if deficit > 0 && best.is_none_or(|(_, d)| deficit > d) {
                best = Some((col_idx, deficit));
            }
        }
        if let Some((col_idx, _)) = best {
            widths[col_idx] += 1;
            remaining -= 1;
        } else {
            break;
        }
    }

    widths
}

fn render_cell_lines(
    cell: &TableCell,
    col_w: usize,
    base_style: Style,
    theme: &Theme,
) -> Vec<Line<'static>> {
    if cell.blocks.is_empty() {
        return vec![Line::raw("")];
    }

    let mut lines = Vec::new();
    for block in &cell.blocks {
        match block {
            BlockNode::Paragraph(inlines)
            | BlockNode::Heading {
                content: inlines, ..
            } => {
                lines.extend(render_inlines_wrapped(
                    inlines,
                    &[],
                    &[],
                    col_w,
                    base_style,
                    theme,
                ));
            }
            other => {
                let mut sub = Vec::new();
                render_block(other, col_w, 0, theme, &mut sub);
                for line in flatten_blocks(&sub) {
                    // Ensure cell line strictly fits `col_w`.
                    let plain = line_plain_text(&line);
                    if UnicodeWidthStr::width(plain.as_str()) <= col_w {
                        lines.push(line);
                    } else {
                        for chunk in hard_wrap_text(&plain, col_w) {
                            lines.push(Line::from(Span::styled(chunk, base_style)));
                        }
                    }
                }
            }
        }
    }

    if lines.is_empty() {
        vec![Line::raw("")]
    } else {
        lines
    }
}

fn render_inlines_wrapped(
    inlines: &[Inline],
    first_prefix: &[Span<'static>],
    cont_prefix: &[Span<'static>],
    width: usize,
    base_style: Style,
    theme: &Theme,
) -> Vec<Line<'static>> {
    // Split on explicit HardBreak first.
    let mut logical_lines: Vec<Vec<Span<'static>>> = vec![Vec::new()];
    for inline in inlines {
        match inline {
            Inline::HardBreak => {
                logical_lines.push(Vec::new());
            }
            other => {
                let spans = inline_to_spans(other, base_style, theme);
                if let Some(last) = logical_lines.last_mut() {
                    last.extend(spans);
                }
            }
        }
    }

    let mut out = Vec::new();
    for (idx, spans) in logical_lines.iter().enumerate() {
        let prefix = if idx == 0 { first_prefix } else { cont_prefix };
        let wrapped = wrap_styled_spans(spans, prefix, cont_prefix, width);
        out.extend(wrapped);
    }
    out
}

fn inline_to_spans(inline: &Inline, base_style: Style, theme: &Theme) -> Vec<Span<'static>> {
    match inline {
        Inline::Text { text, marks } => {
            if text.is_empty() {
                return Vec::new();
            }
            let style = apply_marks(base_style, marks, theme);
            let display = if marks.code {
                format!("`{text}`")
            } else {
                text.clone()
            };
            vec![Span::styled(display, style)]
        }
        Inline::Mention { display, .. } => {
            vec![Span::styled(format!("@{display}"), theme.mention)]
        }
        Inline::Link { text, url, marks } => {
            let link_style = apply_marks(theme.link, marks, theme);
            let trimmed_text = text.trim();
            if trimmed_text.is_empty() || trimmed_text == url {
                vec![Span::styled(url.clone(), link_style)]
            } else {
                vec![
                    Span::styled(trimmed_text.to_string(), link_style),
                    Span::styled(format!(" ({url})"), theme.muted),
                ]
            }
        }
        Inline::Emoji { short_name, text } => {
            let glyph = text
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(short_name);
            vec![Span::styled(glyph.to_string(), base_style)]
        }
        Inline::Status { text, color } => {
            vec![Span::styled(
                format!("[{}]", text.to_ascii_uppercase()),
                theme.status_pill_style(color.as_deref()),
            )]
        }
        Inline::Date { timestamp } => {
            vec![Span::styled(timestamp.clone(), theme.date)]
        }
        Inline::HardBreak => Vec::new(),
    }
}

fn apply_marks(mut style: Style, marks: &TextMarks, theme: &Theme) -> Style {
    if marks.strong {
        style = style.add_modifier(Modifier::BOLD);
    }
    if marks.em {
        style = style.add_modifier(Modifier::ITALIC);
    }
    if marks.strike {
        style = style.add_modifier(Modifier::CROSSED_OUT);
    }
    if marks.underline {
        style = style.add_modifier(Modifier::UNDERLINED);
    }
    if marks.code
        && let Some(fg) = theme.code.fg
    {
        style = style.fg(fg);
    }
    style
}

/// Tokenized word/whitespace unit preserving style for Unicode-width aware line wrapping.
struct StyledToken {
    text: String,
    style: Style,
    width: usize,
    is_ws: bool,
}

fn tokenize_spans(spans: &[Span<'static>]) -> Vec<StyledToken> {
    let mut tokens = Vec::new();
    for span in spans {
        let style = span.style;
        let content = span.content.as_ref();
        let mut cur = String::new();
        let mut cur_ws: Option<bool> = None;

        for grapheme in content.graphemes(true) {
            let is_ws = grapheme.chars().all(char::is_whitespace);
            if cur_ws == Some(is_ws) {
                cur.push_str(grapheme);
            } else {
                if !cur.is_empty() {
                    let w = UnicodeWidthStr::width(cur.as_str());
                    tokens.push(StyledToken {
                        text: std::mem::take(&mut cur),
                        style,
                        width: w,
                        is_ws: cur_ws.unwrap_or(false),
                    });
                }
                cur.push_str(grapheme);
                cur_ws = Some(is_ws);
            }
        }
        if !cur.is_empty() {
            let w = UnicodeWidthStr::width(cur.as_str());
            tokens.push(StyledToken {
                text: cur,
                style,
                width: w,
                is_ws: cur_ws.unwrap_or(false),
            });
        }
    }
    tokens
}

fn wrap_styled_spans(
    spans: &[Span<'static>],
    first_prefix: &[Span<'static>],
    cont_prefix: &[Span<'static>],
    width: usize,
) -> Vec<Line<'static>> {
    let tokens = tokenize_spans(spans);
    let first_pw: usize = first_prefix
        .iter()
        .map(|s| UnicodeWidthStr::width(s.content.as_ref()))
        .sum();
    let cont_pw: usize = cont_prefix
        .iter()
        .map(|s| UnicodeWidthStr::width(s.content.as_ref()))
        .sum();

    if tokens.is_empty() {
        if first_prefix.is_empty() {
            return vec![Line::raw("")];
        }
        return vec![Line::from(first_prefix.to_vec())];
    }

    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut current: Vec<Span<'static>> = first_prefix.to_vec();
    let mut used = first_pw;
    let mut line_has_content = false;
    let max_cont_body = width.saturating_sub(cont_pw).max(1);

    for token in tokens {
        // Collapse/skip leading whitespace on wrapped continuation lines.
        if token.is_ws && !line_has_content {
            continue;
        }

        if used + token.width <= width {
            push_merged_span(&mut current, &token.text, token.style);
            used += token.width;
            if !token.is_ws {
                line_has_content = true;
            }
            continue;
        }

        // Token does not fit on the current line.
        if token.is_ws {
            // Break the line cleanly and drop trailing whitespace.
            trim_trailing_whitespace(&mut current);
            lines.push(Line::from(current));
            current = cont_prefix.to_vec();
            used = cont_pw;
            line_has_content = false;
            continue;
        }

        if line_has_content {
            // Move to next line first so whole words wrap cleanly when possible.
            trim_trailing_whitespace(&mut current);
            lines.push(Line::from(current));
            current = cont_prefix.to_vec();
            used = cont_pw;
            line_has_content = false;

            if used + token.width <= width {
                push_merged_span(&mut current, &token.text, token.style);
                used += token.width;
                line_has_content = true;
                continue;
            }
        }

        // Token itself is wider than a single line: split on grapheme boundaries.
        let avail_first = width.saturating_sub(used).max(1);
        let chunks = hard_wrap_text_first_and_rest(&token.text, avail_first, max_cont_body);
        for (idx, chunk) in chunks.into_iter().enumerate() {
            if idx > 0 {
                lines.push(Line::from(current));
                current = cont_prefix.to_vec();
                used = cont_pw;
            }
            let cw = UnicodeWidthStr::width(chunk.as_str());
            push_merged_span(&mut current, &chunk, token.style);
            used += cw;
            line_has_content = true;
        }
    }

    if line_has_content || lines.is_empty() {
        trim_trailing_whitespace(&mut current);
        lines.push(Line::from(current));
    }

    lines
}

fn push_merged_span(spans: &mut Vec<Span<'static>>, text: &str, style: Style) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = spans.last_mut()
        && last.style == style
    {
        last.content.to_mut().push_str(text);
        return;
    }
    spans.push(Span::styled(text.to_string(), style));
}

fn trim_trailing_whitespace(spans: &mut Vec<Span<'static>>) {
    while let Some(last) = spans.last_mut() {
        let trimmed_len = last.content.trim_end().len();
        if trimmed_len == 0 {
            spans.pop();
        } else {
            if trimmed_len < last.content.len() {
                last.content.to_mut().truncate(trimmed_len);
            }
            break;
        }
    }
}

fn hard_wrap_text(text: &str, max_cols: usize) -> Vec<String> {
    hard_wrap_text_first_and_rest(text, max_cols, max_cols)
}

fn hard_wrap_text_first_and_rest(text: &str, first_cols: usize, rest_cols: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut cur = String::new();
    let mut used = 0_usize;
    let mut limit = first_cols.max(1);

    for grapheme in text.graphemes(true) {
        let gw = UnicodeWidthStr::width(grapheme);
        if used > 0 && used + gw > limit {
            chunks.push(std::mem::take(&mut cur));
            used = 0;
            limit = rest_cols.max(1);
        }
        cur.push_str(grapheme);
        used += gw;
    }

    if !cur.is_empty() || chunks.is_empty() {
        chunks.push(cur);
    }
    chunks
}

fn line_display_width(line: &Line<'_>) -> usize {
    line.spans
        .iter()
        .map(|s| UnicodeWidthStr::width(s.content.as_ref()))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::wiki::parse_wiki;
    use crate::ui::theme::{ColorDepth, ThemeKind};

    #[test]
    fn quote_blocks_italicize_plain_text_for_all_theme_depths() {
        let doc = parse_wiki("bq. Quoted plain text with [~alice] and {{inline_code}}.");
        for (kind, depth) in [
            (ThemeKind::Dark, ColorDepth::Rgb),
            (ThemeKind::Dark, ColorDepth::Indexed256),
            (ThemeKind::Dark, ColorDepth::Ansi16),
            (ThemeKind::Light, ColorDepth::Rgb),
            (ThemeKind::Light, ColorDepth::Indexed256),
            (ThemeKind::Light, ColorDepth::Ansi16),
        ] {
            let theme = Theme::for_kind_and_depth(kind, depth);
            let blocks = render_doc(&doc, 80, &theme);
            let lines = flatten_blocks(&blocks);
            let spans: Vec<_> = lines.iter().flat_map(|l| l.spans.iter()).collect();

            let plain_span = spans
                .iter()
                .find(|s| s.content.contains("Quoted"))
                .expect("quote plain text span");
            assert!(
                plain_span.style.add_modifier.contains(Modifier::ITALIC),
                "expected plain quote text to be italic for {kind:?}/{depth:?}: {:?}",
                plain_span.style
            );

            let mention_span = spans
                .iter()
                .find(|s| s.content.contains("@alice"))
                .expect("quote mention span");
            assert_eq!(mention_span.style.fg, theme.mention.fg);
            assert!(
                !mention_span.style.add_modifier.contains(Modifier::ITALIC),
                "colored mention inside quote should keep non-italic mention style for {kind:?}/{depth:?}"
            );

            let code_span = spans
                .iter()
                .find(|s| s.content.contains("inline_code"))
                .expect("quote code span");
            assert_eq!(code_span.style.fg, theme.code.fg);
            assert!(
                !code_span.style.add_modifier.contains(Modifier::ITALIC),
                "colored code inside quote should keep non-italic code style for {kind:?}/{depth:?}"
            );
        }
    }

    #[test]
    fn wrapped_output_never_exceeds_target_width_with_vietnamese_and_emoji() {
        let wiki = "\
h2. Sửa lỗi hiển thị danh sách khi tên dài có dấu 🚀🎉

Đây là mô tả rất dài với tiếng Việt có dấu đầy đủ như *Khách sạn Sài Gòn*, _Đà Nẵng_, {{https://very-long-internal-host.example.internal/api/v3/bookings/overflow/check?lang=vi}} và [~minh].

||Trình duyệt||Kích thước||Kết quả||Ghi chú||
|Chrome 131|1280x720|Tràn cột|Khách sạn Hương Sen Đà Lạt bị cắt chữ ở cột khách 🚀|
|Safari 18|390x844|Clipped|Cần kiểm tra lại với [~alice] và [~lan]|

!screenshot-vietnamese.png|width=1280,height=720!
";
        let doc = parse_wiki(wiki);
        for width in [60_u16, 100, 140] {
            let rendered = render_doc_plain(&doc, width);
            for line in rendered.lines() {
                let w = UnicodeWidthStr::width(line);
                assert!(
                    w <= usize::from(width),
                    "line exceeded width {width} (got {w}): {line:?}"
                );
            }
            assert!(rendered.contains("[image: screenshot-vietnamese.png 1280x720]"));
        }
    }
}
