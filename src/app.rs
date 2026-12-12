use std::collections::HashSet;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use crossterm::event::{Event, KeyCode, KeyEventKind, MouseButton, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::Backend;
use ratatui::layout::Rect;

use crate::cache::{self, CacheData};
use crate::config::Config;
use crate::fuzzy;
use crate::git;
use crate::jira::{self, Issue, JiraConnection};
use crate::select::{self, Screen, Selection};
use crate::theme::{Flavor, Theme};

const POLL_INTERVAL: Duration = Duration::from_millis(100);
const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(500);
const THEME_CHECK_FRAMES: usize = 10;

pub(crate) fn pane_inner(area: Rect) -> Rect {
    Rect {
        x: area.x.saturating_add(1),
        y: area.y.saturating_add(1),
        width: area.width.saturating_sub(2),
        height: area.height.saturating_sub(2),
    }
}

fn list_first_row(inner: Rect, row: u16) -> Option<usize> {
    (row >= inner.y && row < inner.y + inner.height).then(|| (row - inner.y) as usize)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Issues,
    Detail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Horizontal { strip_percent: u16 },
    Vertical,
}

impl Layout {
    pub fn resolve(configured: &str, strip_percent: u8) -> Self {
        match configured {
            "vertical" => Layout::Vertical,
            _ => Layout::Horizontal {
                strip_percent: strip_percent as u16,
            },
        }
    }
}

pub enum AppState {
    Check,
    Loading,
    IssuesLoaded(Vec<Issue>),
    Error(String),
}

struct Search {
    query: String,
    prompt_open: bool,
}

// A held left button: `dragging` marks a move so a release without one
// still acts as a click; `selectable` records whether the press began
// inside the detail pane, the only region a drag can select.
#[derive(Debug, Clone, Copy)]
struct Press {
    start: (u16, u16),
    dragging: bool,
    selectable: bool,
}

pub struct App {
    running: bool,
    pub(crate) config: Config,
    pub(crate) connection: JiraConnection,
    pub(crate) working_dir: PathBuf,
    pub(crate) state: AppState,
    pub(crate) focus: Focus,
    pub(crate) layout: Layout,
    // The JQL preset currently driving the issue list.
    pub(crate) jql_id: i64,
    pub(crate) jql_label: String,
    pub(crate) jql: String,
    help: bool,
    // None shows all components; the set only its members.
    active_components: Option<HashSet<String>>,
    component_menu: bool,
    component_menu_selection: usize,
    pub(crate) issues_height: u16,
    pub(crate) detail_height: u16,
    pub(crate) detail_width: u16,
    pub(crate) detail_inner: Rect,
    pub(crate) selected_issue: usize,
    pub(crate) issues_offset: usize,
    // Top line of the detail content.
    pub(crate) detail_scroll: usize,
    last_click: Option<(Instant, u16)>,
    press: Option<Press>,
    selection: Option<Selection>,
    screen: Screen,
    note: Option<String>,
    pub(crate) tick: usize,
    base_flavor: Flavor,
    flavor: Flavor,
    // Set once `b` flipped away from the theme file's own flavor; the
    // built-in palette then stands in for flavors the file lacks.
    flavor_toggled: bool,
    theme: Theme,
    theme_file: Option<PathBuf>,
    theme_mtime: Option<SystemTime>,
    loader: Option<jira::Receiver>,
    // A failed refresh keeps the loaded list on screen; the
    // statusline carries this instead.
    pub(crate) load_error: Option<String>,
    search: Option<Search>,
}

impl App {
    // Preloaded issues skip the background load; tests use this to
    // stay synchronous.
    pub fn new(
        connection: JiraConnection,
        config: Config,
        working_dir: PathBuf,
        issues: Option<Vec<Issue>>,
    ) -> Self {
        let layout = Layout::resolve(&config.layout, config.strip_percent);
        let repo_name = git::repo_name(&working_dir);
        let jql_id = jira::resolve_jql_id(&config, repo_name.as_deref()).unwrap_or(-1);
        let (jql_label, jql) = Self::active_jql(&config, jql_id);

        let mut app = Self {
            running: true,
            config,
            connection,
            working_dir,
            state: AppState::Check,
            focus: Focus::Issues,
            layout,
            jql_id,
            jql_label,
            jql,
            help: false,
            active_components: None,
            component_menu: false,
            component_menu_selection: 0,
            issues_height: 10,
            detail_height: 10,
            detail_width: 80,
            detail_inner: Rect::default(),
            selected_issue: 0,
            issues_offset: 0,
            detail_scroll: 0,
            last_click: None,
            press: None,
            selection: None,
            screen: Screen::default(),
            note: None,
            tick: 0,
            base_flavor: Flavor::Dark,
            flavor: Flavor::Dark,
            flavor_toggled: false,
            theme: Theme::terminal(Flavor::Dark),
            theme_file: None,
            theme_mtime: None,
            loader: None,
            load_error: None,
            search: None,
        };

        match issues {
            Some(issues) => app.state = AppState::IssuesLoaded(issues),
            None => {
                let restored = app.config.cache
                    && cache::load(&app.working_dir, app.jql_id, app.config.cache_time_minutes)
                        .is_some_and(|data| {
                            app.restore_from_cache(data);
                            true
                        });
                if !restored {
                    app.state = AppState::Loading;
                    app.begin_issue_load();
                }
            }
        }
        app
    }

    fn active_jql(config: &Config, jql_id: i64) -> (String, String) {
        let preset = (jql_id >= 0).then(|| config.preset(jql_id)).flatten();
        let label = preset
            .map(|preset| preset.label.clone())
            .unwrap_or_else(|| "project".to_string());
        let jql = jira::compose_jql(config, preset);
        (label, jql)
    }

    fn restore_from_cache(&mut self, data: CacheData) {
        self.focus = match data.focus.as_str() {
            "detail" => Focus::Detail,
            _ => Focus::Issues,
        };
        self.selected_issue = data.selected_issue.min(data.issues.len().saturating_sub(1));
        self.state = AppState::IssuesLoaded(data.issues);
    }

    pub fn save_cache(&self) {
        if !self.config.cache {
            return;
        }
        let AppState::IssuesLoaded(issues) = &self.state else {
            return;
        };
        let _ = cache::save(
            &self.working_dir,
            CacheData {
                version: 0,
                working_dir: String::new(),
                written_at: 0,
                jql_id: self.jql_id,
                focus: match self.focus {
                    Focus::Issues => "issues",
                    Focus::Detail => "detail",
                }
                .to_string(),
                selected_issue: self.selected_issue,
                issues: issues.clone(),
            },
        );
    }

    pub fn is_loading(&self) -> bool {
        self.loader.is_some()
    }

    pub(crate) fn load_error(&self) -> Option<&str> {
        self.load_error.as_deref()
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    pub fn set_flavor(&mut self, flavor: Flavor) {
        self.base_flavor = flavor;
        self.apply_theme();
    }

    pub fn set_theme_file(&mut self, path: Option<PathBuf>) {
        self.theme_file = path;
        self.apply_theme();
    }

    fn home_flavor(&self) -> Flavor {
        match &self.theme_file {
            Some(path) => Theme::file_flavor(path).unwrap_or(self.base_flavor),
            None => self.base_flavor,
        }
    }

    fn apply_theme(&mut self) {
        let home = self.home_flavor();
        // A theme file carries only its own flavor; a toggled flavor
        // it was not written for falls back to the built-in palette.
        if self.flavor_toggled && self.flavor != home {
            self.theme = Theme::built_in(self.flavor);
        } else {
            self.flavor = home;
            self.theme = match &self.theme_file {
                Some(path) => Theme::load_path(path, home),
                None => Theme::terminal(home),
            };
        }
        self.theme_mtime = self.theme_file_mtime();
    }

    fn theme_file_mtime(&self) -> Option<SystemTime> {
        let path = self.theme_file.as_ref()?;
        std::fs::metadata(path).ok()?.modified().ok()
    }

    fn reload_theme_if_changed(&mut self) {
        if self.theme_file_mtime() != self.theme_mtime {
            self.apply_theme();
        }
    }

    fn toggle_flavor(&mut self) {
        self.flavor = match self.flavor {
            Flavor::Dark => Flavor::Light,
            Flavor::Light => Flavor::Dark,
        };
        self.flavor_toggled = true;
        self.apply_theme();
    }

    pub(crate) fn search_query(&self) -> Option<&str> {
        self.search.as_ref().map(|search| search.query.as_str())
    }

    pub(crate) fn search_prompt_open(&self) -> bool {
        self.search
            .as_ref()
            .is_some_and(|search| search.prompt_open)
    }

    pub(crate) fn issue_filter(&self) -> Option<&str> {
        self.search.as_ref().map(|search| search.query.as_str())
    }

    fn open_search_prompt(&mut self) {
        let query = self
            .search
            .as_ref()
            .map(|search| search.query.clone())
            .unwrap_or_default();
        self.search = Some(Search {
            query,
            prompt_open: true,
        });
    }

    fn confirm_search(&mut self) {
        let query_is_empty = self
            .search
            .as_ref()
            .is_some_and(|search| search.query.is_empty());
        if query_is_empty {
            self.search = None;
        } else if let Some(search) = &mut self.search {
            search.prompt_open = false;
        }
    }

    fn cancel_search(&mut self) {
        self.search = None;
    }

    fn handle_search_input(&mut self, key: KeyCode) {
        match key {
            KeyCode::Char(c) => {
                if let Some(search) = &mut self.search {
                    search.query.push(c);
                }
                self.select_top_match();
            }
            KeyCode::Backspace => {
                if let Some(search) = &mut self.search {
                    search.query.pop();
                }
                self.select_top_match();
            }
            KeyCode::Enter => self.confirm_search(),
            KeyCode::Esc => self.cancel_search(),
            KeyCode::Up => self.move_selection(-1),
            KeyCode::Down => self.move_selection(1),
            _ => {}
        }
    }

    fn select_top_match(&mut self) {
        if let Some(&first) = self.visible_issues().first() {
            self.selected_issue = first;
        }
    }

    fn snap_selection_to_visible(&mut self) {
        let visible = self.visible_issues();
        let Some(&first_visible) = visible.first() else {
            return; // nothing matches; keep the selection
        };
        if !visible.contains(&self.selected_issue) {
            self.selected_issue = first_visible;
        }
    }

    pub(crate) fn visible_issues(&self) -> Vec<usize> {
        let AppState::IssuesLoaded(issues) = &self.state else {
            return Vec::new();
        };
        let components = self.active_components.as_ref();
        let mut visible: Vec<usize> = issues
            .iter()
            .enumerate()
            .filter(|(_, issue)| {
                components.is_none_or(|active| {
                    issue
                        .components
                        .iter()
                        .any(|component| active.contains(component))
                })
            })
            .map(|(index, _)| index)
            .filter(|&index| {
                self.issue_filter().is_none_or(|query| {
                    query.is_empty() || fuzzy::matches(&issues[index].haystack(), query)
                })
            })
            .collect();
        // While the filter is active the best match leads the list; the
        // stable sort keeps the issue order for equal scores.
        if let Some(query) = self.issue_filter().filter(|query| !query.is_empty()) {
            visible.sort_by_key(|&index| {
                std::cmp::Reverse(fuzzy::score(&issues[index].haystack(), query).unwrap_or(0))
            });
        }
        visible
    }

    pub(crate) fn components(&self) -> Vec<String> {
        let AppState::IssuesLoaded(issues) = &self.state else {
            return Vec::new();
        };
        let mut components: Vec<String> = issues
            .iter()
            .flat_map(|issue| issue.components.iter().cloned())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        components.sort();
        components
    }

    pub(crate) fn component_active(&self, component: &str) -> bool {
        self.active_components
            .as_ref()
            .is_none_or(|active| active.contains(component))
    }

    fn toggle_component(&mut self, component: &str) {
        let all = self.components();
        let active = self
            .active_components
            .get_or_insert_with(|| all.iter().cloned().collect());
        if !active.remove(component) {
            active.insert(component.to_string());
        }
        // All boxes checked again is "no filter": new components from
        // a refresh must stay visible.
        if active.len() == all.len() {
            self.active_components = None;
        }
        self.snap_selection_to_visible();
    }

    pub(crate) fn component_menu_open(&self) -> bool {
        self.component_menu
    }

    pub(crate) fn component_filter_active(&self) -> bool {
        self.active_components.is_some()
    }

    pub(crate) fn component_menu_selection(&self) -> usize {
        self.component_menu_selection
    }

    fn open_component_menu(&mut self) {
        if self.components().is_empty() {
            self.note = Some("no components in the loaded issues".into());
            return;
        }
        self.component_menu = true;
        self.component_menu_selection = 0;
    }

    fn handle_component_menu_key(&mut self, key: KeyCode) {
        let len = self.components().len();
        match key {
            KeyCode::Char('c') | KeyCode::Esc | KeyCode::Enter => self.component_menu = false,
            KeyCode::Up | KeyCode::Char('k') => {
                self.component_menu_selection = self.component_menu_selection.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if len > 0 {
                    self.component_menu_selection =
                        (self.component_menu_selection + 1).min(len - 1);
                }
            }
            KeyCode::Char(' ') => {
                if let Some(component) = self.components().get(self.component_menu_selection) {
                    let component = component.clone();
                    self.toggle_component(&component);
                }
            }
            _ => {}
        }
    }

    fn move_selection(&mut self, step: i32) {
        let visible = self.visible_issues();
        let Some(position) = visible
            .iter()
            .position(|index| *index == self.selected_issue)
        else {
            return;
        };
        if visible.is_empty() {
            return;
        }
        let moved = position as i64 + i64::from(step);
        self.selected_issue = visible[moved.clamp(0, (visible.len() - 1) as i64) as usize];
    }

    fn jump_selection(&mut self, first: bool) {
        let visible = self.visible_issues();
        let target = if first {
            visible.first()
        } else {
            visible.last()
        };
        if let Some(&target) = target {
            self.selected_issue = target;
        }
    }

    fn move_selection_half_page(&mut self, down: bool) {
        let steps = (self.issues_height / 2).max(1);
        let step = if down { 1 } else { -1 };
        for _ in 0..steps {
            self.move_selection(step);
        }
    }

    fn selected_issue_ref(&self) -> Option<&Issue> {
        match &self.state {
            AppState::IssuesLoaded(issues) => issues.get(self.selected_issue),
            _ => None,
        }
    }

    fn begin_issue_load(&mut self) {
        if self.loader.is_some() {
            return;
        }
        self.load_error = None;
        self.loader = Some(jira::spawn_issue_loader(
            self.connection.clone(),
            self.jql.clone(),
            self.config.max_results,
        ));
    }

    // `p` steps through the YAML's JQL presets; the change always
    // refetches, so a stale list never mixes presets.
    fn cycle_jql_preset(&mut self) {
        let ids: Vec<i64> = self.config.presets_by_id().keys().copied().collect();
        if ids.is_empty() {
            self.note = Some("no JQL presets configured".into());
            return;
        }
        let next = ids
            .iter()
            .find(|&&id| id > self.jql_id)
            .or_else(|| ids.first());
        let Some(&next) = next else {
            return;
        };
        self.jql_id = next;
        let (label, jql) = Self::active_jql(&self.config, next);
        self.jql_label = label;
        self.jql = jql;
        // The component filter belongs to the previous search.
        self.active_components = None;
        self.selected_issue = 0;
        self.state = AppState::Loading;
        self.begin_issue_load();
    }

    pub fn pump_issue_events(&mut self) {
        let Some(result) = self.loader.as_ref().and_then(|loader| loader.try_result()) else {
            return;
        };
        match result {
            Ok(issues) => {
                self.selected_issue = self.selected_issue.min(issues.len().saturating_sub(1));
                // Prune the component filter to the fresh list so
                // vanished components stop hiding rows.
                if let Some(active) = &mut self.active_components {
                    let present: HashSet<String> = issues
                        .iter()
                        .flat_map(|issue| issue.components.iter().cloned())
                        .collect();
                    active.retain(|component| present.contains(component));
                }
                self.detail_scroll = 0;
                self.state = AppState::IssuesLoaded(issues);
                self.save_cache();
                self.note = Some(format!("{} loaded", self.jql_label));
            }
            Err(e) => {
                if !matches!(self.state, AppState::IssuesLoaded(_)) {
                    self.state = AppState::Error(e.clone());
                }
                self.load_error = Some(format!("Failed to load issues: {e}"));
            }
        }
        self.loader = None;
    }

    fn create_branch_for_selected(&mut self) {
        // A selection hidden by the filter must not branch.
        if self.issue_filter().is_some() && !self.visible_issues().contains(&self.selected_issue) {
            return;
        }
        let Some(issue) = self.selected_issue_ref().cloned() else {
            return;
        };
        if !git::git_available() {
            self.note = Some("git is not available".into());
            return;
        }
        self.note = match git::create_or_switch_branch(
            &self.working_dir,
            &self.config.git_remote,
            &self.config.branch_template,
            &issue,
        ) {
            Ok(branch) => Some(format!("switched to {branch}")),
            Err(e) => Some(format!("branch failed: {e}")),
        };
    }

    fn open_selected_in_browser(&mut self) {
        let Some(issue) = self.selected_issue_ref() else {
            return;
        };
        let url = issue.url.clone();
        match git::open_in_browser(&url) {
            Ok(()) => self.note = Some(format!("opened {url}")),
            Err(e) => self.note = Some(e),
        }
    }

    fn copy_commit_message(&mut self) {
        let Some(issue) = self.selected_issue_ref().cloned() else {
            return;
        };
        let message = git::commit_message(&self.config.commit_template, &issue);
        self.note = match select::copy_to_clipboard(&message) {
            Ok(()) => Some("commit message copied".into()),
            Err(e) => Some(format!("copy failed: {e}")),
        };
    }

    fn scroll_detail(&mut self, step: i32) {
        let Some(content) = self.detail_content() else {
            return;
        };
        let max = content.len().saturating_sub(1);
        if step > 0 {
            self.detail_scroll = (self.detail_scroll + step as usize).min(max);
        } else {
            self.detail_scroll = self
                .detail_scroll
                .saturating_sub(step.unsigned_abs() as usize);
        }
    }

    fn detail_content(&self) -> Option<Vec<String>> {
        self.selected_issue_ref().map(crate::ui::detail_lines)
    }

    pub fn handle_key_event(&mut self, key: crossterm::event::KeyEvent) {
        if key
            .modifiers
            .contains(crossterm::event::KeyModifiers::CONTROL)
        {
            let overlay = self.search_prompt_open() || self.component_menu || self.help;
            match key.code {
                KeyCode::Char('d') if !overlay => self.move_selection_half_page(true),
                KeyCode::Char('u') if !overlay => self.move_selection_half_page(false),
                _ => {}
            }
            return;
        }
        self.handle_key(key.code);
    }

    pub fn handle_key(&mut self, key: KeyCode) {
        self.selection = None;
        self.note = None;
        if self.help {
            match key {
                KeyCode::Char('?') | KeyCode::Esc => self.help = false,
                _ => {}
            }
            return;
        }
        if self.search_prompt_open() {
            self.handle_search_input(key);
            return;
        }
        if self.component_menu {
            self.handle_component_menu_key(key);
            return;
        }
        match key {
            KeyCode::Tab => self.switch_pane(false),
            KeyCode::BackTab => self.switch_pane(true),
            KeyCode::Char('1') => self.focus = Focus::Issues,
            KeyCode::Char('2') => self.focus = Focus::Detail,
            KeyCode::Char('h') => self.switch_pane(true),
            KeyCode::Char('l') => self.switch_pane(false),
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char('c') => self.open_component_menu(),
            KeyCode::Char('r') => {
                self.state = AppState::Loading;
                self.begin_issue_load();
            }
            KeyCode::Char('p') => self.cycle_jql_preset(),
            KeyCode::Char('/') => {
                if self.focus == Focus::Issues {
                    self.open_search_prompt();
                }
            }
            KeyCode::Char('o') => self.open_selected_in_browser(),
            KeyCode::Char('y') => self.copy_commit_message(),
            KeyCode::Char('b') => self.toggle_flavor(),
            _ => match self.focus {
                Focus::Issues => self.handle_issues_key(key),
                Focus::Detail => self.handle_detail_key(key),
            },
        }
    }

    fn switch_pane(&mut self, back: bool) {
        let target = match (self.focus, back) {
            (Focus::Issues, false) => Focus::Detail,
            (_, true) => Focus::Issues,
            _ => Focus::Issues,
        };
        self.focus = target;
    }

    pub(crate) fn help_open(&self) -> bool {
        self.help
    }

    fn handle_issues_key(&mut self, key: KeyCode) {
        match key {
            KeyCode::Char('q') => self.running = false,
            KeyCode::Esc => {
                if self.issue_filter().is_some() {
                    self.cancel_search();
                } else {
                    self.running = false;
                }
            }
            KeyCode::Up | KeyCode::Char('k') => self.move_selection(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_selection(1),
            KeyCode::Char('g') => self.jump_selection(true),
            KeyCode::Char('G') => self.jump_selection(false),
            KeyCode::Enter => self.create_branch_for_selected(),
            _ => {}
        }
    }

    fn handle_detail_key(&mut self, key: KeyCode) {
        match key {
            KeyCode::Esc => self.focus = Focus::Issues,
            KeyCode::Up | KeyCode::Char('k') => self.scroll_detail(-1),
            KeyCode::Down | KeyCode::Char('j') => self.scroll_detail(1),
            KeyCode::Char('g') | KeyCode::Home => self.detail_scroll = 0,
            KeyCode::Char('G') | KeyCode::End => {
                if let Some(content) = self.detail_content() {
                    self.detail_scroll = content.len().saturating_sub(1);
                }
            }
            KeyCode::PageUp => self.scroll_detail(-10),
            KeyCode::PageDown => self.scroll_detail(10),
            KeyCode::Char('q') => self.running = false,
            _ => {}
        }
    }

    pub fn handle_mouse(&mut self, kind: MouseEventKind, column: u16, row: u16, content: Rect) {
        match kind {
            MouseEventKind::Down(MouseButton::Left) => {
                // While a selection is up, the next click only dismisses it.
                let had_selection = self.selection.take().is_some();
                self.note = None;
                if !had_selection {
                    let point = Rect {
                        x: column,
                        y: row,
                        width: 1,
                        height: 1,
                    };
                    self.press = Some(Press {
                        start: (column, row),
                        dragging: false,
                        selectable: point.intersects(self.detail_inner),
                    });
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some(press) = self.press {
                    self.press = Some(Press {
                        dragging: true,
                        ..press
                    });
                    if press.selectable {
                        self.selection = Some(Selection::new(press.start, (column, row)));
                    }
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                let Some(press) = self.press.take() else {
                    return;
                };
                if let Some(selection) = self.selection.filter(|selection| selection.is_active()) {
                    self.finish_selection(selection);
                } else if !press.dragging {
                    self.dispatch_click(press.start.0, press.start.1, content);
                }
            }
            MouseEventKind::ScrollUp => self.handle_wheel(true, column, row, content),
            MouseEventKind::ScrollDown => self.handle_wheel(false, column, row, content),
            _ => {}
        }
    }

    fn dispatch_click(&mut self, column: u16, row: u16, content: Rect) {
        let panes = crate::ui::pane_areas(content, self.focus, self.layout);
        let point = Rect {
            x: column,
            y: row,
            width: 1,
            height: 1,
        };

        if panes.issues.intersects(point) {
            self.focus = Focus::Issues;
            if self.select_issue_at(row, panes.issues)
                && self.double_clicked(row)
                && let Err(e) = self.create_branch_click()
            {
                self.note = Some(e);
            }
        } else if panes.detail.intersects(point) {
            self.focus = Focus::Detail;
        }
    }

    // Double-clicking an issue runs the branch action, mirroring
    // the gratui pattern: double-click.
    fn double_clicked(&mut self, row: u16) -> bool {
        let now = Instant::now();
        let is_double = self.last_click.is_some_and(|(at, clicked_row)| {
            at.elapsed() <= DOUBLE_CLICK_WINDOW && clicked_row == row
        });
        self.last_click = Some((now, row));
        is_double
    }

    fn create_branch_click(&mut self) -> Result<(), String> {
        self.note = None;
        let Some(issue) = self.selected_issue_ref().cloned() else {
            return Ok(());
        };
        match git::create_or_switch_branch(
            &self.working_dir,
            &self.config.git_remote,
            &self.config.branch_template,
            &issue,
        ) {
            Ok(branch) => {
                self.note = Some(format!("switched to {branch}"));
                Ok(())
            }
            Err(e) => Err(format!("branch failed: {e}")),
        }
    }

    fn handle_wheel(&mut self, up: bool, column: u16, row: u16, content: Rect) {
        let panes = crate::ui::pane_areas(content, self.focus, self.layout);
        let point = Rect {
            x: column,
            y: row,
            width: 1,
            height: 1,
        };

        if panes.issues.intersects(point) {
            self.focus = Focus::Issues;
            self.move_selection(if up { -1 } else { 1 });
        } else if panes.detail.intersects(point) {
            self.focus = Focus::Detail;
            self.scroll_detail(if up { -3 } else { 3 });
        }
    }

    fn finish_selection(&mut self, selection: Selection) {
        let text = self.screen.text(&selection, self.detail_inner);
        if text.trim().is_empty() {
            return;
        }
        let note = match select::copy_to_clipboard(&text) {
            Ok(()) => {
                let lines = text.lines().count();
                format!("copied {lines} line{}", if lines == 1 { "" } else { "s" })
            }
            Err(e) => format!("copy failed: {e}"),
        };
        self.note = Some(note);
    }

    pub(crate) fn selection(&self) -> Option<Selection> {
        self.selection
    }

    pub(crate) fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    fn select_issue_at(&mut self, row: u16, area: Rect) -> bool {
        let visible = self.visible_issues();
        let inner = pane_inner(area);
        let Some(first_row) = list_first_row(inner, row) else {
            return false;
        };
        if let Some(&issue) = visible.get(self.issues_offset + first_row) {
            self.selected_issue = issue;
            true
        } else {
            false
        }
    }

    pub fn run<B: Backend<Error = io::Error>>(
        &mut self,
        terminal: &mut Terminal<B>,
    ) -> io::Result<()> {
        while self.running {
            self.tick = self.tick.wrapping_add(1);
            self.pump_issue_events();

            if self.tick.is_multiple_of(THEME_CHECK_FRAMES) && self.theme_file.is_some() {
                self.reload_theme_if_changed();
            }

            terminal.draw(|frame| {
                crate::ui::render(frame, self);
                crate::ui::highlight_selection(frame, self);
                self.screen = Screen::capture(frame.buffer_mut());
            })?;

            if crossterm::event::poll(POLL_INTERVAL)? {
                let content = match terminal.size() {
                    Ok(size) => {
                        let area = Rect::new(0, 0, size.width, size.height);
                        Rect {
                            height: area.height.saturating_sub(1),
                            ..area
                        }
                    }
                    Err(_) => Rect::default(),
                };
                loop {
                    let event = crossterm::event::read()?;
                    self.handle_event(event, content);
                    if !crossterm::event::poll(Duration::ZERO)? {
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    fn handle_event(&mut self, event: Event, content: Rect) {
        match event {
            Event::Key(key) => {
                if key.kind == KeyEventKind::Press {
                    self.handle_key_event(key);
                }
            }
            Event::Mouse(mouse) => {
                self.handle_mouse(mouse.kind, mouse.column, mouse.row, content);
            }
            _ => {}
        }
    }
}

impl Issue {
    // The fuzzy filter runs over key and summary together so "PROJ
    // login" matches both parts.
    fn haystack(&self) -> String {
        format!("{} {}", self.key, self.summary)
    }
}

#[cfg(test)]
// The environment is process-global, so tests that read or mutate HOME
// take this lock to stay deterministic under the parallel test runner.
pub(crate) mod test_env {
    pub(crate) static HOME: std::sync::Mutex<()> = std::sync::Mutex::new(());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::JqlPreset;
    use serde_json::json;

    fn issue(key: &str, summary: &str, components: &[&str]) -> Issue {
        serde_json::from_value(json!({
            "key": key,
            "summary": summary,
            "description": "",
            "issue_type": "Task",
            "status": "To Do",
            "priority": "",
            "assignee": "",
            "updated": "",
            "project": "PROJ",
            "url": "",
            "fix_versions": [],
            "components": components
        }))
        .unwrap()
    }

    fn connection() -> JiraConnection {
        JiraConnection::from_parts("https://example.atlassian.net", "me@example.com", "secret")
    }

    fn app(issues: Vec<Issue>) -> App {
        let mut config = Config::test();
        config.jql_presets = vec![JqlPreset {
            id: 10,
            label: "My Open Issues".into(),
            expression: "assignee = currentUser() ORDER BY updated DESC".into(),
        }];
        config.default_jql_id = 10;
        App::new(connection(), config, std::env::temp_dir(), Some(issues))
    }

    #[test]
    fn selects_the_configured_jql_preset() {
        let app = app(vec![issue("PROJ-1", "one", &[])]);
        assert_eq!(app.jql_id, 10);
        assert_eq!(app.jql_label, "My Open Issues");
        assert!(app.jql.contains("currentUser()"));
        assert!(app.jql.contains("ORDER BY updated DESC"));
    }

    #[test]
    fn visible_issues_respect_component_and_fuzzy_filters() {
        let mut app = app(vec![
            issue("PROJ-1", "Fix login", &["backend"]),
            issue("PROJ-2", "Fix logout", &["frontend"]),
            issue("PROJ-3", "Add docs", &[]),
        ]);
        assert_eq!(app.visible_issues(), vec![0, 1, 2]);

        app.toggle_component("backend");
        // The backend issue hides; the frontend issue stays visible.
        assert_eq!(app.visible_issues(), vec![1]);

        // The filter applies to any component of the issue.
        app.active_components = None;
        app.handle_key(KeyCode::Char('/'));
        app.handle_search_input(KeyCode::Char('l'));
        app.handle_search_input(KeyCode::Char('o'));
        app.confirm_search();
        // "lo" matches both Fix login and Fix logout.
        assert_eq!(app.visible_issues().len(), 2);
        assert_eq!(app.selected_issue, app.visible_issues()[0]);

        app.cancel_search();
        assert_eq!(app.visible_issues(), vec![0, 1, 2]);
    }

    #[test]
    fn component_menu_toggles_and_closes() {
        let mut app = app(vec![issue("PROJ-1", "one", &["auth"])]);
        app.handle_key(KeyCode::Char('c'));
        assert!(app.component_menu_open());
        app.handle_key(KeyCode::Char(' '));
        assert!(app.component_filter_active());
        assert!(app.visible_issues().is_empty());
        app.handle_key(KeyCode::Esc);
        assert!(!app.component_menu_open());
        app.handle_key(KeyCode::Char('c'));
        app.handle_key(KeyCode::Char(' '));
        assert!(!app.component_filter_active());
    }

    #[test]
    fn empty_list_shows_no_components_menu() {
        let mut app = app(vec![]);
        app.handle_key(KeyCode::Char('c'));
        assert!(!app.component_menu_open());
        assert_eq!(app.note().unwrap(), "no components in the loaded issues");
    }

    #[test]
    fn selection_moves_and_jumps_over_visible_issues() {
        let mut app = app(vec![
            issue("PROJ-1", "one", &[]),
            issue("PROJ-2", "two", &[]),
            issue("PROJ-3", "three", &[]),
        ]);
        app.handle_key(KeyCode::Down);
        assert_eq!(app.selected_issue, 1);
        app.handle_key(KeyCode::Char('G'));
        assert_eq!(app.selected_issue, 2);
        app.handle_key(KeyCode::Char('g'));
        assert_eq!(app.selected_issue, 0);
        app.handle_key(KeyCode::Up);
        assert_eq!(app.selected_issue, 0);
    }

    #[test]
    fn fuzzy_selection_snaps_to_the_top_match() {
        let mut app = app(vec![
            issue("PROJ-1", "Fix login timeout", &[]),
            issue("PROJ-2", "Wrong password message", &[]),
        ]);
        app.handle_key(KeyCode::Char('/'));
        for character in "login".chars() {
            app.handle_search_input(KeyCode::Char(character));
        }
        app.confirm_search();
        assert_eq!(app.visible_issues(), vec![0]);
        assert_eq!(app.selected_issue, 0);
    }

    #[test]
    fn cycling_presets_updates_jql_and_state() {
        let mut app = app(vec![issue("PROJ-1", "one", &[])]);
        app.active_components = None;
        app.cycle_jql_preset();
        // Only one preset exists, so the cycle stays on it.
        assert_eq!(app.jql_id, 10);
        assert!(matches!(app.state, AppState::Loading));
        assert!(app.is_loading());
    }

    #[test]
    fn search_prompt_opens_and_escapes() {
        let mut app = app(vec![]);
        app.handle_key(KeyCode::Char('/'));
        assert!(app.search_prompt_open());
        app.handle_search_input(KeyCode::Char('x'));
        app.handle_search_input(KeyCode::Esc);
        assert!(!app.search_prompt_open());
        assert!(app.issue_filter().is_none());
    }

    #[test]
    fn help_toggles() {
        let mut app = app(vec![]);
        app.handle_key(KeyCode::Char('?'));
        assert!(app.help_open());
        app.handle_key(KeyCode::Esc);
        assert!(!app.help_open());
    }

    #[test]
    fn quits_from_the_issues_pane() {
        let mut app = app(vec![]);
        app.handle_key(KeyCode::Char('q'));
        assert!(!app.running);
    }

    #[test]
    fn detail_keys_scroll_and_return() {
        let mut app = app(vec![issue("PROJ-1", "one", &[])]);
        app.focus = Focus::Detail;
        assert_eq!(app.detail_scroll, 0);
        app.handle_key(KeyCode::Down);
        app.handle_key(KeyCode::Down);
        assert_eq!(app.detail_scroll, 2);
        app.handle_key(KeyCode::Char('g'));
        assert_eq!(app.detail_scroll, 0);
        app.handle_key(KeyCode::Esc);
        assert_eq!(app.focus, Focus::Issues);
    }

    #[test]
    fn branch_requires_a_selected_issue() {
        let mut app = app(vec![]);
        app.handle_key(KeyCode::Enter);
        assert!(app.note().is_none());
    }
}
