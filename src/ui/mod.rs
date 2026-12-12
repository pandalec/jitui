mod detail;
mod issues;

use std::{borrow::Cow, env};

use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::Style,
    text::{Line, Span},
    widgets::{Block, Clear, List, ListState, Paragraph},
};

use crate::app::{App, Focus, Layout as AppLayout};
use crate::theme::Theme;

pub(crate) use detail::detail_lines;

pub(crate) fn panel<'a>(title: impl Into<Cow<'a, str>>, theme: &Theme) -> Block<'a> {
    Block::default()
        .title(Span::styled(
            title,
            Style::default().fg(theme.accent).bold(),
        ))
        .borders(ratatui::widgets::Borders::ALL)
        .border_type(ratatui::widgets::BorderType::Rounded)
        .border_style(Style::default().fg(theme.border))
}

pub(crate) fn pane_title(text: &str, hotkey: char, focused: bool, theme: &Theme) -> Line<'static> {
    let style = if focused {
        Style::default().fg(theme.accent).bold()
    } else {
        Style::default().fg(theme.dim)
    };
    Line::from(vec![
        Span::styled(format!("─[{hotkey}]─"), style),
        Span::styled(text.to_string(), style),
    ])
}

pub(crate) fn panel_line<'a>(title: Line<'a>, focused: bool, theme: &Theme) -> Block<'a> {
    Block::default()
        .title(title)
        .borders(ratatui::widgets::Borders::ALL)
        .border_type(ratatui::widgets::BorderType::Rounded)
        .border_style(if focused {
            Style::default().fg(theme.accent)
        } else {
            Style::default().fg(theme.border)
        })
}

pub(crate) fn spinner(tick: usize) -> &'static str {
    const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    FRAMES[tick % FRAMES.len()]
}

pub(crate) struct Panes {
    pub(crate) issues: Rect,
    pub(crate) detail: Rect,
}

pub(crate) fn pane_areas(content: Rect, focus: Focus, layout: AppLayout) -> Panes {
    match layout {
        AppLayout::Horizontal { strip_percent } => {
            let strip = strip_percent.clamp(1, 99);
            let rest = 100 - strip;
            // The list takes its configured share while it has the
            // cursor and flips to the remainder on the detail pane:
            // panes size by focus, not by content.
            let (issues_pane, detail_pane) = match focus {
                Focus::Issues => (Constraint::Percentage(strip), Constraint::Percentage(rest)),
                Focus::Detail => (Constraint::Percentage(rest), Constraint::Percentage(strip)),
            };
            let rows = Layout::default()
                .direction(Direction::Vertical)
                .constraints([issues_pane, detail_pane])
                .split(content);
            Panes {
                issues: rows[0],
                detail: rows[1],
            }
        }
        AppLayout::Vertical => {
            let (issues_pane, detail_pane) = match focus {
                Focus::Issues => (Constraint::Percentage(40), Constraint::Percentage(60)),
                Focus::Detail => (Constraint::Percentage(25), Constraint::Percentage(75)),
            };
            let columns = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([issues_pane, detail_pane])
                .split(content);
            Panes {
                issues: columns[0],
                detail: columns[1],
            }
        }
    }
}

pub fn render(frame: &mut Frame, app: &mut App) {
    let theme = app.theme().clone();
    let size = frame.area();

    // Widgets only paint the cells they cover, so a shrunk pane would
    // keep the previous frame's content; clear everything first.
    frame.render_widget(Clear, size);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(1)])
        .split(size);
    let content = chunks[0];
    let statusline = chunks[1];

    let panes = pane_areas(content, app.focus, app.layout);
    // Pane sizes and scroll offsets are written back so the jump keys
    // page by the real pane height and the view keeps following the
    // cursor.
    app.issues_height = panes.issues.height.saturating_sub(2);
    app.detail_height = panes.detail.height.saturating_sub(2);
    app.detail_width = panes.detail.width;
    app.detail_inner = crate::app::pane_inner(panes.detail);
    app.issues_offset = issues::render(frame, app, panes.issues, &theme);
    detail::render(frame, app, panes.detail, &theme);

    if app.help_open() {
        render_help(frame, app, content, &theme);
    }
    if app.component_menu_open() {
        render_component_menu(frame, app, content, &theme);
    }
    if app.search_prompt_open() {
        render_search_field(frame, app, content, &theme);
    }

    render_statusline(frame, app, statusline, &theme);
}

// Span foreground colors override the list highlight style, so the
// selected row's spans must carry the contrasting color themselves.
pub(crate) fn restyle_selected(line: &mut Line<'_>, theme: &Theme) {
    let style = Style::default().fg(theme.selected_text);
    for span in line.spans.iter_mut() {
        *span = std::mem::take(span).patch_style(style);
    }
}

pub(crate) fn highlight_selection(frame: &mut Frame, app: &App) {
    let Some(selection) = app.selection() else {
        return;
    };
    let theme = app.theme();
    let style = Style::default().fg(theme.selected_text).bg(theme.selected);
    let buffer = frame.buffer_mut();
    for (row, columns) in selection.line_ranges(app.detail_inner) {
        for column in columns {
            buffer[(column, row)].set_style(style);
        }
    }
}

pub(crate) fn render_search_field(frame: &mut Frame, app: &App, content: Rect, theme: &Theme) {
    let query = app.search_query().unwrap_or_default().to_string();
    let matches = app.visible_issues().len();
    let hint = " Enter confirm | Esc cancel ";
    let width = 60.min(content.width);
    let height = 3.min(content.height);
    let area = Rect {
        x: content.x + (content.width - width) / 2,
        y: content.bottom().saturating_sub(height),
        width,
        height,
    };

    let count = if matches == 1 {
        "1 match".to_string()
    } else {
        format!("{matches} matches")
    };
    frame.render_widget(Clear, area);
    let block = panel(format!(" Search · {count} "), theme);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(0), Constraint::Length(hint.len() as u16)])
        .split(inner);
    let input = Line::from(vec![
        Span::styled("/", Style::default().fg(theme.accent).bold()),
        Span::styled(query, Style::default().fg(theme.text)),
        Span::styled("▎", Style::default().fg(theme.accent)),
    ]);
    frame.render_widget(Paragraph::new(input), columns[0]);
    frame.render_widget(
        Paragraph::new(Span::styled(hint, Style::default().fg(theme.dim)))
            .alignment(Alignment::Right),
        columns[1],
    );
}

fn render_component_menu(frame: &mut Frame, app: &App, content: Rect, theme: &Theme) {
    let components = app.components();
    let text_width = components.iter().map(String::len).max().unwrap_or(0) as u16;
    let width = text_width.saturating_add(10).min(content.width);
    let height = (components.len() as u16 + 2).min(content.height);
    let area = Rect {
        x: content.x + (content.width - width) / 2,
        y: content.y + (content.height - height) / 2,
        width,
        height,
    };

    frame.render_widget(Clear, area);
    let block = panel(" Components ", theme);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let selection = app.component_menu_selection();
    let items: Vec<Line> = components
        .iter()
        .enumerate()
        .map(|(position, component)| {
            let checked = app.component_active(component);
            let mut line = Line::from(vec![
                Span::styled(
                    if checked { "[x] " } else { "[ ] " },
                    if checked {
                        Style::default().fg(theme.success).bold()
                    } else {
                        Style::default().fg(theme.dim)
                    },
                ),
                Span::styled(component.clone(), Style::default().fg(theme.text)),
            ]);
            if position == selection {
                restyle_selected(&mut line, theme);
            }
            line
        })
        .collect();
    let list = List::new(items)
        .highlight_style(Style::default().bg(theme.selected).fg(theme.selected_text))
        .highlight_symbol("▍ ");
    let mut state = ListState::default();
    state.select(Some(selection));
    frame.render_stateful_widget(list, inner, &mut state);
}

// A home of "" or "/" would match nearly everything, and the prefix
// must end at a path boundary so /home/testerer does not half-match
// /home/tester.
fn shorten_home(path: &str, home: &str) -> String {
    let matches = home.len() > 1
        && path.starts_with(home)
        && (path.len() == home.len() || path[home.len()..].starts_with('/'));
    if matches {
        format!("~{}", &path[home.len()..])
    } else {
        path.to_string()
    }
}

fn help_entries(app: &App) -> Vec<(&'static str, &'static str)> {
    let mut entries = match app.focus {
        Focus::Issues => vec![
            ("j/k, arrows", "move selection"),
            ("Enter", "create/switch branch"),
            ("o", "open issue in browser"),
            ("y", "copy commit message"),
            ("g / G", "first / last issue"),
            ("/", "filter issues"),
            ("c", "filter by component"),
            ("p", "cycle JQL preset"),
        ],
        Focus::Detail => vec![
            ("j/k, arrows", "scroll the issue"),
            ("g / G, Home/End", "top / bottom"),
            ("PgUp/PgDn", "scroll the issue"),
        ],
    };
    entries.extend([
        ("Ctrl-d / Ctrl-u", "jump half a page"),
        ("r", "refresh issues"),
        ("1 / 2", "focus Issues / Detail"),
        ("h / l, Tab", "previous / next pane"),
        ("b", "toggle light/dark"),
        ("Esc", "back / clear filter"),
        ("q", "quit"),
    ]);
    entries
}

fn wrapped_lines(line: &str, width: usize) -> usize {
    if width == 0 {
        return 1;
    }
    let mut count = 1;
    let mut current = 0;
    for word in line.split(' ') {
        let word_width = word.chars().count();
        let separator = usize::from(current > 0);
        if current > 0 && current + separator + word_width > width {
            count += 1;
            current = word_width;
        } else {
            current += separator + word_width;
        }
    }
    count
}

fn render_help(frame: &mut Frame, app: &App, content: Rect, theme: &Theme) {
    let entries = help_entries(app);
    let key_width = entries
        .iter()
        .map(|(key, _)| Span::from(*key).width())
        .max()
        .unwrap_or(10)
        .max(10);
    let text_width = key_width
        + 2
        + entries
            .iter()
            .map(|(_, description)| Span::from(*description).width())
            .max()
            .unwrap_or(20);
    let width = (text_width as u16 + 4).min(content.width);
    let inner_width = width.saturating_sub(2) as usize;

    let lines: Vec<Line> = entries
        .iter()
        .map(|(key, description)| {
            Line::from(vec![
                Span::styled(
                    format!("{key:<width$}", width = key_width + 2),
                    Style::default().fg(theme.accent).bold(),
                ),
                Span::styled(*description, Style::default().fg(theme.text)),
            ])
        })
        .collect();
    let paragraph = Paragraph::new(lines).wrap(ratatui::widgets::Wrap { trim: true });
    let wrapped = entries
        .iter()
        .map(|(key, description)| {
            wrapped_lines(
                &format!("{key:<width$}{description}", width = key_width + 2),
                inner_width,
            )
        })
        .sum::<usize>();
    let height = (wrapped as u16 + 2).min(content.height);
    let area = Rect {
        x: content.x + (content.width - width) / 2,
        y: content.y + (content.height - height) / 2,
        width,
        height,
    };

    frame.render_widget(Clear, area);
    let block = panel(" Keybindings ", theme);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    frame.render_widget(paragraph, inner);
}

fn join_statusline_elements(elements: Vec<Span<'static>>) -> Vec<Span<'static>> {
    let mut spans = vec![Span::raw("  ")];
    for (index, element) in elements.into_iter().enumerate() {
        if index > 0 {
            spans.push(Span::raw("  "));
        }
        spans.push(element);
    }
    spans.push(Span::raw("  "));
    spans
}

fn render_statusline(frame: &mut Frame, app: &App, area: Rect, theme: &Theme) {
    let mut left = Vec::new();

    let (label, color) = match app.focus {
        Focus::Issues => ("ISSUES", theme.primary),
        Focus::Detail => ("DETAIL", theme.secondary),
    };
    left.push(Span::styled(label, Style::default().fg(color).bold()));

    let dir = app.working_dir.display().to_string();
    let (parent, file) = match dir.rsplit_once('/') {
        Some((parent, file)) => (parent.to_string(), file.to_string()),
        None => (String::new(), dir),
    };
    if !parent.is_empty() {
        let home = env::var("HOME").unwrap_or_default();
        let parent = shorten_home(&parent, &home);
        left.push(Span::styled(
            format!("  {parent}/"),
            Style::default().fg(theme.dim),
        ));
    }
    left.push(Span::styled(file, Style::default().fg(theme.accent).bold()));

    let right = join_statusline_elements(statusline_right(app, theme));
    let right_width: u16 = right.iter().map(|span| span.width() as u16).sum();

    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Min(0),
            Constraint::Length(right_width.min(area.width)),
        ])
        .split(area);

    frame.render_widget(
        Paragraph::new(Line::from(join_statusline_elements(left))),
        columns[0],
    );
    frame.render_widget(
        Paragraph::new(Line::from(right)).alignment(Alignment::Right),
        columns[1],
    );
}

fn statusline_right(app: &App, theme: &Theme) -> Vec<Span<'static>> {
    let mut spans = Vec::new();

    if app.is_loading() {
        spans.push(Span::styled(
            format!("{} loading", spinner(app.tick)),
            Style::default().fg(theme.warning),
        ));
    }

    if let Some(note) = app.note() {
        spans.push(Span::styled(
            note.to_string(),
            Style::default().fg(theme.success),
        ));
    }

    spans.push(Span::styled(
        app.jql_label.clone(),
        Style::default().fg(theme.accent),
    ));

    if let Some(error) = app.load_error() {
        spans.push(Span::styled(
            error.to_string(),
            Style::default().fg(theme.error),
        ));
    }

    if let Some(query) = app.search_query().filter(|_| !app.search_prompt_open()) {
        let total = match &app.state {
            crate::app::AppState::IssuesLoaded(issues) => issues.len(),
            _ => 0,
        };
        let visible = app.visible_issues().len();
        spans.push(Span::styled(
            format!("/{query}"),
            Style::default().fg(theme.accent),
        ));
        spans.push(Span::styled(
            format!(" {visible}"),
            Style::default().fg(theme.number).bold(),
        ));
        spans.push(Span::styled(
            format!("/ {total}"),
            Style::default().fg(theme.dim),
        ));
    }

    if app.component_filter_active() {
        let components = app.components();
        let enabled = components
            .iter()
            .filter(|component| app.component_active(component))
            .count();
        spans.push(Span::styled(
            format!("cc {enabled}/{}", components.len()),
            Style::default().fg(theme.number).bold(),
        ));
    }

    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shorten_home_only_at_path_boundaries() {
        assert_eq!(shorten_home("/home/tester/x", "/home/tester"), "~/x");
        assert_eq!(shorten_home("/home/tester", "/home/tester"), "~");
        assert_eq!(
            shorten_home("/home/testerer/x", "/home/tester"),
            "/home/testerer/x"
        );
        assert_eq!(shorten_home("/home/tester/x", ""), "/home/tester/x");
        assert_eq!(shorten_home("/home/tester/x", "/"), "/home/tester/x");
    }
}
