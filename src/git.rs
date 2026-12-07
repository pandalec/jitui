use std::process::Command;

use crate::jira::Issue;

fn run_git(directory: &std::path::Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(directory)
        .output()
        .map_err(|e| format!("git {}: {e}", args.first().unwrap_or(&"git")))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

pub fn git_available() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

pub fn repo_name(directory: &std::path::Path) -> Option<String> {
    let toplevel = run_git(directory, &["rev-parse", "--show-toplevel"]).ok()?;
    toplevel
        .rsplit('/')
        .next()
        .map(str::to_string)
        .filter(|name| !name.is_empty())
}

// German diacritics map before lowercasing so branch names stay
// readable (ä -> ae), matching the jiratui.nvim slug rules.
pub fn slugify(text: &str) -> String {
    let text = text
        .replace(['ä', 'Ä'], "ae")
        .replace(['ö', 'Ö'], "oe")
        .replace(['ü', 'Ü'], "ue")
        .replace('ß', "ss")
        .to_lowercase();
    let mut slug = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_ascii_lowercase() || character.is_ascii_digit() {
            slug.push(character);
        } else if character == '.' || character == '-' {
            if !slug.ends_with('.') && !slug.ends_with('-') && !slug.is_empty() {
                slug.push(character);
            }
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    while slug.ends_with('.') || slug.ends_with('-') {
        slug.pop();
    }
    let slug = if slug.len() > 80 {
        // Cut on a char boundary, then drop any dangling separator.
        slug.chars().take(80).collect::<String>()
    } else {
        slug
    };
    let slug = slug
        .trim_matches(|c: char| c == '-' || c == '.')
        .to_string();
    if slug.is_empty() {
        "wip".to_string()
    } else {
        slug
    }
}

pub fn apply_template(template: &str, issue: &Issue) -> String {
    let mut out = template
        .replace("{key}", &issue.key)
        .replace("{lowerkey}", &issue.key.to_lowercase())
        .replace("{upperkey}", &issue.key.to_uppercase())
        .replace("{summary}", &issue.summary)
        .replace("{slug}", &slugify(&issue.summary))
        .replace("{type}", &issue.issue_type)
        .replace("{status}", &issue.status)
        .replace("{assignee}", &issue.assignee)
        .replace("{project}", &issue.project);
    out = out.replace("{components}", &issue.components.join("-"));
    // Templates can collide separators (ticket//KEY--); collapse them.
    let mut collapsed = String::with_capacity(out.len());
    let mut previous_separator = false;
    for character in out.chars() {
        if character == '/' || character == '-' {
            if !previous_separator {
                collapsed.push(character);
            }
            previous_separator = true;
        } else {
            collapsed.push(character);
            previous_separator = false;
        }
    }
    collapsed
        .trim_matches(|c: char| c == '/' || c == '-')
        .to_string()
}

pub fn branch_name(template: &str, issue: &Issue) -> String {
    apply_template(template, issue)
}

pub fn commit_message(template: &str, issue: &Issue) -> String {
    apply_template(template, issue)
}

fn branch_exists_local(directory: &std::path::Path, branch: &str) -> bool {
    run_git(
        directory,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )
    .is_ok()
}

fn branch_exists_remote(directory: &std::path::Path, remote: &str, branch: &str) -> bool {
    run_git(
        directory,
        &["ls-remote", "--exit-code", "--heads", remote, branch],
    )
    .is_ok()
}

fn switch(directory: &std::path::Path, branch: &str) -> Result<(), String> {
    if run_git(directory, &["switch", branch]).is_ok() {
        return Ok(());
    }
    run_git(directory, &["checkout", branch]).map(|_| ())
}

// The base for a fresh branch: the remote's HEAD when it resolves,
// otherwise the current commit.
fn default_base(directory: &std::path::Path, remote: &str) -> String {
    if let Ok(head) = run_git(
        directory,
        &[
            "symbolic-ref",
            "--short",
            &format!("refs/remotes/{remote}/HEAD"),
        ],
    ) && !head.is_empty()
    {
        return head;
    }
    "HEAD".to_string()
}

/// Creates the issue's branch when missing and checks it out.
/// Returns the branch name on success.
pub fn create_or_switch_branch(
    directory: &std::path::Path,
    remote: &str,
    template: &str,
    issue: &Issue,
) -> Result<String, String> {
    let branch = branch_name(template, issue);
    if branch.is_empty() {
        return Err("the branch template produced an empty name".to_string());
    }
    if branch_exists_local(directory, &branch) {
        switch(directory, &branch)?;
        return Ok(branch);
    }
    if branch_exists_remote(directory, remote, &branch) {
        let tracking = format!("{remote}/{branch}");
        if run_git(directory, &["switch", "-c", &branch, "--track", &tracking]).is_ok() {
            return Ok(branch);
        }
        if run_git(directory, &["checkout", "-t", &tracking]).is_ok() {
            return Ok(branch);
        }
        return Err(format!("failed to track {tracking}"));
    }
    // --no-track: a fresh ticket branch must not silently track a
    // stray remote branch (e.g. origin/main).
    let base = default_base(directory, remote);
    run_git(directory, &["branch", "--no-track", &branch, &base])
        .map_err(|e| format!("failed to create branch from {base}: {e}"))?;
    switch(directory, &branch)?;
    Ok(branch)
}

pub fn open_in_browser(url: &str) -> Result<(), String> {
    Command::new("xdg-open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("xdg-open: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn issue() -> Issue {
        serde_json::from_value(json!({
            "key": "PROJ-123",
            "summary": "Fix the lägin timeout",
            "description": "",
            "issue_type": "Bug",
            "status": "In Progress",
            "priority": "",
            "assignee": "Carsten",
            "updated": "",
            "project": "PROJ",
            "url": "",
            "fix_versions": [],
            "components": []
        }))
        .unwrap()
    }

    #[test]
    fn slugifies_summaries_like_the_neovim_plugin() {
        assert_eq!(slugify("Fix the lägin timeout"), "fix-the-laegin-timeout");
        assert_eq!(slugify("Größer  Überfluss"), "groesser-ueberfluss");
        assert_eq!(slugify("A/B  test.vue"), "a-b-test.vue");
        assert_eq!(slugify("  --..--  "), "wip");
        let long = "x".repeat(120);
        let slug = slugify(&long);
        assert!(slug.chars().count() <= 80);
    }

    #[test]
    fn applies_branch_templates() {
        let issue = issue();
        assert_eq!(
            branch_name("ticket/{key}_{slug}", &issue),
            "ticket/PROJ-123_fix-the-laegin-timeout"
        );
        assert_eq!(
            commit_message("{key}: {summary}", &issue),
            "PROJ-123: Fix the lägin timeout"
        );
    }

    #[test]
    fn collapses_template_separator_runs() {
        let issue = issue();
        assert_eq!(
            apply_template("{key}//{slug}--", &issue),
            "PROJ-123/fix-the-laegin-timeout"
        );
    }

    #[test]
    fn template_components_placeholder_joins_values() {
        let mut issue = issue();
        issue.components = vec!["backend".into(), "auth".into()];
        assert_eq!(
            apply_template("work/{components}", &issue),
            "work/backend-auth"
        );
    }
}
