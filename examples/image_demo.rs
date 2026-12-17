//! Image protocol spike for `jtui` (M0).
//!
//! Loads `docs/design/probe.png`, detects the best terminal graphics protocol
//! via `ratatui-image` (falling back to Unicode half-blocks when querying fails
//! or stdio is not a TTY), and renders the image with a status caption.

use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::time::Duration;

use color_eyre::eyre::{Result, WrapErr};
use crossterm::cursor::{Hide, Show};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use jtui::app::terminal::init_fullscreen_terminal;
use jtui::media::{detect_picker as detect_terminal_picker, fallback_halfblocks_picker};
use ratatui::backend::{CrosstermBackend, TestBackend};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::{Frame, Terminal};
use ratatui_image::StatefulImage;
use ratatui_image::picker::{Picker, ProtocolType};
use ratatui_image::protocol::StatefulProtocol;

const PROBE_REL_PATH: &str = "docs/design/probe.png";

struct DemoCaption {
    protocol: ProtocolType,
    font_width: u16,
    font_height: u16,
    image_width: u32,
    image_height: u32,
    fallback_note: Option<String>,
}

/// RAII guard that always restores terminal state on normal exit or early error.
struct TerminalGuard {
    in_alt_screen: bool,
}

impl TerminalGuard {
    fn enter_raw() -> Result<Self> {
        enable_raw_mode().wrap_err("failed to enable terminal raw mode")?;
        Ok(Self {
            in_alt_screen: false,
        })
    }

    fn enter_alternate_screen(&mut self) -> Result<()> {
        execute!(io::stdout(), EnterAlternateScreen, Hide)
            .wrap_err("failed to enter alternate screen")?;
        self.in_alt_screen = true;
        Ok(())
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if self.in_alt_screen {
            restore_terminal();
        } else {
            let _ = disable_raw_mode();
            let _ = execute!(io::stdout(), Show);
        }
    }
}

fn restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(io::stdout(), LeaveAlternateScreen, Show);
}

fn install_panic_hook() {
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        restore_terminal();
        previous_hook(panic_info);
    }));
}

fn resolve_probe_path() -> PathBuf {
    let local = Path::new(PROBE_REL_PATH);
    if local.exists() {
        return local.to_path_buf();
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join(PROBE_REL_PATH)
}

fn detect_picker() -> (Picker, Option<String>) {
    let init = detect_terminal_picker("auto");
    let picker = init.picker.unwrap_or_else(fallback_halfblocks_picker);
    (picker, init.fallback_warning)
}

fn render_frame(frame: &mut Frame<'_>, image_state: &mut StatefulProtocol, caption: &DemoCaption) {
    let outer = Block::default()
        .title(" jtui — image protocol spike ")
        .borders(Borders::ALL);
    let inner = outer.inner(frame.area());
    frame.render_widget(outer, frame.area());

    let chunks = Layout::vertical([Constraint::Min(3), Constraint::Length(3)]).split(inner);

    let image_widget = StatefulImage::default();
    frame.render_stateful_widget(image_widget, chunks[0], image_state);

    let mut status_spans = vec![
        Span::styled("Protocol: ", Style::default().add_modifier(Modifier::BOLD)),
        Span::styled(
            format!("{:?}", caption.protocol),
            Style::default().fg(Color::Cyan),
        ),
        Span::raw("  |  "),
        Span::styled("Font size: ", Style::default().add_modifier(Modifier::BOLD)),
        Span::raw(format!("{}x{} px", caption.font_width, caption.font_height)),
        Span::raw("  |  "),
        Span::styled("Image: ", Style::default().add_modifier(Modifier::BOLD)),
        Span::raw(format!(
            "{}x{} px",
            caption.image_width, caption.image_height
        )),
    ];
    if let Some(note) = &caption.fallback_note {
        status_spans.push(Span::raw("  |  "));
        status_spans.push(Span::styled(
            note.as_str(),
            Style::default().fg(Color::Yellow),
        ));
    }

    let lines = vec![
        Line::from(status_spans),
        Line::from(vec![
            Span::raw("Source: "),
            Span::styled(PROBE_REL_PATH, Style::default().fg(Color::Green)),
            Span::raw("  |  Press "),
            Span::styled("q", Style::default().add_modifier(Modifier::BOLD)),
            Span::raw(" or "),
            Span::styled("Esc", Style::default().add_modifier(Modifier::BOLD)),
            Span::raw(" to quit"),
        ]),
    ];

    let footer = Paragraph::new(lines).block(Block::default().borders(Borders::TOP));
    frame.render_widget(footer, chunks[1]);
}

fn main() -> Result<()> {
    color_eyre::install()?;
    install_panic_hook();

    let probe_path = resolve_probe_path();
    let dyn_img = image::ImageReader::open(&probe_path)
        .with_context(|| format!("failed to open {}", probe_path.display()))?
        .decode()
        .with_context(|| format!("failed to decode {}", probe_path.display()))?;

    let image_width = dyn_img.width();
    let image_height = dyn_img.height();

    let is_tty = io::stdout().is_terminal() && io::stdin().is_terminal();

    if !is_tty {
        let (picker, fallback_note) = detect_picker();
        let font_size = picker.font_size();
        let caption = DemoCaption {
            protocol: picker.protocol_type(),
            font_width: font_size.width,
            font_height: font_size.height,
            image_width,
            image_height,
            fallback_note,
        };
        let mut image_state = picker.new_resize_protocol(dyn_img);
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend)?;
        terminal.draw(|frame| render_frame(frame, &mut image_state, &caption))?;
        println!(
            "Non-TTY fallback rendered {PROBE_REL_PATH} ({}x{} px) with protocol={:?}, font_size={}x{} px.",
            caption.image_width,
            caption.image_height,
            caption.protocol,
            caption.font_width,
            caption.font_height
        );
        return Ok(());
    }

    let mut guard = TerminalGuard::enter_raw()?;

    // Query protocol capabilities before entering the alternate screen.
    let (picker, fallback_note) = detect_picker();
    let font_size = picker.font_size();
    let caption = DemoCaption {
        protocol: picker.protocol_type(),
        font_width: font_size.width,
        font_height: font_size.height,
        image_width,
        image_height,
        fallback_note,
    };

    let mut image_state = picker.new_resize_protocol(dyn_img);

    guard.enter_alternate_screen()?;
    let backend = CrosstermBackend::new(io::stdout());
    let (mut terminal, _viewport_init) = init_fullscreen_terminal(backend)?;

    let mut needs_redraw = true;
    loop {
        if needs_redraw {
            terminal.draw(|frame| render_frame(frame, &mut image_state, &caption))?;
            needs_redraw = false;
        }

        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                    KeyCode::Char('q' | 'Q') | KeyCode::Esc => break,
                    KeyCode::Char('c' | 'C') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        break;
                    }
                    _ => {}
                },
                Event::Resize(_, _) => {
                    needs_redraw = true;
                }
                _ => {}
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_probe_png_with_halfblocks_backend() {
        let probe_path = resolve_probe_path();
        let dyn_img = image::ImageReader::open(&probe_path)
            .expect("probe.png should exist")
            .decode()
            .expect("probe.png should decode");

        let picker = Picker::halfblocks();
        let font_size = picker.font_size();
        let caption = DemoCaption {
            protocol: picker.protocol_type(),
            font_width: font_size.width,
            font_height: font_size.height,
            image_width: dyn_img.width(),
            image_height: dyn_img.height(),
            fallback_note: Some("test backend".to_string()),
        };

        let mut image_state = picker.new_resize_protocol(dyn_img);
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).expect("test terminal should initialize");
        terminal
            .draw(|frame| render_frame(frame, &mut image_state, &caption))
            .expect("frame should draw");

        let buffer = terminal.backend().buffer();
        let rendered: String = buffer
            .content()
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect();
        assert!(rendered.contains("Halfblocks"));
        assert!(rendered.contains("Font size:"));
    }
}
