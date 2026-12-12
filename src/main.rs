use std::io;
use std::path::Path;

use clap::Parser;
use crossterm::ExecutableCommand;
use crossterm::event::{
    DisableMouseCapture, EnableMouseCapture, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::{Terminal, backend::CrosstermBackend};

mod adf;
mod app;
mod cache;
mod config;
mod fuzzy;
mod git;
mod jira;
mod select;
mod theme;
mod ui;

use app::App;
use config::Config;
use jira::JiraConnection;
use theme::Flavor;

#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
struct Args {
    #[arg(short, long, value_name = "DIR", default_value = ".")]
    directory: String,
}

struct TerminalGuard;

impl TerminalGuard {
    fn enter(mouse: bool) -> io::Result<Self> {
        io::stdout().execute(EnterAlternateScreen)?;
        enable_raw_mode()?;
        // Without this, most terminals report Shift-Enter as a plain
        // Enter with no modifiers.
        io::stdout().execute(PushKeyboardEnhancementFlags(
            KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES,
        ))?;
        if mouse {
            io::stdout().execute(EnableMouseCapture)?;
        }
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        // A no-op when capture never came on; never leaks into the shell.
        let _ = io::stdout().execute(DisableMouseCapture);
        let _ = io::stdout().execute(PopKeyboardEnhancementFlags);
        let _ = disable_raw_mode();
        let _ = io::stdout().execute(LeaveAlternateScreen);
    }
}

fn default_theme_path() -> Option<std::path::PathBuf> {
    xdg::BaseDirectories::with_prefix("jitui")
        .place_config_file("theme.toml")
        .ok()
}

// The default project is instance-specific, so the environment
// (private.fish) wins over whatever the config file carries.
fn apply_env_overrides(mut config: Config) -> Config {
    if let Ok(project) = std::env::var("JITUI_DEFAULT_PROJECT") {
        config.default_project = (!project.trim().is_empty()).then(|| project.trim().to_string());
    }
    config
}

fn main() -> io::Result<()> {
    let args = Args::parse();

    let dir = Path::new(&args.directory);
    if !dir.exists() {
        eprintln!("Error: Directory '{}' does not exist", dir.display());
        std::process::exit(1);
    }

    let connection = match JiraConnection::from_env() {
        Ok(connection) => connection,
        Err(e) => {
            eprintln!("Error: {e}");
            eprintln!("jitui reads its Jira credentials from the environment:");
            eprintln!("  JITUI_JIRA_BASE_URL   https://your-company.atlassian.net");
            eprintln!("  JITUI_JIRA_USERNAME   you@example.com");
            eprintln!("  JITUI_JIRA_TOKEN      atlassian-token");
            std::process::exit(1);
        }
    };

    let config = apply_env_overrides(Config::load());
    // Without a resolvable preset or a project key the search would
    // return every issue the account can see; refuse that instead.
    let repo_name = git::repo_name(dir);
    if jira::resolve_jql_id(&config, repo_name.as_deref()).is_none()
        && config.default_project.is_none()
    {
        eprintln!(
            "Error: no JQL preset matches (default_jql_id = {}, repo = {:?}) and \
             no default_project is set (JITUI_DEFAULT_PROJECT).",
            config.default_jql_id,
            repo_name.unwrap_or_default()
        );
        std::process::exit(1);
    }

    let _guard = TerminalGuard::enter(config.mouse)?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;

    // Flavor detection queries the terminal; it needs raw mode and
    // must run before the event loop takes over stdin.
    let mut app = App::new(connection, config.clone(), dir.to_path_buf(), None);
    let theme_path = match config.theme.as_deref() {
        Some("none") | Some("") => None,
        Some(path) => Some(theme::expand_tilde(path)),
        None => default_theme_path(),
    };
    app.set_flavor(Flavor::resolve(&config.flavor));
    app.set_theme_file(theme_path);
    let res = app.run(&mut terminal);
    app.save_cache();

    drop(_guard);

    if let Err(err) = res {
        println!("Error: {err:?}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_overrides_the_default_project() {
        let _home = crate::app::test_env::HOME.lock().unwrap();

        // A developer shell (private.fish) may export this variable;
        // the test needs to start from a clean slate and must put the
        // value back even when an assert fails mid-test.
        let saved = std::env::var("JITUI_DEFAULT_PROJECT").ok();
        struct Restore(&'static str, Option<String>);
        impl Drop for Restore {
            fn drop(&mut self) {
                // SAFETY: dropped on the thread holding the test_env
                // lock.
                unsafe {
                    match &self.1 {
                        Some(value) => std::env::set_var(self.0, value),
                        None => std::env::remove_var(self.0),
                    }
                }
            }
        }
        let _restore = Restore("JITUI_DEFAULT_PROJECT", saved);

        // SAFETY: set per test under the test_env lock.
        unsafe {
            std::env::remove_var("JITUI_DEFAULT_PROJECT");
            let config = apply_env_overrides(Config::default());
            assert_eq!(config.default_project, None);

            std::env::set_var("JITUI_DEFAULT_PROJECT", " PANDA ");
            let config = apply_env_overrides(Config::default());
            assert_eq!(config.default_project.as_deref(), Some("PANDA"));
            std::env::remove_var("JITUI_DEFAULT_PROJECT");

            std::env::set_var("JITUI_DEFAULT_PROJECT", "   ");
            let config = apply_env_overrides(Config::default());
            assert_eq!(config.default_project, None, "blank unsets the fallback");
            std::env::remove_var("JITUI_DEFAULT_PROJECT");
        }
    }

    #[test]
    fn default_theme_path_is_jituis_own_theme_toml() {
        let path = default_theme_path().expect("xdg dirs must resolve");
        assert!(path.ends_with("theme.toml"));
        assert!(
            path.to_string_lossy().contains("jitui"),
            "the theme file must live in jitui's config dir, got {path:?}"
        );
    }
}
