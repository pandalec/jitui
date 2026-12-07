use ratatui::{
    Frame,
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
};

use crate::app::{App, AppState, Focus};
use crate::jira::Issue;
use crate::theme::Theme;

// "2025-12-01T10:00:00.000+0100" -> "2025-12-01"; anything shorter or
// already human stays as is.
fn short_date(updated: &str) -> String {
    updated
        .split('T')
        .next()
        .filter(|date| date.len() == 10)
        .unwrap_or(updated)
        .to_string()
}

/// The detail pane content as plain lines; the app scrolls this by
/// line index.
pub(crate) fn detail_lines(issue: &Issue) -> Vec<String> {
    let mut lines = vec![
        issue.summary.clone(),
        String::new(),
        format!("Type       {}", issue.issue_type),
        format!("Status     {}", issue.status),
    ];
    if !issue.priority.is_empty() {
        lines.push(format!("Priority   {}", issue.priority));
    }
    if !issue.assignee.is_empty() {
        lines.push(format!("Assignee   {}", issue.assignee));
    }
    lines.push(format!("Updated    {}", short_date(&issue.updated)));
    if !issue.project.is_empty() {
        lines.push(format!("Project    {}", issue.project));
    }
    if !issue.fix_versions.is_empty() {
        lines.push(format!("Fix versions {}", issue.fix_versions.join(", ")));
    }
    if !issue.components.is_empty() {
        lines.push(format!("Components {}", issue.components.join(", ")));
    }
    lines.push(format!("URL        {}", issue.url));
    lines.push(String::new());
    if issue.description.is_empty() {
        lines.push("No description".to_string());
    } else {
        lines.push("Description".to_string());
        lines.push("───────────".to_string());
        lines.extend(issue.description.lines().map(str::to_string));
    }
    lines
}

pub(crate) fn render(frame: &mut Frame, app: &App, area: Rect, theme: &Theme) {
    let issue = match &app.state {
        AppState::IssuesLoaded(issues) => issues.get(app.selected_issue),
        _ => None,
    };
    let title = match issue {
        Some(issue) => format!("{} · {}", issue.key, issue.summary),
        None => "Detail".to_string(),
    };
    let block = super::panel_line(
        super::pane_title(&title, '2', app.focus == Focus::Detail, theme),
        app.focus == Focus::Detail,
        theme,
    );
    frame.render_widget(block, area);
    let inner = Rect {
        x: area.x.saturating_add(1),
        y: area.y.saturating_add(1),
        width: area.width.saturating_sub(2),
        height: area.height.saturating_sub(2),
    };

    let mut lines: Vec<Line> = match issue {
        Some(issue) => detail_lines(issue)
            .into_iter()
            .map(|line| Line::from(Span::styled(line, Style::default().fg(theme.text))))
            .collect(),
        None => vec![Line::from(Span::styled(
            "No issue selected",
            Style::default().fg(theme.dim),
        ))],
    };

    if let Some(error) = app.load_error() {
        let mut report: Vec<Line> = error
            .lines()
            .map(|line| {
                Line::from(Span::styled(
                    line.to_string(),
                    Style::default().fg(theme.error),
                ))
            })
            .collect();
        report.push(Line::from(""));
        report.extend(lines);
        lines = report;
    }

    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .style(Style::default().fg(theme.text))
            .scroll((app.detail_scroll as u16, 0)),
        inner,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn issue() -> Issue {
        serde_json::from_value(json!({
            "key": "PROJ-1",
            "summary": "Fix login",
            "description": "Line one\nLine two",
            "issue_type": "Bug",
            "status": "In Progress",
            "priority": "High",
            "assignee": "Carsten",
            "updated": "2025-12-01T10:00:00.000+0100",
            "project": "PROJ",
            "url": "https://example.atlassian.net/browse/PROJ-1",
            "fix_versions": ["1.2.0"],
            "components": ["backend"]
        }))
        .unwrap()
    }

    #[test]
    fn detail_lines_list_fields_then_description() {
        let lines = detail_lines(&issue());
        let joined = lines.join("\n");
        assert!(joined.contains("PROJ-1"));
        assert!(joined.contains("Fix login"));
        assert!(joined.contains("Status     In Progress"));
        assert!(joined.contains("Updated    2025-12-01"));
        assert!(joined.contains("Fix versions 1.2.0"));
        assert!(joined.contains("Components backend"));
        assert!(joined.contains("URL        https://example.atlassian.net/browse/PROJ-1"));
        assert!(joined.contains("Description"));
        assert!(joined.contains("Line one"));
        assert!(joined.contains("Line two"));
    }

    #[test]
    fn missing_optional_fields_are_omitted() {
        let mut issue = issue();
        issue.priority.clear();
        issue.assignee.clear();
        issue.fix_versions.clear();
        issue.components.clear();
        issue.description.clear();
        let joined = detail_lines(&issue).join("\n");
        assert!(!joined.contains("Priority"));
        assert!(!joined.contains("Assignee"));
        assert!(!joined.contains("Fix versions"));
        assert!(!joined.contains("Components"));
        assert!(joined.contains("No description"));
    }

    #[test]
    fn short_dates_strip_the_time_part() {
        assert_eq!(short_date("2025-12-01T10:00:00.000+0100"), "2025-12-01");
        assert_eq!(short_date("yesterday"), "yesterday");
    }
}
