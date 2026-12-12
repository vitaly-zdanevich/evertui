use crate::app::{
    App, FocusTarget, LayoutGeometry, ModalState, NotebookPickerModal, PreferencesModal,
    PromptKind, RawEnmlModal, SaveIndicator, TagEditorModal, TagModalRow, TextPromptModal,
};
use crate::domain::{LeftPanelWidthCols, MAX_LEFT_TITLES};
use crate::enml::PreparedNoteDocument;
use crate::search::ParsedSearch;
use crate::vim_pane::is_basic_tty_term;
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, List, ListItem, ListState, Paragraph, Widget, Wrap};
use std::sync::LazyLock;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Dark green of an added line of a diff, like in the notes of Wikipedia diffs: #004800, darker
/// than 22, the darkest green of the 256 colors.
const ADDED_LINE_GREEN: [u8; 3] = [0x00, 0x48, 0x00];

/// Whether evertui runs in the Linux console. It has only 8 colors for backgrounds, and paints
/// the dark green of added lines black; so evertui sets its green to that dark green on start,
/// see [`LINUX_CONSOLE_SET_GREEN`], and draws green text light green there.
pub static LINUX_CONSOLE: LazyLock<bool> =
    LazyLock::new(|| std::env::var("TERM").is_ok_and(|term| term.trim() == "linux"));

/// Sets green, color 2 of the Linux console, to the dark green of added lines: OSC P.
pub static LINUX_CONSOLE_SET_GREEN: LazyLock<String> = LazyLock::new(|| {
    let [r, g, b] = ADDED_LINE_GREEN;
    format!("\x1b]P2{r:02x}{g:02x}{b:02x}")
});

/// Gives the Linux console its own colors back - those of `setvtrgb`, if it was run: OSC R.
pub const LINUX_CONSOLE_RESET_PALETTE: &str = "\x1b]R";

/// Background of an added line of a diff. In a terminal of 16 colors it is green: the dark green
/// in the Linux console, and the green of the terminal in others.
static ADDED_LINE_BG: LazyLock<Color> = LazyLock::new(|| {
    if is_basic_tty_term(std::env::var("TERM").ok().as_deref()) {
        Color::Green
    } else {
        let [r, g, b] = ADDED_LINE_GREEN;
        Color::Rgb(r, g, b)
    }
});

/// `+`, `-`, and `|` only. Unicode box drawing fails the Linux TTY ASCII check.
const ASCII_BORDER: ratatui::symbols::border::Set<'static> = ratatui::symbols::border::Set {
    top_left: "+",
    top_right: "+",
    bottom_left: "+",
    bottom_right: "+",
    vertical_left: "|",
    vertical_right: "|",
    horizontal_top: "-",
    horizontal_bottom: "-",
};

const SPINNER_FRAMES: &[&str] = &["|", "/", "-", "\\"];
const BAR_FRAMES: &[&str] = &[
    "[==    ]", "[ ==   ]", "[  ==  ]", "[   == ]", "[  ==  ]", "[ ==   ]",
];

pub fn render(frame: &mut Frame<'_>, app: &mut App) {
    let area = frame.area();
    let mut geom = LayoutGeometry {
        terminal_width: area.width,
        ..LayoutGeometry::default()
    };

    let root_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(6),
            Constraint::Length(1),
        ])
        .split(area);

    render_top_bar(frame, app, root_chunks[0], &mut geom);
    render_main_split(frame, app, root_chunks[1], &mut geom);
    render_footer_bar(frame, app, root_chunks[2]);

    render_modal(frame, app, area, &mut geom);
    if *LINUX_CONSOLE {
        fit_greens_to_linux_console(frame.buffer_mut());
    }

    app.geometry = geom;
    app.sync_vim_size();
}

/// In the Linux console, green is the dark green of added lines, see [`LINUX_CONSOLE`]: draws
/// green text light green - of its own color, 10 - and black text on green white, so that both
/// stay readable. Also in Vim.
fn fit_greens_to_linux_console(buf: &mut Buffer) {
    for cell in &mut buf.content {
        if cell.fg == Color::Green {
            cell.fg = Color::LightGreen;
        } else if cell.fg == Color::Black && cell.bg == Color::Green {
            cell.fg = Color::White;
        }
    }
}

fn render_top_bar(frame: &mut Frame<'_>, app: &App, area: Rect, geom: &mut LayoutGeometry) {
    let toggle_label = if app.left_panel_visible {
        " << Hide "
    } else {
        " >> Titles "
    };
    let toggle_w = u16::try_from(toggle_label.width()).unwrap_or(11);

    let status_spans = build_status_spans(app);
    let status_w = u16::try_from(
        status_spans
            .iter()
            .map(|s| s.content.width())
            .sum::<usize>()
            .saturating_add(1),
    )
    .unwrap_or(20)
    .min(area.width.saturating_sub(toggle_w + 10));

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(toggle_w),
            Constraint::Min(10),
            Constraint::Length(status_w),
        ])
        .split(area);

    geom.toggle_left_btn = cols[0];
    geom.search_bar = cols[1];

    let toggle_style = Style::default()
        .fg(Color::Black)
        .bg(Color::Cyan)
        .add_modifier(Modifier::BOLD);
    frame.render_widget(
        Paragraph::new(Span::styled(toggle_label, toggle_style)),
        cols[0],
    );

    let search_focused = app.focus == FocusTarget::SearchInput;
    let search_prefix = if search_focused {
        " / "
    } else {
        " Search (/): "
    };
    let display_query = if search_focused {
        &app.search_input.text
    } else if app.active_query.is_empty() {
        "tag:... notebook:... (t: / n: / t ... / n ...)"
    } else {
        &app.active_query
    };

    let bar_bg = if search_focused {
        Color::Blue
    } else {
        Color::Black
    };

    let query_style = if search_focused {
        Style::default()
            .fg(Color::White)
            .bg(bar_bg)
            .add_modifier(Modifier::BOLD)
    } else if app.active_query.is_empty() {
        Style::default().fg(Color::DarkGray).bg(bar_bg)
    } else {
        Style::default().fg(Color::Yellow).bg(bar_bg)
    };

    let mut search_spans = vec![
        Span::styled(
            search_prefix,
            Style::default()
                .fg(if search_focused {
                    Color::Yellow
                } else {
                    Color::Cyan
                })
                .bg(bar_bg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(display_query, query_style),
    ];

    if search_focused && !app.search_input.text.trim().is_empty() {
        let parsed = ParsedSearch::parse(&app.search_input.text);
        let mut chips = Vec::new();
        if let Some(nb) = &parsed.notebook {
            chips.push(format!("nb={nb}"));
        }
        for tg in &parsed.tags {
            let sign = if tg.negated { "-" } else { "#" };
            chips.push(format!("{sign}{}", tg.name));
        }
        if !chips.is_empty() {
            search_spans.push(Span::styled(
                format!("  ({})", chips.join(" ")),
                Style::default().fg(Color::Green).bg(bar_bg),
            ));
        }
    }

    let search_bar_widget =
        Paragraph::new(Line::from(search_spans)).style(Style::default().bg(bar_bg));
    frame.render_widget(search_bar_widget, cols[1]);

    if search_focused && matches!(app.modal, ModalState::None) {
        let prefix_w = u16::try_from(search_prefix.width()).unwrap_or(3);
        let cursor_prefix: String = app
            .search_input
            .text
            .chars()
            .take(app.search_input.cursor_chars)
            .collect();
        let cursor_x = cols[1]
            .x
            .saturating_add(prefix_w)
            .saturating_add(u16::try_from(cursor_prefix.width()).unwrap_or(0))
            .min(cols[1].x + cols[1].width.saturating_sub(1));
        frame.set_cursor_position((cursor_x, cols[1].y));
    }

    frame.render_widget(
        Paragraph::new(Line::from(status_spans)).style(Style::default().bg(Color::Black)),
        cols[2],
    );
}

fn build_status_spans(app: &App) -> Vec<Span<'static>> {
    match &app.save_indicator {
        SaveIndicator::Saving { label, .. } => {
            let sp = SPINNER_FRAMES[app.anim_tick % SPINNER_FRAMES.len()];
            let bar = BAR_FRAMES[(app.anim_tick / 2) % BAR_FRAMES.len()];
            vec![Span::styled(
                format!(" {sp} {label} {bar} "),
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )]
        }
        SaveIndicator::Saved { label, .. } => vec![Span::styled(
            format!(" [OK] {label} "),
            Style::default()
                .fg(Color::Black)
                .bg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )],
        SaveIndicator::Failed { message, .. } => vec![Span::styled(
            format!(" [ERR] {} ", truncate_ascii_dots(message, 36)),
            Style::default()
                .fg(Color::White)
                .bg(Color::Red)
                .add_modifier(Modifier::BOLD),
        )],
        SaveIndicator::Idle => {
            if let Some(err) = &app.status_error {
                vec![Span::styled(
                    format!(" [!] {} ", truncate_ascii_dots(err, 38)),
                    Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
                )]
            } else if app.unsynced_count() > 0 {
                let n = app.unsynced_count();
                vec![Span::styled(
                    format!(
                        " [!] {n} note{} not saved to Evernote yet ",
                        if n == 1 { "" } else { "s" }
                    ),
                    Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
                )]
            } else if app.loading_list {
                let sp = SPINNER_FRAMES[app.anim_tick % SPINNER_FRAMES.len()];
                vec![Span::styled(
                    format!(" {sp} Syncing... "),
                    Style::default().fg(Color::Cyan),
                )]
            } else {
                vec![Span::styled(
                    format!(" {}/{} notes ", app.notes.len(), app.total_matching),
                    Style::default().fg(Color::Gray),
                )]
            }
        }
    }
}

fn render_main_split(frame: &mut Frame<'_>, app: &mut App, area: Rect, geom: &mut LayoutGeometry) {
    geom.split_y_range = (area.y, area.y.saturating_add(area.height));

    if app.left_panel_visible {
        let clamped_left = LeftPanelWidthCols::new(app.left_width.get(), area.width);
        let panes = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(clamped_left.get()),
                Constraint::Length(1),
                Constraint::Min(20),
            ])
            .split(area);

        render_left_titles_panel(frame, app, panes[0], geom);
        geom.separator_x = Some(panes[1].x);
        render_right_note_panel(frame, app, panes[2], geom);
    } else {
        geom.left_titles_inner = None;
        geom.separator_x = None;
        render_right_note_panel(frame, app, area, geom);
    }
}

fn render_left_titles_panel(
    frame: &mut Frame<'_>,
    app: &App,
    area: Rect,
    geom: &mut LayoutGeometry,
) {
    let focused = app.focus == FocusTarget::LeftTitles;
    geom.left_titles_inner = Some(area);

    if app.notes.is_empty() {
        let msg = if app.loading_list {
            "Loading latest notes..."
        } else {
            "No matching notes."
        };
        frame.render_widget(
            Paragraph::new(msg).style(Style::default().fg(Color::DarkGray)),
            area,
        );
        return;
    }

    let max_title_cols = usize::from(area.width);
    let items: Vec<ListItem<'_>> = app
        .notes
        .iter()
        .take(MAX_LEFT_TITLES)
        .map(|note| {
            let clean_title = if note.title.trim().is_empty() {
                "(Untitled)".to_owned()
            } else {
                truncate_ascii_dots(&note.title, max_title_cols)
            };
            ListItem::new(Line::from(Span::raw(clean_title)))
        })
        .collect();

    let highlight_style = if focused {
        Style::default()
            .fg(Color::Black)
            .bg(Color::Cyan)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(Color::White)
            .bg(Color::Blue)
            .add_modifier(Modifier::BOLD)
    };

    // Start from last frame's scroll position; ratatui moves it only as far as needed to keep
    // the selection visible.
    let mut state = ListState::default()
        .with_offset(app.geometry.left_titles_offset)
        .with_selected(Some(app.selected_index));
    let list = List::new(items).highlight_style(highlight_style);
    frame.render_stateful_widget(list, area, &mut state);
    geom.left_titles_offset = state.offset();
}

/// Styled preview lines for the first `max_lines` lines of `markdown`, borrowing its text.
/// The lines of the indexes in `added_lines`, ascending, are added lines of a diff.
///
/// Each source line takes at least one screen row, so with `max_lines` = scroll + visible rows
/// no visible line is left out, and a long note costs no more per redraw than a short one.
fn preview_lines<'a>(
    markdown: &'a str,
    added_lines: &[usize],
    max_lines: usize,
    added_bg: Color,
) -> Vec<Line<'a>> {
    markdown
        .lines()
        .take(max_lines)
        .enumerate()
        .map(|(idx, line)| {
            let trimmed = line.trim();
            let style = if added_lines.binary_search(&idx).is_ok() {
                Style::default().fg(Color::White).bg(added_bg)
            } else if trimmed.starts_with("[Image: ") || trimmed.starts_with("[Attachment: ") {
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD)
            } else if trimmed.starts_with('#') {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::White)
            };
            Line::from(vec![Span::styled(" ", style), Span::styled(line, style)])
        })
        .collect()
}

/// Draws the text preview of `doc`, scrolled down by `scroll` rows.
fn render_preview(
    buf: &mut Buffer,
    area: Rect,
    doc: &PreparedNoteDocument,
    scroll: u16,
    added_bg: Color,
) {
    let visible = usize::from(scroll).saturating_add(usize::from(area.height));
    Paragraph::new(preview_lines(
        &doc.markdown,
        doc.added_lines(),
        visible,
        added_bg,
    ))
    .wrap(Wrap { trim: false })
    .scroll((scroll, 0))
    .render(area, buf);

    // The paragraph paints only the cells of the text: paint every row of an added line to its
    // end, as the diff does. Such a row is the one with at least one cell of that background.
    for y in area.top()..area.bottom() {
        if (area.left()..area.right()).any(|x| buf[(x, y)].bg == added_bg) {
            for x in area.left()..area.right() {
                buf[(x, y)].set_bg(added_bg);
            }
        }
    }
}

fn render_right_note_panel(
    frame: &mut Frame<'_>,
    app: &mut App,
    area: Rect,
    geom: &mut LayoutGeometry,
) {
    let focused = app.focus == FocusTarget::RightVim;
    let inner = area;

    if inner.height < 4 || inner.width < 10 {
        geom.vim_area = inner;
        return;
    }

    let max_header = inner.height.saturating_sub(1).max(1);
    let header_h = note_header_height(app, inner.width, max_header);
    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(header_h), Constraint::Min(1)])
        .split(inner);

    render_note_metadata_header(frame, app, sections[0], geom);
    geom.vim_area = sections[1];

    if let Some(vim) = &mut app.vim_session {
        vim.resize(sections[1].height, sections[1].width);
        vim.drain_output();
    }

    if let Some(vim) = &app.vim_session {
        let cursor = vim.render(sections[1], frame.buffer_mut());
        if focused
            && matches!(app.modal, ModalState::None)
            && let Some((cx, cy)) = cursor
        {
            frame.set_cursor_position((cx, cy));
        }
    } else if let Some(doc) = app.selected_prepared_doc() {
        if doc.markdown.is_empty() {
            frame.render_widget(
                Paragraph::new(" (Empty note - press Enter to edit in Vim)")
                    .style(Style::default().fg(Color::DarkGray)),
                sections[1],
            );
        } else {
            render_preview(
                frame.buffer_mut(),
                sections[1],
                doc,
                app.preview_scroll,
                *ADDED_LINE_BG,
            );
        }
    } else if app.loading_note_guid.is_some() {
        let sp = SPINNER_FRAMES[app.anim_tick % SPINNER_FRAMES.len()];
        frame.render_widget(
            Paragraph::new(format!(" {sp} Loading note content..."))
                .style(Style::default().fg(Color::Cyan)),
            sections[1],
        );
    } else {
        frame.render_widget(
            Paragraph::new(" Select a note on the left or press 'c' to create a new note.")
                .style(Style::default().fg(Color::DarkGray)),
            sections[1],
        );
    }
}

fn render_note_metadata_header(
    frame: &mut Frame<'_>,
    app: &App,
    area: Rect,
    geom: &mut LayoutGeometry,
) {
    geom.enml_hit = Rect::default();
    let Some(summary) = app.selected_summary() else {
        frame.render_widget(
            Paragraph::new(" No note selected").style(Style::default().fg(Color::DarkGray)),
            area,
        );
        return;
    };

    let detail = app.selected_detail();

    // Title (clickable to rename; wraps across multiple rows when long)
    let title_str = detail.map_or(summary.title.as_str(), |d| d.title.as_str());
    let title_lines = build_title_lines(title_str, area.width);
    let title_rows = u16::try_from(title_lines.len())
        .unwrap_or(1)
        .min(area.height);
    geom.title_hit = Rect {
        x: area.x,
        y: area.y,
        width: area.width,
        height: title_rows,
    };

    // Notebook + Tags (clickable ASCII badges)
    let nb_guid = detail
        .and_then(|d| d.notebook_guid.as_ref())
        .or(summary.notebook_guid.as_ref());
    let nb_name = app.notebook_name(nb_guid);
    let nb_badge = format!(" [Notebook: {nb_name} (n)] ");
    let nb_w = u16::try_from(nb_badge.width())
        .unwrap_or(16)
        .min(area.width);
    let nb_row_y = area.y.saturating_add(title_rows);
    geom.notebook_hit = Rect {
        x: area.x,
        y: nb_row_y,
        width: nb_w,
        height: 1,
    };

    let tags_display = match detail {
        Some(d) if !d.tag_names.is_empty() => d
            .tag_names
            .iter()
            .map(|t| format!("#{t}"))
            .collect::<Vec<_>>()
            .join(" "),
        Some(d) if !d.tag_guids.is_empty() => format!("{} tag(s)", d.tag_guids.len()),
        Some(_) => "(none)".to_owned(),
        None if !summary.tag_guids.is_empty() => format!("{} tag(s)", summary.tag_guids.len()),
        None => "(none)".to_owned(),
    };
    let tags_badge = format!("[Tags: {tags_display} + (t)]");
    geom.tags_hit = Rect {
        x: area.x.saturating_add(nb_w + 1).min(area.x + area.width),
        y: nb_row_y,
        width: area.width.saturating_sub(nb_w + 1),
        height: 1,
    };

    let line_nb_tags = Line::from(vec![
        Span::styled(
            nb_badge,
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            truncate_ascii_dots(
                &tags_badge,
                usize::from(area.width.saturating_sub(nb_w + 2)),
            ),
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
    ]);

    // Created | Updated | Attachments | Size. The source URL is one line below.
    let created = detail
        .and_then(|d| d.created)
        .or(summary.created)
        .map_or_else(|| "-".to_owned(), |ts| ts.format_datetime());
    let updated = detail
        .and_then(|d| d.updated)
        .or(summary.updated)
        .map_or_else(|| "-".to_owned(), |ts| ts.format_datetime());

    let mut meta_extra = Vec::new();
    if let Some(d) = detail {
        let imgs = d.image_count();
        let files = d.attachment_count();
        if imgs > 0 {
            meta_extra.push(format!("{imgs} img"));
        }
        if files > 0 {
            meta_extra.push(format!("{files} file"));
        }
        if let Some(len) = d.content_length.or(summary.content_length) {
            meta_extra.push(format_bytes(len));
        }
    }
    let extra_str = if meta_extra.is_empty() {
        String::new()
    } else {
        format!("  |  {}", meta_extra.join(" | "))
    };

    let mut line_dates = Line::from(vec![
        Span::styled(" Created: ", Style::default().fg(Color::DarkGray)),
        Span::styled(created, Style::default().fg(Color::Gray)),
        Span::styled("  |  Updated: ", Style::default().fg(Color::DarkGray)),
        Span::styled(updated, Style::default().fg(Color::Gray)),
        Span::styled(extra_str, Style::default().fg(Color::DarkGray)),
        Span::raw("  "),
    ]);
    // Clickable only when it fits on the row.
    let enml_x = u16::try_from(line_dates.width()).unwrap_or(u16::MAX);
    let enml_w = u16::try_from(ENML_BUTTON.width()).unwrap_or(u16::MAX);
    let dates_row_offset = title_rows.saturating_add(1);
    if area.height > dates_row_offset && enml_x.saturating_add(enml_w) <= area.width {
        line_dates.push_span(Span::styled(
            ENML_BUTTON,
            Style::default()
                .fg(Color::Magenta)
                .add_modifier(Modifier::BOLD),
        ));
        geom.enml_hit = Rect {
            x: area.x + enml_x,
            y: area.y + dates_row_offset,
            width: enml_w,
            height: 1,
        };
    }

    let meta_height = title_rows.saturating_add(2).min(area.height);
    let mut meta_lines = title_lines;
    meta_lines.push(line_nb_tags);
    meta_lines.push(line_dates);
    frame.render_widget(
        Paragraph::new(meta_lines),
        Rect {
            x: area.x,
            y: area.y,
            width: area.width,
            height: meta_height,
        },
    );

    if let Some(d) = detail {
        let url_area = Rect {
            x: area.x,
            y: area.y.saturating_add(meta_height),
            width: area.width,
            height: area.height.saturating_sub(meta_height),
        };
        geom.url_hit = url_area;
        if url_area.width > 0 && url_area.height > 0 {
            frame.render_widget(
                Paragraph::new(source_url_line(d.source_url.as_deref())),
                url_area,
            );
        }
    }
}

const ENML_BUTTON: &str = "[ENML (x)]";

fn note_header_height(app: &App, width: u16, max_rows: u16) -> u16 {
    let title_rows = app.selected_summary().map_or(1, |summary| {
        let title_str = app
            .selected_detail()
            .map_or(summary.title.as_str(), |d| d.title.as_str());
        u16::try_from(build_title_lines(title_str, width).len()).unwrap_or(1)
    });
    let extra_rows = if app.selected_detail().is_some() {
        3
    } else {
        2
    };
    title_rows.saturating_add(extra_rows).min(max_rows).max(1)
}

fn build_title_lines(title: &str, area_width: u16) -> Vec<Line<'static>> {
    const PREFIX: &str = " Title: ";
    const CONT_PREFIX: &str = " ";
    const SUFFIX: &str = "  [r]";
    const WRAPPED_SUFFIX: &str = " [r]";

    let max_w = usize::from(area_width).max(1);
    let label_style = Style::default().fg(Color::DarkGray);
    let title_style = Style::default()
        .fg(Color::White)
        .add_modifier(Modifier::BOLD);

    let mut rows: Vec<String> = vec![String::new()];
    let mut row_w = PREFIX.width().min(max_w);

    for raw_ch in title.chars() {
        let ch = if raw_ch.is_control() { ' ' } else { raw_ch };
        let cw = ch.width().unwrap_or(0);
        if !rows.last().is_none_or(String::is_empty) && row_w + cw > max_w {
            rows.push(String::new());
            row_w = CONT_PREFIX.width().min(max_w);
        }
        if let Some(last) = rows.last_mut() {
            last.push(ch);
        }
        row_w += cw;
    }

    let suffix_fits = row_w + SUFFIX.width() <= max_w;
    let total_text_rows = rows.len();
    let mut lines: Vec<Line<'static>> = rows
        .into_iter()
        .enumerate()
        .map(|(idx, text)| {
            let prefix_span = if idx == 0 {
                Span::styled(PREFIX, label_style)
            } else {
                Span::styled(CONT_PREFIX, label_style)
            };
            let mut spans = vec![prefix_span, Span::styled(text, title_style)];
            if idx + 1 == total_text_rows && suffix_fits {
                spans.push(Span::styled(SUFFIX, label_style));
            }
            Line::from(spans)
        })
        .collect();

    if !suffix_fits {
        lines.push(Line::from(Span::styled(WRAPPED_SUFFIX, label_style)));
    }
    lines
}

fn source_url_line(url: Option<&str>) -> Line<'static> {
    let body = url.unwrap_or("(none)").to_owned();
    Line::from(vec![
        Span::styled(" URL: ", Style::default().fg(Color::DarkGray)),
        Span::styled(body, Style::default().fg(Color::White)),
        Span::styled("  [u]", Style::default().fg(Color::DarkGray)),
    ])
}

fn render_footer_bar(frame: &mut Frame<'_>, app: &App, area: Rect) {
    let hints = match (&app.modal, app.focus) {
        (ModalState::TagEditor(_), _) => {
            " Space:Toggle tag | Type:Filter / new tag | Enter:Save tags | Esc:Cancel"
        }
        (ModalState::NotebookPicker(_), _) => {
            " Up/Down:Select | Type:Filter notebooks | Enter:Set notebook | Esc:Cancel"
        }
        (ModalState::TextPrompt(pm), _) => match pm.kind {
            PromptKind::SetSourceUrl => {
                " Enter:Save | empty Enter:Clear URL | Ctrl+U:Clear field | Esc:Cancel"
            }
            PromptKind::RenameNote | PromptKind::CreateNote => {
                " Enter:Confirm | Ctrl+U:Clear | Esc:Cancel"
            }
        },
        (ModalState::Preferences(_), _) => {
            " Space/Enter:Toggle checkbox | Up/Down:Select | Esc/p/q:Close preferences"
        }
        (ModalState::Help, _) => " Esc / Enter / q:Close help",
        (ModalState::RawEnml(_), _) => " j/k/PgUp/PgDn/g/G:Scroll | Esc/q/x:Close",
        (ModalState::None, FocusTarget::LeftTitles) => {
            " j/k/1-9:Select  Enter:Edit in Vim  /:Search  Alt+Left/Right:History  t:Tags  n:Notebook  r:Rename  u:URL  x:ENML  c:New  p:Prefs  b:Hide  ?:Help  q:Quit"
        }
        (ModalState::None, FocusTarget::SearchInput) => {
            " Enter:Run search | Syntax: tag:x  notebook:y  t:x  n:y  \"t x\"  \"n y\" | Alt+Left/Right:Word | Ctrl+W:Del word | Ctrl+U:Clear | Esc:Back"
        }
        (ModalState::None, FocusTarget::RightVim) if app.vim_session.is_none() => {
            " j/k/PgUp/PgDn:Scroll  1-9:Note  Enter:Edit in Vim  p:Prefs  Esc/Tab/h:Titles  t:Tags  n:Notebook  u:URL  x:ENML  q:Quit"
        }
        (ModalState::None, FocusTarget::RightVim) => {
            " :w:Save to Evernote | :q:Close Vim | Ctrl+\\ / Alt+h:Titles | F2:Toggle Left | F4:Tags | F5:Notebook | F7:Prefs | F8:URL | F9:ENML"
        }
    };

    let bar = Paragraph::new(Span::styled(
        truncate_ascii_dots(hints, usize::from(area.width)),
        Style::default().fg(Color::Gray).bg(Color::Black),
    ))
    .style(Style::default().bg(Color::Black));
    frame.render_widget(bar, area);
}

fn render_modal(frame: &mut Frame<'_>, app: &App, area: Rect, geom: &mut LayoutGeometry) {
    match &app.modal {
        ModalState::None => {
            geom.modal_area = None;
            geom.modal_inner = None;
        }
        ModalState::TagEditor(tm) => render_tag_modal(frame, app, tm, area, geom),
        ModalState::NotebookPicker(nm) => render_notebook_modal(frame, app, nm, area, geom),
        ModalState::TextPrompt(pm) => render_prompt_modal(frame, pm, area, geom),
        ModalState::Preferences(pm) => render_preferences_modal(frame, app, pm, area, geom),
        ModalState::RawEnml(m) => render_raw_enml_modal(frame, m, area, geom),
        ModalState::Help => render_help_modal(frame, area, geom),
    }
}

fn render_modal_surface(
    frame: &mut Frame<'_>,
    popup: Rect,
    title: Span<'_>,
    geom: &mut LayoutGeometry,
) -> Rect {
    frame.render_widget(Clear, popup);
    let block = Block::bordered()
        .border_set(ASCII_BORDER)
        .border_style(Style::default().fg(Color::Gray).bg(Color::Black))
        .style(Style::default().bg(Color::Black))
        .title(title);
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    geom.modal_area = Some(popup);
    geom.modal_inner = Some(inner);
    inner
}

fn render_tag_modal(
    frame: &mut Frame<'_>,
    app: &App,
    tm: &TagEditorModal,
    area: Rect,
    geom: &mut LayoutGeometry,
) {
    let popup = centered_rect(area, 62, 16);
    let inner = render_modal_surface(
        frame,
        popup,
        Span::styled(
            format!("Manage Tags - {}", truncate_ascii_dots(&tm.note_title, 36)),
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
        geom,
    );

    if inner.height < 3 {
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .split(inner);

    let active_summary = if tm.selected_tags.is_empty() {
        "Active: (none)".to_owned()
    } else {
        format!(
            "Active: {}",
            tm.selected_tags
                .iter()
                .map(|t| format!("#{t}"))
                .collect::<Vec<_>>()
                .join(" ")
        )
    };
    frame.render_widget(
        Paragraph::new(truncate_ascii_dots(
            &active_summary,
            usize::from(chunks[0].width),
        ))
        .style(Style::default().fg(Color::Green)),
        chunks[0],
    );

    let prompt = "Filter / New tag: ";
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(prompt, Style::default().fg(Color::Cyan)),
            Span::styled(&tm.filter.text, Style::default().fg(Color::White)),
        ])),
        chunks[1],
    );
    set_input_cursor(
        frame,
        chunks[1],
        prompt,
        &tm.filter.text,
        tm.filter.cursor_chars,
    );

    let rows = tm.visible_rows(&app.tags);
    let items: Vec<ListItem<'_>> = rows
        .iter()
        .map(|row| match row {
            TagModalRow::CreateNew(name) => ListItem::new(Line::from(vec![
                Span::styled(" [+] ", Style::default().fg(Color::Yellow)),
                Span::styled(
                    format!("Create & add tag \"{name}\""),
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ),
            ])),
            TagModalRow::Existing { name, checked } => {
                let box_span = if *checked {
                    Span::styled(" [x] ", Style::default().fg(Color::Green))
                } else {
                    Span::styled(" [ ] ", Style::default().fg(Color::DarkGray))
                };
                ListItem::new(Line::from(vec![box_span, Span::raw(name.clone())]))
            }
        })
        .collect();

    let mut state = ListState::default();
    if !items.is_empty() {
        state.select(Some(tm.cursor.min(items.len() - 1)));
    }
    let list = List::new(items).highlight_style(
        Style::default()
            .fg(Color::Black)
            .bg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    );
    frame.render_stateful_widget(list, chunks[2], &mut state);
}

fn render_notebook_modal(
    frame: &mut Frame<'_>,
    app: &App,
    nm: &NotebookPickerModal,
    area: Rect,
    geom: &mut LayoutGeometry,
) {
    let popup = centered_rect(area, 58, 16);
    let inner = render_modal_surface(
        frame,
        popup,
        Span::styled(
            format!("Set Notebook - {}", truncate_ascii_dots(&nm.note_title, 34)),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        geom,
    );

    if inner.height < 3 {
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .split(inner);

    let cur_name = app.notebook_name(nm.current_notebook.as_ref());
    frame.render_widget(
        Paragraph::new(format!("Current: {cur_name}")).style(Style::default().fg(Color::Gray)),
        chunks[0],
    );

    let prompt = "Filter: ";
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(prompt, Style::default().fg(Color::Cyan)),
            Span::styled(&nm.filter.text, Style::default().fg(Color::White)),
        ])),
        chunks[1],
    );
    set_input_cursor(
        frame,
        chunks[1],
        prompt,
        &nm.filter.text,
        nm.filter.cursor_chars,
    );

    let filtered = nm.filtered(&app.notebooks);
    let items: Vec<ListItem<'_>> = filtered
        .iter()
        .map(|nb| {
            let is_cur = nm.current_notebook.as_ref() == Some(&nb.guid);
            let marker = if is_cur { " * " } else { "   " };
            let label = match &nb.stack {
                Some(s) if !s.is_empty() => format!("{s} / {}", nb.name),
                _ => nb.name.clone(),
            };
            ListItem::new(Line::from(vec![
                Span::styled(
                    marker,
                    Style::default().fg(if is_cur {
                        Color::Yellow
                    } else {
                        Color::DarkGray
                    }),
                ),
                Span::raw(label),
            ]))
        })
        .collect();

    let mut state = ListState::default();
    if !items.is_empty() {
        state.select(Some(nm.cursor.min(items.len() - 1)));
    }
    let list = List::new(items).highlight_style(
        Style::default()
            .fg(Color::Black)
            .bg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    );
    frame.render_stateful_widget(list, chunks[2], &mut state);
}

fn render_prompt_modal(
    frame: &mut Frame<'_>,
    pm: &TextPromptModal,
    area: Rect,
    geom: &mut LayoutGeometry,
) {
    let prompt = match pm.kind {
        PromptKind::RenameNote => "",
        PromptKind::CreateNote => "Title: ",
        PromptKind::SetSourceUrl => "URL: ",
    };
    let target_width = u16::try_from(usize::from(area.width) * 80 / 100).unwrap_or(area.width);
    let popup_width = target_width.min(area.width.saturating_sub(2)).max(16);
    let inner_width = usize::from(popup_width.saturating_sub(2)).max(1);
    let (rows, cursor_row, cursor_col) =
        wrap_prompt_input(prompt, &pm.input.text, pm.input.cursor_chars, inner_width);
    let popup_height = u16::try_from(rows.len().saturating_add(2)).unwrap_or(u16::MAX);
    let popup = centered_rect(area, popup_width, popup_height);
    let title = match pm.kind {
        PromptKind::RenameNote => "Rename Note Title",
        PromptKind::CreateNote => "Create New Note",
        PromptKind::SetSourceUrl => "Source URL",
    };

    let inner = render_modal_surface(
        frame,
        popup,
        Span::styled(
            title,
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        geom,
    );

    if inner.height < 1 || inner.width < 1 {
        return;
    }

    let visible_h = usize::from(inner.height);
    let scroll = if cursor_row >= visible_h {
        cursor_row + 1 - visible_h
    } else {
        0
    };
    let lines: Vec<Line<'_>> = rows
        .iter()
        .enumerate()
        .skip(scroll)
        .take(visible_h)
        .map(|(idx, row_text)| {
            if idx == 0 {
                Line::from(vec![
                    Span::styled(prompt, Style::default().fg(Color::Cyan)),
                    Span::styled(row_text.as_str(), Style::default().fg(Color::White)),
                ])
            } else {
                Line::from(Span::styled(
                    row_text.as_str(),
                    Style::default().fg(Color::White),
                ))
            }
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);

    let cx = inner
        .x
        .saturating_add(u16::try_from(cursor_col).unwrap_or(0))
        .min(inner.x + inner.width.saturating_sub(1));
    let cy = inner
        .y
        .saturating_add(u16::try_from(cursor_row.saturating_sub(scroll)).unwrap_or(0))
        .min(inner.y + inner.height.saturating_sub(1));
    frame.set_cursor_position((cx, cy));
}

/// Wraps a prompt's input across rows of `width` columns (the first row starts after
/// `prompt`) and returns `(rows, cursor_row, cursor_col)`.
fn wrap_prompt_input(
    prompt: &str,
    text: &str,
    cursor_chars: usize,
    width: usize,
) -> (Vec<String>, usize, usize) {
    let width = width.max(1);
    let prompt_w = prompt.width().min(width);
    let mut rows = vec![String::new()];
    let mut row = 0usize;
    let mut col = prompt_w;
    let mut cursor_pos = None;

    for (idx, raw_ch) in text.chars().enumerate() {
        let ch = if raw_ch.is_control() { ' ' } else { raw_ch };
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        if col + cw > width && col > 0 {
            row += 1;
            col = 0;
            rows.push(String::new());
        }
        if idx == cursor_chars {
            cursor_pos = Some((row, col));
        }
        rows[row].push(ch);
        col += cw;
    }

    let (cursor_row, cursor_col) = match cursor_pos {
        Some(pos) => pos,
        None => {
            if col >= width {
                row += 1;
                col = 0;
                rows.push(String::new());
            }
            (row, col)
        }
    };
    (rows, cursor_row, cursor_col)
}

fn render_preferences_modal(
    frame: &mut Frame<'_>,
    app: &App,
    pm: &PreferencesModal,
    area: Rect,
    geom: &mut LayoutGeometry,
) {
    let popup = centered_rect(area, 68, 8);
    let inner = render_modal_surface(
        frame,
        popup,
        Span::styled(
            "Preferences (p)",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        geom,
    );

    if inner.height < 3 {
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .split(inner);

    frame.render_widget(
        Paragraph::new("Space / Enter toggles option (saved automatically):")
            .style(Style::default().fg(Color::Gray)),
        chunks[0],
    );

    let checked_span = if app.preferences.vim_preview {
        Span::styled(" [x] ", Style::default().fg(Color::Green))
    } else {
        Span::styled(" [ ] ", Style::default().fg(Color::DarkGray))
    };
    let items = vec![ListItem::new(Line::from(vec![
        checked_span,
        Span::raw("Vim preview"),
    ]))];
    let mut state = ListState::default();
    state.select(Some(pm.cursor.min(items.len().saturating_sub(1))));
    let list = List::new(items).highlight_style(
        Style::default()
            .fg(Color::Black)
            .bg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    );
    frame.render_stateful_widget(list, chunks[1], &mut state);

    let desc = vec![
        Line::from(Span::styled(
            "Unchecked (default): fast text preview; press Enter to edit in Vim.",
            Style::default().fg(Color::Gray),
        )),
        Line::from(Span::styled(
            "Checked: open every selected note directly in embedded Vim.",
            Style::default().fg(Color::DarkGray),
        )),
    ];
    frame.render_widget(Paragraph::new(desc), chunks[2]);
}

fn render_raw_enml_modal(
    frame: &mut Frame<'_>,
    modal: &RawEnmlModal,
    area: Rect,
    geom: &mut LayoutGeometry,
) {
    let popup = centered_rect(
        area,
        area.width.saturating_sub(4),
        area.height.saturating_sub(2),
    );
    let width = usize::from(popup.width.saturating_sub(2)).max(1);
    let height = usize::from(popup.height.saturating_sub(2));
    let rows = hard_wrap(&modal.enml, width);
    let max_scroll = rows.len().saturating_sub(height);
    let scroll = modal.scroll.min(max_scroll);
    let last_shown = (scroll + height).min(rows.len());
    let title = format!(
        "Raw ENML - {} - {} bytes, rows {}-{last_shown} of {}",
        truncate_ascii_dots(&modal.note_title, 30),
        modal.enml.len(),
        (scroll + 1).min(last_shown),
        rows.len(),
    );
    let inner = render_modal_surface(
        frame,
        popup,
        Span::styled(
            title,
            Style::default()
                .fg(Color::Magenta)
                .add_modifier(Modifier::BOLD),
        ),
        geom,
    );
    geom.raw_enml_max_scroll = max_scroll;

    let lines: Vec<Line<'_>> = rows[scroll..last_shown]
        .iter()
        .map(|row| Line::from(row.as_str()))
        .collect();
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().fg(Color::Gray).bg(Color::Black)),
        inner,
    );
}

/// Splits text into rows of at most `width` columns. Breaks anywhere, since markup like
/// ENML often has no spaces where a row should end; line breaks in the text are kept.
/// Tabs and other control characters show as one space, so every column stays aligned.
fn hard_wrap(text: &str, width: usize) -> Vec<String> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let mut row = String::new();
        let mut row_width = 0;
        for ch in line.chars() {
            let ch = if ch.is_control() { ' ' } else { ch };
            let ch_width = ch.width().unwrap_or(0);
            if row_width + ch_width > width && !row.is_empty() {
                rows.push(std::mem::take(&mut row));
                row_width = 0;
            }
            row.push(ch);
            row_width += ch_width;
        }
        rows.push(row);
    }
    rows
}

fn render_help_modal(frame: &mut Frame<'_>, area: Rect, geom: &mut LayoutGeometry) {
    let lines = vec![
        Line::from(Span::styled(
            "Search Syntax (/ or F3 / Alt+s):",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from("  * tag:work   t:work   t work   -t:archive   t:\"two words\""),
        Line::from("  * notebook:INBOX   n:INBOX   n INBOX   n \"Work Notes\""),
        Line::from(
            "  * Alt+Left / Alt+Right       Back / forward through searches (outside the field)",
        ),
        Line::from("  * While typing: Alt+Left / Alt+Right move by word"),
        Line::from("  * Typing: Ctrl+W deletes the word before the cursor"),
        Line::from(""),
        Line::from(Span::styled(
            "Left Panel (Titles, max 20):",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from("  * j / k / 1-9 / Click        Select note (fast text preview)"),
        Line::from("  * Enter / e / i              Replace preview with embedded Vim"),
        Line::from("  * Tab / l / PgUp / PgDn      Focus or scroll text preview"),
        Line::from("  * p (or F7 / Alt+p)          Preferences (\"Vim preview\" toggle)"),
        Line::from("  * t (or F4 / Alt+t)          Add / remove tags on note"),
        Line::from("  * n (or F5 / Alt+n)          Change note's notebook"),
        Line::from("  * r (or F6 / Alt+r)          Rename note title"),
        Line::from("  * u (or F8 / Alt+u / click)  Set source URL (empty clears)"),
        Line::from("  * x (or F9 / Alt+x / click)  Show the note's raw ENML"),
        Line::from("  * c                          Create new note"),
        Line::from("  * b (or F2 / Alt+b)          Hide / show left panel"),
        Line::from(""),
        Line::from(Span::styled(
            "Right Panel (Real Embedded Vim + Mouse):",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from("  * :w                         Save buffer directly to Evernote"),
        Line::from("  * :q / :wq                   Close Vim & return to preview"),
        Line::from("  * Ctrl+\\ or Alt+h            Switch focus to Left Panel"),
        Line::from("  * Drag seam between panels   Resize panels live with mouse"),
    ];
    // Tall enough for every line (plus the border) when the terminal allows it.
    let height = u16::try_from(lines.len() + 2).unwrap_or(u16::MAX);
    let popup = centered_rect(area, 78, height);
    let inner = render_modal_surface(
        frame,
        popup,
        Span::styled(
            "evertui Help",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        geom,
    );
    frame.render_widget(Paragraph::new(lines), inner);
}

fn set_input_cursor(
    frame: &mut Frame<'_>,
    area: Rect,
    prefix: &str,
    text: &str,
    cursor_chars: usize,
) {
    let prefix_w = u16::try_from(prefix.width()).unwrap_or(0);
    let before: String = text.chars().take(cursor_chars).collect();
    let x = area
        .x
        .saturating_add(prefix_w)
        .saturating_add(u16::try_from(before.width()).unwrap_or(0))
        .min(area.x + area.width.saturating_sub(1));
    frame.set_cursor_position((x, area.y));
}

fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(area.width.saturating_sub(2)).max(16);
    let h = height.min(area.height.saturating_sub(2)).max(4);
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + area.height.saturating_sub(h) / 2;
    Rect {
        x,
        y,
        width: w,
        height: h,
    }
}

fn truncate_ascii_dots(input: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if input.width() <= max_width {
        return input.to_owned();
    }
    if max_width <= 3 {
        return ".".repeat(max_width);
    }
    let mut out = String::new();
    let mut used = 0usize;
    let budget = max_width - 3;
    for ch in input.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + cw > budget {
            break;
        }
        out.push(ch);
        used += cw;
    }
    out.push_str("...");
    out
}

fn format_bytes(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{
        NoteDetail, NoteGuid, NoteSummary, Notebook, NotebookGuid, SearchPage, Tag, TagGuid,
    };
    use crate::worker::WorkerEvent;
    use crossterm::event::{
        Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use std::sync::mpsc;
    use std::time::Instant;

    #[test]
    fn renders_strictly_simple_ascii_and_ansi16_colors_for_tty() {
        let (tx, _rx) = mpsc::channel();
        let mut app = App::new(tx);
        app.handle_worker_event(WorkerEvent::InitialNotes {
            page: SearchPage {
                total_matching: 1,
                notes: vec![NoteSummary {
                    guid: "g1".into(),
                    title: "ASCII Note".to_owned(),
                    created: None,
                    updated: None,
                    notebook_guid: Some(NotebookGuid::from("nb1")),
                    tag_guids: vec![TagGuid::from("t1")],
                    content_length: Some(128),
                }],
            },
        });
        app.handle_worker_event(WorkerEvent::CatalogLoaded {
            notebooks: vec![Notebook {
                guid: NotebookGuid::from("nb1"),
                name: "INBOX".to_owned(),
                stack: None,
                is_default: true,
            }],
            tags: vec![Tag {
                guid: TagGuid::from("t1"),
                name: "tui".to_owned(),
            }],
        });
        app.save_indicator = SaveIndicator::Saving {
            label: "Saving note".to_owned(),
            started_at: Instant::now(),
            pending_completion: None,
        };
        app.modal = ModalState::Help;

        let mut terminal = Terminal::new(TestBackend::new(100, 28)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();

        assert_pure_ascii_and_ansi16(terminal.backend().buffer());

        // Also verify Preferences modal renders strictly pure ASCII and ANSI-16 colors.
        app.open_preferences_modal();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        assert_pure_ascii_and_ansi16(terminal.backend().buffer());
    }

    #[test]
    fn title_list_keeps_its_scroll_position_and_clicks_hit_the_shown_note() {
        let (tx, _rx) = mpsc::channel();
        let mut app = App::new(tx);
        let notes = (0..20)
            .map(|i| NoteSummary {
                guid: format!("g{i}").into(),
                title: format!("Note {i}"),
                created: None,
                updated: None,
                notebook_guid: None,
                tag_guids: Vec::new(),
                content_length: None,
            })
            .collect();
        app.handle_worker_event(WorkerEvent::InitialNotes {
            page: SearchPage {
                total_matching: 20,
                notes,
            },
        });

        // A short terminal: fewer rows than the 20 titles.
        let mut terminal = Terminal::new(TestBackend::new(100, 12)).unwrap();
        app.set_selection(18);
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let inner = app.geometry.left_titles_inner.expect("left panel visible");
        assert!(usize::from(inner.height) < 20);
        let offset = app.geometry.left_titles_offset;
        assert!(offset > 0, "selecting note 18 must scroll the list");

        // One step up stays inside the view, so the list must not scroll.
        app.set_selection(17);
        terminal.draw(|f| render(f, &mut app)).unwrap();
        assert_eq!(app.geometry.left_titles_offset, offset);

        // The top row shows note `offset`; clicking it selects that note, not note 0.
        let top_row: String = (inner.x..inner.x + inner.width)
            .map(|x| terminal.backend().buffer()[(x, inner.y)].symbol())
            .collect();
        assert!(
            top_row.starts_with(&format!("Note {offset}")),
            "{top_row:?}"
        );
        app.handle_terminal_event(Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: inner.x + 1,
            row: inner.y,
            modifiers: KeyModifiers::empty(),
        }));
        assert_eq!(app.selected_index, offset);
    }

    #[test]
    fn preview_builds_only_reachable_lines_and_shows_the_same_screen() {
        use ratatui::buffer::Buffer;
        use ratatui::widgets::Widget;
        // Long lines wrap to several rows, so rows and source lines differ.
        let markdown: String = (0..5_000)
            .map(|i| {
                if i % 7 == 0 {
                    format!("# Heading {i}\n")
                } else {
                    format!("line {i} {}\n", "word ".repeat(i % 40))
                }
            })
            .collect();
        let added: Vec<usize> = (0..5_000).filter(|i| i % 5 == 1).collect();
        let area = Rect::new(0, 0, 60, 20);
        let draw = |lines: Vec<Line<'_>>, scroll: u16| {
            let mut buf = Buffer::empty(area);
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .scroll((scroll, 0))
                .render(area, &mut buf);
            buf
        };
        for scroll in [0u16, 1, 37, 400, 2_000] {
            let reachable = usize::from(scroll) + usize::from(area.height);
            let lines = preview_lines(&markdown, &added, reachable, Color::Green);
            assert!(lines.len() <= reachable);
            assert_eq!(
                draw(lines, scroll),
                draw(
                    preview_lines(&markdown, &added, usize::MAX, Color::Green),
                    scroll
                ),
                "scroll {scroll}"
            );
        }
    }

    #[test]
    fn preview_paints_every_row_of_an_added_diff_line_dark_green() {
        use ratatui::buffer::Buffer;
        let diff_line = |marker: &str, text: &str| {
            format!(
                "<div style=\"background:#d6f5d6;\"><span style=\"width:1.4em;\">{marker}</span>\
                 <span>{text}</span></div>"
            )
        };
        let enml = format!(
            "<en-note><div>+1 typed by hand</div><div style=\"font-family:monospace;\">{}{}{}</div>\
             </en-note>",
            diff_line(" ", "context"),
            diff_line("+", "added line, long enough to wrap to a second row"),
            diff_line("+", "&lt;/gallery&gt;"),
        );
        let doc = PreparedNoteDocument::from_enml(&enml, &[]);
        let area = Rect::new(0, 0, 30, 6);
        let [r, g, b] = ADDED_LINE_GREEN;
        let bg = Color::Rgb(r, g, b);
        let mut buf = Buffer::empty(area);
        render_preview(&mut buf, area, &doc, 0, bg);

        let row = |y: u16| -> (String, Vec<Color>) {
            (0..area.width)
                .map(|x| (buf[(x, y)].symbol().to_owned(), buf[(x, y)].bg))
                .unzip()
        };
        for y in 0..area.height {
            let (text, bgs) = row(y);
            let added = (2..=4).contains(&y);
            assert!(
                bgs.iter().all(|&c| (c == bg) == added),
                "row {y} {text:?}: {bgs:?}"
            );
        }
        assert_eq!(row(0).0.trim_end(), " +1 typed by hand");
        assert_eq!(row(1).0.trim_end(), "  context");
        assert!(row(2).0.starts_with(" +added line"));
        assert_eq!(row(4).0.trim_end(), " +</gallery>");
    }

    #[test]
    fn linux_console_gets_the_dark_green_and_keeps_green_text_readable() {
        use ratatui::buffer::Buffer;
        assert_eq!(*LINUX_CONSOLE_SET_GREEN, "\x1b]P2004800");

        let mut buf = Buffer::empty(Rect::new(0, 0, 4, 1));
        buf[(0, 0)].set_fg(Color::Green);
        buf[(1, 0)].set_fg(Color::Black).set_bg(Color::Green);
        buf[(2, 0)].set_fg(Color::White).set_bg(Color::Green);
        buf[(3, 0)].set_fg(Color::Black).set_bg(Color::Yellow);
        fit_greens_to_linux_console(&mut buf);
        let colors: Vec<(Color, Color)> = buf.content.iter().map(|c| (c.fg, c.bg)).collect();
        assert_eq!(
            colors,
            [
                (Color::LightGreen, Color::Reset),
                (Color::White, Color::Green),
                (Color::White, Color::Green),
                (Color::Black, Color::Yellow),
            ]
        );
    }

    #[test]
    fn left_panel_renders_titles_without_index_numbers() {
        let (tx, _rx) = mpsc::channel();
        let mut app = App::new(tx);
        app.handle_worker_event(WorkerEvent::InitialNotes {
            page: SearchPage {
                total_matching: 2,
                notes: vec![
                    NoteSummary {
                        guid: "g1".into(),
                        title: "Alpha title".to_owned(),
                        created: None,
                        updated: None,
                        notebook_guid: None,
                        tag_guids: Vec::new(),
                        content_length: None,
                    },
                    NoteSummary {
                        guid: "g2".into(),
                        title: "Beta title".to_owned(),
                        created: None,
                        updated: None,
                        notebook_guid: None,
                        tag_guids: Vec::new(),
                        content_length: None,
                    },
                ],
            },
        });
        app.handle_worker_event(WorkerEvent::CatalogLoaded {
            notebooks: Vec::new(),
            tags: Vec::new(),
        });

        let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();

        let inner = app.geometry.left_titles_inner.expect("left panel visible");
        let buf = terminal.backend().buffer();
        let row0: String = (inner.x..inner.x + inner.width)
            .map(|x| buf[(x, inner.y)].symbol())
            .collect();
        let row1: String = (inner.x..inner.x + inner.width)
            .map(|x| buf[(x, inner.y + 1)].symbol())
            .collect();
        assert!(row0.starts_with("Alpha title"), "unexpected row0: {row0:?}");
        assert!(row1.starts_with("Beta title"), "unexpected row1: {row1:?}");
    }

    #[test]
    fn renders_borderless_layout_saving_space_and_photons() {
        let (tx, _rx) = mpsc::channel();
        let mut app = App::new(tx);
        app.handle_worker_event(WorkerEvent::InitialNotes {
            page: SearchPage {
                total_matching: 1,
                notes: vec![NoteSummary {
                    guid: "g1".into(),
                    title: "Clean Note".to_owned(),
                    created: None,
                    updated: None,
                    notebook_guid: None,
                    tag_guids: Vec::new(),
                    content_length: Some(64),
                }],
            },
        });
        app.handle_worker_event(WorkerEvent::CatalogLoaded {
            notebooks: Vec::new(),
            tags: Vec::new(),
        });

        let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();

        // Left panel starts flush at (0, 1) with full split height (rows 1..19 => 18 rows).
        let left_inner = app.geometry.left_titles_inner.expect("left panel visible");
        assert_eq!(left_inner.x, 0);
        assert_eq!(left_inner.y, 1);
        assert_eq!(left_inner.height, 18);

        // Right panel metadata starts at y=1 and body (`vim_area`) starts at y=4 (no rule row).
        assert_eq!(app.geometry.title_hit.y, 1);
        assert_eq!(app.geometry.vim_area.y, 4);

        // Vertical separator column is blank space (no `|` or `+` border glyphs).
        let sep_x = app.geometry.separator_x.expect("separator hit-zone exists");
        let buf = terminal.backend().buffer();
        for y in 1..19 {
            assert_eq!(
                buf[(sep_x, y)].symbol(),
                " ",
                "unexpected border glyph at separator ({sep_x}, {y})"
            );
        }

        // No `+---` box borders or `----` horizontal rules on the main screen.
        let mut screen = String::new();
        for y in 0..20 {
            for x in 0..100 {
                screen.push_str(buf[(x, y)].symbol());
            }
            screen.push('\n');
        }
        assert!(!screen.contains("+---"));
        assert!(!screen.contains("----"));

        app.open_preferences_modal();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let buf = terminal.backend().buffer();
        let popup = app.geometry.modal_area.expect("preferences popup");
        assert_eq!(buf[(popup.x, popup.y)].symbol(), "+");
        assert_eq!(buf[(popup.right() - 1, popup.y)].symbol(), "+");
        assert_eq!(buf[(popup.x, popup.bottom() - 1)].symbol(), "+");
        assert_eq!(buf[(popup.right() - 1, popup.bottom() - 1)].symbol(), "+");
        assert_eq!(buf[(popup.x, popup.y + 1)].symbol(), "|");
        assert_eq!(buf[(popup.right() - 2, popup.y)].symbol(), "-");
        assert_eq!(buf[(popup.x + 1, popup.bottom() - 1)].symbol(), "-");

        let mut modal_screen = String::new();
        for y in 0..20 {
            for x in 0..100 {
                modal_screen.push_str(buf[(x, y)].symbol());
            }
            modal_screen.push('\n');
        }
        assert!(modal_screen.contains("Preferences (p)"));
        assert!(modal_screen.contains("+---") || modal_screen.contains("---+"));
    }

    #[test]
    fn source_url_stays_on_one_line_and_click_opens_editor() {
        let url = "https://music.yandex.com/album/3794/track/123456789?lyrics=1&from=evertui";
        let (tx, _rx) = mpsc::channel();
        let mut app = App::new(tx);
        app.left_panel_visible = false;
        app.handle_worker_event(WorkerEvent::InitialNotes {
            page: SearchPage {
                total_matching: 1,
                notes: vec![NoteSummary {
                    guid: "g1".into(),
                    title: "Track".to_owned(),
                    created: None,
                    updated: None,
                    notebook_guid: None,
                    tag_guids: Vec::new(),
                    content_length: Some(8192),
                }],
            },
        });
        app.handle_worker_event(WorkerEvent::CatalogLoaded {
            notebooks: Vec::new(),
            tags: Vec::new(),
        });
        app.handle_worker_event(WorkerEvent::NoteLoaded {
            request_id: 1,
            note: NoteDetail {
                guid: NoteGuid::from("g1"),
                title: "Track".to_owned(),
                enml: "<en-note><div>body</div></en-note>".to_owned(),
                created: None,
                updated: None,
                notebook_guid: None,
                tag_guids: Vec::new(),
                tag_names: Vec::new(),
                source_url: Some(url.to_owned()),
                content_length: Some(8192),
                resources: Vec::new(),
            },
        });

        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();

        let hit = app.geometry.url_hit;
        assert_eq!(hit.height, 1);
        assert_eq!(app.geometry.vim_area.y, hit.y + 1);

        let buf = terminal.backend().buffer();
        let row: String = (hit.x..hit.x + hit.width)
            .map(|x| buf[(x, hit.y)].symbol())
            .collect();
        let shown = row.trim_end();
        assert_eq!(shown, format!(" URL: {url}  [u]"));
        assert!(!shown.contains("..."));

        let dates: String = (hit.x..hit.x + hit.width)
            .map(|x| buf[(x, hit.y - 1)].symbol())
            .collect();
        assert!(dates.contains("8.0 KB"));
        assert!(!dates.contains("yandex"));

        app.handle_terminal_event(Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: hit.x,
            row: hit.y,
            modifiers: KeyModifiers::empty(),
        }));
        let ModalState::TextPrompt(pm) = &app.modal else {
            panic!("click should open source URL prompt, got {:?}", app.modal);
        };
        assert_eq!(pm.kind, PromptKind::SetSourceUrl);
        assert_eq!(pm.input.text, url);
    }

    #[test]
    fn wrap_prompt_input_splits_rows_and_tracks_cursor_across_lines() {
        let (rows, row, col) = wrap_prompt_input("Title: ", "ab", 2, 10);
        assert_eq!(rows, ["ab"]);
        assert_eq!((row, col), (0, 9));

        let (rows, row, col) = wrap_prompt_input("Title: ", "abc", 3, 10);
        assert_eq!(rows, ["abc", ""]);
        assert_eq!((row, col), (1, 0));

        let (rows, row, col) = wrap_prompt_input("Title: ", "abcdefghij", 10, 10);
        assert_eq!(rows, ["abc", "defghij"]);
        assert_eq!((row, col), (1, 7));

        let (rows, row, col) = wrap_prompt_input("Title: ", "abcdefghij", 3, 10);
        assert_eq!(rows, ["abc", "defghij"]);
        assert_eq!((row, col), (1, 0));

        let (rows, row, col) = wrap_prompt_input("Title: ", "abcdefghij", 0, 10);
        assert_eq!(rows, ["abc", "defghij"]);
        assert_eq!((row, col), (0, 7));
    }

    #[test]
    fn long_title_is_multiline_in_header_and_in_80_percent_wide_rename_popup() {
        let long_title = "Star Monkey from 2001 by Small Rockets (was born from the ashes of Fiendish Games, a department of Criterion Games): find creators, write them to make it free and open source";
        let (tx, _rx) = mpsc::channel();
        let mut app = App::new(tx);
        app.handle_worker_event(WorkerEvent::InitialNotes {
            page: SearchPage {
                total_matching: 1,
                notes: vec![NoteSummary {
                    guid: "g1".into(),
                    title: long_title.to_owned(),
                    created: None,
                    updated: None,
                    notebook_guid: None,
                    tag_guids: Vec::new(),
                    content_length: Some(240),
                }],
            },
        });
        app.handle_worker_event(WorkerEvent::CatalogLoaded {
            notebooks: Vec::new(),
            tags: Vec::new(),
        });
        app.handle_worker_event(WorkerEvent::NoteLoaded {
            request_id: 1,
            note: NoteDetail {
                guid: NoteGuid::from("g1"),
                title: long_title.to_owned(),
                enml: "<en-note><div>body</div></en-note>".to_owned(),
                created: None,
                updated: None,
                notebook_guid: None,
                tag_guids: Vec::new(),
                tag_names: Vec::new(),
                source_url: Some("https://en.wikipedia.org/wiki/Small_Rockets".to_owned()),
                content_length: Some(240),
                resources: Vec::new(),
            },
        });

        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();

        let title_hit = app.geometry.title_hit;
        assert!(
            title_hit.height >= 3,
            "long title must span multiple header rows, got {}",
            title_hit.height
        );
        assert_eq!(app.geometry.notebook_hit.y, title_hit.y + title_hit.height);
        assert_eq!(app.geometry.url_hit.y, title_hit.y + title_hit.height + 2);
        assert_eq!(app.geometry.vim_area.y, title_hit.y + title_hit.height + 3);

        let buf = terminal.backend().buffer();
        let mut rendered_title = String::new();
        for y in title_hit.y..title_hit.y + title_hit.height {
            let row: String = (title_hit.x..title_hit.x + title_hit.width)
                .map(|x| buf[(x, y)].symbol())
                .collect();
            let stripped = row.strip_prefix(' ').unwrap_or(&row).trim_end();
            rendered_title.push_str(stripped);
        }
        assert_eq!(rendered_title, format!("Title: {long_title}  [r]"));

        // Clicking the last wrapped line of the title opens the Rename Note Title popup.
        app.handle_terminal_event(Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: title_hit.x + 2,
            row: title_hit.y + title_hit.height - 1,
            modifiers: KeyModifiers::empty(),
        }));
        assert!(matches!(
            app.modal,
            ModalState::TextPrompt(TextPromptModal {
                kind: PromptKind::RenameNote,
                ..
            })
        ));

        terminal.draw(|f| render(f, &mut app)).unwrap();
        let popup = app.geometry.modal_area.expect("rename popup");
        let inner = app.geometry.modal_inner.expect("rename popup inner");
        assert_eq!(popup.width, 80, "rename popup must be 80% of screen width");
        assert!(
            inner.height >= 3,
            "rename popup must grow to fit all wrapped lines"
        );

        let buf = terminal.backend().buffer();
        let mut popup_text = String::new();
        for y in inner.y..inner.y + inner.height {
            let row: String = (inner.x..inner.x + inner.width)
                .map(|x| buf[(x, y)].symbol())
                .collect();
            popup_text.push_str(row.trim_end());
        }
        assert_eq!(popup_text, long_title);
    }

    fn assert_pure_ascii_and_ansi16(buf: &ratatui::buffer::Buffer) {
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                let cell = &buf[(x, y)];
                assert!(
                    cell.symbol().is_ascii(),
                    "Non-ASCII symbol {:?} found at ({x}, {y})",
                    cell.symbol()
                );
                assert!(
                    !matches!(cell.fg, Color::Rgb(_, _, _))
                        && !matches!(cell.bg, Color::Rgb(_, _, _)),
                    "24-bit RGB color used at ({x}, {y}) which breaks Linux TTY"
                );
            }
        }
    }

    #[test]
    fn raw_enml_rows_break_anywhere_and_keep_line_breaks() {
        assert_eq!(
            hard_wrap("<en-note><div>ab</div></en-note>", 10),
            ["<en-note><", "div>ab</di", "v></en-not", "e>"]
        );
        assert_eq!(hard_wrap("a\tb\n\nc", 10), ["a b", "", "c"]);
        assert_eq!(
            hard_wrap("日本語", 4),
            ["日本", "語"],
            "wide characters never split"
        );
    }

    #[test]
    fn enml_button_opens_a_scrollable_raw_view_of_the_note() {
        let (tx, _rx) = mpsc::channel();
        let mut app = App::new(tx);
        app.handle_worker_event(WorkerEvent::InitialNotes {
            page: SearchPage {
                total_matching: 1,
                notes: vec![NoteSummary {
                    guid: "g1".into(),
                    title: "Raw".to_owned(),
                    created: None,
                    updated: None,
                    notebook_guid: None,
                    tag_guids: Vec::new(),
                    content_length: None,
                }],
            },
        });
        let enml: String = (0..40).map(|i| format!("<div>line {i}</div>\n")).collect();
        let enml = format!("<en-note>\n{enml}</en-note>");
        app.note_cache.insert(
            NoteGuid::from("g1"),
            NoteDetail {
                guid: NoteGuid::from("g1"),
                title: "Raw".to_owned(),
                enml: enml.clone(),
                created: None,
                updated: None,
                notebook_guid: None,
                tag_guids: Vec::new(),
                tag_names: Vec::new(),
                source_url: None,
                content_length: None,
                resources: Vec::new(),
            },
        );

        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let hit = app.geometry.enml_hit;
        assert_eq!(hit.width, u16::try_from(ENML_BUTTON.len()).unwrap());
        let button: String = (hit.x..hit.x + hit.width)
            .map(|x| terminal.backend().buffer()[(x, hit.y)].symbol().to_owned())
            .collect();
        assert_eq!(button, ENML_BUTTON);

        app.handle_terminal_event(Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: hit.x,
            row: hit.y,
            modifiers: KeyModifiers::empty(),
        }));
        let ModalState::RawEnml(m) = &app.modal else {
            panic!("click should open the raw ENML view, got {:?}", app.modal);
        };
        assert_eq!(m.enml, enml);

        terminal.draw(|f| render(f, &mut app)).unwrap();
        assert_pure_ascii_and_ansi16(terminal.backend().buffer());
        let inner = app.geometry.modal_inner.unwrap();
        let first_row = |terminal: &Terminal<TestBackend>| -> String {
            (inner.x..inner.x + inner.width)
                .map(|x| {
                    terminal.backend().buffer()[(x, inner.y)]
                        .symbol()
                        .to_owned()
                })
                .collect::<String>()
                .trim_end()
                .to_owned()
        };
        assert_eq!(first_row(&terminal), "<en-note>");

        let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
        app.handle_terminal_event(key(KeyCode::Char('j')));
        terminal.draw(|f| render(f, &mut app)).unwrap();
        assert_eq!(first_row(&terminal), "<div>line 0</div>");

        app.handle_terminal_event(key(KeyCode::Char('G')));
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let ModalState::RawEnml(m) = &app.modal else {
            panic!("G must keep the view open");
        };
        assert_eq!(
            m.scroll,
            42 - usize::from(inner.height),
            "last row at the bottom"
        );

        app.handle_terminal_event(key(KeyCode::Char('k')));
        let ModalState::RawEnml(m2) = &app.modal else {
            panic!("k must keep the view open");
        };
        assert_eq!(
            m2.scroll,
            41 - usize::from(inner.height),
            "k moves at once after G"
        );

        app.handle_terminal_event(key(KeyCode::Esc));
        assert!(matches!(app.modal, ModalState::None));
        app.handle_terminal_event(key(KeyCode::Char('x')));
        assert!(
            matches!(app.modal, ModalState::RawEnml(_)),
            "x opens it too"
        );
    }

    #[test]
    fn help_shows_every_line_when_the_terminal_is_tall_enough() {
        let (tx, _rx) = mpsc::channel();
        let mut app = App::new(tx);
        app.modal = ModalState::Help;
        let mut terminal = Terminal::new(TestBackend::new(100, 40)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();

        let inner = app.geometry.modal_inner.unwrap();
        let last_row: String = (inner.x..inner.x + inner.width)
            .map(|x| {
                terminal.backend().buffer()[(x, inner.y + inner.height - 1)]
                    .symbol()
                    .to_owned()
            })
            .collect();
        assert!(
            last_row.contains("Drag seam between panels"),
            "last help line cut off: {last_row:?}"
        );
    }
}
