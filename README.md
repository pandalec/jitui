# jitui

> [!NOTE]
> This project was developed with the help of AI tools. It is a sibling of my
> [gratui](https://github.com/pandalec/gratui) Gradle TUI — same ratatui/crossterm
> architecture — and replaces my `jiratui.nvim` Neovim plugin for daily Jira work.

A simple terminal UI for Jira issues, written in Rust with ratatui and crossterm.
List your issues, filter them (fuzzy, by component, by JQL preset), read them in a
detail pane, and create a git branch straight from a ticket.

## Usage

```bash
jitui [--directory DIR]
```

Run inside a Git repository; the issue list loads in the background. Two panes:
Issues `[1]` and the Detail pane `[2]` showing the selected issue's fields and
description. The `layout` config key selects the arrangement: `horizontal`
(default, list above the detail pane) or `vertical` (list left, detail right).

`Enter` creates the ticket's branch and switches to it — an existing local
branch is reused, an existing remote branch is tracked, and a fresh one is cut
from the remote HEAD without wiring an upstream.

## Credentials

jitui reads its Jira credentials from the environment — keep them in your
shell's private config (e.g. fish's `conf.d/private.fish`):

```fish
set -gx JITUI_JIRA_BASE_URL "https://your-company.atlassian.net"
set -gx JITUI_JIRA_USERNAME "you@example.com"
set -gx JITUI_JIRA_TOKEN "atlassian-token"

# instance-specific: project fallback when no preset label matches
set -gx JITUI_DEFAULT_PROJECT "PROJ"
```

## JQL presets

Predefined JQL expressions live in `~/.config/jitui/config.toml`:

```toml
default_jql_id = -1   # -1 auto-selects by repo name; or a preset id

[[jql_presets]]
id = 10
label = My Open Issues
expression = "assignee = currentUser() AND statusCategory != Done ORDER BY updated DESC"

[[jql_presets]]
id = 30
label = repository-name          # matched against the repo name
expression = "project = \"PROJ\" ORDER BY updated DESC"

# default_project is better kept in the environment (JITUI_DEFAULT_PROJECT)
```

With `default_jql_id = -1` (the default), jitui matches the current repository
name against the preset labels and auto-selects that JQL. If nothing matches, it
falls back to the single preset, then to `default_project` (the
`JITUI_DEFAULT_PROJECT` environment variable wins over the config file).
`p` cycles
the presets inside the TUI; extra filters from the config (`project`, `assignee`,
`status`, `day_interval`) merge into the preset while its `ORDER BY` is kept.
`max_results = -1` paginates through everything.

## Keys

| Key             | Action                                            |
| --------------- | ------------------------------------------------ |
| `j`/`k`, arrows | Move selection / scroll the detail pane          |
| `Enter`         | Create/switch the branch for the selected issue |
| `o`             | Open the issue in the browser                   |
| `y`             | Copy the commit message for the issue           |
| `g`/`G`         | First / last entry; top / bottom of the detail   |
| `/`             | Fuzzy filter the issues                          |
| `c`             | Component filter (checkbox menu, `Space` ticks) |
| `p`             | Cycle the JQL preset                             |
| `1`/`2`, `h`/`l`, `Tab` | Focus Issues / Detail                   |
| `Ctrl-d`/`Ctrl-u` | Jump half a page                              |
| `PgUp`/`PgDn`   | Scroll the detail pane                           |
| `r`             | Refresh the issues from Jira                     |
| `b`             | Toggle light/dark palette                        |
| `?`             | Keybindings for the focused pane                 |
| `Esc`           | Back: clear filter, then pane, then quit         |
| `q`             | Quit                                             |

`/` opens a floating search field above the statusline. Results rank by match
quality and the selection follows the best match; the pane title shows
`visible/total` while the filter is active.

Mouse (on by default): click selects an issue, double-click runs the branch
action, the wheel scrolls. Drag inside the detail pane to select text;
releasing the button copies the selection to the clipboard automatically (via
OSC 52, so it also works over ssh). Hold `Shift` to select with the terminal
itself instead.

## Configuration

`~/.config/jitui/config.toml` (defaults; written on first start):

```toml
default_jql_id = -1                   # preset id from jql_presets; -1 auto-selects by repo name
jql_presets = []                      # see "JQL presets" above
project = ""                          # extra JQL hard filter
assignee = ""                         # "me" or a Jira username
status = []                          # e.g. ["In Progress", "To Do"]
day_interval = 0                      # only issues updated in the last N days
max_results = 100                     # -1 fetches all (paginated)

branch_template = "ticket/{key}_{slug}" # {key} {lowerkey} {upperkey} {summary}
                                      # {slug} {type} {status} {assignee}
                                      # {project} {components}
commit_template = "{key}: {summary}"
git_remote = "origin"

flavor = "auto"                       # auto | dark | light
layout = "horizontal"                 # horizontal | vertical
strip_percent = 60                     # horizontal: list share while Issues is focused
mouse = true
cache = true                          # restore the last session from /tmp on start
cache_time_minutes = 10               # a cache older than this is ignored
# theme = "~/.config/jitui/theme.toml" # or "none"
```

## Cache

With `cache = true`, jitui writes its session to `/tmp/jitui-cache-<hash>.toml`
(one file per project directory, keyed to the active JQL preset) when the issues
load and on quit. On the next start, a cache younger than `cache_time_minutes`
restores the issue list and selection at once — no loading spinner. `r` refreshes
from Jira as usual.

## CI/CD

GitHub Actions (`.github/workflows/`):

- **CI** runs on every push and pull request: `cargo check`, `cargo test`, `cargo fmt --check`, `cargo clippy -D warnings`, `cargo build` (all `--locked`).
- **Release** runs on a `v*` tag: sets the tag's version in `Cargo.toml`/`Cargo.lock`, builds Linux binaries natively for amd64 (ubuntu-latest) and arm64 (ubuntu-24.04-arm), packages them as `jitui-<tag>-linux-<arch>.tar.gz` with a `checksums.txt`, and publishes the GitHub release as a draft that gains its assets before being published once — compatible with immutable releases. A follow-up job packages the release binaries as pacman packages — signed with the GPG key from the `ARCH_REPO_SIGNING_KEY` secret (and optional `ARCH_REPO_SIGNING_PASSPHRASE`) — and publishes them, their signatures, the signed databases, and the exported public key into the general [pandalec/arch-repo](https://github.com/pandalec/arch-repo) repository (pushed with the `ARCH_REPO_TOKEN` secret, served via GitHub Pages); another opens a self-merging PR that writes the released version back into `Cargo.toml` on `main`. Run `scripts/release.sh` to create one.
- **Dependabot** updates cargo dependencies and GitHub Actions daily; patch bumps auto-merge once CI passes.

## Theming

Without a theme file, the terminal's own ANSI colors are used. With
`~/.config/jitui/theme.toml` (a yazi-format theme), it is merged over the
built-in palette matching its background color. The file is watched; edits apply
to a running jitui within about a second. `b` toggles the palette.
