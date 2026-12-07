use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::jira::Issue;

pub const CACHE_VERSION: u64 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheData {
    #[serde(default)]
    pub version: u64,
    #[serde(default)]
    pub working_dir: String,
    #[serde(default)]
    pub written_at: u64,
    pub jql_id: i64,
    pub focus: String,
    pub selected_issue: usize,
    pub issues: Vec<Issue>,
}

// One cache file per project directory, named by an FNV-1a hash of
// the canonical path so projects never share a file.
pub(crate) fn cache_path(dir: &Path) -> PathBuf {
    let canonical = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in canonical.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    std::env::temp_dir().join(format!("jitui-cache-{hash:016x}.toml"))
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since_epoch| since_epoch.as_secs())
        .unwrap_or(0)
}

pub fn save(dir: &Path, mut data: CacheData) -> io::Result<()> {
    data.version = CACHE_VERSION;
    data.working_dir = dir
        .canonicalize()
        .unwrap_or_else(|_| dir.to_path_buf())
        .display()
        .to_string();
    data.written_at = now_secs();
    let content = toml::to_string(&data).map_err(io::Error::other)?;
    std::fs::write(cache_path(dir), content)
}

pub fn load(dir: &Path, jql_id: i64, ttl_minutes: u64) -> Option<CacheData> {
    let path = cache_path(dir);
    let content = std::fs::read_to_string(&path).ok()?;
    let data: CacheData = toml::from_str(&content).ok()?;
    let canonical = dir
        .canonicalize()
        .map(|path| path.display().to_string())
        .ok()?;
    let expired = now_secs().saturating_sub(data.written_at) > ttl_minutes.saturating_mul(60);
    let valid = data.version == CACHE_VERSION
        && data.working_dir == canonical
        && data.jql_id == jql_id
        && !expired;
    if !valid {
        if expired {
            let _ = std::fs::remove_file(&path);
        }
        return None;
    }
    Some(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn issue(key: &str) -> Issue {
        serde_json::from_value(json!({
            "key": key,
            "summary": format!("summary {key}"),
            "description": "text",
            "issue_type": "Bug",
            "status": "To Do",
            "priority": "",
            "assignee": "",
            "updated": "",
            "project": "PROJ",
            "url": "",
            "fix_versions": [],
            "components": ["backend"]
        }))
        .unwrap()
    }

    fn data(jql_id: i64, issues: usize) -> CacheData {
        CacheData {
            version: 0,
            working_dir: String::new(),
            written_at: 0,
            jql_id,
            focus: "issues".into(),
            selected_issue: 0,
            issues: (0..issues)
                .map(|index| issue(&format!("PROJ-{index}")))
                .collect(),
        }
    }

    fn test_dir(label: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("jitui-cache-test-{label}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_file(cache_path(dir));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = test_dir("roundtrip");
        save(&dir, data(10, 2)).unwrap();

        let loaded = load(&dir, 10, 10).unwrap();
        assert_eq!(loaded.version, CACHE_VERSION);
        assert_eq!(loaded.issues.len(), 2);
        assert_eq!(loaded.issues[0].key, "PROJ-0");
        assert_eq!(
            loaded.working_dir,
            dir.canonicalize().unwrap().display().to_string()
        );

        // a different JQL preset must not serve another search's cache
        assert!(load(&dir, 20, 10).is_none());
        let other = test_dir("other");
        assert!(load(&other, 10, 10).is_none());

        cleanup(&dir);
        cleanup(&other);
    }

    #[test]
    fn expired_cache_is_ignored_and_removed() {
        let dir = test_dir("expired");
        let mut stale = data(10, 1);
        stale.written_at = now_secs().saturating_sub(2 * 60);
        let content = toml::to_string(&stale).unwrap();
        let path = cache_path(&dir);
        std::fs::write(&path, content).unwrap();

        assert!(load(&dir, 10, 1).is_none(), "cache older than the TTL");
        assert!(!path.exists(), "an expired cache file is removed");

        save(&dir, data(10, 1)).unwrap();
        assert!(load(&dir, 10, 1).is_some());

        cleanup(&dir);
    }

    #[test]
    fn cache_files_are_per_directory() {
        let one = test_dir("per-a");
        let two = test_dir("per-b");
        assert_ne!(cache_path(&one), cache_path(&two));
        save(&one, data(10, 1)).unwrap();
        assert!(load(&one, 10, 10).is_some());
        assert!(load(&two, 10, 10).is_none(), "no shared file");

        cleanup(&one);
        cleanup(&two);
    }
}
