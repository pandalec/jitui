use std::io;
use std::sync::mpsc;
use std::thread;

use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::adf;
use crate::config::{Config, JqlPreset};

/// Credentials come from the environment (e.g. fish's private.fish),
/// never from a file checked in anywhere.
#[derive(Debug, Clone)]
pub struct JiraConnection {
    pub base_url: String,
    username: String,
    token: String,
}

impl JiraConnection {
    pub fn from_env() -> Result<Self, String> {
        let missing = |name: &str| format!("{name} is not set");
        let base_url =
            std::env::var("JITUI_JIRA_BASE_URL").map_err(|_| missing("JITUI_JIRA_BASE_URL"))?;
        let username =
            std::env::var("JITUI_JIRA_USERNAME").map_err(|_| missing("JITUI_JIRA_USERNAME"))?;
        let token = std::env::var("JITUI_JIRA_TOKEN").map_err(|_| missing("JITUI_JIRA_TOKEN"))?;
        if base_url.trim().is_empty() {
            return Err("JITUI_JIRA_BASE_URL is empty".to_string());
        }
        if token.trim().is_empty() {
            return Err("JITUI_JIRA_TOKEN is empty".to_string());
        }
        Ok(Self::from_parts(&base_url, &username, &token))
    }

    pub fn from_parts(base_url: &str, username: &str, token: &str) -> Self {
        Self {
            base_url: base_url.trim().trim_end_matches('/').to_string(),
            username: username.to_string(),
            token: token.to_string(),
        }
    }
}

/// The preset id the app starts with: the configured id, the one
/// matching the repository name, or the project fallback.
pub fn resolve_jql_id(config: &Config, repo_name: Option<&str>) -> Option<i64> {
    if config.default_jql_id >= 0 && config.preset(config.default_jql_id).is_some() {
        return Some(config.default_jql_id);
    }
    if let Some(repo) = repo_name
        && let Some(preset) = config.jql_presets.iter().find(|preset| {
            preset.label.eq_ignore_ascii_case(repo) && !preset.expression.trim().is_empty()
        })
    {
        return Some(preset.id);
    }
    // One preset means no ambiguity to resolve; otherwise the
    // project key narrows the server-wide default search down.
    let usable = config.presets_by_id();
    if usable.len() == 1 {
        return usable.keys().next().copied();
    }
    None
}

// Splits "where ORDER BY order" so extra filters can merge into the
// where part without touching the sort.
fn split_order_clause(jql: &str) -> (Option<&str>, Option<&str>) {
    let jql = jql.trim();
    if jql.is_empty() {
        return (None, None);
    }
    // to_ascii_lowercase keeps byte offsets stable, so the position
    // found in the lowered string indexes the original.
    if let Some(position) = jql.to_ascii_lowercase().find(" order by ") {
        let where_part = jql[..position].trim();
        let order = jql[position + " order by ".len()..].trim();
        let where_part = (!where_part.is_empty()).then_some(where_part);
        let order = (!order.is_empty()).then_some(order);
        return (where_part, order);
    }
    if jql.to_ascii_lowercase().starts_with("order by ") {
        let order = jql["order by ".len()..].trim();
        if !order.is_empty() {
            return (None, Some(order));
        }
    }
    (Some(jql), None)
}

pub fn compose_jql(config: &Config, preset: Option<&JqlPreset>) -> String {
    let (where_part, order) = preset
        .map(|preset| split_order_clause(&preset.expression))
        .unwrap_or((None, None));
    let mut where_part = where_part.filter(|part| !part.trim().is_empty());

    let mut extras = Vec::new();
    let project = config
        .project
        .as_deref()
        .filter(|p| !p.trim().is_empty())
        .map(str::to_string)
        .or_else(|| {
            // Without a preset the project key keeps the search scoped.
            (preset.is_none())
                .then(|| config.default_project.clone())
                .flatten()
        });
    if let Some(project) = project {
        extras.push(format!("project = \"{project}\""));
    }
    if let Some(assignee) = config.assignee.as_deref().filter(|a| !a.trim().is_empty()) {
        let who = if assignee.eq_ignore_ascii_case("me") {
            "currentUser()".to_string()
        } else {
            assignee.to_string()
        };
        extras.push(format!("assignee = {who}"));
    }
    if !config.status.is_empty() {
        let joined = config
            .status
            .iter()
            .map(|status| format!("\"{status}\""))
            .collect::<Vec<_>>()
            .join(",");
        extras.push(format!("status in ({joined})"));
    }
    if let Some(days) = config.day_interval {
        extras.push(format!("updated >= -{days}d"));
    }

    let mut parts = Vec::new();
    if let Some(where_part) = where_part.take() {
        parts.push(format!("({where_part})"));
    }
    if !extras.is_empty() {
        parts.push(extras.join(" AND "));
    }
    let mut merged = parts.join(" AND ");
    if !merged.is_empty() {
        if let Some(order) = order {
            merged = format!("{merged} ORDER BY {order}");
        }
        merged
    } else {
        String::new()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Issue {
    pub key: String,
    pub summary: String,
    pub description: String,
    pub issue_type: String,
    pub status: String,
    pub priority: String,
    pub assignee: String,
    pub updated: String,
    pub project: String,
    pub url: String,
    pub fix_versions: Vec<String>,
    pub components: Vec<String>,
}

// The search endpoint rejects a comma-separated fields string; it
// must be an array.
const SEARCH_FIELDS: [&str; 10] = [
    "summary",
    "description",
    "status",
    "assignee",
    "priority",
    "issuetype",
    "updated",
    "project",
    "fixVersions",
    "components",
];

fn basic_auth(username: &str, token: &str) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(format!("{username}:{token}"));
    format!("Basic {encoded}")
}

fn name_field(value: Option<&serde_json::Value>) -> String {
    value
        .and_then(|value| value.get("name"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn display_name_field(value: Option<&serde_json::Value>) -> String {
    value
        .and_then(|value| {
            value
                .get("displayName")
                .or_else(|| value.get("name"))
                .and_then(serde_json::Value::as_str)
        })
        .unwrap_or_default()
        .to_string()
}

fn string_list_field(value: Option<&serde_json::Value>) -> Vec<String> {
    value
        .and_then(serde_json::Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| {
                    entry
                        .get("name")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn normalize_issue(raw: &serde_json::Value, base_url: &str) -> Issue {
    let key = raw
        .get("key")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let fields = raw.get("fields");
    let get = |name: &str| fields.and_then(|fields| fields.get(name));
    Issue {
        url: format!("{base_url}/browse/{key}"),
        key,
        summary: get("summary")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string(),
        description: adf::to_plain_text(get("description")),
        issue_type: name_field(get("issuetype")),
        status: name_field(get("status")),
        priority: name_field(get("priority")),
        assignee: display_name_field(get("assignee")),
        updated: get("updated")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string(),
        project: fields
            .and_then(|fields| fields.get("project"))
            .and_then(|project| project.get("key"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string(),
        fix_versions: string_list_field(get("fixVersions")),
        components: string_list_field(get("components")),
    }
}

// One search page; an empty JQL lets the server apply its defaults.
fn search_page(
    connection: &JiraConnection,
    jql: &str,
    next_page_token: Option<&str>,
    page_size: u64,
) -> Result<serde_json::Value, String> {
    let url = format!("{}/rest/api/3/search/jql", connection.base_url);
    let mut body = serde_json::json!({
        "fields": SEARCH_FIELDS,
        "maxResults": page_size,
    });
    if !jql.trim().is_empty() {
        body["jql"] =
            serde_json::Value::String(jql.split_whitespace().collect::<Vec<_>>().join(" "));
    }
    if let Some(token) = next_page_token.filter(|token| !token.is_empty()) {
        body["nextPageToken"] = serde_json::Value::String(token.to_string());
    }
    let response = ureq::post(&url)
        .set(
            "Authorization",
            &basic_auth(&connection.username, &connection.token),
        )
        .set("Accept", "application/json")
        .send_json(body)
        .map_err(|e| format!("{url}: {e}"))?;
    response
        .into_json::<serde_json::Value>()
        .map_err(|e| format!("invalid JSON response: {e}"))
}

pub fn fetch_issues(
    connection: &JiraConnection,
    jql: &str,
    max_results: i64,
) -> Result<Vec<Issue>, String> {
    let paginate = max_results == -1 || max_results > 100;
    let page_size = if paginate {
        100
    } else {
        max_results.max(1) as u64
    };

    let mut collected: Vec<Issue> = Vec::new();
    let mut next_page_token: Option<String> = None;
    loop {
        let page = search_page(
            connection,
            jql,
            next_page_token.as_deref(),
            if collected.is_empty() { page_size } else { 100 },
        )?;
        if let Some(issues) = page.get("issues").and_then(serde_json::Value::as_array) {
            collected.extend(
                issues
                    .iter()
                    .map(|raw| normalize_issue(raw, &connection.base_url)),
            );
        }
        next_page_token = page
            .get("nextPageToken")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
        let is_last = page
            .get("isLast")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(next_page_token.is_none());
        let have_enough = max_results != -1 && collected.len() >= max_results as usize;
        if is_last || have_enough {
            break;
        }
    }
    if max_results != -1 && collected.len() > max_results as usize {
        collected.truncate(max_results as usize);
    }
    Ok(collected)
}

pub enum LoadResult {
    Loaded(Vec<Issue>),
    Error(String),
}

pub fn spawn_issue_loader(connection: JiraConnection, jql: String, max_results: i64) -> Receiver {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let result = match fetch_issues(&connection, &jql, max_results) {
            Ok(issues) => LoadResult::Loaded(issues),
            Err(e) => LoadResult::Error(e),
        };
        let _ = sender.send(result);
    });
    Receiver { receiver }
}

// A thin wrapper so App can hold the loader without a generic type.
pub struct Receiver {
    receiver: mpsc::Receiver<LoadResult>,
}

impl Receiver {
    pub fn try_result(&self) -> Option<Result<Vec<Issue>, String>> {
        match self.receiver.try_recv() {
            Ok(LoadResult::Loaded(issues)) => Some(Ok(issues)),
            Ok(LoadResult::Error(e)) => Some(Err(e)),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(io::Error::other(
                "issue loader exited unexpectedly",
            )
            .to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        let mut config = Config::test();
        config.jql_presets = vec![
            JqlPreset {
                id: 10,
                label: "My Open Issues".into(),
                expression: "assignee = currentUser() ORDER BY updated DESC".into(),
            },
            JqlPreset {
                id: 20,
                label: "repo-name".into(),
                expression: "project = \"OTHER\" AND status != Done".into(),
            },
        ];
        config.default_project = Some("PROJ".into());
        config
    }

    #[test]
    fn resolves_jql_id_by_config_repo_or_single_preset() {
        let mut config = config();
        config.default_jql_id = 20;
        assert_eq!(resolve_jql_id(&config, None), Some(20));
        config.default_jql_id = 10;
        assert_eq!(resolve_jql_id(&config, None), Some(10));
        config.default_jql_id = 99;
        assert_eq!(resolve_jql_id(&config, None), None);
        config.default_jql_id = -1;
        assert_eq!(resolve_jql_id(&config, Some("repo-name")), Some(20));
        assert_eq!(resolve_jql_id(&config, Some("Repo-Name")), Some(20));
        assert_eq!(resolve_jql_id(&config, Some("other")), None);
    }

    #[test]
    fn a_configured_id_only_counts_with_a_preset() {
        let mut config = config();
        config.jql_presets.clear();
        config.default_jql_id = 10;
        assert_eq!(
            resolve_jql_id(&config, None),
            None,
            "an id without a preset must not select anything"
        );
    }

    #[test]
    fn falls_back_to_the_only_preset() {
        let mut config = config();
        config.jql_presets.truncate(1);
        assert_eq!(resolve_jql_id(&config, None), Some(10));
    }

    #[test]
    fn composes_jql_from_preset_and_filters() {
        let mut config = config();
        config.default_jql_id = 10;
        config.assignee = Some("me".into());
        config.status = vec!["In Progress".into(), "To Do".into()];
        config.day_interval = Some(7);
        let preset = config.preset(10).unwrap();
        let jql = compose_jql(&config, Some(preset));
        assert_eq!(
            jql,
            "(assignee = currentUser()) AND assignee = currentUser() \
             AND status in (\"In Progress\",\"To Do\") AND updated >= -7d \
             ORDER BY updated DESC"
        );
    }

    #[test]
    fn composes_jql_without_a_preset_from_the_project_key() {
        let config = config();
        let jql = compose_jql(&config, None);
        assert_eq!(jql, "project = \"PROJ\"");
    }

    #[test]
    fn merges_extras_into_a_preset_without_order() {
        let mut config = config();
        config.default_jql_id = 20;
        config.project = Some("THIRD".into());
        let preset = config.preset(20).unwrap();
        let jql = compose_jql(&config, Some(preset));
        assert_eq!(
            jql,
            "(project = \"OTHER\" AND status != Done) AND project = \"THIRD\""
        );
    }

    #[test]
    fn composes_jql_from_env_parts() {
        let connection = JiraConnection::from_parts(
            "https://example.atlassian.net/",
            "me@example.com",
            "secret",
        );
        assert_eq!(connection.base_url, "https://example.atlassian.net");
    }

    #[test]
    fn normalizes_issues_from_raw_json() {
        let raw = serde_json::json!({
            "key": "PROJ-42",
            "fields": {
                "summary": "Fix login",
                "description": {"type": "doc", "content": [
                    {"type": "paragraph", "content": [{"type": "text", "text": "It breaks."}]}
                ]},
                "status": {"name": "In Progress"},
                "issuetype": {"name": "Bug"},
                "priority": {"name": "High"},
                "assignee": {"displayName": "Carsten"},
                "updated": "2025-12-01T10:00:00.000+0100",
                "project": {"key": "PROJ"},
                "fixVersions": [{"name": "1.2.0"}],
                "components": [{"name": "backend"}, {"name": "auth"}]
            }
        });
        let issue = normalize_issue(&raw, "https://example.atlassian.net");
        assert_eq!(issue.key, "PROJ-42");
        assert_eq!(issue.summary, "Fix login");
        assert_eq!(issue.description, "It breaks.");
        assert_eq!(issue.status, "In Progress");
        assert_eq!(issue.issue_type, "Bug");
        assert_eq!(issue.priority, "High");
        assert_eq!(issue.assignee, "Carsten");
        assert_eq!(issue.project, "PROJ");
        assert_eq!(issue.fix_versions, ["1.2.0"]);
        assert_eq!(issue.components, ["backend", "auth"]);
        assert_eq!(issue.url, "https://example.atlassian.net/browse/PROJ-42");
    }
}
