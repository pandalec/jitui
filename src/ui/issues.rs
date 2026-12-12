use ratatui::{
    Frame,
    layout::{Alignment, Rect},
    style::Style,
    text::{Line, Span, Text},
    widgets::{List, ListState, Paragraph},
};

use super::spinner;
use crate::app::{App, AppState, Focus};
use crate::fuzzy;
use crate::jira::Issue;
use crate::theme::Theme;

pub(crate) fn render(frame: &mut Frame, app: &App, area: Rect, theme: &Theme) -> usize {
    let title = match &app.state {
        AppState::IssuesLoaded(issues) => {
            let visible = app.visible_issues().len();
            if visible < issues.len() {
                format!("Issues ({visible}/{})", issues.len())
            } else {
                format!("Issues ({})", issues.len())
            }
        }
        _ => "Issues".to_string(),
    };
    let block = super::panel_line(
        super::pane_title(&title, '1', app.focus == Focus::Issues, theme),
        app.focus == Focus::Issues,
        theme,
    );
    let block = if matches!(app.state, AppState::Error(_)) {
        block.border_style(Style::default().fg(theme.error))
    } else {
        block
    };
    let inner = block.inner(area);
    frame.render_widget(block, area);
    match &app.state {
        AppState::Check | AppState::Loading => {
            render_loading_content(frame, app.tick, inner, theme);
            0
        }
        AppState::IssuesLoaded(issues) => render_issue_list(frame, app, issues, inner, theme),
        AppState::Error(message) => {
            render_error_content(frame, message, inner, theme);
            0
        }
    }
}

// One row's head: "KEY summary" with the fuzzy matches highlighted.
// The filter runs over the combined text, so a match can straddle the
// key/summary boundary.
fn issue_row_spans(issue: &Issue, query: Option<&str>, theme: &Theme) -> Vec<Span<'static>> {
    let key_style = Style::default().fg(theme.accent).bold();
    let summary_style = Style::default().fg(theme.text);
    let match_style = Style::default().fg(theme.accent).bold();

    let combined = format!("{} {}", issue.key, issue.summary);
    let matched: std::collections::HashSet<usize> = query
        .and_then(|query| fuzzy::match_positions(&combined, query))
        .map(|positions| positions.into_iter().collect())
        .unwrap_or_default();

    let key_len = issue.key.chars().count();
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut current = String::new();
    let mut current_is_match = false;
    let mut current_is_key = true;
    for (position, character) in combined.chars().enumerate() {
        let is_key = position < key_len;
        let is_match = matched.contains(&position);
        if !current.is_empty() && (is_match != current_is_match || is_key != current_is_key) {
            let style = if current_is_match {
                match_style
            } else if current_is_key {
                key_style
            } else {
                summary_style
            };
            spans.push(Span::styled(std::mem::take(&mut current), style));
        }
        current_is_match = is_match;
        current_is_key = is_key;
        current.push(character);
    }
    if !current.is_empty() {
        let style = if current_is_match {
            match_style
        } else if current_is_key {
            key_style
        } else {
            summary_style
        };
        spans.push(Span::styled(current, style));
    }
    spans
}

fn render_issue_list(
    frame: &mut Frame,
    app: &App,
    issues: &[Issue],
    inner: Rect,
    theme: &Theme,
) -> usize {
    let query = app.issue_filter();
    let visible = app.visible_issues();

    if visible.is_empty() {
        let message = if query.is_some() || app.component_filter_active() {
            "No matches"
        } else {
            "No issues found"
        };
        frame.render_widget(Paragraph::new(message), inner);
        return 0;
    }

    let row_width = inner.width.saturating_sub(2) as usize;

    let selected_position = visible
        .iter()
        .position(|&index| index == app.selected_issue)
        .unwrap_or(0);

    let items: Vec<Line> = visible
        .iter()
        .enumerate()
        .map(|(position, &index)| {
            let issue = &issues[index];
            let mut spans = issue_row_spans(issue, query, theme);

            let used: usize = spans.iter().map(Span::width).sum();
            let status_width = issue.status.chars().count();
            if used + status_width < row_width {
                let gap = row_width - used - status_width;
                spans.push(Span::raw(" ".repeat(gap)));
                spans.push(Span::styled(
                    issue.status.clone(),
                    Style::default().fg(theme.dim),
                ));
            }
            let mut line = Line::from(spans);
            if position == selected_position {
                super::restyle_selected(&mut line, theme);
            }
            line
        })
        .collect();

    let list = List::new(items)
        .highlight_style(Style::default().bg(theme.selected).fg(theme.selected_text))
        .highlight_symbol("▍ ");

    let mut state = ListState::default();
    // Seed the offset kept from the last frame, so ratatui scrolls
    // minimally instead of pinning the selection to a pane edge.
    *state.offset_mut() = app.issues_offset;
    state.select(Some(selected_position));
    frame.render_stateful_widget(list, inner, &mut state);

    state.offset()
}

fn render_loading_content(frame: &mut Frame, tick: usize, inner: Rect, theme: &Theme) {
    let content = Text::from(vec![
        Line::from(Span::styled(
            format!("{} Loading issues...", spinner(tick)),
            Style::default().fg(theme.warning),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "searching Jira",
            Style::default().fg(theme.dim),
        )),
    ]);

    let paragraph = Paragraph::new(content).alignment(Alignment::Center);
    frame.render_widget(paragraph, inner);
}

fn render_error_content(frame: &mut Frame, message: &str, inner: Rect, theme: &Theme) {
    let content = Text::from(vec![
        Line::from(Span::styled(message, Style::default().fg(theme.error))),
        Line::from(""),
        Line::from(Span::styled(
            "Press r to retry, q to quit",
            Style::default().fg(theme.dim),
        )),
    ]);

    let paragraph = Paragraph::new(content).alignment(Alignment::Center);
    frame.render_widget(paragraph, inner);
}
