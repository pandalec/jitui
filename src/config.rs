use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use xdg::BaseDirectories;

/// A predefined JQL expression from the config; the `id` pairs with
/// `default_jql_id` and the `label` can match the repository name.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct JqlPreset {
    pub id: i64,
    pub label: String,
    pub expression: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// JQL preset id from `jql_presets`; -1 auto-selects by matching
    /// the repository name against the preset labels.
    #[serde(default = "default_jql_id")]
    pub default_jql_id: i64,
    #[serde(default)]
    pub jql_presets: Vec<JqlPreset>,
    /// Fallback JQL hard filter merged into the preset expression.
    #[serde(default)]
    pub project: Option<String>,
    /// Project key narrowing the search when no preset is selected.
    #[serde(default)]
    pub default_project: Option<String>,
    /// "me" or a Jira username.
    #[serde(default)]
    pub assignee: Option<String>,
    /// -1 fetches all issues via pagination.
    #[serde(default = "default_max_results")]
    pub max_results: i64,
    #[serde(default)]
    pub status: Vec<String>,
    /// Limits the search to issues updated within the last N days.
    #[serde(default)]
    pub day_interval: Option<u32>,
    #[serde(default = "default_branch_template")]
    pub branch_template: String,
    #[serde(default = "default_commit_template")]
    pub commit_template: String,
    #[serde(default = "default_remote")]
    pub git_remote: String,
    #[serde(default = "default_flavor")]
    pub flavor: String,
    #[serde(default = "default_layout")]
    pub layout: String,
    #[serde(default = "default_strip_percent")]
    pub strip_percent: u8,
    #[serde(default = "default_true")]
    pub mouse: bool,
    #[serde(default)]
    pub theme: Option<String>,
    #[serde(default = "default_true")]
    pub cache: bool,
    #[serde(default = "default_cache_time_minutes")]
    pub cache_time_minutes: u64,
}

fn default_true() -> bool {
    true
}

fn default_jql_id() -> i64 {
    -1
}

fn default_max_results() -> i64 {
    100
}

fn default_branch_template() -> String {
    "ticket/{key}_{slug}".to_string()
}

fn default_commit_template() -> String {
    "{key}: {summary}".to_string()
}

fn default_remote() -> String {
    "origin".to_string()
}

fn default_flavor() -> String {
    "auto".to_string()
}

fn default_layout() -> String {
    "horizontal".to_string()
}

fn default_strip_percent() -> u8 {
    60
}

fn default_cache_time_minutes() -> u64 {
    10
}

impl Default for Config {
    fn default() -> Self {
        Self {
            default_jql_id: default_jql_id(),
            jql_presets: Vec::new(),
            project: None,
            default_project: None,
            assignee: None,
            max_results: default_max_results(),
            status: Vec::new(),
            day_interval: None,
            branch_template: default_branch_template(),
            commit_template: default_commit_template(),
            git_remote: default_remote(),
            flavor: default_flavor(),
            layout: default_layout(),
            strip_percent: default_strip_percent(),
            mouse: default_true(),
            theme: None,
            cache: default_true(),
            cache_time_minutes: default_cache_time_minutes(),
        }
    }
}

impl Config {
    #[cfg(test)]
    pub(crate) fn test() -> Self {
        Self {
            cache: false,
            ..Self::default()
        }
    }

    /// The presets ordered by id; the first entry is the cycle start
    /// for `p`.
    pub fn presets_by_id(&self) -> BTreeMap<i64, &JqlPreset> {
        self.jql_presets
            .iter()
            .map(|preset| (preset.id, preset))
            .collect()
    }

    pub fn preset(&self, id: i64) -> Option<&JqlPreset> {
        self.jql_presets
            .iter()
            .find(|preset| preset.id == id)
            .filter(|preset| !preset.expression.trim().is_empty())
    }

    pub fn load() -> Self {
        let xdg_dirs = BaseDirectories::with_prefix("jitui");
        let config_path = xdg_dirs.find_config_file("config.toml");
        if let Some(path) = config_path
            && let Ok(content) = std::fs::read_to_string(&path)
            && let Ok(config) = toml::from_str(&content)
        {
            return config;
        }
        let default_config = Self::default();
        if let Err(e) = default_config.save() {
            eprintln!("Warning: Failed to save default config: {}", e);
        }
        default_config
    }

    pub fn save(&self) -> io::Result<()> {
        let dirs = BaseDirectories::with_prefix("jitui");
        let config_path = dirs.place_config_file("config.toml")?;

        let content = toml::to_string(self).map_err(io::Error::other)?;
        std::fs::write(config_path, content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_serializes_round_trip() {
        let config = Config::default();
        let content = toml::to_string(&config).unwrap();
        let parsed: Config = toml::from_str(&content).unwrap();
        assert_eq!(parsed.default_jql_id, -1);
        assert_eq!(parsed.branch_template, "ticket/{key}_{slug}");
        assert_eq!(parsed.commit_template, "{key}: {summary}");
        assert_eq!(parsed.max_results, 100);
        assert_eq!(parsed.cache_time_minutes, 10);
        assert_eq!(parsed.strip_percent, 60);
        assert!(parsed.theme.is_none());
    }

    #[test]
    fn filters_can_be_overridden() {
        let parsed: Config = toml::from_str(
            r#"
default_jql_id = 10
project = "PROJ"
assignee = "me"
max_results = -1
status = ["In Progress", "To Do"]
day_interval = 7
"#,
        )
        .unwrap();
        assert_eq!(parsed.default_jql_id, 10);
        assert_eq!(parsed.project.as_deref(), Some("PROJ"));
        assert_eq!(parsed.assignee.as_deref(), Some("me"));
        assert_eq!(parsed.max_results, -1);
        assert_eq!(parsed.status, ["In Progress", "To Do"]);
        assert_eq!(parsed.day_interval, Some(7));
    }

    #[test]
    fn theme_path_round_trip() {
        let content = r#"
flavor = "dark"
theme = "~/.config/yazi/theme.toml"
"#;
        let parsed: Config = toml::from_str(content).unwrap();
        assert_eq!(parsed.theme.as_deref(), Some("~/.config/yazi/theme.toml"));
    }

    #[test]
    fn mouse_can_be_disabled() {
        let parsed: Config = toml::from_str("mouse = false").unwrap();
        assert!(!parsed.mouse);
    }

    #[test]
    fn cache_can_be_disabled_and_retimed() {
        let parsed: Config = toml::from_str("cache = false\ncache_time_minutes = 1\n").unwrap();
        assert!(!parsed.cache);
        assert_eq!(parsed.cache_time_minutes, 1);
    }

    #[test]
    fn jql_presets_parse_from_toml() {
        let content = r#"
default_jql_id = 30

[[jql_presets]]
id = 10
label = "My Open Issues"
expression = "assignee = currentUser() ORDER BY updated DESC"

[[jql_presets]]
id = 30
label = "repo-name"
expression = "project = \"PROJ\""
"#;
        let parsed: Config = toml::from_str(content).unwrap();
        assert_eq!(parsed.jql_presets.len(), 2);
        assert!(parsed.preset(10).is_some());
        assert!(parsed.preset(30).is_some());
        assert!(parsed.preset(99).is_none());
        assert_eq!(parsed.presets_by_id()[&10].label, "My Open Issues");
        assert_eq!(parsed.default_jql_id, 30);
        assert_eq!(parsed.default_project, None);
    }

    #[test]
    fn empty_preset_expressions_are_ignored() {
        let content = r#"
[[jql_presets]]
id = 10
label = "Broken"
expression = ""
"#;
        let parsed: Config = toml::from_str(content).unwrap();
        assert!(
            parsed.preset(10).is_none(),
            "an empty expression is not a preset"
        );
    }

    #[test]
    fn default_project_round_trip() {
        let content = r#"
default_project = "PANDA"
"#;
        let parsed: Config = toml::from_str(content).unwrap();
        assert_eq!(parsed.default_project.as_deref(), Some("PANDA"));
        assert!(parsed.jql_presets.is_empty());
    }
}
