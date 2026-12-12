//! Help text generation for the Browser4 CLI.

use crate::commands::{all_commands, deprecation_notice, is_deprecated, CommandDef};

/// CLI version, set at build time from git tags or Cargo.toml.
const VERSION: &str = env!("BROWSER4_CLI_VERSION");

/// Default help line budget, used when `COLUMNS` is unset or unusable.
const MAX_LINE_WIDTH: usize = 120;

/// Narrowest help line budget `COLUMNS` may impose.
///
/// 80 is the floor because the Quick Start box is 76 columns wide (74 inner
/// columns plus both borders); below that the box cannot be drawn at all.
const MIN_HELP_WIDTH: usize = 80;

/// Widest help line budget `COLUMNS` may impose.
const MAX_HELP_WIDTH: usize = 160;

/// The help line budget, in display columns.
///
/// Help used to ignore the terminal entirely: 145 of the 377 reference lines
/// are wider than 80 columns, so on a default 80-column Windows terminal (and
/// in most CI logs) they wrapped *inside* the terminal and the description
/// column collapsed into a staircase. `COLUMNS` is the one portable way to
/// state the width — it is already what `agent result` honours — so the help
/// renderer follows it, clamped to a range that still keeps the box and the
/// 32-column description gutter intact. A missing or unusable value keeps the
/// historical 120-column budget, so piped output stays as it was.
fn help_width() -> usize {
    width_from_columns(std::env::var("COLUMNS").ok().as_deref())
}

/// The help line budget for a `COLUMNS` value, clamped between
/// [`MIN_HELP_WIDTH`] and [`MAX_HELP_WIDTH`] and defaulting to
/// [`MAX_LINE_WIDTH`].
fn width_from_columns(raw: Option<&str>) -> usize {
    raw.and_then(|value| value.trim().parse::<usize>().ok())
        .map(|width| width.clamp(MIN_HELP_WIDTH, MAX_HELP_WIDTH))
        .unwrap_or(MAX_LINE_WIDTH)
}

/// Inner width of the Quick Start box, i.e. the columns between its borders.
const QUICK_START_BOX_WIDTH: usize = 74;

/// Longest command description listed in a category (the full text stays
/// available through `--help <command>` and `--help-json`).
const LISTING_DESC_WIDTH: usize = 110;

/// Minimum columns a wrapped description must keep on its first line.
///
/// A command whose syntax already fills the line (`htmlsnapshot get <field>
/// [selector] [name] [--page N] …`, `swarm query [url] --sql <query> …`) would
/// otherwise leave a 30-column sliver for the summary; when the space left
/// inline is under twice this, the summary starts on its own line at the
/// gutter instead.
const MIN_DESCRIPTION_COLUMN: usize = 24;

/// Display width of `s` in terminal columns.
///
/// `str::len()` counts UTF-8 bytes, so every column computed from it drifts on
/// non-ASCII text: the `★` high-frequency marker is one column wide but three
/// bytes, which pushed every starred row two columns left of its neighbours.
/// Count characters instead, and charge East-Asian wide characters and emoji
/// the two columns they actually occupy.
fn display_width(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

/// Terminal columns occupied by one character: 0 for zero-width marks, 2 for
/// East-Asian wide characters and emoji, 1 otherwise.
fn char_width(c: char) -> usize {
    match c as u32 {
        // Combining marks, ZWSP/ZWNJ/ZWJ/LRM/RLM, variation selectors, BOM.
        0x0300..=0x036F | 0x200B..=0x200F | 0xFE00..=0xFE0F | 0xFEFF => 0,
        // Wide / fullwidth: CJK, Hangul, fullwidth forms, emoji.
        0x1100..=0x115F
        | 0x2E80..=0x303E
        | 0x3041..=0x33FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF
        | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

pub fn public_command_name(name: &str) -> &str {
    match name {
        "auth-check" => "auth check",
        "agent-run" => "agent run",
        "agent-status" => "agent status",
        "agent-answer" => "agent answer",
        "agent-result" => "agent result",
        "agent-list" => "agent list",
        "agent-channels" => "agent channels",
        "session-info" => "session info",
        "swarm-create" => "swarm create",
        "swarm-submit" => "swarm submit",
        "swarm-query" => "swarm query",
        "swarm-status" => "swarm status",
        "swarm-result" => "swarm result",
        "swarm-list" => "swarm list",
        "swarm-close" => "swarm close",
        "crawl-status" => "crawl status",
        "crawl-result" => "crawl result",
        "crawl-cancel" => "crawl cancel",
        "crawl-clear" => "crawl clear",
        "crawl-list" => "crawl list",
        "crawl-resume" => "crawl resume",
        "scrape-formats" => "scrape formats",
        "htmlsnapshot-capture" => "htmlsnapshot capture",
        "htmlsnapshot-get" => "htmlsnapshot get",
        "htmlsnapshot-get-all" => "htmlsnapshot get all",
        "htmlsnapshot-query" => "htmlsnapshot query",
        "htmlsnapshot-export" => "htmlsnapshot export",
        "htmlsnapshot-summary" => "htmlsnapshot summary",
        "htmlsnapshot-algorithms" => "htmlsnapshot algorithms",
        "htmlsnapshot-grep" => "htmlsnapshot grep",
        "htmlsnapshot-inspect" => "htmlsnapshot inspect",
        "htmlsnapshot-readability" => "htmlsnapshot readability",
        "snapshot-grep" => "snapshot grep",
        "snapshot-list" => "snapshot list",
        "snapshot-clean" => "snapshot clean",
        "webdb-export" => "webdb export",
        "webdb-normalize" => "webdb normalize",
        "doctor-log" => "doctor log",
        "doctor-metrics" => "doctor metrics",
        "experience-save" => "experience save",
        "experience-query" => "experience query",
        "experience-list" => "experience list",
        "experience-deep-learn" => "experience deep learn",
        "plugin-list" => "plugin list",
        "plugin-info" => "plugin info",
        "plugin-install" => "plugin install",
        "plugin-remove" => "plugin remove",
        "config-list" => "config list",
        "config-get" => "config get",
        "config-set" => "config set",
        "config-delete" => "config delete",
        "webminer-install" => "webminer install",
        "webminer-update" => "webminer update",
        "webminer-version" => "webminer version",
        "webminer-uninstall" => "webminer uninstall",
        "webminer-run-example" => "webminer run example",
        "webminer-all" => "webminer all",
        "webminer-views" => "webminer views",
        "agent-cancel" => "agent cancel",
        "agent-supervise" => "agent supervise",
        "agent-trace" => "agent trace",
        "tool-call" => "tool call",
        "tool-list" => "tool list",
        "chat-result" => "chat result",
        "doctor-status" => "doctor status",
        "relocate-data" => "relocate data",
        "skills-list" => "skills list",
        "skills-get" => "skills get",
        "skills-path" => "skills path",
        "skills-unpack" => "skills unpack",
        "code-read" => "code read",
        "code-write" => "code write",
        "code-append" => "code append",
        "code-replace" => "code replace",
        "code-delete" => "code delete",
        "code-copy" => "code copy",
        "code-move" => "code move",
        "code-list" => "code list",
        "code-stat" => "code stat",
        "code-glob" => "code glob",
        "code-grep" => "code grep",
        "code-mkdir" => "code mkdir",
        "code-diff" => "code diff",
        "code-changes" => "code changes",
        "code-shell" => "code shell",
        "code-shell-output" => "code shell output",
        "code-shell-status" => "code shell status",
        "code-shell-kill" => "code shell kill",
        "code-shell-wait" => "code shell wait",
        "code-scaffold" => "code scaffold",
        "code-validate" => "code validate",
        "code-mvn" => "code mvn",
        "code-run" => "code run",
        "code-devtask" => "code devtask",
        "code-verify" => "code verify",
        "code-resume" => "code resume",
        "code-impact" => "code impact",
        "code-workspace" => "code workspace",
        "code-javap" => "code javap",
        "is-visible" => "is visible",
        "is-enabled" => "is enabled",
        "is-checked" => "is checked",
        "window-new" => "window new",
        "diff-snapshot" => "diff snapshot",
        "profiler-start" => "profiler start",
        "profiler-stop" => "profiler stop",
        "network-requests" => "network requests",
        "network-request" => "network request",
        "network-route" => "network route",
        "network-unroute" => "network unroute",
        "network-routes" => "network routes",
        "har-start" => "network har start",
        "har-stop" => "network har stop",
        "profiles-list" => "profiles list",
        // Families whose public spelling is the spaced form; the kebab
        // spelling is still accepted as an alias (`tab list`, `cookie get`,
        // …). Keeping the table exhaustive (instead of splitting on `-`) is
        // what lets the public name differ from the registry key where the
        // grouping word is not the first token (`har-start` → `network har
        // start`) or the tail is already hyphenated (`webminer run example`).
        "close-all" => "close all",
        "cookie-clear" => "cookie clear",
        "cookie-delete" => "cookie delete",
        "cookie-get" => "cookie get",
        "cookie-list" => "cookie list",
        "cookie-set" => "cookie set",
        "delete-data" => "delete data",
        "dialog-accept" => "dialog accept",
        "dialog-dismiss" => "dialog dismiss",
        "dialog-status" => "dialog status",
        "generate-locator" => "generate locator",
        "go-back" => "go back",
        "go-forward" => "go forward",
        "kill-all" => "kill all",
        "localstorage-clear" => "localstorage clear",
        "localstorage-delete" => "localstorage delete",
        "localstorage-get" => "localstorage get",
        "localstorage-list" => "localstorage list",
        "localstorage-set" => "localstorage set",
        "page-info" => "page info",
        // `profile-import` deliberately keeps its kebab name: the spaced form
        // `profile import` is a plugin-declared CLI command (`ToolSpec.cliName`
        // in browser4-profile-import), and the CLI resolves that spec before
        // normalising, so advertising the built-in under the same spelling
        // would point at a command the declared one shadows.
        "session-default" => "session default",
        "sessionstorage-clear" => "sessionstorage clear",
        "sessionstorage-delete" => "sessionstorage delete",
        "sessionstorage-get" => "sessionstorage get",
        "sessionstorage-list" => "sessionstorage list",
        "sessionstorage-set" => "sessionstorage set",
        "skill-info" => "skill info",
        "skill-install" => "skill install",
        "skill-list" => "skill list",
        "skill-reload" => "skill reload",
        "skill-uninstall" => "skill uninstall",
        "state-load" => "state load",
        "state-save" => "state save",
        "tab-close" => "tab close",
        "tab-list" => "tab list",
        "tab-new" => "tab new",
        "tab-select" => "tab select",
        "web-vitals" => "web vitals",
        _ => name,
    }
}

/// Categories in display order with their titles.
/// Public so that `print_help` in main.rs can look up titles for category-filtered help.
pub const CATEGORY_TITLES: &[(&str, &str)] = &[
    ("core", "Core"),
    ("navigation", "Navigation"),
    ("snapshot", "HTML Snapshot (htmlsnapshot)"),
    ("keyboard", "Keyboard"),
    ("mouse", "Mouse"),
    ("export", "Capture"),
    ("tabs", "Tabs"),
    ("storage", "Storage"),
    ("devtools", "DevTools"),
    ("network", "Network"),
    ("agent", "Agent"),
    ("swarm", "Swarm"),
    ("browsers", "Browser sessions"),
    ("config", "Config"),
    ("install", "Install"),
    ("webminer", "WebMiner"),
    ("skill", "Skill management"),
    ("skills", "Skills"),
    ("plugins", "Plugins"),
];

/// Short aliases for category-based help filtering.
/// e.g. `browser4-cli --help nav` shows Navigation commands.
///
/// Canonical category names already resolve on their own, so this table holds
/// only genuine aliases — no `alias = itself` entries (the `skill` alias used
/// to point at the one-command [Skills] section instead of the [Skill
/// management] family callers obviously meant).
pub const CATEGORY_ALIASES: &[(&str, &str)] = &[
    ("nav", "navigation"),
    ("kb", "keyboard"),
    ("input", "keyboard"),
    // NB: `extract` is deliberately absent — it is the name of the AI
    // extraction command, and an exact command always wins over a category, so
    // the alias could never fire. The [HTML Snapshot] section is reached
    // through `extraction`, `data`, or `ss`.
    ("extraction", "snapshot"),
    ("data", "snapshot"),
    ("session", "browsers"),
    ("sessions", "browsers"),
    ("cap", "export"),
    ("capture", "export"),
    ("ss", "snapshot"),
    ("state", "storage"),
    ("plugin", "plugins"),
    // NB: `crawl` was removed for the same reason as `extract`: `crawl` is an
    // exact command name (`browser4-cli crawl <url>`), so `--help crawl` prints
    // the crawl command page and the advertised `crawl=swarm` alias could never
    // fire. The [Swarm] section is reached through `swarm` itself, where
    // `crawl list` / `swarm query` are listed side by side.
    ("cfg", "config"),
    ("settings", "config"),
];

/// A global CLI option — parsed before the command name (see `args.rs`),
/// except where noted.
///
/// The human-readable help and `--help-json` both render from this one table.
/// They used to be maintained separately and had already drifted: `--pretty`
/// and `--proxy` were missing from the printed help, while `--help`,
/// `--version`, and `-h` were missing from the JSON schema.
pub struct GlobalOption {
    /// Flags exactly as the user types them, e.g. `-s, --session <name>`.
    pub flags: &'static str,
    /// Key used in the `--help-json` `global_options` map.
    pub json_key: &'static str,
    /// JSON type of the value: `bool`, `string`, or `int`.
    pub json_type: &'static str,
    /// One-line description, wrapped by the help renderer.
    pub description: &'static str,
}

/// Every global option the CLI accepts, in help display order.
pub const GLOBAL_OPTIONS: &[GlobalOption] = &[
    GlobalOption {
        flags: "-s, --session <name>",
        json_key: "-s, --session",
        json_type: "string",
        description: "Named session label — a GLOBAL flag: place it BEFORE the command (`browser4-cli -s job-42 snapshot`); after the command it is rejected as a positional argument. Parallel runs must each pass their own name: invocations without `-s` share the unnamed DEFAULT session (last writer wins) and navigate each other's pages",
    },
    GlobalOption {
        flags: "--json",
        json_key: "--json",
        json_type: "bool",
        description: "Emit JSON to stdout only (suppresses tips, hints, and human-readable text); after a command it belongs to that command",
    },
    GlobalOption {
        flags: "-q, --quiet",
        json_key: "-q, --quiet",
        json_type: "bool",
        description: "Suppress normal output, only show errors; also accepted after the command (`htmlsnapshot -q`)",
    },
    GlobalOption {
        flags: "--pretty",
        json_key: "--pretty",
        json_type: "bool",
        description: "Pretty-print JSON results that parse as an object or array",
    },
    GlobalOption {
        flags: "--show-tip, -tip",
        json_key: "-tip, --show-tip",
        json_type: "bool",
        description: "Show a relevant tip on stderr after each command (before the command name only)",
    },
    GlobalOption {
        flags: "--server <url>",
        json_key: "--server",
        json_type: "string",
        description: "Override the Browser4 server URL (default http://localhost:18182)",
    },
    GlobalOption {
        flags: "--timeout <seconds>",
        json_key: "--timeout",
        json_type: "int",
        description: "Override the default HTTP timeout for tool calls (e.g. --timeout 300 for long-running plugin tools); also accepted after the command unless the command defines its own --timeout",
    },
    GlobalOption {
        flags: "--proxy <url>",
        json_key: "--proxy",
        json_type: "string",
        description: "HTTP proxy for downloads (runtime bundle, webminer), overriding https_proxy and the system proxy",
    },
    GlobalOption {
        flags: "-h, --help [cmd|category]",
        json_key: "-h, --help",
        json_type: "string",
        description: "Print help: no argument for the command reference, a command name for its full page, a category for one section (see Categories above), `category:<name>` to force a category listing, `hidden:<prefix>` to list a hidden family",
    },
    GlobalOption {
        flags: "--help-json [command]",
        json_key: "--help-json",
        json_type: "string",
        description: "Emit the command reference (or one command) as machine-readable JSON for AI agents and scripts",
    },
    GlobalOption {
        flags: "--help --examples",
        json_key: "--help --examples",
        json_type: "bool",
        description: "Print runnable usage examples: the command's bundled CLI examples, then the MCP argument examples the backend publishes for the tool it maps to",
    },
    GlobalOption {
        flags: "-v, --version",
        json_key: "-v, --version",
        json_type: "bool",
        description: "Print the browser4-cli version. `-v` is the version only as a global flag: after a command it is that command's own flag (`snapshot -v 0` sets the snapshot view depth)",
    },
];

/// One environment variable the CLI honours.
struct EnvVarDef {
    /// Variable name, printed as-is in both surfaces.
    name: &'static str,
    /// JSON type in `--help-json`.
    json_type: &'static str,
    /// One-line description, wrapped by the renderer.
    description: &'static str,
}

/// Environment variables the CLI honours, shared by `--help` and `--help-json`.
///
/// The two surfaces used to carry separate hand-written lists of two entries,
/// so they could drift, and neither mentioned the two variables that matter most
/// in practice: `BROWSER4_CLI_SESSION` and `BROWSER4_CLI_SERVER` are the
/// defaults behind the global `-s` / `--server` flags. Everything here is read
/// by the CLI itself (see `args.rs::apply_env_defaults`, `daemon.rs`,
/// `skills.rs`), not by the backend.
const ENVIRONMENT_VARIABLES: &[EnvVarDef] = &[
    EnvVarDef {
        name: "BROWSER4_CLI_STATE_DIR",
        json_type: "string",
        description: "Override CLI session state directory (default: ~/.browser4); when that is not writable the CLI anchors a fallback at <workspace>/.b4scratch/cli-state (./.browser4-cli-state outside a workspace) and migrates an older fallback into it — reads and writes use the same directory, and an agent sandbox injects this variable",
    },
    EnvVarDef {
        name: "BROWSER4_RUNTIME_DIR",
        json_type: "string",
        description: "Override Browser4 runtime data directory (JRE, JARs, launchers); when the JVM cannot write its logs there, `open`/`goto` hang until the startup timeout with `Access denied` — point it at a writable directory",
    },
    EnvVarDef {
        name: "BROWSER4_CLI_SESSION",
        json_type: "string",
        description: "Default value for the global `-s, --session` flag",
    },
    EnvVarDef {
        name: "BROWSER4_CLI_SERVER",
        json_type: "string",
        description: "Default value for `--server` (e.g. http://localhost:18182)",
    },
    EnvVarDef {
        name: "BROWSER4_CLI_PROXY",
        json_type: "string",
        description: "Default value for `--proxy`: the proxy downloads use (runtime bundle, webminer)",
    },
    EnvVarDef {
        name: "BROWSER4_SKILLS_DIR",
        json_type: "string",
        description: "Override the directory `skills path` and `skills unpack` use for the bundled skills",
    },
    EnvVarDef {
        name: "BROWSER4_AGENTS_SKILLS_DIR",
        json_type: "string",
        description: "Override the AI-agent skills directory (default: ~/.agents/skills) that install and upgrade copy skills into",
    },
    EnvVarDef {
        name: "BROWSER4_SERVER_LOG_DIR",
        json_type: "string",
        description: "Directory for backend server logs; `doctor log` reads it when the backend is down",
    },
    EnvVarDef {
        name: "BROWSER4_CLI_AGENT_WAIT_TIMEOUT_SECS",
        json_type: "int",
        description: "Default wait timeout in seconds for async agent tasks (default: 600)",
    },
    EnvVarDef {
        name: "BROWSER4_CLI_DISCOVER_SESSIONS_TIMEOUT_SECS",
        json_type: "int",
        description: "Budget in seconds for `discover`'s managed-sessions probe, 1-30 (default: 3); the probe is a bounded convenience, not a hard dependency",
    },
    EnvVarDef {
        name: "BROWSER4_CLI_FORCE_REMOTE_BUNDLE",
        json_type: "bool",
        description: "Use the released runtime bundle instead of building from a source checkout (also disables dev mode)",
    },
    EnvVarDef {
        name: "BROWSER4_CLI_DISABLE_AOT_CACHE",
        json_type: "bool",
        description: "Disable JVM AOT cache training and loading on JDK 24+ (slower starts, no background training)",
    },
    EnvVarDef {
        name: "NO_COLOR",
        json_type: "bool",
        description: "Disable ANSI colour in human-readable output (https://no-color.org)",
    },
    EnvVarDef {
        name: "COLUMNS",
        json_type: "int",
        description: "Terminal width used by `agent result` and by this help output (this help clamps it to 80-160)",
    },
];

/// Resolve a user-typed command name to the internal registry key.
///
/// Accepts the displayed spaced form (`is visible`, `htmlsnapshot get`), the
/// internal kebab form (`is-visible`), and any case. `--help <command>` has
/// always accepted every spelling; `--help-json "is visible"` used to answer
/// `{"error":"Unknown command: is visible"}` because it looked the raw string
/// up in the registry, so both surfaces now resolve through this one function.
pub fn resolve_command_name(name: &str) -> Option<&'static str> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lowered = trimmed.to_lowercase();
    let candidates = [lowered.clone(), lowered.replace(' ', "-"), lowered.replace('_', "-")];
    let cmds = all_commands();
    for candidate in candidates {
        if let Some(cmd) = cmds.iter().find(|cmd| cmd.name == candidate) {
            return Some(cmd.name);
        }
    }
    None
}

/// Resolve a category alias to its canonical category name, or return the
/// input unchanged if it's already a canonical name or not recognized.
pub fn resolve_category_alias(alias: &str) -> Option<&'static str> {
    let lower = alias.to_lowercase();
    // Check aliases first
    for (a, canonical) in CATEGORY_ALIASES {
        if *a == lower.as_str() {
            return Some(canonical);
        }
    }
    // Check if it's already a canonical name
    for (canonical, _title) in CATEGORY_TITLES {
        if *canonical == lower.as_str() {
            return Some(canonical);
        }
    }
    None
}

/// Sort order for the rows of a category listing: high-frequency (★) commands
/// first, then alphabetical by public name.
///
/// Declaration order used to be listing order, which put `batch` and `loop` at
/// the top of `[Core]` and made every section read like an implementation
/// detail instead of a menu.
fn listing_sort_key(cmd: &CommandDef) -> (bool, String) {
    (
        !is_high_frequency_command(cmd.name),
        public_command_name(cmd.name).to_string(),
    )
}

/// Return all advertised commands belonging to a category, in listing order.
///
/// "Advertised" excludes hidden commands and deprecated ones: a deprecated command still
/// runs, but it must not appear in any discovery surface (see
/// [`crate::commands::DEPRECATED_COMMANDS`]).
pub fn commands_in_category(category_name: &str) -> Vec<CommandDef> {
    let cmds = all_commands();
    let mut matching: Vec<CommandDef> = cmds
        .into_iter()
        .filter(|c| is_advertised(c) && c.category.as_str() == category_name)
        .collect();
    matching.sort_by_key(listing_sort_key);
    matching
}

/// True when [cmd] belongs in a discovery surface (not hidden, not deprecated).
fn is_advertised(cmd: &CommandDef) -> bool {
    !cmd.hidden && !is_deprecated(cmd.name)
}

/// One row of the Quick Start box: `║` + content padded to the box width + `║`.
fn box_row(content: &str) -> String {
    let pad = QUICK_START_BOX_WIDTH.saturating_sub(display_width(content));
    debug_assert!(
        display_width(content) <= QUICK_START_BOX_WIDTH,
        "Quick Start row is wider than the box: {content}"
    );
    format!("║{}{}║", content, " ".repeat(pad))
}

/// Render the Quick Start box.
///
/// Every row is padded to [`QUICK_START_BOX_WIDTH`] display columns, so the
/// right border stays flush whatever glyphs a row contains. The command column
/// is computed from the widest entry, so editing an entry cannot misalign the
/// table (the previous hand-spaced version had a one-column drift on `fill`,
/// a missing right border, and three different line widths).
fn quick_start_box() -> Vec<String> {
    const ENTRIES: &[(&str, &str)] = &[
        ("goto <url>", "Navigate to a page (auto-starts server & session)"),
        ("snapshot [-v <N>]", "Capture the accessibility tree with element refs"),
        ("snapshot -i", "Interactive-oriented tree (text merged into refs)"),
        ("click <ref>", "Click an element by ref (e5) or CSS selector"),
        ("fill <ref> \"<txt>\"", "Fill a form field (--submit presses Enter)"),
        ("htmlsnapshot", "Capture the live page into the store (reads too)"),
        ("dialog accept", "Accept a native JS dialog (alert/confirm/prompt)"),
    ];
    let cmd_col = ENTRIES
        .iter()
        .map(|(cmd, _)| display_width(cmd))
        .max()
        .unwrap_or(0);

    let title = "╔══ Quick Start ";
    let mut rows = vec![
        format!(
            "{}{}╗",
            title,
            "═".repeat(QUICK_START_BOX_WIDTH + 1 - display_width(title))
        ),
        box_row("  The commands you'll use most often:"),
        box_row(""),
    ];
    for (cmd, desc) in ENTRIES {
        let pad = " ".repeat(cmd_col - display_width(cmd) + 2);
        rows.push(box_row(&format!("    {cmd}{pad}{desc}")));
    }
    rows.push(box_row(""));
    rows.push(box_row(
        "  Learn more: browser4-cli --help <command>  ·  --help-json (AI/scripts)",
    ));
    rows.push(format!(
        "╚{}╝",
        "═".repeat(QUICK_START_BOX_WIDTH)
    ));
    rows
}

/// Split `text` into word-wrapped lines, the first prefixed with
/// `first_line_prefix` and continuations indented to `indent` columns.
fn wrapped_lines(text: &str, first_line_prefix: &str, indent: usize) -> Vec<String> {
    wrap_text(text, first_line_prefix, indent)
        .lines()
        .map(str::to_string)
        .collect()
}

/// Render the category index: every name `--help <category>` accepts, plus the
/// short aliases grouped by the category they resolve to.
///
/// Generated from [`CATEGORY_TITLES`] / [`CATEGORY_ALIASES`] so the advertised
/// set cannot drift from the one that actually resolves — the previous
/// hand-written list ("nav, extract, session, kb, agent, swarm") named `session`
/// and `extract`, which resolved to something else entirely.
///
/// A category whose name is also a command (`snapshot`, `config`, `install`,
/// `skills`) is marked with `*`: an exact command wins, so that name shows the
/// command and the section is reached through one of its aliases instead.
fn category_index_lines() -> Vec<String> {
    let cmd_map = crate::commands::commands_map();
    let mut names: Vec<String> = Vec::new();
    let mut shadowed: Vec<&str> = Vec::new();
    for (name, _title) in CATEGORY_TITLES {
        if commands_in_category(name).is_empty() {
            continue;
        }
        if cmd_map.contains_key(*name) {
            shadowed.push(*name);
            names.push(format!("{name}*"));
        } else {
            names.push((*name).to_string());
        }
    }

    let mut out = vec![
        "\n── Categories (--help <category>) ───────────────────────────────────".to_string(),
        "  Each [Section] below is a category; `--help <name>` lists just that one.".to_string(),
    ];
    if !shadowed.is_empty() {
        out.extend(wrapped_lines(
            &format!(
                "(*) {} {} also command names, so `--help <name>` prints that command — use an alias where one exists (e.g. `--help extraction` for HTML Snapshot), or `--help category:<name>` for the listing.",
                shadowed.join(", "),
                if shadowed.len() == 1 { "is" } else { "are" }
            ),
            "  ",
            6,
        ));
    }
    out.extend(wrapped_lines(&names.join(", "), "    ", 4));
    // Every name above is a category, including the ones whose own name is a
    // command (`install`, `webminer`, `skills`): `category:<name>` is the form
    // that always means "list this section", so no section is unreachable.
    out.extend(wrapped_lines(
        "Any section also answers `--help category:<name>` (e.g. `--help category:install`).",
        "  ",
        4,
    ));

    // Aliases grouped by target: `nav=navigation  kb,input=keyboard  …`
    let mut targets: Vec<&str> = Vec::new();
    for (_alias, canonical) in CATEGORY_ALIASES {
        if !targets.contains(canonical) {
            targets.push(canonical);
        }
    }
    let groups: Vec<String> = targets
        .iter()
        .map(|target| {
            let aliases: Vec<&str> = CATEGORY_ALIASES
                .iter()
                .filter(|(_alias, canonical)| canonical == target)
                .map(|(alias, _)| *alias)
                .collect();
            format!("{}={}", aliases.join(","), target)
        })
        .collect();
    out.push("  Short aliases:".to_string());
    out.extend(wrapped_lines(&groups.join("  "), "    ", 4));
    out
}

/// The reference's "Common workflows" block: one runnable command per row, with
/// an optional trailing `#` comment.
const COMMON_WORKFLOWS: &[(&str, &[(&str, Option<&str>)])] = &[
    (
        "Navigate & inspect:",
        &[(
            "goto <url>  →  snapshot -v 0  →  click <ref>  →  snapshot -v 0",
            None,
        )],
    ),
    (
        "Extract data:",
        &[
            (
                "htmlsnapshot",
                Some("the capture every htmlsnapshot command runs"),
            ),
            (
                "htmlsnapshot get text \"<css>\"",
                Some("single field (captures the tab first)"),
            ),
            (
                "htmlsnapshot query --sql @query.sql",
                Some("structured extraction (also captures first)"),
            ),
            (
                "scrape --formats \"markdown,links\"",
                Some("one capture → many outputs in one document"),
            ),
            (
                "htmlsnapshot get text \"<css>\" --expires 1d",
                Some("read the stored snapshot instead (tab untouched)"),
            ),
        ],
    ),
    (
        "Form interaction:",
        &[("fill <ref> \"<text>\" --submit", Some("fill + press Enter"))],
    ),
    (
        "Handle dialogs (two-step):",
        &[
            (
                "click <ref> --auto-dismiss-dialogs",
                Some("auto-accept dialog in one step"),
            ),
            (
                "OR click <ref>  →  dialog accept",
                Some("a click parked on a dialog (DIALOG_PENDING); then accept"),
            ),
        ],
    ),
    (
        "Run JavaScript:",
        &[(
            "eval --file script.js",
            Some("read JS from file (no quoting issues)"),
        )],
    ),
    (
        "Bulk crawl:",
        &[(
            "crawl <url> --out-link-selector \"...\" --depth 1 --sql @query.sql",
            None,
        )],
    ),
    (
        "Parallel extraction:",
        &[
            (
                "swarm create  →  swarm query --sql @q.sql --seed-file urls.txt",
                None,
            ),
            ("→  swarm result <id>", None),
        ],
    ),
    (
        "Use my own browser (no new browser, no CDP port):",
        &[
            (
                "attach --extension <edge|chrome>",
                Some("needs the Browser4 extension from the Web Store"),
            ),
            (
                "→  goto <url>  →  ...  →  disconnect",
                Some("drives the tab it opened; your own tabs stay"),
            ),
        ],
    ),
];

/// One row of the Common-workflows block.
///
/// The comment is aligned at [`WORKFLOW_COMMENT_COLUMN`] when the row fits, and
/// moves to its own indented line when it does not — so a narrow `COLUMNS` no
/// longer wraps the example inside the terminal, which is the failure mode the
/// width fix exists to remove.
fn workflow_lines(command: &str, comment: Option<&str>) -> Vec<String> {
    /// Column where the `#` comments line up (a command longer than this gets
    /// the minimum two-space gap instead, like the original hand-aligned block).
    const WORKFLOW_COMMENT_COLUMN: usize = 44;
    let head = format!("    {command}");
    let Some(comment) = comment else {
        return vec![head];
    };
    let gap = WORKFLOW_COMMENT_COLUMN
        .saturating_sub(display_width(&head))
        .max(2);
    let aligned = format!("{head}{}# {comment}", " ".repeat(gap));
    if display_width(&aligned) <= help_width() {
        return vec![aligned];
    }
    // A narrow terminal: keep the comment on the row with a small gap before
    // moving it to its own line.
    let compact = format!("{head}  # {comment}");
    if display_width(&compact) <= help_width() {
        return vec![compact];
    }
    let mut lines = vec![head];
    lines.extend(
        wrap_text(&format!("# {comment}"), "      ", 8)
            .lines()
            .map(str::to_string)
            .collect::<Vec<_>>(),
    );
    lines
}

/// Generate global help text listing all available commands by category.
pub fn generate_help() -> String {
    let cmds = all_commands();
    let mut lines: Vec<String> = vec![
        format!("browser4-cli {} — Control a Browser4 server from the command line", VERSION),
        "Usage: browser4-cli [-s <session>] <command> [args] [options]".to_string(),
    ];

    // Quick Start — the commands new users reach for first
    lines.extend(quick_start_box());

    // Common workflows — compact pipe-style. Rendered through
    // `workflow_lines`, which drops a comment onto its own line when the
    // aligned form would not fit the terminal.
    lines.push("\n── Common workflows ─────────────────────────────────────────────────".to_string());
    for (heading, entries) in COMMON_WORKFLOWS {
        lines.push(format!("  {heading}"));
        for (command, comment) in *entries {
            lines.extend(workflow_lines(command, *comment));
        }
    }

    // Category index — which `--help <category>` targets exist
    lines.extend(category_index_lines());

    // Category listing — each category with its commands
    let mut first_category = true;
    for (cat_name, cat_title) in CATEGORY_TITLES {
        let mut cat_cmds: Vec<&CommandDef> = cmds
            .iter()
            .filter(|c| is_advertised(c) && c.category.as_str() == *cat_name)
            .collect();
        if cat_cmds.is_empty() {
            continue;
        }
        if first_category {
            lines.push("\n── Commands ─────────────────────────────────────────────────────────".to_string());
            // Legend for the ★ marker used on high-frequency command rows below.
            lines.push("  ★ = high-frequency command — good starting points for new users".to_string());
            lines.extend(wrapped_lines(
                "Rows show a short summary (one or two lines); `--help <command>` has the full description, options, and examples.",
                "  ",
                4,
            ));
        }
        first_category = false;
        // ★ first, then alphabetical. Declaration order used to be the listing
        // order, which put `batch` and `loop` at the top of [Core] and made
        // every section read like an implementation detail instead of a menu.
        cat_cmds.sort_by_key(|cmd| listing_sort_key(cmd));
        lines.push(format!("\n  [{}]", cat_title));
        if *cat_name == "snapshot" {
            // `snapshot` is also a command (the accessibility tree), and the
            // category is reached through an alias — name both surfaces where a
            // reader first meets the second one.
            lines.extend(wrapped_lines(
                "`htmlsnapshot` reads Browser4's HTML page store; the accessibility-tree command is `snapshot` (listed under [Core]).",
                "  ",
                4,
            ));
        }
        for cmd in cat_cmds {
            lines.push(generate_help_entry(cmd));
        }
    }

    // Hidden commands — supported, but deliberately absent from the category
    // list above. Naming the families here is what makes them discoverable at
    // all; the per-family listing is one `--help <family>` away.
    let hidden_groups = hidden_command_groups();
    if !hidden_groups.is_empty() {
        lines.push(
            "\n── Hidden commands ──────────────────────────────────────────────────".to_string(),
        );
        lines.extend(wrapped_lines(
            "Supported, but kept out of the category list above — `--help hidden:<prefix>` lists one:",
            "  ",
            4,
        ));
        let width = hidden_groups
            .iter()
            .map(|group| display_width(&group.prefix))
            .max()
            .unwrap_or(0);
        for group in &hidden_groups {
            let noun = if group.count == 1 { "command " } else { "commands" };
            lines.push(format!(
                "    {}{}  {}  →  browser4-cli --help hidden:{}",
                group.prefix,
                " ".repeat(width - display_width(&group.prefix)),
                format_args!("{:>2} {}", group.count, noun),
                group.prefix
            ));
        }
    }

    // Plugin tools
    lines.push("\n── Plugin tools ─────────────────────────────────────────────────────".to_string());
    lines.push("  Plugin domains are invoked as `plugin <domain> <method>`:".to_string());
    for (command, comment) in [
        ("plugin", Some("plugin tool domains with their methods")),
        ("plugin <domain> --help", Some("methods of one plugin domain")),
        (
            "plugin <domain> <method>",
            Some("run one method (e.g. plugin media detectVideos)"),
        ),
        (
            "tool list [--filter <x>]",
            Some("every advertised MCP tool name (GET /mcp/tools)"),
        ),
        (
            "tool call <mcp-name>",
            Some("invoke any MCP tool (e.g. tool call captcha_detect)"),
        ),
    ] {
        lines.extend(workflow_lines(command, comment));
    }
    lines.extend(wrapped_lines(
        "`plugin list` lists the installed plugin JARs and their status, not their tools.",
        "  ",
        4,
    ));

    // Server plugins (first-party)
    lines.push("\n── Server plugins ───────────────────────────────────────────────────".to_string());
    lines.push("  First-party plugins live in browser4-plugins/<name>/target/*.jar.".to_string());
    lines.push("  Bundled by default: swarm, images, markdown, media, seo.".to_string());
    lines.push("  Install on demand: captcha, pptx, profile-import, summary-demo.".to_string());
    lines.extend(workflow_lines(
        "browser4-cli plugin install browser4-plugins/<name>/target/*.jar",
        None,
    ));
    lines.extend(workflow_lines(
        "browser4-cli stop",
        Some("next command auto-restarts the dev backend"),
    ));
    lines.extend(wrapped_lines(
        "The CLI expands the * wildcard (PowerShell does not, for native commands); when several JARs match, the one for this CLI's version is installed and reported.",
        "  ",
        4,
    ));
    lines.extend(wrapped_lines(
        "After restart, plugin tools are callable via: browser4-cli tool call <mcp-name>",
        "  ",
        4,
    ));
    lines.extend(wrapped_lines(
        "Tool names are snake_case (captcha.detect -> captcha_detect); see docs/config.md §CAPTCHA.",
        "  ",
        4,
    ));

    // Global options — rendered from GLOBAL_OPTIONS so the printed list and
    // the --help-json schema cannot drift apart.
    lines.push("\n── Global options ───────────────────────────────────────────────────".to_string());
    for opt in GLOBAL_OPTIONS {
        lines.push(format_with_gap(&format!("  {}", opt.flags), opt.description, 30));
    }

    // Environment variables — rendered from ENVIRONMENT_VARIABLES, the same
    // table `--help-json` emits, so the two surfaces cannot drift. The
    // description column is computed from the longest name: a fixed gutter left
    // the long names flush against their text while the short ones sat in a
    // ragged second column.
    lines.push(
        "\n── Environment variables ─────────────────────────────────────────────"
            .to_string(),
    );
    let env_col = ENVIRONMENT_VARIABLES
        .iter()
        .map(|var| display_width(&format!("  {}", var.name)))
        .max()
        .unwrap_or(0)
        + 2;
    for var in ENVIRONMENT_VARIABLES {
        lines.push(format_with_gap(
            &format!("  {}", var.name),
            var.description,
            env_col,
        ));
    }

    lines.push(String::new());
    lines.extend(wrapped_lines(
        "Run `browser4-cli help <command>` or `<command> --help` for detailed options and examples.",
        "",
        0,
    ));
    // The `--help --examples` surface is only discoverable from a command page
    // otherwise, so the top-level help names it too.
    lines.extend(wrapped_lines(
        "Add `--examples`: `browser4-cli --help <command> --examples` prints the command's runnable examples.",
        "",
        0,
    ));
    // Git Bash / MSYS users cannot discover the wrapper rule from anywhere else
    // in the CLI: MSYS rewrites a '/' -leading argument before the CLI starts,
    // so the failure looks like the CLI rejecting a value the user typed.
    lines.push(String::new());
    lines.extend(wrapped_lines(&GIT_BASH_HELP_LINES.join(" "), "  ", 2));
    // How to run the CLI from a source checkout. Meaningless in a released
    // binary (there is no checkout on the user's machine), so it is printed only
    // when the CLI is actually running from one.
    lines.extend(dev_mode_lines());

    lines.join("\n")
}

/// The `Dev mode:` line, or nothing in a released build.
///
/// `is_dev` is passed in so the gate is testable both ways without depending on
/// where the test runs.
fn dev_mode_line(is_dev: bool) -> Option<&'static str> {
    if is_dev {
        Some("Dev mode: cargo run --manifest-path cli/browser4-cli/Cargo.toml -- <command>")
    } else {
        None
    }
}

/// The trailing lines that tell a source-checkout user how to run the CLI.
fn dev_mode_lines() -> Vec<String> {
    dev_mode_line(crate::daemon::is_dev_mode())
        .map(|line| vec![line.to_string()])
        .unwrap_or_default()
}

/// Generate the no-argument help screen: the CLI's **minimal usable manual**.
///
/// It has to take a newcomer (or an AI agent) from zero to a working loop —
/// navigate, act, extract, switch tabs, recover — without becoming the full
/// reference, which stays behind `--help` (350+ lines) and
/// `browser4-cli skills get browser4-cli --full` (the long-form documents).
///
/// Budget, and why each number is what it is (enforced by
/// `test_generate_quick_reference_stays_within_its_budget`):
///
/// * **≤ 60 lines** — about two and a half 24-line terminal screens. A
///   one-screen cheat sheet stopped being possible once the surface grew past
///   150 commands *and* dialog handling, the ref lifecycle, tabs and the
///   recovery entry points all had to be on the first screen; 60 keeps it
///   scrollable-but-complete instead of pretending it still fits one screen.
/// * **≤ 7 sections, ≤ 12 rows each** — scannability: a section that grows past
///   a dozen rows is a wall, and the fix is a `--help <category>` pointer, not
///   more rows.
/// * **≤ 6 KB** — every no-argument call pays this cost, so it caps the
///   first-screen context an AI agent spends before doing any work (~1 KB of
///   ASCII ≈ 250 tokens).
pub fn generate_quick_reference() -> String {
    let mut lines: Vec<String> = Vec::new();

    // Header
    lines.push(format!("browser4-cli {} — Control a Browser4 server from the command line", VERSION));
    lines.push("Usage: browser4-cli [-s <session>] <command> [args] [options]".to_string());

    // ── Core loop ──
    // The first screen teaches the loop *and* its two traps: refs expire, and a
    // native dialog blocks every later command until it is answered.
    lines.push(String::new());
    lines.push("── Core loop ───────────────────────────────────────────────────────".to_string());
    lines.push(fmt_cmd(
        "goto <url>",
        "Navigate — the first command also starts the backend (~10 s)",
    ));
    lines.push(fmt_cmd(
        "snapshot [-v <N>]",
        "Accessibility tree with element refs; bound big pages with -v 0 / --selector / --depth",
    ));
    lines.push(fmt_cmd(
        "click <ref>",
        "Click a snapshot ref (e5) or a CSS selector",
    ));
    lines.push(fmt_cmd(
        "fill <ref> \"<text>\"",
        "Fill a field (--submit presses Enter) · select <ref> <val> picks a dropdown option",
    ));
    lines.push(fmt_cmd(
        "press <key> [ref]",
        "Press Enter/Escape/ArrowDown… · check/uncheck <ref> · hover/drag <ref>",
    ));
    lines.push(fmt_cmd(
        "type <text> [ref]",
        "Type into the focused element or a ref (--method chars|exec)",
    ));
    lines.push(fmt_cmd(
        "wait <target>",
        "Wait for element, text, URL, time, or page load",
    ));
    lines.push(fmt_cmd(
        "scroll <direction> <pixels>",
        "Scroll the page · screenshot [ref] [-o <file>] captures page or element",
    ));
    lines.push("  Refs are single-use: re-snapshot after any interaction, navigation, or tab switch.".to_string());
    lines.push("  A native dialog blocks every later command — click --auto-dismiss-dialogs, or dialog accept.".to_string());

    // ── Extract & Query ──
    lines.push(String::new());
    lines.push("── Extract & Query ─────────────────────────────────────────────────".to_string());
    lines.push(fmt_cmd("htmlsnapshot", "Capture the live page into the store (the capture every read runs)"));
    lines.push(fmt_cmd(
        "htmlsnapshot get text \"<css>\"",
        "One field · htmlsnapshot query --sql @q.sql extracts structured rows",
    ));
    lines.push(fmt_cmd(
        "scrape --formats \"markdown,links\"",
        "One capture, many outputs in one document (screenshot/pdf need --output)",
    ));
    lines.push(fmt_cmd(
        "snapshot grep \"<pattern>\"",
        "Find text inside a big tree without dumping it",
    ));
    lines.push(fmt_cmd(
        "extract \"<instr>\"",
        "AI extraction — saves to a file (add --stdout to print it)",
    ));
    lines.push(fmt_cmd("get <mode> <sel>", "Read text, html, attr, box, or styles from the page"));
    lines.push(fmt_cmd(
        "eval \"<js>\" [--file]",
        "Run JavaScript (--file/--stdin avoid Windows quoting traps)",
    ));
    lines.push(fmt_cmd("crawl <url>", "Crawl websites with link discovery & X-SQL"));

    // ── Sessions & Tabs ──
    lines.push(String::new());
    lines.push("── Sessions & Tabs ─────────────────────────────────────────────────".to_string());
    lines.push(fmt_cmd("open [url]", "Open or reconnect a browser session"));
    lines.push(fmt_cmd(
        "open --headed [url]",
        "Visible browser for login/CAPTCHA (ignored when reconnecting — add --fresh)",
    ));
    lines.push(fmt_cmd(
        "open --display-mode GUI|HEADLESS [url]",
        "Same display choice in the backend's own spelling (replaces --headed/--headless)",
    ));
    lines.push(fmt_cmd(
        "close · list · attach",
        "Close the session · list sessions · attach to an external browser",
    ));
    lines.push(fmt_cmd(
        "tab list · tab select <n> · tab new",
        "Tabs — list, switch, open; needed after --follow or a target=_blank click",
    ));
    lines.push(fmt_cmd(
        "status · doctor",
        "Is the server up? · diagnostics and repair",
    ));

    // ── Automation ──
    lines.push(String::new());
    lines.push("── Automation ──────────────────────────────────────────────────────".to_string());
    lines.push(fmt_cmd("agent run \"<task>\"", "Run autonomous AI agent task"));
    lines.push(fmt_cmd("swarm create|submit", "Create swarm session or submit scrape jobs"));
    lines.push(fmt_cmd("loop \"<task>\"", "Execute a task repeatedly on an interval"));

    // ── Global flags ──
    lines.push(String::new());
    lines.push("── Global flags ────────────────────────────────────────────────────".to_string());
    lines.push(fmt_cmd(
        "-s, --session <name>",
        "Named session label — a global flag: place it before the command",
    ));
    lines.push(fmt_cmd("--json", "Machine-parseable JSON output"));
    lines.push(fmt_cmd("--pretty", "Pretty-print JSON results"));
    lines.push(fmt_cmd("-q, --quiet", "Suppress normal output"));
    lines.push(fmt_cmd(
        "--server <url> · --timeout <seconds>",
        "Override the Browser4 server URL or the HTTP timeout for tool calls",
    ));

    // ── Learn more ──
    lines.push(String::new());
    lines.push("── Learn more ──────────────────────────────────────────────────────".to_string());
    lines.push("  browser4-cli --help              Full command reference by category".to_string());
    lines.push("  browser4-cli --help <category>   One section (nav, kb, capture, storage, …)".to_string());
    lines.push("  browser4-cli --help <command>    Detailed help: args, options, examples".to_string());
    lines.push("  browser4-cli --help-json         Machine-readable reference (for AI / scripts)".to_string());
    lines.push("  browser4-cli skills get browser4-cli --full   Every bundled reference document".to_string());

    lines.join("\n")
}

/// Format a compact command entry: "  command     description" aligned at column 28.
fn fmt_cmd(cmd: &str, desc: &str) -> String {
    format_with_gap(&format!("  {}", cmd), desc, 28)
}

/// Generate machine-readable JSON help for AI agents and scripts.
///
/// When `sub_command` is `Some(name)`, output is scoped to that command only.
/// When `None`, the full command catalog is emitted.
pub fn generate_help_json(sub_command: Option<&str>) -> String {
    let cmd_map = crate::commands::commands_map();

    // If a specific command was requested, emit just that one.
    if let Some(name) = sub_command {
        // Every spelling the text help accepts must resolve here too: the
        // displayed spaced form (`--help-json "is visible"`) used to be rejected
        // as an unknown command while `--help "is visible"` worked.
        if let Some(command) = resolve_command_name(name) {
            let cmd = &cmd_map[command];
            let entry = command_to_json(cmd);
            return serde_json::to_string_pretty(&serde_json::json!({
                "cli": "browser4-cli",
                "version": VERSION,
                "command": entry,
            }))
            .unwrap_or_else(|_| "{}".to_string());
        }
        let name = name.trim();
        // Plugin tool domains (e.g. "plugin-pptx") are not statically
        // registered — they are discovered at runtime from installed plugin
        // manifests. Surface a hint instead of a bare "Unknown command".
        if name.starts_with("plugin-") {
            let domain = &name["plugin-".len()..];
            return serde_json::to_string_pretty(&serde_json::json!({
                "error": format!("Unknown command: {}", name),
                "hint": format!(
                    "Plugin tool domain '{}' is discovered dynamically. \
                     Run `browser4-cli plugin` to list installed plugins, \
                     or `browser4-cli tool call <mcp-tool-name>` to invoke directly.",
                    domain
                ),
            }))
            .unwrap_or_else(|_| "{}".to_string());
        }
        // Unknown command — return an error object
        return serde_json::to_string_pretty(&serde_json::json!({
            "error": format!("Unknown command: {}", name),
        }))
        .unwrap_or_else(|_| "{}".to_string());
    }

    // Full catalog: group commands by category.
    let cmds = all_commands();
    let mut categories_json: Vec<serde_json::Value> = Vec::new();

    for (cat_name, cat_title) in CATEGORY_TITLES {
        let cat_cmds: Vec<&CommandDef> = cmds
            .iter()
            .filter(|c| is_advertised(c) && c.category.as_str() == *cat_name)
            .collect();
        if cat_cmds.is_empty() {
            continue;
        }
        let commands: Vec<serde_json::Value> = cat_cmds.iter().map(|c| command_to_json(c)).collect();
        categories_json.push(serde_json::json!({
            "name": cat_name,
            "title": cat_title,
            "commands": commands,
        }));
    }

    // Global options — the same table the printed help renders, so the JSON
    // schema and the human-readable list stay in step (see GLOBAL_OPTIONS).
    let mut global_options = serde_json::Map::new();
    for opt in GLOBAL_OPTIONS {
        global_options.insert(
            opt.json_key.to_string(),
            serde_json::json!({"type": opt.json_type, "description": opt.description}),
        );
    }

    // Category aliases — the same table `resolve_category_alias` consults.
    let mut category_aliases = serde_json::Map::new();
    for (alias, canonical) in CATEGORY_ALIASES {
        category_aliases.insert((*alias).to_string(), serde_json::json!(canonical));
    }

    // Hidden commands: absent from the category list, but a machine consumer
    // needs them too — `--help-json` used to be unable to reveal `code …`.
    let hidden_commands: Vec<serde_json::Value> = all_commands()
        .into_iter()
        .filter(|c| c.hidden)
        .map(|c| command_to_json(&c))
        .collect();

    // Environment variables — the same table the printed help renders, so a
    // variable cannot be documented on one surface and missing from the other.
    let mut environment_variables = serde_json::Map::new();
    for var in ENVIRONMENT_VARIABLES {
        environment_variables.insert(
            var.name.to_string(),
            serde_json::json!({
                "type": var.json_type,
                "description": var.description,
            }),
        );
    }

    let output = serde_json::json!({
        "cli": "browser4-cli",
        "version": VERSION,
        "usage": "browser4-cli [-s <session>] <command> [args] [options]",
        "global_options": serde_json::Value::Object(global_options),
        "environment_variables": environment_variables,
        "categories": categories_json,
        "category_aliases": serde_json::Value::Object(category_aliases),
        "hidden_commands": hidden_commands,
    });

    serde_json::to_string_pretty(&output).unwrap_or_else(|_| "{}".to_string())
}

/// Convert a single CommandDef into a JSON value for machine-readable output.
fn command_to_json(cmd: &CommandDef) -> serde_json::Value {
    let args: Vec<serde_json::Value> = cmd
        .args
        .iter()
        .map(|a| {
            serde_json::json!({
                "name": a.name,
                "description": a.description,
                "optional": a.optional,
                "type": "string",
            })
        })
        .collect();

    let options: Vec<serde_json::Value> = cmd
        .options
        .iter()
        .map(|o| {
            let typ = if o.is_bool { "bool" } else { "string" };
            let mut opt = serde_json::json!({
                // Machine key only: OptionDef.name may carry a display
                // placeholder ("max-files <n>"), which must not leak into
                // the machine-readable catalog.
                "name": o.key(),
                "description": o.description,
                "type": typ,
            });
            if let Some(short) = o.short {
                opt["short"] = serde_json::json!(short);
            }
            opt
        })
        .collect();

    serde_json::json!({
        "name": cmd.name,
        "display_name": public_command_name(cmd.name),
        "description": cmd.description,
        "category": cmd.category.as_str(),
        "args": args,
        "options": options,
        "batch_supported": cmd.batch_supported,
    })
}

/// Generate per-command help text.
pub fn generate_command_help(cmd: &CommandDef) -> String {
    let args_text = cmd
        .args
        .iter()
        .map(|a| {
            if a.optional {
                format!("[{}]", a.name)
            } else {
                format!("<{}>", a.name)
            }
        })
        .collect::<Vec<_>>()
        .join(" ");

    let mut lines: Vec<String> = vec![
        format!(
            "browser4-cli {} {}",
            public_command_name(cmd.name),
            args_text
        )
        .trim()
        .to_string(),
        String::new(),
        wrap_text(cmd.description, "", 0),
        String::new(),
    ];

    // A deprecated command's page is reachable only when someone already knows the name,
    // so the banner is the one place that must say "use this instead".
    if let Some(notice) = deprecation_notice(cmd.name) {
        lines.push(wrap_text(&format!("DEPRECATED: {notice}."), "", 0));
        lines.push(String::new());
    }

    if !cmd.args.is_empty() {
        lines.push("Arguments:".to_string());
        for arg in cmd.args {
            let label = if arg.optional {
                format!("  [{}]", arg.name)
            } else {
                format!("  <{}>", arg.name)
            };
            lines.push(format_with_gap(&label, arg.description, 30));
        }
    }

    if !cmd.options.is_empty() {
        // One blank line between the two lists: without it the first option
        // reads as another argument of the command.
        if !cmd.args.is_empty() {
            lines.push(String::new());
        }
        lines.push("Options:".to_string());
        for opt in cmd.options {
            let label = match opt.short {
                Some(s) => format!("  -{}, --{}", s, opt.name),
                None => format!("  --{}", opt.name),
            };
            lines.push(format_with_gap(&label, opt.description, 30));
        }
    }

    if cmd.name == "batch" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push("  - Quote each subcommand so it is parsed as one batch item.".to_string());
        lines.push(
            "  - Every step runs on the client through the same path as the standalone".to_string(),
        );
        lines.push(
            "    command it mirrors, so each step is its own backend call — the steps".to_string(),
        );
        lines.push(
            "    are not packed into a single request, and a step behaves exactly like".to_string(),
        );
        lines.push(
            "    the equivalent standalone command (session bootstrap, snapshot after".to_string(),
        );
        lines.push("    the step, focus and mouse-position restore, per-step --timeout).".to_string());
        lines.push(
            "  - A failing step is reported as 'Batch command N failed (<command>): <reason>'".to_string(),
        );
        lines.push(
            "    on stderr; the batch continues with the next step unless --bail was given.".to_string(),
        );
        lines.push(
            "  - Exit code 5 means at least one step failed; 0 means every step succeeded.".to_string(),
        );
        lines.push("  - Use --bail to stop execution on the first failed subcommand.".to_string());
        lines.push("  - Use --json to read command arrays from stdin JSON payload.".to_string());
        lines.push(
            "    stdin is then consumed by the command list, so 'eval --stdin' is not".to_string(),
        );
        lines.push(
            "    available inside a --json batch — use 'eval --file .b4scratch/x.js' or an".to_string(),
        );
        lines.push("    inline expression instead.".to_string());
        lines.push(
            "  - Batch mode only supports DOM operations (navigation, keyboard, mouse,".to_string(),
        );
        lines.push(
            "    core interactions, export, and tabs). Session lifecycle commands".to_string(),
        );
        lines.push("    (open, close) must be executed separately.".to_string());
        lines.push(
            "  - Browser-configuration commands must run first as their own command: a batch".to_string(),
        );
        lines.push(
            "    cannot set the download folder — run 'download --dir <folder>' first, then".to_string(),
        );
        lines.push("    batch the page steps that trigger the downloads.".to_string());
        lines.push(
            "  - Every step is compiled before the first one runs: unbuildable steps are".to_string(),
        );
        lines.push(
            "    reported and skipped, the steps that do compile still run; with --bail the".to_string(),
        );
        lines.push("    batch stops at the first failure of either kind, in command order.".to_string());
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli batch \"goto https://browser4.io\" \"snapshot\"".to_string());
        lines.push(
            "  browser4-cli batch --bail \"goto https://browser4.io\" \"click e1\" \"screenshot\""
                .to_string(),
        );
        lines.push(
            "  echo '[ [\"goto\", \"https://browser4.io\"], [\"snapshot\"] ]' | browser4-cli batch --json"
                .to_string(),
        );
    }

    if cmd.name == "eval" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - Prefer --file or --stdin for complex expressions — they avoid shell quoting"
                .to_string(),
        );
        lines.push(
            "    issues on Windows (multiple layers of Bash → cargo → CLI → JS escaping)."
                .to_string(),
        );
        lines.push(
            "  - Use --base64 for short inline expressions that contain quotes."
                .to_string(),
        );
        lines.push(
            "  - Use --await for async JavaScript (fetch, Promises)."
                .to_string(),
        );
        lines.push(
            "  - Return values are always printed: `null` for JS null/undefined, `\"\"` for empty string,"
                .to_string(),
        );
        lines.push(
            "    or the value itself otherwise. JS exceptions are surfaced as errors."
                .to_string(),
        );
        lines.push(
            "  - console.log() output is NOT captured — only the expression's return value is shown."
                .to_string(),
        );
        lines.push(
            "    Use `return` instead of `console.log` for values you want to see."
                .to_string(),
        );
        lines.push(
            "  - Objects and arrays are serialized as valid JSON. Use --json to JSON-wrap"
                .to_string(),
        );
        lines.push(
            "    scalar results (strings get quoted, numbers/booleans/null pass through)."
                .to_string(),
        );
        lines.push(
            "  - When using --ref or [ref] to scope evaluation to an element, the expression"
                .to_string(),
        );
        lines.push(
            "    MUST be an arrow function: element => element.property (NOT element.property)."
                .to_string(),
        );
        lines.push(
            "    The element DOM node is passed as the first argument to your function."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  # Primary (recommended): read JavaScript from a file — no shell quoting needed".to_string());
        lines.push("  browser4-cli eval --file script.js".to_string());
        lines.push("  browser4-cli eval --file script.js e5".to_string());
        lines.push(
            "  # Pipe from stdin — ideal for heredocs and one-liners with complex quoting:".to_string(),
        );
        lines.push("  browser4-cli eval --js << 'EOF'".to_string());
        lines.push("  document.querySelector('a[href*=\"jobs\"]')?.textContent".to_string());
        lines.push("  EOF".to_string());
        lines.push("  echo 'document.title' | browser4-cli eval --stdin".to_string());
        lines.push("  echo 'document.title' | browser4-cli eval --js   # --js is a shorthand for --stdin".to_string());
        lines.push("  # Base64 (inline, avoids quoting). Encode with: echo -n 'expr' | base64".to_string());
        lines.push("  browser4-cli eval --base64 ZG9jdW1lbnQudGl0bGU=".to_string());
        lines.push("  # On Windows (PowerShell): [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes('expr'))".to_string());
        lines.push("  # Inline (simple expressions only — avoid on Windows with complex JS):".to_string());
        lines.push("  browser4-cli eval \"document.title\"".to_string());
        lines.push("  browser4-cli eval --json \"document.title\"".to_string());
        lines.push("  # Element-scoped evaluation (expression MUST be an arrow function):".to_string());
        lines.push("  browser4-cli eval \"element => element.textContent\" --ref e5".to_string());
        lines.push("  browser4-cli eval \"element => element.tagName\" e5       # positional ref (e5 → element)".to_string());
        lines.push("  browser4-cli eval --file script.js e5                    # positional ref with --file".to_string());
    }

    if cmd.name == "set" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        for line in [
            "  - Modes: geo, offline, headers, media, device. Scope: the current tab of the",
            "    session — emulation is tab state, not session data, so `delete data` does not",
            "    clear it; closing the session does.",
            "  - Persistence: geo, media and headers survive `reload`, `go back` and a cross-URL",
            "    `goto`. Device metrics survive those too — a `goto` re-applies the override after",
            "    normalising the viewport, and `resize` changes the size while keeping the scale",
            "    factor and the mobile flag — so `set device` stands until you clear it.",
            "  - Undo: `set offline off`; `set media --color-scheme no-preference`;",
            "    `set headers --json '{}'` clears the extra headers. Geo and device metrics have",
            "    no clear flag yet — `cdp Emulation.setGeolocationOverride --json '{}'` and",
            "    `cdp Emulation.clearDeviceMetricsOverride` remove them.",
            "  - `set geo` also needs the geolocation permission for the page origin: the override",
            "    alone leaves `navigator.geolocation.getCurrentPosition()` pending forever. If the",
            "    promise never settles, grant it with `cdp Browser.grantPermissions --json",
            "    '{\"permissions\":[\"geolocation\"],\"origin\":\"<origin>\"}'`.",
            "  - `set device --mobile` enables touch metrics and a mobile viewport; the user agent",
            "    is left unchanged, so UA-sniffing pages still see a desktop browser.",
            "  - `set headers` replaces the whole extra-header set: the JSON object you pass becomes",
            "    the complete set, and a malformed payload is refused instead of applied as `{}`.",
            "  - `set headers --json '{...}'` carries the header payload; put the global `--json`",
            "    before the command for the raw JSON envelope.",
            "  - Windows: `cmd.exe` does not strip single quotes, so write the JSON payload with",
            "    double quotes and escape the inner ones, e.g. --json \"{\\\"X-Api-Key\\\": \\\"abc\\\"}\".",
            "    PowerShell, Git Bash and POSIX shells accept the single-quoted form above.",
        ] {
            lines.push(line.to_string());
        }
    }

    if cmd.name == "tool-call" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        for line in [
            "  - `--json` takes a JSON object. On `cmd.exe` single quotes are literal, so write it",
            "    with double quotes and escape the inner ones: --json \"{\\\"siteKey\\\": \\\"...\\\"}\".",
            "    Git Bash, PowerShell and POSIX shells accept the single-quoted form in the examples.",
            "  - A tool name the backend does not advertise fails loudly; `tool list` shows what is",
            "    callable on this backend, including plugin-contributed tools.",
        ] {
            lines.push(line.to_string());
        }
    }

    if matches!(cmd.name, "is-visible" | "is-enabled" | "is-checked") {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        for line in [
            "  - Output is the assertion result: `true` or `false` (a selector that matches",
            "    nothing is `false`).",
            "  - Exit code: 0 whether the result is true or false — a false assertion is a result,",
            "    not a command failure. Add --fail-on-false to exit 1 on `false`, which is what a",
            "    script gate wants.",
            "  - For machine parsing, `--json` wraps the result",
            "    (`{\"status\":\"ok\",…,\"output\":{\"result\":\"false\"}}`).",
        ] {
            lines.push(line.to_string());
        }
    }

    if cmd.name == "htmlsnapshot-query" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - The query serves a FRESH snapshot of the active page: the live tab is captured first,"
                .to_string(),
        );
        lines.push(
            "    then queried, so the query sees the document as the tab shows it now (login state,"
                .to_string(),
        );
        lines.push(
            "    SPA updates, eval mutations). A URL argument targets THAT url's stored page instead"
                .to_string(),
        );
        lines.push(
            "    (loaded independently when the store has nothing) — a url the tab does not show"
                .to_string(),
        );
        lines.push(
            "    cannot be captured."
                .to_string(),
        );
        lines.push(
            "  - Function names are case-insensitive (DOM_FIRST_TEXT = dom_first_text).".to_string(),
        );
        lines.push(
            "  - Use --format table for human-readable output (json, csv, or table).".to_string(),
        );
        lines.push(
            "  - Use --result-only to extract just the resultSet array, omitting wrapper metadata."
                .to_string(),
        );
        lines.push(
            "  - Use --sql @file.sql to avoid shell quoting issues on Windows.".to_string(),
        );
        lines.push(
            "  - Use --sql-stdin or --sql-base64 to avoid shell quoting issues with inline SQL."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        // Printed verbatim: wrapping a command mid-string breaks the quoted
        // X-SQL payload, and a help example exists to be pasted as one line.
        lines.push(
            "  browser4-cli htmlsnapshot query --sql \"SELECT DOM_FIRST_TEXT(DOM, 'h1') AS title FROM DOM_LOAD_AND_SELECT(@url, ':root')\""
                .to_string(),
        );
        lines.push("  browser4-cli htmlsnapshot query --sql @query.sql".to_string());
        lines.push("  browser4-cli htmlsnapshot query --sql-stdin < query.sql".to_string());
        lines.push("  browser4-cli htmlsnapshot query --sql-base64 \"$(base64 -w0 query.sql)\"        # bash / macOS".to_string());
        lines.push("  browser4-cli htmlsnapshot query --sql-base64 ([Convert]::ToBase64String([IO.File]::ReadAllBytes('query.sql')))   # PowerShell".to_string());
        lines.push("  browser4-cli htmlsnapshot query --sql @query.sql --result-only".to_string());
        lines.push("  browser4-cli htmlsnapshot query --sql @query.sql --format table".to_string());
    }

    if cmd.name == "htmlsnapshot-inspect" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - Inspects a FRESH snapshot of the current page (the tab is captured first), so it"
                .to_string(),
        );
        lines.push(
            "    already reflects what the tab shows right now."
                .to_string(),
        );
        lines.push(
            "  - Without a selector, auto-discovers repeating content patterns (product cards,"
                .to_string(),
        );
        lines.push(
            "    search results, article lists) across the entire page — it answers \"what repeats?\""
                .to_string(),
        );
        lines.push(
            "    For a page landmark outline (header/nav/main/aside/footer), use `htmlsnapshot summary`."
                .to_string(),
        );
        lines.push(
            "  - With a selector, analyzes matched elements and suggests child CSS selectors"
                .to_string(),
        );
        lines.push(
            "    for extracting text, attributes, or nested values."
                .to_string(),
        );
        lines.push(
            "  - --max controls how many of the matched elements to analyze (default: 20)."
                .to_string(),
        );
        lines.push(
            "  - --depth limits how many descendant levels to explore for selector suggestions"
                .to_string(),
        );
        lines.push(
            "    (default: 5). It deepens the \"Suggested selectors\" list only — the printed"
                .to_string(),
        );
        lines.push(
            "    \"Sample structure\" tree always shows direct children (one level). If the DOM"
                .to_string(),
        );
        lines.push(
            "    under the selector is shallower, the actual depth is used."
                .to_string(),
        );
        lines.push(
            "  - Selectors describe today's markup: a site redesign breaks them, so re-run"
                .to_string(),
        );
        lines.push(
            "    inspect instead of reusing an old selector; scenario docs are patterns, not recipes."
                .to_string(),
        );
        lines.push(
            "  - Suggested selectors are ranked by quality (★ = high, reliable for extraction)."
                .to_string(),
        );
        lines.push(
            "  - Use the output selectors with `htmlsnapshot get` to extract data."
                .to_string(),
        );
        lines.push(
            "  - Use --stdin or --selector-base64 to avoid shell quoting issues on Windows."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  # Auto-discover repeating patterns on the current page".to_string());
        lines.push("  browser4-cli htmlsnapshot inspect".to_string());
        lines.push("  # Analyze product cards and find selectors for titles, prices, images".to_string());
        lines.push("  browser4-cli htmlsnapshot inspect \".product_pod\" --max 5 --depth 3".to_string());
        lines.push("  # Inspect a sidebar or navigation for link selectors".to_string());
        lines.push("  browser4-cli htmlsnapshot inspect \".sidebar\" --max 10".to_string());
        lines.push("  # Read selector from file or stdin (avoids quoting issues on Windows)".to_string());
        lines.push("  browser4-cli htmlsnapshot inspect --stdin < selector.txt".to_string());
    }

    // `loop` gets its full page from the single block near the end of this
    // function: it used to have TWO blocks (this one plus the richer one with
    // Modes / Persistence & Control), so the page printed `Notes:` and
    // `Examples:` twice with overlapping content.

    if cmd.name == "wait" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - Six wait modes are supported, selected by which option or positional argument is provided:"
                .to_string(),
        );
        lines.push(
            "    • selector — wait for an element matching a CSS selector or snapshot ref (e.g. e1) to appear"
                .to_string(),
        );
        lines.push(
            "    • time — wait a fixed number of milliseconds (numeric target argument)"
                .to_string(),
        );
        lines.push(
            "    • text — wait until the given text appears anywhere in the page body"
                .to_string(),
        );
        lines.push(
            "    • url — wait until the page URL matches a glob pattern"
                .to_string(),
        );
        lines.push(
            "    • load — wait for a page-load state: domcontentloaded, load, or networkidle"
                .to_string(),
        );
        lines.push(wrap_text(
            "networkidle only settles the network — it does not mean late-rendered results exist. \
             Poll the result element instead: browser4-cli wait \"<result-selector>\".",
            "      ",
            6,
        ));
        lines.push(
            "    • fn — wait until a custom JavaScript expression returns true"
                .to_string(),
        );
        lines.push(
            "  - --timeout sets the maximum wait time in milliseconds (default: 30000)."
                .to_string(),
        );
        lines.push(wrap_text(
            "The target positional argument is interpreted as milliseconds when numeric, otherwise as a CSS selector or element ref.",
            "  - ",
            4,
        ));
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli wait e1".to_string());
        lines.push("  browser4-cli wait 2000".to_string());
        lines.push("  browser4-cli wait --text \"Success\"".to_string());
        lines.push("  browser4-cli wait --url \"**/dashboard\"".to_string());
        lines.push("  browser4-cli wait --load networkidle".to_string());
        lines.push("  browser4-cli wait --fn \"document.querySelector('.loaded') !== null\"".to_string());
        lines.push("  browser4-cli wait --text \"Ready\" --timeout 60000".to_string());
    }

    if cmd.name == "get" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - Extracts data from a page element in one of six modes: text, html, box, styles, property, or attr."
                .to_string(),
        );
        lines.push(
            "  - text — returns the visible inner text of the first matching element."
                .to_string(),
        );
        lines.push(
            "  - html — returns the inner HTML of the first matching element."
                .to_string(),
        );
        lines.push(
            "  - box — returns the bounding box {x, y, width, height} of the first matching element."
                .to_string(),
        );
        lines.push(
            "  - styles — returns all computed CSS styles as a key-value object."
                .to_string(),
        );
        lines.push(
            "  - property — returns a DOM property value (requires the name argument)."
                .to_string(),
        );
        lines.push(
            "  - attr — returns an HTML attribute value (requires the name argument)."
                .to_string(),
        );
        // This warning used to sit *after* the examples, where it read as
        // another example line (and `--examples` treated it as one).
        lines.push(
            "  - `<selector>` resolves against the LIVE page: snapshot refs (e5) always resolve;"
                .to_string(),
        );
        lines.push(
            "    CSS selectors are supported, but resolution can vary by mode and element type"
                .to_string(),
        );
        lines.push(
            "    (attr/property reads are the least reliable). A missing attribute/property reads"
                .to_string(),
        );
        lines.push(
            "    as null — re-run `snapshot` for fresh refs, or use `htmlsnapshot` +"
                .to_string(),
        );
        lines.push(
            "    `htmlsnapshot get` to extract from a fresh snapshot of the active page."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli get text \".price\"".to_string());
        lines.push("  browser4-cli get html e3".to_string());
        lines.push("  browser4-cli get box \"#header\"".to_string());
        lines.push("  browser4-cli get styles e9".to_string());
        lines.push("  browser4-cli get property \"input[name=email]\" value".to_string());
        lines.push("  browser4-cli get attr \"a.link\" href".to_string());
    }

    // Interaction core: click / fill / type / press / scroll / screenshot had a
    // usage line, an argument list and nothing else — no example, no note about
    // refs, dialogs or where the screenshot lands. These are the commands a
    // first-time user reaches for, so they carry the operational detail.
    if cmd.name == "click" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(wrap_text(
            "The target may be a snapshot ref (e5) or a CSS selector (#submit, button.primary). Refs are single-use: a click that changes the DOM invalidates them, so take a fresh snapshot before the next interaction — the automatic post-command snapshot does that for you.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "A native dialog raised by the click leaves the page blocked for the following command: pass --auto-dismiss-dialogs to accept it in the same step, or answer it afterwards with `dialog accept` / `dialog dismiss` / `dialog status`.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "--modifiers holds one modifier key during the click (Control, Shift, Alt, Meta). To hold a key across several commands, use `keydown` and `keyup` instead.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "--count <n> clicks the same element n times in one call (2 = double click, 3 = triple click for text selection), each press carrying an increasing clickCount. It combines with --button but not with --modifiers — a repeated click repeats one button press.",
            "  - ",
            4,
        ));
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli click e5".to_string());
        lines.push("  browser4-cli click \"#submit\"".to_string());
        lines.push("  browser4-cli click e12 --auto-dismiss-dialogs".to_string());
        lines.push("  browser4-cli click e7 --follow".to_string());
        lines.push("  browser4-cli click e3 --modifiers Control".to_string());
        lines.push("  browser4-cli click \"#note\" --count=3            # triple click".to_string());
    }

    if cmd.name == "mousemove" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(wrap_text(
            "The coordinates are CSS pixels relative to the top-left corner of the main frame's viewport — the browser's content area, not the desktop screen. This injects a page event: the OS cursor does not move, and `resize` changes the emulated viewport rather than the window.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "A coordinate outside the viewport is how a script expresses 'leave the page' (the page sees mouseleave); it cannot place the pointer over a taskbar or outside the browser window.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Box coordinates are a different space: `snapshot`/`htmlsnapshot` boxes are document-absolute, so they go stale as soon as the page scrolls. Pass them with --space document and the engine converts them at dispatch time (recommended); subtracting scrollY yourself is only correct if nothing scrolls in between.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "--steps / --duration control the movement itself: the step count and the total time to spread over it. Defaults let the driver derive a human-like curved path (distance-based steps, 8-16 ms each); an explicit pace turns that off.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "--allow-outside only silences the out-of-viewport hint (the note printed when the coordinate falls outside the visible viewport). The dispatch is identical either way.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "--no-snapshot skips the automatic post-command accessibility snapshot, which keeps a long sequence of pointer moves fast.",
            "  - ",
            4,
        ));
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli mousemove 100 200".to_string());
        lines.push("  browser4-cli mousemove 0 0                      # viewport top-left".to_string());
        lines.push("  browser4-cli mousemove 640 1200                 # below the viewport = leave the page".to_string());
        lines.push("  browser4-cli mousemove 120 2400 --space document  # document-absolute box".to_string());
        lines.push("  browser4-cli mousemove 10 10 --steps 3 --duration 60   # a quick flick".to_string());
        lines.push("  browser4-cli mousemove 5 5 --no-snapshot".to_string());
    }

    if cmd.name == "fill" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(wrap_text(
            "Accepts a snapshot ref (e5) or a CSS selector. The element must be editable (input, textarea, or a contenteditable node); dropdowns go through `select` instead.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "--submit presses Enter once the text is in place — that is how a search box is normally driven. A write the page drops entirely (read-only widget, re-render, wrong element) fails even without --verify; --verify also fails when the editor content does not match the text.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Replaces the existing content and works on framework-controlled inputs (React/Vue value trackers) and rich-text composers (Draft.js/ProseMirror/Lexical) — use it for a long post; `type` inserts at the caret and appends.",
            "  - ",
            4,
        ));
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli fill e3 \"ada@example.com\"".to_string());
        lines.push("  browser4-cli fill \"#search\" \"browser4\" --submit".to_string());
        lines.push("  browser4-cli fill e9 \"hello\" --verify".to_string());
    }

    if cmd.name == "type" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(wrap_text(
            "--method picks the insertion strategy: auto (default), chars (always per-character, closest to human typing), exec (always one bulk insert).",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "auto switches to a bulk insert for text longer than 150 characters or containing newlines. If a site ignores bulk-inserted text, force --method chars.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "--focus clicks the target first so the element is in an interactive state before the first keystroke.",
            "  - ",
            4,
        ));
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli type \"lorem ipsum\" e5".to_string());
        lines.push("  browser4-cli type \"lorem ipsum\" --focus \"#search\" --submit".to_string());
        lines.push("  browser4-cli type \"hello\" e9 --method chars".to_string());
    }

    if cmd.name == "press" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(wrap_text(
            "<key> is a key name (Enter, Tab, Escape, ArrowLeft, …) or a single character. Without a ref the press goes to whatever holds focus, so click or `focus` the target first.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "To hold a key across several commands (Shift+drag, Control+click), use `keydown` before and `keyup` after.",
            "  - ",
            4,
        ));
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli press Enter e5".to_string());
        lines.push("  browser4-cli press ArrowDown".to_string());
        lines.push("  browser4-cli press Escape --verify".to_string());
    }

    if cmd.name == "scroll" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(wrap_text(
            "<pixels> is relative to the current position, and the command prints the direction, the amount, and the resulting scroll position.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "down/up scroll the page; left/right scroll horizontally. To bring a specific element into view, use `scrollintoview <selector>` instead.",
            "  - ",
            4,
        ));
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli scroll down 800".to_string());
        lines.push("  browser4-cli scroll up 400".to_string());
        lines.push("  browser4-cli scroll right 1200".to_string());
    }

    if cmd.name == "screenshot" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(wrap_text(
            "Without -o the capture is written to the snapshot directory under a timestamped name, and the printed line reports the path. A bare file name also lands there; a name containing a path separator is resolved against the current directory.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "The extension selects the format: .png (default) or .jpg/.jpeg. --full-page captures the whole scrollable page; -v <n> captures one screen-height chunk around the current position.",
            "  - ",
            4,
        ));
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli screenshot".to_string());
        lines.push("  browser4-cli screenshot e12 -o card.png".to_string());
        lines.push("  browser4-cli screenshot --full-page -o page.jpg".to_string());
        lines.push("  browser4-cli screenshot -v 1".to_string());
    }

    if cmd.name == "select" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - <val> accepts the option's VALUE or its visible label, case-insensitively"
                .to_string(),
        );
        lines.push(
            "    (e.g. 'sg' or 'Singapore' for the same option)."
                .to_string(),
        );
        lines.push(
            "  - --verify re-checks the selection with the same value-or-label,"
                .to_string(),
        );
        lines.push(
            "    case-insensitive semantics. A genuine mismatch exits non-zero, so scripts"
                .to_string(),
        );
        lines.push("    can rely on --verify.".to_string());
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli select e1918 \"Singapore\" --verify   # by visible label".to_string());
        lines.push("  browser4-cli select e1918 sg --verify             # by option value".to_string());
    }

    if cmd.name == "extract" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - Uses AI to extract structured data from the current page based on a natural-language instruction."
                .to_string(),
        );
        lines.push(
            "  - Requires: an LLM API key configured on the Browser4 backend server (the CLI shell itself does not need the key)."
                .to_string(),
        );
        lines.push(wrap_text(
            "--schema accepts a JSON schema to constrain the extracted data.  Both standard JSON Schema ({\"type\":\"object\",\"properties\":{...}}) and the compact {fields:[{name,type,description,required}]} format are supported.  Use @file.json to avoid shell quoting issues.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Output is saved to a timestamped file by default. Use --stdout (or --raw) to print to stdout instead, or --filename to specify a custom path.",
            "  - ",
            4,
        ));
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli extract \"product name, price, ratings\"".to_string());
        lines.push(wrap_text(
            "browser4-cli extract \"all contact info\" --schema @schema.json",
            "  ",
            2,
        ));
        lines.push("  browser4-cli extract \"article titles and dates\" --stdout".to_string());
        lines.push("  browser4-cli extract \"page metadata\" --filename meta.json".to_string());
    }

    if cmd.name == "summarize" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - Uses AI to generate a natural-language summary of the current page content."
                .to_string(),
        );
        lines.push(
            "  - Requires: an LLM API key configured on the Browser4 backend server (the CLI shell itself does not need the key)."
                .to_string(),
        );
        lines.push(wrap_text(
            "An optional instruction tells the model what to focus on, e.g. 'summarize the product reviews' or 'give me the key takeaways'.",
            "  - ",
            4,
        ));
        lines.push(
            "  - --selector limits summarization to a specific CSS selector (e.g. '#main-content', '.article-body')."
                .to_string(),
        );
        lines.push(wrap_text(
            "Output is saved to a timestamped file by default. Use --stdout (or --raw) to print to stdout instead, or --filename to specify a custom path.",
            "  - ",
            4,
        ));
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli summarize".to_string());
        lines.push("  browser4-cli summarize \"key takeaways from this article\"".to_string());
        lines.push("  browser4-cli summarize \"summarize the product reviews\" --selector \"#reviews\"".to_string());
        lines.push("  browser4-cli summarize --stdout".to_string());
        lines.push("  browser4-cli summarize --filename summary.txt".to_string());
    }

    if cmd.name == "agent-run" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - Agent tasks are available only via the spaced `agent <subcommand>` form."
                .to_string(),
        );
        lines.push(
            "  - Session binding: the task runs in this CLI's CURRENT session — `-s <name>` when"
                .to_string(),
        );
        lines.push(
            "    given, otherwise the unnamed slot, including a browser attached with"
                .to_string(),
        );
        lines.push(
            "    `attach --extension`/`--cdp`. It never falls back to the backend's DEFAULT session."
                .to_string(),
        );
        lines.push(
            "    The `Task submitted:` line echoes that session id and connection, so a run cannot"
                .to_string(),
        );
        lines.push(
            "    silently land somewhere else. Use `goto`, not `open`: `open` deliberately starts a"
                .to_string(),
        );
        lines.push(
            "    new session when the current one is an attached/extension session."
                .to_string(),
        );
        lines.push(
            "  - Requires: an LLM API key configured on the Browser4 backend server (the CLI shell itself does not need the key)."
                .to_string(),
        );
        lines.push(
            "  - Task text is ONE argument: `agent run \"the whole task\"`. Extra positional"
                .to_string(),
        );
        lines.push(
            "    arguments are rejected (they are not appended to the task).".to_string(),
        );
        lines.push(
            "  - Task type: browser by default (never auto-detected). --coding marks a pure coding task (file/build work)."
                .to_string(),
        );
        lines.push(
            "  - --access <preset> narrows this task's coding tools: full (default), write (no shell),".to_string(),
        );
        lines.push(
            "    read-build (read + project build, no shell, no file mutation), read. Omitted, the".to_string(),
        );
        lines.push(
            "    backend-wide browser4.agent.access applies; the preset is reset when the task ends.".to_string(),
        );
        lines.push(
            "  - --unrestricted runs this task with YOUR own OS permissions: full preset, external"
                .to_string(),
        );
        lines.push(
            "    access, network, destructive commands, no protected rails, no OS sandbox, and the"
                .to_string(),
        );
        lines.push(
            "    shell's command allow-list is off too, so inline scripts and PowerShell cmdlets run"
                .to_string(),
        );
        lines.push(
            "    as written (shapes the checker cannot decompose are handed to the platform shell)."
                .to_string(),
        );
        lines.push(
            "    It removes the rails"
                .to_string(),
        );
        lines.push(
            "    as well as the scope, so it is opt-in per task, is audited (coding.access), and a"
                .to_string(),
        );
        lines.push(
            "    --resume of that task keeps it. With -i it applies to every task of the session."
                .to_string(),
        );
        lines.push(
            "    OS credential stores (~/.ssh, ~/.aws, ~/.gnupg, ~/.config/gcloud) stay refused, as"
                .to_string(),
        );
        lines.push(
            "    do the commands that would kill or rebuild this backend: 'my permissions' is not"
                .to_string(),
        );
        lines.push("    'my secrets', and a task must not destroy its own runtime.".to_string());
        lines.push(
            "  - Reads are wider than writes: Browser4's own folders (the data root, e.g. ~/.browser4".to_string(),
        );
        lines.push(
            "    with its logs, task data and tmp; the source checkout; any -Dbrowser4.agent.readPaths".to_string(),
        );
        lines.push(
            "    folder) are readable from every task but stay read-only. OS credential stores".to_string(),
        );
        lines.push(
            "    (~/.ssh, ~/.aws, ~/.gnupg, ~/.config/gcloud) stay refused; coding.permissions lists".to_string(),
        );
        lines.push("    the roots in effect.".to_string());
        lines.push(
            "  - A refused step is not a dead end: the agent calls coding.requestAccess(effect, target),".to_string(),
        );
        lines.push(
            "    which returns a pending requestId immediately and never blocks the task; allowed steps".to_string(),
        );
        lines.push(
            "    keep running. An operator approves it through POST api/agent/<taskId>/access/<requestId>/approve."
                .to_string(),
        );
        lines.push(
            "    denyTools, protected paths and the workspace boundary are never approved away."
                .to_string(),
        );
        lines.push(
            "  - Without a TTY nobody can answer an approval, so an unattended run starts from full".to_string(),
        );
        lines.push(
            "    (network on) instead of the server-wide preset; browser4.agent.access.unattended".to_string(),
        );
        lines.push(
            "    overrides that. A watched -i session on a TTY keeps browser4.agent.access.".to_string(),
        );
        lines.push(
            "  - --follow streams the task's steps (tool calls, model text, slow/failed tools)".to_string(),
        );
        lines.push("    and then the result; --ndjson makes every line JSON.".to_string());
        lines.push(
            "  - -i opens an interactive session: tasks one after another, and a line typed".to_string(),
        );
        lines.push(
            "    while a task runs steers it at the next model round (/help lists the commands)."
                .to_string(),
        );
        lines.push(
            "    The prompt says what the next line does: agent> a task, steer> steering,"
                .to_string(),
        );
        lines.push(
            "    steer[N]> N messages the agent has not seen yet, steer!> an access request waiting"
                .to_string(),
        );
        lines.push(
            "    for /approve (a pending request is announced as it appears, and /status reports"
                .to_string(),
        );
        lines.push(
            "    steps, elapsed time and the step in flight; /tasks lists the session's task ids)."
                .to_string(),
        );
        lines.push(
            "    agent run -i --continue resumes the session the last interactive run recorded"
                .to_string(),
        );
        lines.push(
            "    (the backend keeps its conversation for 12h by default; -s <id> is the explicit"
                .to_string(),
        );
        lines.push("    form, and the banner prints the id).".to_string());
        lines.push(
            "    On Windows the console keeps its own line editing (no persisted history, Tab".to_string(),
        );
        lines.push(
            "    completion or bracketed paste): everything else behaves the same.".to_string(),
        );
        lines.push(
            "    Inside the session, /add-dir <dir> grants the following tasks an extra folder and"
                .to_string(),
        );
        lines.push(
            "    /dirs [clear] lists or drops those grants; /coding, /quiet, /verbose, /intent,"
                .to_string(),
        );
        lines.push("    /tools and /noop-limit tune the other knobs live.".to_string());
        lines.push(
            "    The session banner prints a browser URL (…/agent.html?session=…) bound to the".to_string(),
        );
        lines.push(
            "    same session, where the same tasks can be submitted, watched, steered and stopped."
                .to_string(),
        );
        lines.push(
            "    A bare line while a task runs steers it at the next model round; /followup <text>".to_string(),
        );
        lines.push(
            "    instead delivers when the task would finish, so the same task continues with it."
                .to_string(),
        );
        lines.push(
            "    /rewind <task-id> continues this session's conversation from where that task began".to_string(),
        );
        lines.push("    (the abandoned branch is summarized); /rewind off cancels it.".to_string());
        lines.push(
            "  - A finished task's payload is rendered as sections (Summary / Key findings / Files".to_string(),
        );
        lines.push(
            "    written / Problems / Data) instead of one line of raw JSON; /result --json prints".to_string(),
        );
        lines.push(
            "    the envelope as pretty JSON and /result --full shows every entry. After each task".to_string(),
        );
        lines.push(
            "    the session predicts 2-3 next steps - the model's own nextSuggestions first, then".to_string(),
        );
        lines.push(
            "    what the payload left open - so type the number, or your own task.".to_string(),
        );
        lines.push(
            "  - Every task of a session inherits the ACTUAL conversation of the earlier ones".to_string(),
        );
        lines.push(
            "    (instructions, model messages, tool calls and results, your steering lines) as a".to_string(),
        );
        lines.push(
            "    `## Session context` block; over `browser4.agent.session.contextTokens` the model".to_string(),
        );
        lines.push(
            "    compacts it with a compression instruction that keeps the goal, corrections,".to_string(),
        );
        lines.push(
            "    files and open problems. It survives a backend restart, and an unnamed -i uses".to_string(),
        );
        lines.push(
            "    its own interactive-<hash> session, not the shared DEFAULT pool. /new is only".to_string(),
        );
        lines.push(
            "    for a deliberately fresh context. --ndjson stays machine-only and is unaffected.".to_string(),
        );
        lines.push(
            "  - -i, --follow and --wait end with the same line: `✔ Agent completed in 41.3s ·".to_string(),
        );
        lines.push(
            "    <id> · 3 round(s) · 39 tool(s) · 54.4k tokens · cache 80%` (a cost part is omitted"
                .to_string(),
        );
        lines.push(
            "    when the backend does not answer the stats call within 2s; `cache <pct>` appears"
                .to_string(),
        );
        lines.push(
            "    only when the provider reported prompt-cache details).".to_string(),
        );
        lines.push(
            "  - A run silent for 30s prints `⋯ still running · N step(s) · 30s since the last".to_string(),
        );
        lines.push(
            "    step`(at most every 30s). Terminal only: a pipe, --quiet, --json and --ndjson".to_string(),
        );
        lines.push(
            "    carry steps and nothing else.".to_string(),
        );
        lines.push(
            "  - `-i --json` keeps task_id / raw / stats describing the LAST task and adds".to_string(),
        );
        lines.push(
            "    `tasks[]` (taskId/status/isDone/elapsedMs/steps) for every task of the session."
                .to_string(),
        );
        lines.push(
            "  - `NO_COLOR` (any non-empty value) turns ANSI off even on a terminal.".to_string(),
        );
        lines.push(
            "  - In the session, /quiet [on|off] silences the human lines (like -q) and".to_string(),
        );
        lines.push(
            "    /verbose [on|off] adds round markers and fast successful tools.".to_string(),
        );
        lines.push(
            "  - In the session, /intent [on|off] shows the purpose the model states for each".to_string(),
        );
        lines.push(
            "    next step (off also stops asking for it, so the line costs no tokens), and".to_string(),
        );
        lines.push("    /tools [on|off] shows the tool call/result lines.".to_string());
        lines.push(
            "  - In the session, /stats reports the run's LLM rounds and requests, token usage"
                .to_string(),
        );
        lines.push(
            "    (prompt-cache reads/writes and the hit ratio included when the provider reports"
                .to_string(),
        );
        lines.push(
            "    them) and tool calls (served by the backend's run counters; /stats <task-id> for"
                .to_string(),
        );
        lines.push(
            "    another task).".to_string(),
        );
        lines.push(
            "  - In the session, /resume [--budget <n>] [task-id] continues an interrupted or"
                .to_string(),
        );
        lines.push(
            "    budget-aborted task with its workspace and files; after every task ends, -i"
                .to_string(),
        );
        lines.push(
            "    offers 2-3 numbered next TASKS predicted from what the run produced (type the".to_string(),
        );
        lines.push(
            "    number, or your own task).".to_string(),
        );
        lines.push(
            "  - A step the CLI cannot parse is skipped (one notice line) instead of ending the"
                .to_string(),
        );
        lines.push(
            "    live view; -i keeps following a task the backend still reports as running."
                .to_string(),
        );
        lines.push(
            "  - Workspace: every task runs in its own directory (<agent data>/workspace.<task-id>),"
                .to_string(),
        );
        lines.push(
            "    so files from an earlier run never appear in this run's result. --resume keeps the"
                .to_string(),
        );
        lines.push(
            "    interrupted task's workspace; --shared-workspace restores the old shared directory"
                .to_string(),
        );
        lines.push(
            "    (--fresh-workspace is now a no-op, kept for compatibility).".to_string(),
        );
        lines.push(
            "  - --token-budget <n> overrides agent.token.budget.total for THIS task only (0 ="
                .to_string(),
        );
        lines.push(
            "    unlimited). The budget counts CACHE-MISS tokens (uncached prompt + output):"
                .to_string(),
        );
        lines.push(
            "    prompt-cache reads cost ~10% of the input price and are free here, so a cached"
                .to_string(),
        );
        lines.push(
            "    loop no longer aborts a run that costs little. The configured default applies"
                .to_string(),
        );
        lines.push(
            "    again to the next task; `config set` is the process-wide knob.".to_string(),
        );
        lines.push(
            "  - --follow prints a `budget <charged> / <limit> (<pct>) · cache <read> (<pct>)`"
                .to_string(),
        );
        lines.push(
            "    line every 10 requests or 15s (the cache part only when the provider reports it),"
                .to_string(),
        );
        lines.push(
            "    a one-time warning at 80% of the budget, and an explicit abort line at 100%. A"
                .to_string(),
        );
        lines.push(
            "    budget abort is resumable: `-i` offers to continue with a doubled budget, and"
                .to_string(),
        );
        lines.push(
            "    `agent run --resume <id> --token-budget <n>` does the same from a script."
                .to_string(),
        );
        lines.push(
            "  - --add-dir <dir> grants this task's agent an extra folder besides its workspace:"
                .to_string(),
        );
        lines.push(
            "    readable, writable and usable as a shell working directory. Repeat the flag for"
                .to_string(),
        );
        lines.push(
            "    more folders; a relative path resolves against your shell directory and a leading"
                .to_string(),
        );
        lines.push(
            "    ~ is your home directory. The folder must already exist on the backend machine, OS"
                .to_string(),
        );
        lines.push(
            "    credential stores (~/.ssh, ~/.aws, ~/.gnupg, ~/.config/gcloud) stay refused, and the"
                .to_string(),
        );
        lines.push(
            "    grant lasts for this task only. The preset still decides what may be done there"
                .to_string(),
        );
        lines.push(
            "    (--access read keeps it read-only); coding.permissions lists the folders in effect."
                .to_string(),
        );
        lines.push(
            "  - --workspace <dir> runs this task IN PLACE in an existing directory instead of a"
                .to_string(),
        );
        lines.push(
            "    per-task workspace: the agent reads and writes there directly, nothing is copied in"
                .to_string(),
        );
        lines.push(
            "    or merged out, and Browser4 never creates, archives or sweeps the folder. A relative"
                .to_string(),
        );
        lines.push(
            "    path resolves against your shell directory and a leading ~ is your home directory."
                .to_string(),
        );
        lines.push(
            "    With --coding the run is still in place (no worktree, no merge), which is the point"
                .to_string(),
        );
        lines.push(
            "    for a non-git corpus; the backend's own coding checkout is refused there, because an"
                .to_string(),
        );
        lines.push(
            "    in-place run would bypass the isolated worktree and its verify-gated merge. Cannot"
                .to_string(),
        );
        lines.push(
            "    be combined with --resume or --shared-workspace. Distinct from the backend-wide"
                .to_string(),
        );
        lines.push(
            "    -Dbrowser4.agent.workspace=<checkout>, which names the checkout coding tasks mirror."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push(
            "  browser4-cli agent run \"Open browser4.io and summarize the hero section\""
                .to_string(),
        );
        lines.push(
            "  browser4-cli agent run \"Read pom.xml, fix the failing module build\" --coding"
                .to_string(),
        );
        lines.push(
            "  browser4-cli agent run \"Report the failing module\" --coding --access read-build"
                .to_string(),
        );
        lines.push(
            "  browser4-cli agent run \"Fix the failing test\" --coding --access read --follow"
                .to_string(),
        );
        lines.push(
            "  browser4-cli agent run \"Port the helpers from ../shared-libs\" --coding --add-dir ../shared-libs"
                .to_string(),
        );
        lines.push(
            "  browser4-cli agent run \"Summarize every file here\" --workspace D:/corpus".to_string(),
        );
        lines.push(
            "  browser4-cli agent run \"Collect the top 5 products\" --follow".to_string(),
        );
        lines.push(
            "  browser4-cli agent run -i \"Summarize this page\"".to_string(),
        );
        lines.push(
            "  browser4-cli agent run \"Collect the top 5 products\" --follow --ndjson | jq -c ."
                .to_string(),
        );
    }

    if cmd.name == "agent-status" {
        lines.push("Notes:".to_string());
        lines.push("  - Accepts the task ID returned by `agent run`.".to_string());
        lines.push(
            "  - A task parked on the operator is still `running`. The command reads both"
                .to_string(),
        );
        lines.push(
            "    channels (the `pendingQuestion` in the status envelope and the pending"
                .to_string(),
        );
        lines.push(
            "    approvals behind `/api/agent/{id}/access`) and prints one `waiting for you`"
                .to_string(),
        );
        lines.push(
            "    line with the commands that unblock it; an idle run prints none."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli agent status agent-task-1".to_string());
    }

    if cmd.name == "agent-answer" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - Answers the question `agent status` reports as `pendingQuestion`."
                .to_string(),
        );
        lines.push(
            "  - Pass `--question-id` (the `questionId` from the status): a late answer is then"
                .to_string(),
        );
        lines.push(
            "    refused instead of landing on whatever the agent asks next."
                .to_string(),
        );
        lines.push(
            "  - The answer is plain text and grants no capability; a run waiting for one is not"
                .to_string(),
        );
        lines.push(
            "    failed when nobody answers — it reports `not answered: timeout` and continues."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push(
            "  browser4-cli agent answer agent-task-1 --question-id q-7f3c9a Shanghai"
                .to_string(),
        );
    }

    if cmd.name == "agent-supervise" {
        lines.push("Notes:".to_string());
        lines.push("  - Accepts the task ID returned by `agent run`.".to_string());
        lines.push(
            "  - One read-only view of the run: counters next to the file mutations (is it converging?),"
                .to_string(),
        );
        lines.push(
            "    the finish gate / coding.verify verdicts, repair rounds, pending approvals, and the"
                .to_string(),
        );
        lines.push(
            "    cursor window of the step log. `agent status` answers \"is it alive\", `agent result`"
                .to_string(),
        );
        lines.push("    answers \"what did it produce\"; this answers \"will it be judged done\".".to_string());
        lines.push(
            "  - Works on a running and a finished task, and keeps working when the run log expired:"
                .to_string(),
        );
        lines.push(
            "    the failure evidence travels on the status envelope, so it survives a restart."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli agent supervise agent-task-1".to_string());
        lines.push("  browser4-cli agent supervise agent-task-1 --json".to_string());
    }

    if cmd.name == "agent-trace" {
        lines.push("Notes:".to_string());
        lines.push("  - Accepts the task ID returned by `agent run`.".to_string());
        lines.push(
            "  - The step log (`agent events`) is the live summary; the trace is the audit trail the"
                .to_string(),
        );
        lines.push(
            "    run wrote: the exact prompt per round, every tool's complete arguments and output,"
                .to_string(),
        );
        lines.push("    provider usage per request, and the page timeline.".to_string());
        lines.push(
            "  - Without --file it lists the artifacts (name, size, last write). With --file it pages"
                .to_string(),
        );
        lines.push(
            "    one artifact by line: --offset continues where a page stopped, --limit sizes it"
                .to_string(),
        );
        lines.push("    (default 200).".to_string());
        lines.push(
            "  - Credentials are redacted when the trace is written and again when it is read, so a"
                .to_string(),
        );
        lines.push(
            "    password typed into a form never appears in the output. A missing trace means tracing"
                .to_string(),
        );
        lines.push(
            "    was off for that run or the retention policy (browser4.agent.trace.retentionDays)"
                .to_string(),
        );
        lines.push("    already removed it.".to_string());
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli agent trace agent-task-1".to_string());
        lines.push("  browser4-cli agent trace agent-task-1 --file cli-tool-trace.jsonl".to_string());
        lines.push(
            "  browser4-cli agent trace agent-task-1 --file cli-tool-trace.jsonl --offset 200"
                .to_string(),
        );
        lines.push("  browser4-cli agent trace agent-task-1 --json".to_string());
    }
    if cmd.name == "agent-result" {
        lines.push("Notes:".to_string());
        lines.push("  - Accepts the task ID returned by `agent run`.".to_string());
        lines.push(
            "  - Human output renders the completion report as sections (Summary / Key findings /"
                .to_string(),
        );
        lines.push(
            "    Files written / Problems / Data); --json prints the raw command_result envelope."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli agent result agent-task-1".to_string());
    }

    if cmd.name == "agent-list" {
        lines.push("Notes:".to_string());
        lines.push("  - Lists all tracked agent tasks and their status.".to_string());
        lines.push("  - Tasks are ordered by submission time (latest first).".to_string());
        lines.push("  - Use `--limit N` to show at most N tasks and `--offset N` to skip the first N.".to_string());
        lines.push("  - Use `--clear` to remove all tracked agent tasks from the list.".to_string());
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli agent list".to_string());
        lines.push("  browser4-cli agent list --limit 20".to_string());
        lines.push("  browser4-cli agent list --clear".to_string());
    }


    if cmd.name == "session-info" {
        lines.push("Notes:".to_string());
        lines.push("  - Read-only probe: it reports whether the active session already has a browser.".to_string());
        lines.push("  - It never creates or launches a browser.".to_string());
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli session info".to_string());
    }

    if cmd.name == "agent-channels" {
        lines.push("Notes:".to_string());
        lines.push("  - Read-only aggregate of `browser.channel.selected` steps across tracked tasks.".to_string());
        lines.push("  - Groups by action and target, with login verdicts and measured durations.".to_string());
        lines.push("  - Reads the persisted step shards; it needs no bound browser and launches none.".to_string());
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli agent channels".to_string());
    }


    if cmd.name == "attach" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - Attach to an already-running browser via CDP (Chrome DevTools Protocol) endpoint or channel name."
                .to_string(),
        );
        lines.push(
            "  - --cdp accepts a CDP endpoint URL (e.g. http://localhost:9222) or a browser channel name."
                .to_string(),
        );
        lines.push(
            "    Supported channels: chrome, chrome-beta, chrome-dev, chrome-canary,"
                .to_string(),
        );
        lines.push(
            "                        msedge, msedge-beta, msedge-dev, msedge-canary,"
                .to_string(),
        );
        lines.push(
            "                        brave, brave-beta, ego-lite"
                .to_string(),
        );
        lines.push(
            "  - A channel name is resolved from the browser's DevToolsActivePort file, its"
                .to_string(),
        );
        lines.push(
            "    --remote-debugging-port and its listening ports; the first endpoint that can host a page wins."
                .to_string(),
        );
        lines.push(wrap_text(
            "- ego-lite (Citro Labs) is CDP-only: it reports the same /json/version product as Chrome and writes no DevToolsActivePort file, so it is resolved from its own processes — start it with ego --remote-debugging-port=<port>, then run `attach --cdp ego-lite` (its normal profile works; --extension ego-lite is refused).",
            "  ",
            4,
        ));
        lines.push(wrap_text(
            "- A DevToolsActivePort file survives the browser that wrote it: a stale copy whose port no longer answers is dropped, not treated as a running debug target.",
            "  ",
            4,
        ));
        lines.push(
            "  - A browser-level WebSocket URL (ws://host:port/devtools/browser/<uuid>) is driven over that"
                .to_string(),
        );
        lines.push(
            "    socket — this is what Chrome's chrome://inspect/#remote-debugging toggle publishes."
                .to_string(),
        );
        lines.push(wrap_text(
            "  - --cdp-format browser|page|auto overrides how a WebSocket --cdp value is classified when its path does not look like Chrome's. A hosted provider hands out a browser-level socket under its own route (wss://provider/browser-run?token=...); by path it is read as a page-level socket and reduced to its host:port, so the attach times out. --cdp-format browser drives that URL verbatim, path and query preserved (the backend receives cdpFormat=browser).",
            "  ",
            4,
        ));
        lines.push(wrap_text(
            "- For chrome://inspect/#remote-debugging mode, attach --extension is the supported path; a channel name reaches it only while the published port is live.",
            "  ",
            4,
        ));
        lines.push(
            "  - --endpoint accepts a remote Browser4 server URL (e.g. http://browser4-server:18182) for distributed setups."
                .to_string(),
        );
        lines.push(wrap_text(
            "  - One transport per invocation: --cdp, --extension and --endpoint cannot be combined. A channel name passed with --endpoint only resolves on THIS machine, so a non-loopback --endpoint is refused (pass the CDP URL reachable from that server instead). `--endpoint` alone switches the CLI to the server and clears any attach markers from the previous slot.",
            "  ",
            4,
        ));
        lines.push(
            "  - When attaching, the current session slot is associated with the external browser."
                .to_string(),
        );
        lines.push(
            "  - --extension connects via the Browser4 Chrome Extension (browser must have the extension installed)."
                .to_string(),
        );
        lines.push(
            "    Supported channels: chrome, chrome-beta, chrome-dev, chrome-canary,"
                .to_string(),
        );
        lines.push(
            "                        msedge, msedge-beta, msedge-dev, msedge-canary (chrome is the default)."
                .to_string(),
        );
        lines.push(wrap_text(
            "  - The extension connect page is opened ONLY in the requested channel's browser (never the other family, never the OS default handler); if that browser cannot be launched the URL is printed for a manual open. The browser that actually answers is read from the extension WebSocket handshake: a different family fails the attach, disconnects the session and drops its local record instead of silently driving the wrong browser.",
            "  ",
            4,
        ));
        lines.push(
            "    Note: Navigating to chrome:// internal pages (chrome://version, chrome://settings, etc.)"
                .to_string(),
        );
        lines.push(
            "    may disconnect the extension. Re-attach with `attach --extension` if this occurs."
                .to_string(),
        );
        lines.push(wrap_text(
            "  - Outcome: the endpoint is verified before the session is bound — `/json/version` must answer and `/json` (or `Target.getTargets` on a browser-level WebSocket) must list at least one page target. Unreachable, page-less and non-CDP endpoints fail loudly with a non-zero exit and a dedicated, non-retryable code: ENDPOINT_UNREACHABLE, ENDPOINT_NOT_CDP (something answered but is not a DevTools endpoint, e.g. HTTP 404 on /json/version) or ENDPOINT_NO_PAGE_TARGETS.",
            "  ",
            4,
        ));
        lines.push(wrap_text(
            "  - A browser on another machine: pass it by IP (`--cdp http://<ip>:9222`), and the session is driven over the browser-level WebSocket `/json/version` advertises — the transport that carries that host. A HOSTNAME is refused by DevTools itself (its DNS-rebinding protection answers a name Host header with HTTP 500, reported as such), and a remote endpoint that advertises no `webSocketDebuggerUrl` is refused with ENDPOINT_NOT_CDP instead of being driven through the server's own loopback.",
            "  ",
            4,
        ));
        lines.push(wrap_text(
            "  - Zero-page endpoint: `--create-tab` opens exactly one blank tab in a reachable `--cdp` endpoint that advertises no page target, then attaches (the response reports `createdTab: true`). It is opt-in because it changes a browser Browser4 does not own; without it the attach is refused with ENDPOINT_NO_PAGE_TARGETS. `--extension` already opens its own session tab, so the flag is rejected there.",
            "  ",
            4,
        ));
        lines.push(wrap_text(
            "  - After binding, the browser's product is re-read and compared with the probe: if the debugging port changed hands (another instance grabbed it) the attach fails naming both products and every observed page target, instead of silently driving a different browser.",
            "  ",
            4,
        ));
        lines.push(wrap_text(
            "  - Channel identity is enforced: `attach --cdp msedge` fails when the resolved endpoint reports a Chrome-family browser, and `attach --extension msedge` fails when Chrome answers the extension relay. Both undo the session (disconnect + forget the local record) and name the browsers they saw — Chrome and Edge share the conventional port 9222, so a family check is the only thing that catches it.",
            "  ",
            4,
        ));
        lines.push(wrap_text(
            "  - Multi-instance hazard: `--cdp <channel>` resolves the first attachable candidate, which may be a browser other than the one you just opened — pin the instance with `--cdp http://localhost:<port>`. Attaching to a browser a live session already drives is allowed and reported: the warning names the owning session and the response carries `ownedBySessionId`.",
            "  ",
            4,
        ));
        lines.push(wrap_text(
            "  - One unnamed session at a time: if the unnamed slot already drives a browser, attach refuses (for --cdp, --endpoint and --extension alike) and asks for `-s <name>`. For --cdp it also refuses when that endpoint is already attached under a named session, and names the session(s) with the exact `-s <name> attach --cdp <endpoint>` command — re-attaching that name also recovers a tab lost to ENDPOINT_NO_PAGE_TARGETS. Use `-s <name>` to attach a second browser under its own session name; closing one name never tears down another.",
            "  ",
            4,
        ));
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli attach --cdp http://localhost:9222".to_string());
        lines.push("  browser4-cli attach --cdp chrome".to_string());
        lines.push("  browser4-cli attach --cdp msedge".to_string());
        lines.push("  browser4-cli attach --cdp ego-lite    # ego lite started with --remote-debugging-port".to_string());
        lines.push("  browser4-cli attach --extension".to_string());
        lines.push("  browser4-cli attach --extension chrome-canary".to_string());
        lines.push("  browser4-cli attach --extension msedge".to_string());
        lines.push("  browser4-cli attach --endpoint http://browser4-server:18182".to_string());
        lines.push("  browser4-cli attach --endpoint http://remote:18182 --cdp http://browser-host:9222".to_string());
        lines.push(String::new());
        lines.push("  # A named session attaches a second browser without touching the unnamed slot".to_string());
        lines.push("  browser4-cli -s research attach --cdp chrome".to_string());
        lines.push(String::new());
        lines.push("  # Failure example — a reachable endpoint with no page target".to_string());
        lines.push("  #   Error: [ENDPOINT_NO_PAGE_TARGETS] attach_browser failed: ... has no page target".to_string());
        lines.push("  #   Fix: open a tab in that browser, or let Browser4 open one:".to_string());
        lines.push("  browser4-cli attach --cdp http://localhost:9222 --create-tab".to_string());
        lines.push(String::new());
        lines.push("  # A hosted provider's browser-level socket (no /devtools/browser path)".to_string());
        lines.push("  browser4-cli attach --cdp 'wss://provider/browser-run?token=...' --cdp-format browser".to_string());
    }

    if cmd.name == "open" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - `open` reconnects to the saved session for the current slot when the backend still reports it as active."
                .to_string(),
        );
        lines.push(
            "    The command shows \"Using existing session\", the current page URL, and the number of open tabs when reconnecting."
                .to_string(),
        );
        lines.push(
            "  - If the saved session is missing or stale, `open` creates a new browser session."
                .to_string(),
        );
        lines.push(wrap_text(
            "When reconnecting, `--headless`/`--headed`/`--display-mode` are ignored (the display mode is set when the session is created); a warning is printed on stderr.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "`--display-mode GUI|HEADLESS|SUPERVISED` is the backend's own display capability (the same one `swarm create --display-mode` sets). It carries the display choice by itself, so do not combine it with `--headed`/`--headless`.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "`--channel chrome|brave|ego-lite|cloakbrowser` picks which browser the backend launches and manages: Chrome (the default), an installed Brave Browser, ego lite, or CloakBrowser (a stealth Chromium you install yourself — its binary is proprietary and is never downloaded by Browser4). Like the display mode, the channel is fixed when the session is created — reconnecting ignores it; use `close` or `--fresh` to switch. When Brave, ego lite, or CloakBrowser are not in their standard locations, point the backend at the binary with the `brave.path`, `ego.path`, or `cloakbrowser.path` system property respectively (CloakBrowser is also discovered under `~/.cloakbrowser/chromium-*`).",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "`--max-open-tabs <n>` caps how many tabs the session's browser context may keep open; `--interact-level` and `--profile-mode` tune the rest of the session.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "`--expect-url <glob>` (opt-in) warns on stderr when the page the launch landed on does not match the glob (`*` = any run, `?` = one character, case-insensitive). It never fails the command. Without it, `open` still prints a hint on stderr when a managed launch is redirected to a login/onboarding page — a managed session uses an isolated profile, so it has no cookie for the site; use `attach --list` then `attach --cdp <port>` to drive your already-logged-in browser instead.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Use `--fresh` to close the current session and start a new one instead of reconnecting, so tabs, cookies, and location state from a prior run are not inherited.",
            "  - ",
            4,
        ));
        lines.push(
            "  - `open` without a URL reconnects or creates a session at about:blank without navigating."
                .to_string(),
        );
        lines.push(
            "  - Use `-s <name>` to create a named session that can be targeted by subsequent commands."
                .to_string(),
        );
        lines.push(
            "    `-s` / `--session` is a GLOBAL flag, so it goes BEFORE the command: `browser4-cli -s job-42 open <url>`."
                .to_string(),
        );
        lines.push(
            "    Written after the command (`open <url> -s job-42`) it is rejected as a positional argument."
                .to_string(),
        );
        lines.push(wrap_text(
            "Window verification: after a fresh `open --headed` (not a reconnect) the CLI asks the backend for the session's window state and prints a warning on stderr only when the verdict is HIDDEN — the reason and its source (CDP window, process command line or the requested display mode) are included. The verdict is also in the --json envelope as window_visibility / window_verified / window_source / window_reason, so --quiet never hides it. UNKNOWN is not a failure: it means the probe could not tell (e.g. no window system), and nothing is printed.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "A named session whose `close` discarded its profile is announced when it is opened again: the browser starts with a fresh profile. Move state with `state save` before closing and `state load` after reopening.",
            "  - ",
            4,
        ));
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli open https://browser4.io                      # headless (default)".to_string());
        lines.push("  browser4-cli open --headed https://browser4.io              # visible browser window".to_string());
        lines.push("  browser4-cli open --headless https://browser4.io            # explicit headless".to_string());
        lines.push("  browser4-cli open --display-mode GUI https://browser4.io    # same axis, backend spelling".to_string());
        lines.push("  browser4-cli open --channel ego-lite https://browser4.io    # launch ego lite instead of Chrome".to_string());
        lines.push("  browser4-cli open --channel brave https://browser4.io      # launch Brave Browser instead of Chrome".to_string());
        lines.push("  browser4-cli open --channel cloakbrowser https://browser4.io   # launch a user-installed CloakBrowser".to_string());
        lines.push("  browser4-cli open --max-open-tabs 4 https://browser4.io    # cap the tab count".to_string());
        lines.push("  browser4-cli open --expect-url \"https://x.com/home\" https://x.com/home   # warn on a redirect".to_string());
        lines.push("  browser4-cli open --fresh --headless https://browser4.io    # new session, not a reconnect".to_string());
        lines.push("  browser4-cli -s job-42 open https://browser4.io            # named session (global flag first)".to_string());
    }

    if cmd.name == "install" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - Downloads the self-contained Browser4 runtime bundle for the current OS/architecture."
                .to_string(),
        );
        lines.push(
            "  - The bundle contains all dependency jars, a minimal `jlink`-built JRE, and platform launcher scripts."
                .to_string(),
        );
        lines.push(
            "  - Probes configured download mirrors in order and uses the first reachable one."
                .to_string(),
        );
        lines.push(
            "  - When no --tag is given the latest release is resolved automatically.".to_string(),
        );
        lines.push(
            "  - When the requested version is already installed, the download is skipped."
                .to_string(),
        );
        lines.push(
            "  - Use --force to re-download even when the requested version is already installed."
                .to_string(),
        );
        lines.push(
            "  - Also unpacks the bundled AI-agent skill files into the versioned install"
                .to_string(),
        );
        lines.push(
            "    directory (<install_dir>/skills) and into ~/.agents/skills for AI agents;"
                .to_string(),
        );
        lines.push(
            "    files that are already up to date are skipped."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli install".to_string());
        lines.push("  browser4-cli install --tag v4.9.3".to_string());
        lines.push("  browser4-cli install --tag 4.9.3 --force".to_string());
    }

    if cmd.name == "upgrade" {
        lines.push("Notes:".to_string());
        lines.push(wrap_text(
            "Like `install`, but also upgrades the browser4-cli binary itself, and skips the download when the requested version is already installed.",
            "  - ",
            4,
        ));
        lines.push(
            "  - When the requested version is already installed, the download is skipped."
                .to_string(),
        );
        lines.push(
            "  - After upgrading, restart the server: browser4-cli stop && browser4-cli open <url>"
                .to_string(),
        );
        lines.push(
            "  - Supports the same mirror selection and proxy configuration as `install`."
                .to_string(),
        );
        lines.push(
            "  - Also unpacks/refreshes the bundled skill files into the versioned install"
                .to_string(),
        );
        lines.push(
            "    directory and into ~/.agents/skills for AI agents, so the on-disk skills"
                .to_string(),
        );
        lines.push(
            "    match the upgraded CLI binary."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli upgrade".to_string());
        lines.push("  browser4-cli upgrade --tag v4.11.0".to_string());
        lines.push("  browser4-cli upgrade --force".to_string());
    }

    if cmd.name == "uninstall" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - Attempts to remove browser4-cli from npm global packages and cargo installs."
                .to_string(),
        );
        lines.push(
            "  - Removes the Browser4 runtime data and runtime cache directories.".to_string(),
        );
        lines.push(
            "  - Prompts for confirmation before removing data directories unless --yes is passed."
                .to_string(),
        );
        lines.push(
            "  - Pass --dry-run to preview what would be removed without making changes."
                .to_string(),
        );
        lines.push("  - Does not require a running server.".to_string());
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli uninstall".to_string());
        lines.push("  browser4-cli uninstall -y".to_string());
        lines.push("  browser4-cli uninstall --dry-run".to_string());
    }

    if cmd.name == "discover" {
        lines.push("Notes:".to_string());
        lines.push(wrap_text(
            "The output has four sections. The first two (CDP browsers, browser-family inventory) are pure client-side probes — no backend is required and they return in under two seconds. The third section (managed sessions) hits the backend; it is bounded to 3 seconds by default (override with BROWSER4_CLI_DISCOVER_SESSIONS_TIMEOUT_SECS, 1-30) and prints a one-line skip message when the backend is down or too slow, and the command never starts or restarts a backend for it. The fourth section (two-dimension recommendation) picks paths by effective tier (resource creation × authorization) rather than by which browser is listed first, so it can tell you when attach --extension would be hijacking the user's daily browser for zero benefit.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Use the three sections as a decision table. Each CDP browser reports PROFILE, an AUTH tier and the SESSION(s) already bound to its port: PROFILE says whether the endpoint runs the user's default profile (default profile) or a dedicated automation profile (dedicated (custom)); AUTH is '🟢 ok' for a dedicated automation resource, '🟡 risky' or '🟡 unknown' when it is the user's browser or unmeasured; SESSION names the CLI session(s) already bound to that port, to re-attach rather than create a second session for the same browser. For a task that needs no login, an AUTH='🟢 ok' row is the one to reuse; a '🟡' row takes over the user's daily browser for a page that did not need it. For a task that needs logins, the recommendation prints every place the login might already live (dedicated CDP browser, warm managed session, state file, the user's daily browser) and only suggests attach --extension when no other source exists.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "--no-recommend skips section 4 entirely when the caller already has a policy in place — e.g. when you wrap discover inside a larger agent framework that enforces its own rules about which resources to touch.",
            "  - ",
            4,
        ));
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli discover".to_string());
        lines.push("  browser4-cli discover --no-recommend".to_string());
        lines.push(
            "  browser4-cli discover  # then pick the 🟢 or lowest 🟡 path from the recommendation"
                .to_string(),
        );
    }

    if cmd.name == "auth-check" {
        lines.push("Notes:".to_string());
        lines.push(wrap_text(
            "Read-only login-state probe for the session's ALREADY-BOUND browser. L0 reads the open page (a visible password form / login-wall URL is absent; a logout affordance is verified); L1 reads cookie metadata for the target host; L2 (opt-in, --probe-url) sends one same-origin read-only GET. It never navigates, reloads, clicks, submits a form, or prints a cookie value.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Verdict: verified | absent | unknown, with confidence high/medium/low and the levels actually run. L0/L1 cap at medium; unknown is not 'logged out'. L2 is only enabled by --probe-url (or --level l2 with one) and can reach high.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "A session with no bound browser answers unknown / no-browser-bound without launching one; select a channel (or probe an existing session with -s) first.",
            "  - ",
            4,
        ));
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli auth check --url https://example.com/account".to_string());
        lines.push("  browser4-cli auth check --url https://example.com/account --level l0".to_string());
        lines.push("  browser4-cli auth check --url https://example.com/account --probe-url /api/me".to_string());
        lines.push("  browser4-cli -s work auth check --url https://example.com/account --refresh".to_string());
    }

    if cmd.name == "list" {
        lines.push("Notes:".to_string());        lines.push(
            "  - Status shows whether the backend currently reports the saved session as Active, Stale, or Unknown."
                .to_string(),
        );
        lines.push(wrap_text(
            "Display shows the display mode fixed when the session was created: Headed, Headless, Supervised, or Attached (a user-owned browser); '-' means neither the backend nor local state recorded it.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Next open shows whether `browser4-cli open <url>` will Reuse the saved session or Refresh it (a new session is created only when a URL is provided).",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "URL shows each session's current page URL as reported by the backend. '-' means the backend is unreachable or the saved record is stale; '?' means the session is live but its page URL could not be read (a one-line legend is printed on stderr in that case). It is capped to 48 characters in the plain table.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Use --verbose to remove the width caps on the URL and Session ID columns. The Session ID cap is 40 characters; current UUIDs are 36 characters and already fit, so for IDs the flag is effectively a no-op today, but it always reveals the full untruncated URL.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Use --all to add a Workspace column and include the sessions persisted by every other workspace on this machine — in development mode each checkout keeps its own state namespace. The workspace you are running in is marked with '*'. Sessions of other workspaces are read from their local state only: this backend cannot verify them, so their Status reads Unknown, URL is '-', and Next open is Refresh. With --json, each row carries workspace and workspace_current when --all is given.",
            "  - ",
            4,
        ));
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli list".to_string());
        lines.push("  browser4-cli list --verbose".to_string());
        lines.push("  browser4-cli list --all".to_string());
    }

    if cmd.name == "goto" {
        lines.push("Notes:".to_string());
        lines.push(wrap_text(
            "Reuses the current active session when possible and auto-opens a fresh one when the saved session is missing or stale.",
            "  - ",
            4,
        ));
        lines.push(
            "  - If the backend had been stopped, `goto` starts or reconnects through the current slot before navigating."
                .to_string(),
        );
        lines.push(wrap_text(
            "Navigation returns once the page stops changing (two matching DOM samples), capped by `browser.navigation.settle.ms` (default 1000; env `BROWSER4_NAVIGATION_SETTLE_MS`; 0 disables). A lazy-loading SPA may still render after it — follow with `wait \"<css>\"`.",
            "  - ",
            4,
        ));
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli goto https://browser4.io".to_string());
        lines.push("  browser4-cli -s mysession goto https://browser4.io".to_string());
    }

    if cmd.name == "swarm-create" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - Creates a swarm scrape session using the fixed session ID `SWARM` and stores it in the current CLI slot."
                .to_string(),
        );
        lines.push(
            "  - `--profile-mode` defaults to `SEQUENTIAL` and only supports `SEQUENTIAL` or `TEMPORARY`."
                .to_string(),
        );
        lines.push(
            "  - Use `--clear-stale` to automatically clear stale tasks from prior sessions before creating the new session."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli swarm create".to_string());
        lines.push(
            "  browser4-cli swarm create --profile-mode TEMPORARY --max-open-tabs 12 --max-browser-contexts 3 --display-mode HEADLESS"
                .to_string(),
        );
        lines.push(
            "  browser4-cli swarm create --clear-stale"
                .to_string(),
        );
    }

    if cmd.name == "swarm-submit" {
        lines.push("Notes:".to_string());
        lines.push(wrap_text(
            "Accepts a direct URL, a `--seed-file`, or both, and submits each entry as a scrape job through the scrape submit API.",
            "  - ",
            4,
        ));
        lines.push(
            "  - Seed files are plain text with one URL per line; blank lines and lines beginning with `#` are ignored."
                .to_string(),
        );
        lines.push(
            "  - URLs plus load options are forwarded as a raw payload string to `SwarmController.submit(payload)`."
                .to_string(),
        );
        lines.push(
            "  - When `--sql` is provided, the CLI sends a structured JSON body to `SwarmController.query(query)`"
                .to_string(),
        );
        lines.push("    instead of a raw string to `SwarmController.submit(payload)`.".to_string());
        lines.push(
            "  - `--sql` accepts inline X-SQL or a file path prefixed with `@` (e.g. `--sql @query.sql`)."
                .to_string(),
        );
        lines.push(
            "  - Use `@url` in the X-SQL as a placeholder for the target page URL.".to_string(),
        );
        lines.push(
            "  - Pass `--wait` to block until all submitted jobs complete instead of returning immediately."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push(
            "  browser4-cli swarm submit https://example.com/direct --seed-file ./swarm-seeds.txt --deadline 2026-03-30T00:00:00Z --expires 1d --refresh"
                .to_string(),
        );
        lines.push(String::new());
        lines.push("  # Submit with an inline X-SQL query:".to_string());
        lines.push(
            r#"  browser4-cli swarm submit "https://www.amazon.com/dp/B08PP5MSVB" --sql "SELECT DOM_BASE_URI(DOM) AS url, DOM_FIRST_TEXT(DOM, '#productTitle') AS title FROM DOM_LOAD_AND_SELECT(@url, 'body')""#
                .to_string(),
        );
        lines.push(String::new());
        lines.push("  # Submit with a query file:".to_string());
        lines.push(
            r##"  browser4-cli swarm submit "https://www.amazon.com/dp/B08PP5MSVB" --sql @query.sql"##
                .to_string(),
        );
    }

    if cmd.name == "swarm-query" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - Submits an X-SQL query against a loaded webpage and returns structured data."
                .to_string(),
        );
        lines.push(
            "  - `--sql` is required. Accepts inline X-SQL or a file path prefixed with `@` (e.g. `--sql @query.sql`)."
                .to_string(),
        );
        lines.push(
            "  - Use `@url` in the X-SQL as a placeholder for the target page URL.".to_string(),
        );
        lines.push(
            "  - The CLI sends a structured JSON body to `SwarmController.query(query)`."
                .to_string(),
        );
        lines.push(
            "  - Accepts a direct URL, a `--seed-file`, or both, and runs the same query against each."
                .to_string(),
        );
        lines.push(
            "  - Seed files are plain text with one URL per line; blank lines and lines beginning with `#` are ignored."
                .to_string(),
        );
        lines.push(wrap_text(
            "`--seed-file` takes a direct file path (no `@` prefix); only `--sql` uses `@` to disambiguate inline X-SQL from file paths.",
            "  - ",
            4,
        ));
        lines.push(
            "  - Pass `--wait` to block until all submitted jobs complete instead of returning immediately."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  # Inline X-SQL:".to_string());
        lines.push(
            r#"  browser4-cli swarm query "https://www.amazon.com/dp/B08PP5MSVB" --sql "SELECT DOM_BASE_URI(DOM) AS url, DOM_FIRST_TEXT(DOM, '#productTitle') AS title FROM DOM_LOAD_AND_SELECT(@url, 'body')""#
                .to_string(),
        );
        lines.push(String::new());
        lines.push("  # From a query file:".to_string());
        lines.push(
            r##"  browser4-cli swarm query "https://www.amazon.com/dp/B08PP5MSVB" --sql @query.sql"##
                .to_string(),
        );
        lines.push(String::new());
        lines.push("  # With seed file:".to_string());
        lines.push(
            "  browser4-cli swarm query --sql @query.sql --seed-file ./swarm-seeds.txt --refresh"
                .to_string(),
        );
    }

    if cmd.name == "swarm-status" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - Reads the scrape job status from `SwarmController.getStatus(id)` and prints the returned JSON payload."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli swarm status <task-id>".to_string());
    }

    if cmd.name == "swarm-result" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - Reads the scrape job result from `SwarmController.getResult(id)` and prints the returned payload."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli swarm result <task-id>".to_string());
    }

    if cmd.name == "swarm-list" {
        lines.push("Notes:".to_string());
        lines.push("  - Lists all tracked swarm tasks and their current status.".to_string());
        lines.push("  - Tasks are ordered by submission time (latest first).".to_string());
        lines.push("  - Use `--limit N` to show at most N tasks and `--offset N` to skip the first N.".to_string());
        lines.push("  - Use `--clear` to remove all tracked swarm tasks from the list.".to_string());
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli swarm list".to_string());
        lines.push("  browser4-cli swarm list --limit 20".to_string());
        lines.push("  browser4-cli swarm list --limit 20 --offset 20".to_string());
        lines.push("  browser4-cli swarm list --clear".to_string());
    }

    if cmd.name == "swarm-close" {
        lines.push("Notes:".to_string());
        lines.push("  - Closes the active swarm session and releases browser resources.".to_string());
        lines.push("  - Pending (queued/processing) tasks are aborted and marked as failed (closed),".to_string());
        lines.push("    so they don't stay \"queued\" forever and leak across sessions.".to_string());
        lines.push("  - Equivalent to `close` when a swarm session is active.".to_string());
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli swarm close".to_string());
    }

    if cmd.name == "crawl-status" {
        lines.push("Notes:".to_string());
        lines.push("  - Accepts the task ID returned by `crawl`.".to_string());
        lines.push(
            "  - --json wraps the task record in an envelope (the record is the stable key"
                .to_string(),
        );
        lines.push("    \"record\"); the human summary then moves to stderr.".to_string());
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli crawl status <task-id>".to_string());
        lines.push("  browser4-cli crawl status <task-id> --json".to_string());
    }

    if cmd.name == "crawl-result" {
        lines.push("Notes:".to_string());
        lines.push("  - Accepts the task ID returned by `crawl`.".to_string());
        lines.push("  - Only returns results for completed tasks.".to_string());
        lines.push(
            "  - --verbose also prints each page (on stderr) with its provenance: rows a resumed"
                .to_string(),
        );
        lines.push(
            "    run restored from a checkpoint were not fetched again by that run."
                .to_string(),
        );
        lines.push(
            "  - --json wraps the task record in an envelope (the record is the stable key"
                .to_string(),
        );
        lines.push("    \"record\"); the human summary then moves to stderr.".to_string());
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli crawl result <task-id>".to_string());
        lines.push("  browser4-cli crawl result <task-id> --verbose".to_string());
        lines.push("  browser4-cli crawl result <task-id> --json".to_string());
    }

    if cmd.name == "crawl-cancel" {
        lines.push("Notes:".to_string());
        lines.push("  - Accepts the task ID returned by `crawl`.".to_string());
        lines.push("  - Only cancels tasks that are still running or queued.".to_string());
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli crawl cancel <task-id>".to_string());
    }

    if cmd.name == "crawl-clear" {
        lines.push("Notes:".to_string());
        lines.push("  - Removes all completed, failed, or cancelled crawl tasks from the task store.".to_string());
        lines.push("  - Running tasks are not affected.".to_string());
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli crawl clear".to_string());
    }

    if cmd.name == "crawl-list" {
        lines.push("Notes:".to_string());
        lines.push("  - Lists all tracked crawl tasks and their current status.".to_string());
        lines.push("  - Tasks are ordered by submission time (latest first).".to_string());
        lines.push("  - Use `--limit N` to show at most N tasks and `--offset N` to skip the first N.".to_string());
        lines.push("  - Use `--clear` to remove all tracked crawl tasks from the list.".to_string());
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli crawl list".to_string());
        lines.push("  browser4-cli crawl list --limit 20".to_string());
        lines.push("  browser4-cli crawl list --clear".to_string());
    }

    if cmd.name == "crawl-resume" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - Continues a crawl whose worker died with the backend process — the status"
                .to_string(),
        );
        lines.push(
            "    `Interrupted`. Such a task is terminal (nothing advances it on its own) but"
                .to_string(),
        );
        lines.push(
            "    resumable: `crawl status <task-id>` reports `resumable` and what is left."
                .to_string(),
        );
        lines.push(
            "  - The task keeps its ID: a resume is the same task continuing, not a new one."
                .to_string(),
        );
        lines.push(
            "  - URLs the earlier run already fetched are restored from the checkpoint and are"
                .to_string(),
        );
        lines.push(
            "    NOT requested again; the URLs that were in flight and the discovered frontier"
                .to_string(),
        );
        lines.push(
            "    are re-submitted, and pages already fetched are marked `restoredFromCheckpoint`."
                .to_string(),
        );
        lines.push(
            "  - --retry-failed also re-submits the URLs that failed terminally before, instead"
                .to_string(),
        );
        lines.push(
            "    of keeping them failed (default: they stay failed)."
                .to_string(),
        );
        lines.push(
            "  - --force (-f) attempts a resume even when the task's record says it completed"
                .to_string(),
        );
        lines.push(
            "    successfully. URLs that already have a row are still skipped, so it stays a no-op"
                .to_string(),
        );
        lines.push(
            "    when nothing is left to fetch; without it such a task reports `resumed: false`."
                .to_string(),
        );
        lines.push(
            "  - Combine --force with --retry-failed to fetch the URLs the task lost: a completed"
                .to_string(),
        );
        lines.push(
            "    crawl keeps its checkpoint for exactly that."
                .to_string(),
        );
        lines.push(
            "  - --background (-bg) starts the resumed run and returns immediately; without it"
                .to_string(),
        );
        lines.push(
            "    the CLI polls the task until it reaches a terminal status."
                .to_string(),
        );
        lines.push(
            "  - A task still owned by a live worker is refused with HTTP 409: two workers on"
                .to_string(),
        );
        lines.push(
            "    one checkpoint would fetch everything twice."
                .to_string(),
        );
        lines.push(
            "  - `crawl clear --all` discards resumable state; plain `crawl clear` keeps the"
                .to_string(),
        );
        lines.push(
            "    checkpoint of a task that still has work left, so it stays resumable."
                .to_string(),
        );
        lines.push(
            "  - Automatic resume when the backend starts is OFF by default (`crawl.autoResume`),"
                .to_string(),
        );
        lines.push(
            "    so resuming is always an explicit request."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli crawl resume <task-id>".to_string());
        lines.push("  browser4-cli crawl resume <task-id> --retry-failed".to_string());
        // `--background` is the canonical spelling (short form `-bg`). The
        // reference docs used to show `--bg`, which is now accepted too: a
        // two-dash key resolves through the short-option map for
        // multi-character shorts (see `args::double_dash_short_alias`).
        lines.push("  browser4-cli crawl resume <task-id> --background".to_string());
        lines.push("  browser4-cli crawl resume <task-id> --force --retry-failed".to_string());
    }

    if cmd.name == "crawl" {
        lines.push("Modes:".to_string());
        lines.push(
            "  Link discovery (depth >= 1): start from a seed URL, follow links up to N levels."
                .to_string(),
        );
        lines.push(
            "  Bulk fetch (depth 0): load each URL from --seed-file directly, no link discovery."
                .to_string(),
        );
        lines.push(
            "  X-SQL extraction (--sql): run a query against each crawled page and format results."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(
            "  - Provide a positional URL or --seed-file (or both) — at least one is required."
                .to_string(),
        );
        lines.push(
            "  - Every seed must be an absolute URL (https://example.com/page or file:///path/page.html)."
                .to_string(),
        );
        lines.push(
            "    A value the crawl"
                .to_string(),
        );
        lines.push(
            "    could never fetch ('formats', 'example.com', 'htps://exmple.com') is refused before"
                .to_string(),
        );
        lines.push(
            "    the crawl is submitted — naming the seed, and the seed file line it came from."
                .to_string(),
        );
        lines.push(
            "  - --depth (-d) controls how many levels of links to follow (default: 1). Use 0 to skip link discovery."
                .to_string(),
        );
        lines.push(
            "  - --out-link-selector (-ol) specifies a CSS selector to extract links. Required for link discovery;"
                .to_string(),
        );
        lines.push(
            "    without it, only seed URLs are processed regardless of depth."
                .to_string(),
        );
        lines.push(
            "  - --out-link-pattern (-olp) filters extracted links with a regex (default: .+). It is"
                .to_string(),
        );
        lines.push(
            "    matched anywhere in the link URL (a substring, no implicit anchors); an invalid regex"
                .to_string(),
        );
        lines.push(
            "    filters nothing rather than failing the crawl."
                .to_string(),
        );
        for line in GIT_BASH_CRAWL_NOTE {
            lines.push((*line).to_string());
        }
        lines.push(
            "  - --top-links (-tl) limits the number of links extracted per page (default: 20)."
                .to_string(),
        );
        lines.push(
            "  - --sql accepts inline X-SQL, a file path with @ prefix (e.g. --sql @query.sql), or stdin via --sql-stdin."
                .to_string(),
        );
        lines.push(
            "  - --format controls output: 'table' (default, aligned columns), 'csv', or 'json'."
                .to_string(),
        );
        lines.push(
            "  - --output (-o) writes results to a file instead of stdout."
                .to_string(),
        );
        lines.push(
            "  - Boolean flags --refresh, --parse, --ignore-url-query, --no-norm, --readonly control fetch behavior."
                .to_string(),
        );
        lines.push(
            "  - --args (-a) passes additional LoadOptions through as a raw string (e.g. -a \"-nMaxRetry 5\")."
                .to_string(),
        );
        lines.push(
            "  - --expires sets cache expiration (e.g. 1d, 1h, 30m; a bare number is seconds). It only"
                .to_string(),
        );
        lines.push(
            "    takes effect with --readonly: a fetching crawl always fetches every page fresh."
                .to_string(),
        );
        lines.push(
            "  - --page-load-timeout caps one page load (a bare number is seconds, same as --timeout)."
                .to_string(),
        );
        lines.push(
            "  - --priority sets queue priority (lower = higher priority)."
                .to_string(),
        );
        lines.push(
            "  - --parallel sets how many units (one browser tab each) are collected at the same time"
                .to_string(),
        );
        lines.push(
            "    (default: 4; 1 = strictly sequential). Each unit needs its own tab, so the browser"
                .to_string(),
        );
        lines.push(
            "    driver pool is the hard ceiling. The completion report shows the budget used and the"
                .to_string(),
        );
        lines.push(
            "    peak number of units that actually overlapped."
                .to_string(),
        );
        lines.push(
            "  - --depth N (N >= 1) only performs link discovery when --out-link-selector (-ol) is"
                .to_string(),
        );
        lines.push(
            "    given; without it only the seed URLs are processed, whatever the depth."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli crawl https://example.com".to_string());
        // Slash-free pattern: the leading-'/' spelling is mangled by MSYS before
        // the CLI sees it, so the documented command must run on Git Bash too.
        lines.push("  browser4-cli crawl https://example.com -d 2 -ol \"a.product\" -olp \"product/\"".to_string());
        lines.push("  browser4-cli crawl https://example.com --depth 3 --refresh -ol \"a[href]\"".to_string());
        lines.push("  browser4-cli crawl --seed-file urls.txt --depth 0 --refresh".to_string());
        lines.push("  browser4-cli crawl --seed-file urls.txt --depth 0 --parallel 8 --refresh".to_string());
        lines.push("  browser4-cli crawl --seed-file urls.txt --depth 0 --parallel 1 --refresh".to_string());
        lines.push("  browser4-cli crawl https://example.com --depth 1 --timeout 30m".to_string());
        // `-a` takes a raw LoadOptions string, which always starts with '-':
        // quote it (the equals form --args="-nMaxRetry 5" also works).
        lines.push("  browser4-cli crawl --seed-file urls.txt --depth 0 -a \"-nMaxRetry 5 -lazyFlush\"".to_string());
        // @file paths must be quoted on PowerShell, where an unquoted @ token
        // is parsed as the splatting operator (see SKILL.md quoting warning).
        lines.push("  browser4-cli crawl --seed-file urls.txt --sql \"@extract.sql\" --format csv -o results.csv".to_string());
        lines.push("  browser4-cli crawl --seed-file urls.txt --sql-stdin --format table < query.sql".to_string());
    }

    if cmd.name == "htmlsnapshot" {
        lines.push("Subcommands:".to_string());
        lines.push(format_with_gap(
            "  htmlsnapshot get <field> [selector] [name] [--page N] [--page-size N] [--all]",
            "Extract elements from a FRESH snapshot of the active page (the tab is captured first): text, textcontent, html, outerhtml, attr",
            50,
        ));
        lines.push(format_with_gap(
            "  htmlsnapshot get all <field> [selector] [name] [--offset N] [--limit N] [--page N] [--page-size N] [--all]",
            "Extract ALL matching elements from that fresh snapshot (querySelectorAll semantics)",
            50,
        ));
        lines.push(format_with_gap(
            "  htmlsnapshot query [url]",
            "Run X-SQL over a fresh snapshot of the active page, or an explicit URL's stored page. Use --format table for human-readable output.",
            50,
        ));
        lines.push(format_with_gap(
            "  htmlsnapshot export",
            "Export that fresh snapshot's HTML to a local file",
            50,
        ));
        lines.push(format_with_gap(
            "  htmlsnapshot summary [--algorithm <id>]",
            "Summarize: produce a compressed Web Page Summary Index (WPSI) from that fresh snapshot. --algorithm selects an installed summary algorithm.",
            50,
        ));
        lines.push(format_with_gap(
            "  htmlsnapshot algorithms",
            "List summary algorithms available to 'htmlsnapshot summary' (built-in wpsi plus plugin-contributed ids) — no page required",
            50,
        ));
        lines.push(format_with_gap(
            "  htmlsnapshot grep [OPTIONS] <pattern>",
            "Search that fresh snapshot's HTML with regex patterns and grep-style output. Use | for alternation or -e for multiple patterns.",
            50,
        ));
        lines.push(format_with_gap(
            "  htmlsnapshot inspect [selector] [--max N] [--depth D]",
            "Analyze a fresh snapshot of the active page's DOM and discover CSS selectors for recurring patterns",
            50,
        ));
        lines.push(format_with_gap(
            "  htmlsnapshot readability [url]",
            "Extract the main article with a Readability-style heuristic (no LLM) — the active page, or that URL's stored copy",
            50,
        ));
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(wrap_text(
            "The base `htmlsnapshot` command captures a static HTML snapshot, stores it in Browser4's page storage, and returns enriched metadata (URL, title, timestamps, image/link counts, interactive elements with tag/class/id/aria/bounding-box). It serializes the document the active tab is showing — without navigating — and overwrites the stored copy of the tab's normalized URL. Every other command captures the active page the same way first, then operates on that snapshot, so a read already sees the live document (form submissions, SPA updates, `eval` mutations, login state) with no capture of its own. A command aimed at another URL (`readability <url>`, `query <url>`) reads that URL's own stored copy instead and never files the tab's document under it.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Extract elements by CSS selector with `htmlsnapshot get <field> [selector]` — it captures the tab first and reads that fresh snapshot, so changes that exist only in the tab need no separate capture.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "The `get` subcommand supports five fields: `text` (the element's whitespace-normalized inner text), `textcontent` (the raw textContent — original whitespace and newlines kept; neither of the two is a rendered-text read, so CSS overflow does not clip them), `html` (the element's INNER markup), `outerhtml` (the element ITSELF, wrapper tag and classes included — the field to use when a task asks for \"the HTML of the container\"), and `attr` (attribute value). Neither text field can recover text that the page itself truncated in its HTML source (e.g. a clipped link label) — use `attr` (often the `title` attribute) or open the detail page for that.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Argument order: `get <field:text|textcontent|html|outerhtml|attr> <css-selector> [attribute-name]`.  When using `attr`, the third argument is the attribute name (e.g. `href`, `src`, `class`).",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Tip: `htmlsnapshot get attr \"div\" class` → extracts the class attribute from the first matching div.  Use `get all attr \"img\" src` for every image's src. Attribute values are returned RAW (href/src are often relative); add `--absolute` to resolve them against the page URL, e.g. `get all attr \"a[href]\" href --absolute`.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Each `get all` call runs independently against the whole document. To extract correlated fields (e.g. title + price + URL per product), use `htmlsnapshot query` with X-SQL's `DOM_LOAD_AND_SELECT` — it scopes each row to a parent container so fields stay aligned.",
            "  - ",
            4,
        ));
        lines.push(
            "  - Element references (`e5`, `backend:15`) are NOT supported by `htmlsnapshot get` — use CSS selectors only."
                .to_string(),
        );
        lines.push(wrap_text(
            "Unlike top-level `get` (accessibility tree), `htmlsnapshot get` uses CSS selectors on a fresh snapshot of the active page. For live page queries (AXTree-based), use `get text <ref>`. For CSS extraction, no capture step is needed.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "X-SQL queries via `htmlsnapshot query --sql` use `@url` as a placeholder for the target page URL (unquoted — SQLTemplate handles escaping). The query captures the active page first and then serves that fresh snapshot, so it sees the page as the tab shows it now (login state, SPA updates, eval mutations).",
            "  - ",
            4,
        ));
        lines.push(
            "  - `htmlsnapshot query --sql` also supports reading from a file with `--sql @file.sql`."
                .to_string(),
        );
        lines.push(
            "  - Use `--sql-stdin` to pipe X-SQL queries directly from stdin, avoiding shell quoting issues on Windows."
                .to_string(),
        );
        lines.push(
            "  - Use `--sql-base64` to decode the `--sql` value (or stdin input) as base64 before execution."
                .to_string(),
        );
        lines.push(wrap_text(
            "Use `--result-only` to extract and print only the `resultSet` array from the response JSON, omitting wrapper metadata.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Export a fresh snapshot of the active page's HTML to a local file with `htmlsnapshot export --file <path>`. Add `--clean` to strip scripts, styles, and non-standard attributes. The export captures the tab first, so it is already the page as it is right now. The file is an ANNOTATED serialization, not View-Source: every element carries a vi=\"x y w h\" visual box (plus tv0/tv1 text-node rects) and <head> gains synthetic <link rel=\"normalizedURI\">/<link rel=\"href\"> elements that are absent from the live DOM. --clean keeps both, so filter those link elements when you need a pristine head.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Generate a compressed page summary (WPSI) from a fresh snapshot of the active page with `htmlsnapshot summary`. The summary identifies page type, structure, key content nodes, repeated lists, tables, and stats — far smaller than the HTML for large, boilerplate-heavy pages, though on dense listing pages (many repeated items, each with a link and bounding box) it can approach the HTML size. The summarization algorithm is pluggable: the built-in default is `wpsi`, and installed plugins can contribute additional algorithm ids. Run `htmlsnapshot algorithms` to list them and pass `--algorithm <id>` to choose one; output from non-wpsi algorithms is printed verbatim.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Search a fresh snapshot of the active page's HTML with regex patterns using `htmlsnapshot grep <pattern>`. It searches the CAPTURED HTML text — an annotated serialization (vi=\"…\" boxes, synthetic <link rel=\"normalizedURI\">/<link rel=\"href\"> head elements), not the page's View-Source — so a pattern can match tool-generated markup as well. Supports standard grep flags: -e (repeatable), -i, -n (GNU grep compatibility — line numbers are printed by default, so -n is a no-op), -A, -B, -C, -v, -c, -o, -l, -F, -w, --no-line-number. Use --selector to scope to the first matching CSS element (querySelector), or --selector-all to search across ALL matching elements (querySelectorAll) with element-index annotations. Regex dialect is Rust regex: | is alternation (an escaped \\| is also accepted and converted), and ^/$ anchor the start/end of a line, so write a literal dollar as [$] (e.g. '[$][0-9]+') — it survives every shell layer; add -F to match plain text.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Analyze a fresh snapshot of the active page's DOM and discover CSS selectors for recurring patterns with `htmlsnapshot inspect [selector]`. When the selector matches multiple elements (e.g. `.product-card`), it compares child structures across matches and suggests selectors ranked by recurrence. Use --max to control sample size and --depth to limit descendant traversal. For detail pages (single product, article) where no repeating patterns exist, inspect falls back to showing the page's top-level container structure — use `htmlsnapshot get` and `htmlsnapshot summary` to extract individual fields.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Output from `get html` and `grep` is paginated by default (2000 lines per page). `get all …` (any field) and the `text` / `textcontent` fields are not paginated (they print in full). Use --page N for subsequent pages, --page-size N to change the page size, or --all to disable pagination and show all content. Pagination is automatically skipped in --json and --quiet modes.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Every read accepts --expires <dur> (also -expires, default 0s) — the same meaning as the load option: how old the stored snapshot of the active page may be before the read takes a new one. `--expires 0s` never reuses a stored copy, so the read captures the page the tab shows right now; a positive value (e.g. `--expires 1d`) serves the stored snapshot while it is younger than that and leaves the tab untouched, which is how you work on the PREVIOUS snapshot version. When the store has nothing, or its copy is older than the window, the read captures the live page as usual. Prefer --expires 0s over the older -refresh spelling: it says what it means and never implies the page is re-fetched.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "A read of a URL the tab does not show (`readability <url>`, `query <url>`) is not governed by --expires: that target is already read from the store, or loaded read-only when the store has nothing, and is never captured.",
            "  - ",
            4,
        ));
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  # Capture a HTML snapshot and display metadata".to_string());
        lines.push("  browser4-cli htmlsnapshot".to_string());
        lines.push(String::new());
        lines.push("  # Get the text content of the whole page (:root)".to_string());
        lines.push("  browser4-cli htmlsnapshot get text".to_string());
        lines.push(String::new());
        lines.push("  # Get the HTML of a specific element by CSS selector".to_string());
        lines.push("  browser4-cli htmlsnapshot get html \"#main-content\"".to_string());
        lines.push(String::new());
        lines.push("  # Get an attribute value (requires attribute name)".to_string());
        lines.push("  browser4-cli htmlsnapshot get attr \"a.product-link\" href".to_string());
        lines.push(String::new());
        lines.push("  # Get all matching elements by CSS selector (returns a JSON array)".to_string());
        lines.push("  browser4-cli htmlsnapshot get all text \"h2 a\"".to_string());
        lines.push(String::new());
        lines.push("  # Correlated multi-field extraction: title, price, and link per product".to_string());
        // Verbatim (see the note in `htmlsnapshot-query`): wrapping it breaks
        // the quoted SQL the example is meant to be pasted as.
        lines.push(
            "  browser4-cli htmlsnapshot query --sql \"SELECT DOM_FIRST_TEXT(DOM, '.title') AS title, DOM_FIRST_TEXT(DOM, '.price') AS price, DOM_FIRST_HREF(DOM, 'a') AS link FROM DOM_LOAD_AND_SELECT(@url, '.product')\""
                .to_string(),
        );
        lines.push(String::new());
        lines.push("  # Get all matching elements with element-level pagination".to_string());
        lines.push("  browser4-cli htmlsnapshot get all text \".result\" --limit 5 --offset 10".to_string());
        lines.push(String::new());
        lines.push("  # Get HTML with line-level pagination (default 2000 lines, page 2)".to_string());
        lines.push("  browser4-cli htmlsnapshot get html \"body\" --page 2".to_string());
        lines.push(String::new());
        lines.push("  # Get all text with custom page size".to_string());
        lines.push("  browser4-cli htmlsnapshot get all text \"p\" --page-size 200".to_string());
        lines.push(String::new());
        lines.push("  # Get full HTML (disable pagination)".to_string());
        lines.push("  browser4-cli htmlsnapshot get html --all".to_string());
        lines.push(String::new());
        lines.push("  # Read the snapshot already in the store instead of the live page".to_string());
        lines.push("  browser4-cli htmlsnapshot get text \"h1\" --expires 1d      # stored copy if younger than 1 day".to_string());
        lines.push("  browser4-cli htmlsnapshot query --sql @query.sql --expires 30m".to_string());
        lines.push(String::new());
        lines.push("  # Run an X-SQL query against the current page URL".to_string());
        lines.push(
            "  browser4-cli htmlsnapshot query --sql \"SELECT DOM_FIRST_TEXT(DOM, 'h1') AS title FROM DOM_LOAD_AND_SELECT(@url, ':root')\""
                .to_string(),
        );
        lines.push(String::new());
        lines.push("  # Run an X-SQL query from a file".to_string());
        lines.push("  browser4-cli htmlsnapshot query --sql @query.sql".to_string());
        lines.push(String::new());
        lines.push("  # Pipe an X-SQL query from stdin (avoids shell quoting issues)".to_string());
        lines.push("  browser4-cli htmlsnapshot query --sql-stdin < query.sql".to_string());
        lines.push(String::new());
        lines.push("  # Decode a base64-encoded X-SQL query (avoids shell quoting issues)".to_string());
        lines.push("  # bash / macOS:".to_string());
        lines.push("  browser4-cli htmlsnapshot query --sql-base64 \"$(base64 -w0 query.sql)\"".to_string());
        lines.push("  # PowerShell:".to_string());
        lines.push("  browser4-cli htmlsnapshot query --sql-base64 ([Convert]::ToBase64String([IO.File]::ReadAllBytes('query.sql')))".to_string());
        lines.push(String::new());
        lines.push("  # Return only the resultSet array, omitting wrapper metadata".to_string());
        lines.push("  browser4-cli htmlsnapshot query --sql @query.sql --result-only".to_string());
        lines.push(String::new());
        lines.push("  # Export the active page's fresh snapshot to a file (add --clean for LLM consumption)".to_string());
        lines.push("  browser4-cli htmlsnapshot export --file snapshot.html".to_string());
        lines.push("  browser4-cli htmlsnapshot export --file clean.html --clean".to_string());
        lines.push(String::new());
        lines.push("  # Generate a compressed page summary from the active page's fresh snapshot".to_string());
        lines.push("  browser4-cli htmlsnapshot summary".to_string());
        lines.push(String::new());
        lines.push("  # List installed summary algorithms (built-in wpsi plus plugins)".to_string());
        lines.push("  browser4-cli htmlsnapshot algorithms".to_string());
        lines.push(String::new());
        lines.push("  # Generate the summary with a plugin-contributed algorithm".to_string());
        lines.push("  browser4-cli htmlsnapshot summary --algorithm my-algorithm".to_string());
        lines.push(String::new());
        lines.push("  # Search for 'error' case-insensitively".to_string());
        lines.push("  browser4-cli htmlsnapshot grep -i error".to_string());
        lines.push(String::new());
        lines.push("  # Match any of multiple words with alternation (| is alternation in Rust regex)".to_string());
        lines.push("  browser4-cli htmlsnapshot grep -i \"price|rating|stars\"".to_string());
        lines.push(String::new());
        lines.push("  # Same search using -e repeatable flags (avoids shell escaping)".to_string());
        lines.push("  browser4-cli htmlsnapshot grep -i -e price -e rating -e stars".to_string());
        lines.push(String::new());
        lines.push("  # Literal string match with 2 lines of context".to_string());
        lines.push("  browser4-cli htmlsnapshot grep -F -C 2 \"404 Not Found\"".to_string());
        lines.push(String::new());
        lines.push("  # Search only within <main> element (first match)".to_string());
        lines.push("  browser4-cli htmlsnapshot grep --selector main \"Submit\"".to_string());
        lines.push(String::new());
        lines.push("  # Search across all .product_pod elements (querySelectorAll)".to_string());
        lines.push("  browser4-cli htmlsnapshot grep --selector-all \".product_pod\" \"price_color\"".to_string());
        lines.push(String::new());
        lines.push("  # Search with pagination (page 2, custom page size)".to_string());
        lines.push("  browser4-cli htmlsnapshot grep -i error --page 2 --page-size 200".to_string());
        lines.push(String::new());
        lines.push("  # Search and show all matches (disable pagination)".to_string());
        lines.push("  browser4-cli htmlsnapshot grep --all \"TODOs\"".to_string());
        lines.push(String::new());
        lines.push("  # Discover CSS selectors for recurring product cards".to_string());
        lines.push("  browser4-cli htmlsnapshot inspect \".product_pod\"".to_string());
        lines.push(String::new());
        lines.push("  # Inspect with deeper analysis and larger sample".to_string());
        lines.push("  browser4-cli htmlsnapshot inspect \".s-result-item\" --depth 6 --max 20".to_string());
        lines.push(String::new());
        lines.push("  # Read selector from file (avoids shell escaping on Windows)".to_string());
        lines.push("  browser4-cli htmlsnapshot inspect @selector.txt".to_string());
        lines.push(String::new());
        lines.push("  # Pipe selector via stdin (avoids shell quoting issues)".to_string());
        lines.push("  echo '[data-component-type=\"s-search-result\"]' | browser4-cli htmlsnapshot inspect --stdin".to_string());
        lines.push(String::new());
        lines.push("  # Base64-encoded selector (avoids Windows shell escaping)".to_string());
        lines.push("  browser4-cli htmlsnapshot inspect --selector-base64 W2RhdGEtY29tcG9uZW50LXR5cGU9InMtc2VhcmNoLXJlc3VsdCJd".to_string());
    }

    if cmd.name == "htmlsnapshot-get" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(wrap_text(
            "The active tab is captured first, so the read sees the page as it is now (form results, SPA updates, `eval` mutations). --expires 30s serves the snapshot already in the store instead, while it is younger than the window, and leaves the tab untouched.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "field=text collapses whitespace, textcontent keeps it raw, html returns the inner markup, outerhtml the element itself, and attr needs the attribute name as the third argument. Add --absolute to resolve href/src against the page URL — attribute values are otherwise returned exactly as the page holds them (often relative).",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "One call returns the first match. Use `htmlsnapshot get all` for every match, and `htmlsnapshot query` when several fields must stay aligned row by row.",
            "  - ",
            4,
        ));
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli htmlsnapshot get text \"h1\"".to_string());
        lines.push("  browser4-cli htmlsnapshot get attr \"a.buy\" href --absolute".to_string());
        lines.push("  browser4-cli htmlsnapshot get text \"body\" --expires 30s".to_string());
    }

    if cmd.name == "htmlsnapshot-get-all" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(wrap_text(
            "querySelectorAll semantics: every match is returned, paginated with --offset (0-based) and --limit. Each call is an independent capture unless --expires is given.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Fields behave exactly as in `htmlsnapshot get`. Rows are not correlated with each other — for title + price + link per product, use `htmlsnapshot query` with X-SQL's DOM_LOAD_AND_SELECT so the columns stay aligned.",
            "  - ",
            4,
        ));
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli htmlsnapshot get all text \".price\"".to_string());
        lines.push("  browser4-cli htmlsnapshot get all attr \"img\" src --absolute --limit 50".to_string());
        lines.push("  browser4-cli htmlsnapshot get all text \"li.item\" --offset 20 --limit 20".to_string());
    }

    if cmd.name == "snapshot" {
        lines.push("Subcommands:".to_string());
        lines.push(format_with_gap(
            "  snapshot grep [OPTIONS] <pattern>",
            "Search snapshot YAML content with regex patterns and grep-style output. Use | for alternation (e.g. 'price|rating|stars') or -e for multiple patterns. For large pages, capture a specific viewport first with -v <N> before grepping. Supports --page N, --page-size N, and --all for output pagination (2000 lines per page default).",
            50,
        ));
        lines.push(format_with_gap(
            "  snapshot list [-n <count>] [--all]",
            "List saved snapshot files with timestamps and sizes (20 most recent by default; --all includes the archive)",
            50,
        ));
        lines.push(format_with_gap(
            "  snapshot clean [-k <count>] [--all] [--dry-run]",
            "Remove old snapshot files from the snapshot directory (keeps the 100 most recent by default; --dry-run previews)",
            50,
        ));
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(
            "  - For large pages, read the page viewport by viewport — just like a human scrolls. Important"
                .to_string(),
        );
        lines.push(
            "    content usually appears at the top of the page first. Use --viewport / -v as the first choice"
                .to_string(),
        );
        lines.push(
            "    to keep output manageable: -v 0 (current screen), -v 1 (one below), -v 0-2 (three screens),"
                .to_string(),
        );
        lines.push(
            "    -v all (entire page).".to_string(),
        );
        lines.push(
            "  - --viewport accepts single indices (3), comma-separated lists (0,2,4), ranges (1-3),"
                .to_string(),
        );
        lines.push(
            "    or mixed (0,2-4,7).  Passed directly to the server's ViewportSpec parser."
                .to_string(),
        );
        lines.push(
            "  - Use --stdout (or --raw) to print snapshot content directly to stdout for piping."
                .to_string(),
        );
        lines.push(
            "  - Use --depth / -d <n> to limit the accessibility tree depth (e.g. -d 4)."
                .to_string(),
        );
        lines.push(
            "    A warning is printed on stderr when content has been truncated by the depth limit."
                .to_string(),
        );
        lines.push(
            "  - snapshot grep searches the accessibility-tree YAML, not the DOM HTML."
                .to_string(),
        );
        lines.push(
            "  - Uses Rust regex syntax (bare `|` for alternation, not `\\|`). Use `-F` for literal matching."
                .to_string(),
        );
        lines.push(
            "    The `-E` (extended regex) flag is accepted for grep compatibility but is a no-op: Rust regex is always ERE-like."
                .to_string(),
        );
        lines.push(wrap_text(
            "snapshot grep supports the same grep options as htmlsnapshot grep: -e (repeatable), -i, -n, -A, -B, -C, -v, -c, -l, -F, -w, --no-line-number, --selector, --selector-all, --diff, --page N, --page-size N, and --all.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "The short flags follow grep semantics here and deliberately differ from the `snapshot` command's: -i is case-insensitive (not --interactive), -v selects non-matching lines (not a viewport index), and -c counts matches (not --compact).",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "This search always runs against a freshly captured tree, so it can never see --auto-diff markers (`## Added`, `+ `, `- `): redirect `snapshot --auto-diff --stdout --all` to a file and grep that, or use `snapshot grep --diff` for the persisted diff report.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Output is paginated by default (2000 lines per page). Use --page N for subsequent pages, --page-size N to change the page size, or --all to show all content.",
            "  - ",
            4,
        ));
        lines.push(String::new());
        lines.push("Viewports (page chunks):".to_string());
        lines.push("  A viewport is one screen-height chunk of the page (~viewport height px).".to_string());
        lines.push("  Indices are scroll-relative: -v 0 is the screen currently visible, -v 1 the one".to_string());
        lines.push("  below it, and -v -1 the one above. After a fresh navigation -v 0 is the top of the page.".to_string());
        lines.push("  Long pages are split into multiple viewports. -v N captures chunk N (0-indexed).".to_string());
        lines.push("  The snapshot filters the accessibility tree by Y-range — the page is not scrolled.".to_string());
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  # Read the page viewport by viewport (0 = current screen)".to_string());
        lines.push("  browser4-cli snapshot -v 0".to_string());
        lines.push(String::new());
        lines.push("  # Capture a range of viewports".to_string());
        lines.push("  browser4-cli snapshot --viewport 1-3".to_string());
        lines.push(String::new());
        lines.push("  # Capture specific viewports using ViewportSpec format".to_string());
        lines.push("  browser4-cli snapshot --viewport 0,2,4".to_string());
        lines.push(String::new());
        lines.push("  # Capture snapshot and print to stdout for piping".to_string());
        lines.push("  browser4-cli snapshot --stdout | head -20".to_string());
        lines.push(String::new());
        lines.push("  # Print raw snapshot content (no page info, no header)".to_string());
        lines.push("  browser4-cli snapshot --raw | grep \"button\"".to_string());
        lines.push(String::new());
        lines.push("  # Limit tree depth to reduce output size".to_string());
        lines.push("  browser4-cli snapshot --depth 4".to_string());
        lines.push(String::new());
        lines.push("  # Search for 'error' in snapshot YAML".to_string());
        lines.push("  browser4-cli snapshot grep -i error".to_string());
        lines.push(String::new());
        lines.push("  # Match any of multiple words with alternation".to_string());
        lines.push("  browser4-cli snapshot grep -i \"price|rating|stars\"".to_string());
        lines.push(String::new());
        lines.push("  # Same search using -e repeatable flags (avoids shell escaping)".to_string());
        lines.push("  browser4-cli snapshot grep -i -e price -e rating -e stars".to_string());
        lines.push(String::new());
        lines.push("  # Search with context lines".to_string());
        lines.push("  browser4-cli snapshot grep -C 2 \"timeout\"".to_string());
        lines.push(String::new());
        lines.push("  # Search with pagination (page 2, custom page size)".to_string());
        lines.push("  browser4-cli snapshot grep error --page 2 --page-size 200".to_string());
    }

    if cmd.name == "snapshot-grep" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(wrap_text(
            "The search runs against a fresh snapshot of the active page, not against a saved file. --selector scopes the snapshot itself, so matches stay inside that subtree.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "A fresh tree never contains --auto-diff markers (`## Added`, `+ `, `- `). Use --diff to search the diff report persisted by the last `snapshot --auto-diff` (written next to its capture as <capture>.diff.txt), or redirect that command's output to a file and grep it.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Short flags follow grep (not `snapshot`) semantics: -i is case-insensitive, -v selects non-matching lines, -c counts matches — not --interactive / --viewport / --compact.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Patterns use the Rust regex dialect: ^ and $ anchor line starts/ends, so a literal dollar is [$] (\\$ also compiles but survives fewer shells). Shell quoting still applies — quote a pattern containing |, and add more alternatives with -e PATTERN.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Line numbers are printed by default, so GNU grep -n is a no-op; --no-line-number suppresses them. Long trees are paginated (2000 lines per page): --page/--page-size/--all control that.",
            "  - ",
            4,
        ));
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli snapshot grep \"price|rating\"".to_string());
        lines.push("  browser4-cli snapshot grep -i \"sign in\"".to_string());
        lines.push("  browser4-cli snapshot grep -C 3 \"Add to cart\" --selector \".product-list\"".to_string());
        lines.push("  browser4-cli snapshot grep -F \"a.b.c\"".to_string());
        lines.push("  browser4-cli snapshot grep \"item\" -c".to_string());
    }

    if cmd.name == "skills" {
        lines.push("Subcommands:".to_string());
        lines.push(format_with_gap(
            "  skills",
            "List all bundled skill names with file counts",
            50,
        ));
        lines.push(format_with_gap(
            "  skills list",
            "Same as `skills` — list all bundled skill names",
            50,
        ));
        lines.push(format_with_gap(
            "  skills get <name>",
            "Output a skill's SKILL.md content",
            50,
        ));
        lines.push(format_with_gap(
            "  skills get <name> --full",
            "Include all reference files and extra documentation",
            50,
        ));
        lines.push(format_with_gap(
            "  skills get --all",
            "Output every bundled skill concatenated",
            50,
        ));
        lines.push(format_with_gap(
            "  skills path [name]",
            "Print the skills directory path (or path to a specific skill)",
            50,
        ));
        lines.push(format_with_gap(
            "  skills unpack [dest]",
            "Unpack bundled skill files to a directory",
            50,
        ));
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(
            "  - Skills are AI agent instruction files bundled into the browser4-cli binary"
                .to_string(),
        );
        lines.push(
            "    at compile time."
                .to_string(),
        );
        lines.push(
            "  - `skills` (or `skills list`) lists all bundled skill names with file counts."
                .to_string(),
        );
        lines.push(
            "  - `skills get <name>` outputs a skill's SKILL.md. Use --full to include all"
                .to_string(),
        );
        lines.push(
            "    reference files and templates, or --all to output every skill concatenated."
                .to_string(),
        );
        lines.push(
            "  - `skills path [name]` prints the skills directory (or a specific skill's path)."
                .to_string(),
        );
        lines.push(
            "  - `skills unpack [dest]` writes bundled skill files to disk."
                .to_string(),
        );
        lines.push(
            "  - AI agents use these commands to fetch current instructions that always match"
                .to_string(),
        );
        lines.push(
            "    the installed CLI version, rather than relying on cached copies."
                .to_string(),
        );
        lines.push(
            "  - Skill files are unpacked to the versioned installation directory during"
                .to_string(),
        );
        lines.push(
            "    `browser4-cli install` and refreshed by `upgrade` (idempotent — unchanged"
                .to_string(),
        );
        lines.push(
            "    files are skipped). Use `skills path` to locate them on disk."
                .to_string(),
        );
        lines.push(
            "  - `install` / `upgrade` also copy the bundled skills into ~/.agents/skills"
                .to_string(),
        );
        lines.push(
            "    so AI agents (e.g. Codex) can load them automatically."
                .to_string(),
        );
        lines.push(
            "  - Set BROWSER4_SKILLS_DIR to override the skills directory path."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli skills".to_string());
        lines.push("  browser4-cli skills list".to_string());
        lines.push("  browser4-cli skills get browser4-cli".to_string());
        lines.push("  browser4-cli skills get browser4-cli --full".to_string());
        lines.push("  browser4-cli skills get --all".to_string());
        lines.push("  browser4-cli skills path".to_string());
        lines.push("  browser4-cli skills path browser4-cli".to_string());
        lines.push("  browser4-cli skills unpack".to_string());
        lines.push("  browser4-cli skills unpack /custom/path".to_string());
        lines.push("  BROWSER4_SKILLS_DIR=/custom/path browser4-cli skills path".to_string());
    }

    if cmd.name == "generate-locator" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - Generates a unique CSS selector path for an element identified by a snapshot ref (e5, backend:15) or a CSS selector."
                .to_string(),
        );
        lines.push(
            "  - Useful for creating stable selectors that survive page reloads and DOM changes."
                .to_string(),
        );
        lines.push(
            "  - The generated selector path is based on the element's tag, id, classes, and structural position."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli generate locator e5".to_string());
        lines.push("  browser4-cli generate locator backend:15".to_string());
        lines.push("  browser4-cli generate locator \".product-card\"".to_string());
    }

    if cmd.name == "loop" {
        lines.push(String::new());
        lines.push("Modes:".to_string());
        lines.push("  - Plain text: the task string is submitted to the Browser4 server as-is.".to_string());
        lines.push("    X-SQL queries are auto-detected by the server.".to_string());
        lines.push("  - --shell: the task is executed via the OS shell (cmd /C or sh -c).".to_string());
        lines.push(
            "  - -- (double dash): everything after -- is executed as a browser4-cli subcommand."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Persistence & Control:".to_string());
        lines.push(
            "  - Progress is saved after each iteration to the CLI state directory:"
                .to_string(),
        );
        lines.push(
            "    <state dir>/loop-state.json (default) or <state dir>/loops/<name>.json (named"
                .to_string(),
        );
        lines.push(
            "    loops), plus <state dir>/loop-history.jsonl.  In a source checkout the state dir"
                .to_string(),
        );
        lines.push(
            "    is the per-checkout workspace directory (~/.browser4/workspaces/<checkout>-<hash>),"
                .to_string(),
        );
        lines.push(
            "    not ~/.browser4; `loop --list` prints the resolved path and `loop --status` the"
                .to_string(),
        );
        lines.push("    exact state file.".to_string());
        lines.push(
            "  - If the process is interrupted (Ctrl+C), the loop can be resumed by running"
                .to_string(),
        );
        lines.push("    the same command again. State is auto-cleared on normal completion.".to_string());
        lines.push("  - Use --stop to clear persisted state, --status to inspect it.".to_string());
        lines.push("  - Use --name <n> to run multiple independent loops (name: only letters,".to_string());
        lines.push("    digits, dots, hyphens, underscores). Use --list to see all loops.".to_string());
        lines.push(
            "  - Use --pause to suspend a running loop (control op) or combine --pause with"
                .to_string(),
        );
        lines.push(
            "    a task to start in paused state. Use --resume to continue a paused loop."
                .to_string(),
        );
        lines.push(
            "  - Use --pause-all / --resume-all to control all loops at once."
                .to_string(),
        );
        lines.push("  - Use --stop-all to stop and clear all persisted loops.".to_string());
        lines.push(
            "  - Use --history to list recently completed loops (up to 200 most recent)."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(
            "  - The interval is measured from the start of each iteration.".to_string(),
        );
        lines.push(
            "  - If an iteration takes longer than the interval, the next starts immediately."
                .to_string(),
        );
        lines.push(
            "  - Errors during an iteration are logged but the loop continues.".to_string(),
        );
        lines.push(
            "  - The timeout is checked at the start of each iteration; a long-running"
                .to_string(),
        );
        lines.push("    iteration may exceed the timeout.".to_string());
        lines.push(
            "  - Defaults: 1 hour interval, 1 week timeout. Use --count, --interval,"
                .to_string(),
        );
        lines.push("    or --timeout to adjust.".to_string());
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  # Plain-text task (requires an LLM provider on the backend)".to_string());
        lines.push(
            "  browser4-cli loop \"check if the login page loads\" --interval 300".to_string(),
        );
        lines.push("  # Shell command every 60 s, stopping after 10 iterations".to_string());
        lines.push(
            "  browser4-cli loop --shell \"curl -s https://api.example.com/health\" -i 60 -n 10"
                .to_string(),
        );
        lines.push("  # X-SQL task (auto-detected by the server)".to_string());
        lines.push(
            "  browser4-cli loop \"select dom.title from DOM_LOAD_AND_SELECT('https://example.com')\" --count 5"
                .to_string(),
        );
        lines.push("  # Browser4 CLI subcommand: everything after -- is one CLI invocation".to_string());
        lines.push("  browser4-cli loop -- eval \"document.title\" -i 300".to_string());
        lines.push("  browser4-cli loop --count 5 --interval 10 -- status".to_string());
        lines.push("  # Multi-token subcommand: everything after -- is one CLI invocation".to_string());
        lines.push(
            "  browser4-cli loop --count 3 --interval 30 -- snapshot -v 0".to_string(),
        );
        lines.push("  # Start a loop in paused state, then resume and stop it".to_string());
        lines.push("  browser4-cli loop --pause --shell \"echo hi\" -i 60".to_string());
        lines.push("  browser4-cli loop --resume".to_string());
        lines.push("  browser4-cli loop --stop".to_string());
        lines.push("  # Inspect loops, one named loop, and recent history".to_string());
        lines.push("  browser4-cli loop --list".to_string());
        lines.push("  browser4-cli loop --status".to_string());
        lines.push("  browser4-cli loop --status --name my-loop".to_string());
        lines.push("  browser4-cli loop --pause --name my-loop".to_string());
        lines.push("  browser4-cli loop --resume --name my-loop".to_string());
        lines.push("  browser4-cli loop --stop --name my-loop".to_string());
        lines.push("  browser4-cli loop --history".to_string());
    }

    if cmd.name == "skills-get" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - Without a name argument, lists all available skills (same as `skills list`)."
                .to_string(),
        );
        lines.push(
            "  - With a name, outputs that skill's SKILL.md content."
                .to_string(),
        );
        lines.push(
            "  - --full includes all bundled reference files and templates, concatenated"
                .to_string(),
        );
        lines.push(
            "    with file-path headers."
                .to_string(),
        );
        lines.push(
            "  - --all outputs every bundled skill concatenated together."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli skills get browser4-cli".to_string());
        lines.push("  browser4-cli skills get browser4-cli --full".to_string());
        lines.push("  browser4-cli skills get --all".to_string());
    }

    if cmd.name == "skills-path" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - Without a name argument, prints the skills root directory path."
                .to_string(),
        );
        lines.push(
            "  - With a skill name, prints the path to that skill's subdirectory."
                .to_string(),
        );
        lines.push(
            "  - The path honours BROWSER4_SKILLS_DIR as an override."
                .to_string(),
        );
        lines.push(
            "  - When no override is set, the path points to the versioned installation"
                .to_string(),
        );
        lines.push(
            "    directory (e.g. <runtime>/versions/<tag>/skills/)."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli skills path".to_string());
        lines.push("  browser4-cli skills path browser4-cli".to_string());
    }

    if cmd.name == "skills-unpack" {
        lines.push("Notes:".to_string());
        lines.push(
            "  - Writes all bundled skill files from the binary to the destination directory."
                .to_string(),
        );
        lines.push(
            "  - Without a dest argument, unpacks to the default skills directory,"
                .to_string(),
        );
        lines.push(
            "    which honours BROWSER4_SKILLS_DIR as an override."
                .to_string(),
        );
        lines.push(
            "  - The destination directory is created if it does not exist."
                .to_string(),
        );
        lines.push(
            "  - Existing files are overwritten."
                .to_string(),
        );
        lines.push(
            "  - `browser4-cli install` runs unpack automatically — use `skills unpack`"
                .to_string(),
        );
        lines.push(
            "    only when you need to refresh or relocate skill files."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli skills unpack".to_string());
        lines.push("  browser4-cli skills unpack /custom/path".to_string());
    }

    if cmd.name == "page-info" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(
            "  - Shows the current page identity — title and URL — without the full"
                .to_string(),
        );
        lines.push(
            "    accessibility tree or HTML snapshot."
                .to_string(),
        );
        lines.push(
            "  - Use this for quick 'what page am I on?' checks instead of piping"
                .to_string(),
        );
        lines.push(
            "    `snapshot --stdout | head` or running a full `tab list`."
                .to_string(),
        );
        lines.push(
            "  - In JSON mode (`--json`), returns an array of page objects with"
                .to_string(),
        );
        lines.push(
            "    title, url, index, and guid fields."
                .to_string(),
        );
        lines.push(
            "  - page info does NOT trigger a post-command snapshot — it is"
                .to_string(),
        );
        lines.push(
            "    read-only."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli page info".to_string());
        lines.push("  browser4-cli --json page info".to_string());
        lines.push("  browser4-cli -s <session> page info".to_string());
    }

    if cmd.name == "tab-new" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(
            "  - When no URL is given, the new tab opens with about:blank."
                .to_string(),
        );
        lines.push(
            "  - The tab's index is its position in the backend's tab listing (creation order),"
                .to_string(),
        );
        lines.push(
            "    which is NOT the browser window's tab-strip order — a brand-new tab can land"
                .to_string(),
        );
        lines.push(
            "    anywhere in it. Read the index from `tab list` instead of predicting it, and"
                .to_string(),
        );
        lines.push(
            "    prefer `--guid` when the order matters (a GUID is stable across calls)."
                .to_string(),
        );
        lines.push(
            "  - After creation, the CLI auto-selects the new tab and prints its index."
                .to_string(),
        );
        lines.push(
            "  - Use the printed index or GUID from tab list to reference the tab in"
                .to_string(),
        );
        lines.push(
            "    subsequent commands (tab select, tab close)."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli tab new".to_string());
        lines.push("  browser4-cli tab new https://example.com".to_string());
        lines.push("  browser4-cli -s <session> tab new https://httpbin.org/get".to_string());
    }

    if cmd.name == "tab-list" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(
            "  - Outputs a table with Index, GUID, Title, and URL columns by default."
                .to_string(),
        );
        lines.push(wrap_text(
            "The active tab — the one page commands act on — is marked with ▶ next to its index (a freshly opened session marks its first tab active). `--json` reports the same fact as the `active` boolean on each tab.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "Index is the position in this listing (creation order), not the browser's tab-strip order, and it can shift when tabs are created or closed — use `--guid` for a stable target.",
            "  - ",
            4,
        ));
        lines.push(wrap_text(
            "`--json` is accepted on either side of the command (`browser4-cli --json tab list` or `browser4-cli tab list --json`) and returns { tabs: [...], count: N }. Only `-s/--session` must come before the command.",
            "  - ",
            4,
        ));
        lines.push(
            "  - GUIDs from extension sessions are prefixed with `chrome:` to distinguish"
                .to_string(),
        );
        lines.push(
            "    them from regular Browser4 session GUIDs (32-char hex)."
                .to_string(),
        );
        lines.push(
            "  - After a tab list, the current tab's page metadata is NOT captured —"
                .to_string(),
        );
        lines.push(
            "    tab list is read-only and does not trigger a snapshot. Run `snapshot`"
                .to_string(),
        );
        lines.push(
            "    explicitly if you need element refs after a tab switch."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli tab list".to_string());
        lines.push("  browser4-cli --json tab list".to_string());
        lines.push("  browser4-cli -s <session> tab list".to_string());
    }

    if cmd.name == "tab-close" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(
            "  - Zero-based indexing — the first tab is index 0."
                .to_string(),
        );
        lines.push(
            "  - Closing a tab shifts the indices of all subsequent tabs down by 1."
                .to_string(),
        );
        lines.push(
            "    Run tab list to see the updated indices."
                .to_string(),
        );
        lines.push(
            "  - When the last tab is closed, Chrome automatically creates a replacement"
                .to_string(),
        );
        lines.push(
            "    tab — tab list will still show 1 tab afterward."
                .to_string(),
        );
        lines.push(
            "  - Use --guid <guid> for stable targeting across tab reordering. GUIDs are"
                .to_string(),
        );
        lines.push(
            "    printed by tab list and survive index shifts."
                .to_string(),
        );
        lines.push(
            "  - On extension sessions, the backend may report an error even when the"
                .to_string(),
        );
        lines.push(
            "    close succeeded. The CLI verifies the tab was actually removed and treats"
                .to_string(),
        );
        lines.push(
            "    it as successful in that case."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli tab close 1           # Close tab at index 1".to_string());
        lines.push("  browser4-cli tab close              # Close the current tab".to_string());
        lines.push("  browser4-cli tab close --guid <guid> # Close by stable GUID".to_string());
        lines.push("  browser4-cli -s <session> tab close 0".to_string());
    }

    if cmd.name == "tab-select" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(
            "  - Zero-based indexing — the first tab is index 0."
                .to_string(),
        );
        lines.push(
            "  - Index is the tab's position in the backend's tab listing (creation order),"
                .to_string(),
        );
        lines.push(
            "    not the browser's tab-strip order: a new tab can land anywhere in it, and"
                .to_string(),
        );
        lines.push(
            "    creating or closing tabs shifts later indices. Read the index from `tab list`"
                .to_string(),
        );
        lines.push(
            "    rather than predicting it, or use --guid for a stable target."
                .to_string(),
        );
        lines.push(
            "  - After switching tabs, capture a fresh snapshot to get valid element refs"
                .to_string(),
        );
        lines.push(
            "    for the new active page. Snapshot refs do not carry over between tabs."
                .to_string(),
        );
        lines.push(
            "  - Use --guid <guid> for stable targeting across tab reordering."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli tab select 0           # Select the first tab".to_string());
        lines.push("  browser4-cli tab select 2           # Select tab at index 2".to_string());
        lines.push("  browser4-cli tab select --guid <guid> # Select by stable GUID".to_string());
    }

    if cmd.name == "state-save" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(
            "  - Saves cookies and localStorage only. sessionStorage is NOT persisted"
                .to_string(),
        );
        lines.push(
            "    — it is intentionally scoped to the browsing session."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli state save".to_string());
        lines.push("  browser4-cli state save auth-state.json".to_string());
    }

    if cmd.name == "state-load" {
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli state load auth-state.json".to_string());
        lines.push("  browser4-cli state load auth-state.json && browser4-cli open https://example.com".to_string());
    }

    if cmd.name == "cookie-set" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(
            "  - When --domain is omitted, the cookie is scoped to the current page domain."
                .to_string(),
        );
        lines.push(
            "  - --expires accepts a Unix timestamp (seconds since epoch), a relative duration"
                .to_string(),
        );
        lines.push(
            "    with a unit suffix (e.g. 7d, 1w, 30m, 2h — s/m/h/d/w for seconds/minutes/hours/"
                .to_string(),
        );
        lines.push(
            "    days/weeks), or an RFC 3339 datetime (e.g. 2026-08-21T00:00:00Z). Durations and"
                .to_string(),
        );
        lines.push(
            "    datetimes are resolved to an absolute timestamp before the cookie is set."
                .to_string(),
        );
        lines.push(
            "  - --sameSite values: Strict, Lax, or None (case-sensitive)."
                .to_string(),
        );
        lines.push(
            "  - The confirmation line echoes the attributes that were actually forwarded"
                .to_string(),
        );
        lines.push(
            "    (domain/path/httpOnly/secure/expires/sameSite) so a flag the backend ignored"
                .to_string(),
        );
        lines.push("    becomes visible without a cookie list round trip.".to_string());
        lines.push(
            "  - Git Bash rewrites a bare --path / before the command starts (MSYS path"
                .to_string(),
        );
        lines.push(
            "    conversion turns it into '<Git>/', which the CLI rejects). Run via ./b4w.sh"
                .to_string(),
        );
        lines.push(
            "    or prefix MSYS2_ARG_CONV_EXCL='*' when invoking ./b4w.ps1 from Git Bash."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli cookie set session abc123".to_string());
        lines.push("  browser4-cli cookie set session abc123 --domain localhost --path / --httpOnly --secure".to_string());
        lines.push("  browser4-cli cookie set theme dark --sameSite Lax --expires 7d".to_string());
        lines.push("  browser4-cli cookie set theme dark --sameSite Lax --expires 2026-08-21T00:00:00Z".to_string());
    }

    if cmd.name == "cookie-list" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(
            "  - Use cookie get <name> to look up a single cookie by name."
                .to_string(),
        );
        lines.push(
            "  - Output is always JSON (an array of cookie objects), sorted by domain, path,"
                .to_string(),
        );
        lines.push(
            "    then name; whole-number expires values are printed as integers."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli cookie list".to_string());
        lines.push("  browser4-cli cookie list --domain localhost".to_string());
        lines.push("  browser4-cli cookie list --domain example.com --path /api".to_string());
    }

    if cmd.name == "cookie-get" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(
            "  - Prints the bare cookie VALUE by default (matching localstorage get and"
                .to_string(),
        );
        lines.push(
            "    sessionstorage get). Use --full to print the whole cookie object with all"
                .to_string(),
        );
        lines.push(
            "    attributes (domain, path, expires, httpOnly, secure, sameSite)."
                .to_string(),
        );
        lines.push(
            "  - When several cookies share the name across domains, the most specific match"
                .to_string(),
        );
        lines.push(
            "    is used and the output states which domain matched. Pass --domain <domain> to"
                .to_string(),
        );
        lines.push("    prefer an exact domain match.".to_string());
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli cookie get session_id".to_string());
        lines.push("  browser4-cli cookie get theme --full".to_string());
        lines.push("  browser4-cli cookie get theme --domain localhost".to_string());
    }

    if cmd.name == "cookie-delete" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(
            "  - Deleting a cookie that is not present reports 'Cookie not found: <name>'"
                .to_string(),
        );
        lines.push(
            "    and exits 0, so delete stays idempotent in scripts."
                .to_string(),
        );
        lines.push(
            "  - Git Bash rewrites a bare --path / (MSYS path conversion) before the command"
                .to_string(),
        );
        lines.push(
            "    starts. Run via ./b4w.sh or prefix MSYS2_ARG_CONV_EXCL='*' when invoking"
                .to_string(),
        );
        lines.push(
            "    ./b4w.ps1 from Git Bash."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli cookie delete session_id".to_string());
        lines.push("  browser4-cli cookie delete session_id --domain localhost --path /".to_string());
    }

    if cmd.name == "cookie-clear" {
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli cookie clear".to_string());
    }

    if cmd.name == "localstorage-set" {
        lines.push(String::new());
        lines.push("Notes:".to_string());
        lines.push(
            "  - For JSON values containing spaces or double quotes, use single quotes"
                .to_string(),
        );
        lines.push(
            "    in bash (e.g. '{\"key\":\"val\"}') or escaped double quotes in PowerShell."
                .to_string(),
        );
        lines.push(
            "    See the storage-state.md reference for quoting workarounds."
                .to_string(),
        );
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli localstorage set theme dark".to_string());
        lines.push("  browser4-cli localstorage set user_prefs '{\"lang\":\"en\",\"tz\":\"UTC\"}'".to_string());
    }

    if cmd.name == "localstorage-get" {
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli localstorage get token".to_string());
    }

    if cmd.name == "localstorage-list" {
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli localstorage list".to_string());
    }

    if cmd.name == "localstorage-delete" {
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli localstorage delete token".to_string());
    }

    if cmd.name == "localstorage-clear" {
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli localstorage clear".to_string());
    }

    if cmd.name == "sessionstorage-set" {
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli sessionstorage set step 3".to_string());
        lines.push("  browser4-cli sessionstorage set form_data '{\"name\":\"value\"}'".to_string());
    }

    if cmd.name == "sessionstorage-get" {
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli sessionstorage get form_data".to_string());
    }

    if cmd.name == "sessionstorage-list" {
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli sessionstorage list".to_string());
    }

    if cmd.name == "sessionstorage-delete" {
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli sessionstorage delete step".to_string());
    }

    if cmd.name == "sessionstorage-clear" {
        lines.push(String::new());
        lines.push("Examples:".to_string());
        lines.push("  browser4-cli sessionstorage clear".to_string());
    }

    if cmd.name == "star" {
        // `add_note_line` inserts directly below the heading, so these are
        // written back-to-front to read top-to-bottom.
        add_note_line(
            &mut lines,
            "The reminder printed after value-producing commands appears at most 3 times, at least \
             7 days apart, and never in --json/--quiet output; BROWSER4_NO_PROMO=1 turns it off \
             permanently.",
        );
        add_note_line(
            &mut lines,
            "Browser order (no signed-in `gh`, or --no-gh): the attached browser you are already \
             using, then (only after you confirm) a local browser started with \
             --remote-debugging-port, then your default browser. Only the first two can be \
             verified, so the fallback says so.",
        );
        add_note_line(
            &mut lines,
            "A star is only ever written by a `star` you ran yourself: interactive runs ask once \
             ([Y/n]), and a piped or agent-driven run only writes it with --gh. `gh` owns the \
             credentials — the CLI never reads a token.",
        );
    }

    // Subcommands — `config` never mentioned `config get|set|delete`, `crawl`
    // never mentioned `crawl resume`, `doctor` never mentioned `doctor log`, and
    // so on: the family was only visible in the top-level reference, which is
    // not where a user who already typed the parent command looks.
    //
    // Generated last, then spliced in above the first prose section, so the
    // hand-written blocks (htmlsnapshot, snapshot, skills) keep their
    // better-worded, annotated lists instead of being duplicated by this one.
    let subs = subcommands_of(cmd);
    if !subs.is_empty() && !lines.iter().any(|line| line == "Subcommands:") {
        let mut block: Vec<String> = vec![String::new(), "Subcommands:".to_string()];
        for sub in &subs {
            block.push(generate_help_entry(sub));
        }
        block.push(String::new());
        block.push(format!(
            "Run `browser4-cli --help {} <subcommand>` for one subcommand's own page.",
            public_command_name(cmd.name)
        ));
        let at = lines
            .iter()
            .position(|line| PROSE_SECTIONS.contains(&line.as_str()))
            .unwrap_or(lines.len());
        lines.splice(at..at, block);
    }

    // Examples that ship in the binary. Without them `--help <command>
    // --examples` had nothing to print for these commands while their own help
    // page still advertised runnable examples.
    if !lines.iter().any(|line| line == "Examples:") {
        if let Some(examples) = static_examples(cmd.name) {
            lines.push(String::new());
            lines.push("Examples:".to_string());
            for example in examples {
                lines.push(format!("  {example}"));
            }
        }
    }

    // Commands whose selectors are resolved by the driver inside the frame
    // selected with `frame` must say so: the scoping was documented only on
    // `frame`/`frames`, so a reader of `click --help` had no way to learn that
    // their selector resolves somewhere other than the main document.
    if FRAME_SCOPED_COMMANDS.contains(&cmd.name) {
        add_note_line(&mut lines, FRAME_SCOPE_NOTE);
    }

    // Long-form material lives in the bundled reference documents; point at
    // them so the help page does not have to carry (or omit) it.
    let references = references_for(cmd.name);
    if !references.is_empty() {
        let docs: Vec<String> = references
            .iter()
            .map(|doc| format!("references/{doc}"))
            .collect();
        lines.push(String::new());
        lines.push(format!("See also: {}", docs.join(", ")));
        lines.push(
            "  `browser4-cli skills get browser4-cli --full` prints every bundled document."
                .to_string(),
        );
    }

    // Normalise the section spacing last, once every block (hand-written prose,
    // generated subcommands, bundled examples, notes) is in place: headings
    // used to butt directly against the previous block on most pages, so
    // `Arguments:` ran straight into `Options:` and the first option read as an
    // argument.
    ensure_section_spacing(&mut lines);

    // Point every per-command help page at the runnable examples of the tool
    // the command maps to (requirement 2.3). The examples live in the backend
    // tool spec, so this is the only place the CLI can advertise them.
    //
    // Only when the page has some: the line used to be unconditional, so the
    // 92 visible commands without an Examples section promised a runnable
    // example block that `--help <cmd> --examples` answered with "No examples
    // available". A page without bundled examples says so instead (issue #634).
    lines.push(String::new());
    if page_has_examples(&lines) {
        lines.push(format!(
            "Runnable examples: `browser4-cli {} --help --examples`.",
            public_command_name(cmd.name)
        ));
    } else {
        lines.extend(wrapped_lines(
            "No examples are bundled with this command yet; `--help --examples` prints \
             the backend's tool-level examples when it advertises them.",
            "",
            0,
        ));
    }

    lines.join("\n")
}

/// True when a rendered page carries an `Examples:` section with at least one
/// example line (including a `  # …` group comment).
///
/// [`command_examples`] reads the same shape, so "the page advertises examples"
/// and "`--examples` can answer from the binary" cannot drift apart.
fn page_has_examples(lines: &[String]) -> bool {
    let Some(start) = lines.iter().position(|line| line == "Examples:") else {
        return false;
    };
    lines[start + 1..]
        .iter()
        .take_while(|line| line.trim().is_empty() || line.starts_with("  "))
        .any(|line| line.starts_with("  "))
}

/// Section headings that must start a paragraph of their own.
const HELP_SECTION_HEADINGS: &[&str] = &[
    "Arguments:",
    "Options:",
    "Notes:",
    "Examples:",
    "Subcommands:",
    "Modes:",
    "Persistence & Control:",
    "Workflow:",
    "Troubleshooting:",
];

/// Insert the missing blank line above every section heading, and never more
/// than one.
///
/// Idempotent, and only ever inserts — the hand-written prose blocks already
/// start most sections with a blank line, so the normaliser just fills the gaps
/// (79 pages had `Arguments:` immediately followed by `Options:`). Several
/// blocks also start with their own blank line on a page that already ended
/// with one, so runs of blank lines are collapsed first.
fn ensure_section_spacing(lines: &mut Vec<String>) {
    lines.dedup_by(|current, previous| current.is_empty() && previous.is_empty());
    let mut index = 1;
    while index < lines.len() {
        if HELP_SECTION_HEADINGS.contains(&lines[index].as_str()) && !lines[index - 1].is_empty() {
            lines.insert(index, String::new());
            index += 1;
        }
        index += 1;
    }
}

/// Section headers used by the hand-written per-command prose blocks. The
/// generated Subcommands section is spliced in above the first one that a page
/// has, so it sits with Arguments/Options instead of after the examples.
const PROSE_SECTIONS: &[&str] = &["Notes:", "Examples:", "Subcommands:", "Workflow:"];

/// One-line note added to every command whose selectors are resolved inside the
/// frame selected by `frame` (see [`FRAME_SCOPED_COMMANDS`]).
const FRAME_SCOPE_NOTE: &str =
    "Selectors resolve inside the frame selected by `frame`; default is the main document.";

/// How a Git Bash / MSYS user invokes the CLI, printed by the top-level help.
///
/// MSYS rewrites a `/`-leading argument into a Windows path *before* the CLI
/// starts, so the wrappers can only refuse it; the CLI's own help is the one
/// surface a bash user reads, and it mentioned neither `./b4w.sh` nor the
/// `MSYS2_ARG_CONV_EXCL` escape hatch. Lines are pre-wrapped to the 100-column
/// prose budget (asserted by a test) because option descriptions in this file
/// follow the older, wider convention.
const GIT_BASH_HELP_LINES: &[&str] = &[
    "Git Bash / MSYS (Windows): invoke the CLI as `./b4w.sh <command>`, or prefix",
    "MSYS2_ARG_CONV_EXCL='*' — MSYS rewrites a '/' -leading argument into a Windows path",
    "before the CLI starts. Slash-leading values can also be written without the leading",
    "slash (e.g. -olp \"product/\" instead of -olp \"/product/\"; a cookie --path / is the",
    "default and can be omitted).",
];

/// The same guidance for `--help crawl`, next to the `-olp` example it applies to.
const GIT_BASH_CRAWL_NOTE: &[&str] = &[
    "  - Git Bash / MSYS (Windows): a value that starts with '/' (-olp \"/product/\", or any",
    "    absolute path) is rewritten into a Windows path by MSYS before the CLI starts.",
    "    Run the crawl through `./b4w.sh`, export MSYS2_ARG_CONV_EXCL='*', or drop the",
    "    leading slash — the examples below use the slash-free form.",
];

/// Commands whose element selectors are frame-scoped by the driver.
const FRAME_SCOPED_COMMANDS: &[&str] = &[
    "click",
    "fill",
    "type",
    "get",
    "is-visible",
    "is-enabled",
    "is-checked",
    "snapshot",
];

/// Runnable examples that ship in the binary for commands whose help page has no
/// hand-written `Examples:` block.
///
/// They are printed as the page's `Examples:` section, which is also the source
/// `--help <command> --examples` reads, so a user gets something runnable even
/// when the backend advertises no tool-level examples (the normal case on a
/// stock install).
const CLI_EXAMPLES: &[(&str, &[&str])] = &[
    (
        "set",
        &[
            "browser4-cli set geo --lat 48.8584 --lon 2.2945 --accuracy 10",
            "browser4-cli set offline on",
            "browser4-cli set offline off",
            "browser4-cli set headers --json '{\"X-Api-Key\": \"abc\"}'",
            "browser4-cli set media --color-scheme dark",
            "browser4-cli set device --width 390 --height 844 --dpr 2 --mobile",
        ],
    ),
    (
        "is-visible",
        &[
            "browser4-cli is visible \"#hidden-target\"",
            "browser4-cli is visible \"#submit\" --fail-on-false",
        ],
    ),
    (
        "is-enabled",
        &[
            "browser4-cli is enabled \"#submit\"",
            "browser4-cli is enabled \"#disabled-target\" --fail-on-false",
        ],
    ),
    (
        "is-checked",
        &[
            "browser4-cli is checked \"#agree\"",
            "browser4-cli is checked \"#agree\" --fail-on-false",
        ],
    ),
    (
        "check",
        &[
            "browser4-cli check \"#agree\"",
            "browser4-cli check e5 --no-snapshot",
        ],
    ),
    (
        "uncheck",
        &[
            "browser4-cli uncheck \"#agree\"",
            "browser4-cli uncheck e5 --no-snapshot",
        ],
    ),
    (
        "focus",
        &[
            "browser4-cli focus \"#search\"",
            "browser4-cli focus e5",
        ],
    ),
    (
        "scrollintoview",
        &[
            "browser4-cli scrollintoview \"#results\"",
            "browser4-cli scrollintoview e12",
        ],
    ),
    (
        "highlight",
        &[
            "browser4-cli highlight \"#price\"",
            "browser4-cli highlight e5",
        ],
    ),
    (
        "pushstate",
        &[
            "browser4-cli pushstate \"/checkout/step-2\"",
            "browser4-cli pushstate \"?page=2\"",
        ],
    ),
    (
        "tool-call",
        &[
            "browser4-cli tool list",
            "browser4-cli tool call captcha_detect",
            "browser4-cli tool call captcha_detect --json '{\"minConfidence\": 0.5}'",
            "browser4-cli tool list --filter image",
            "browser4-cli tool call markdown_fetch --json '{\"url\": \"https://example.com\"}' --fail-on-error",
        ],
    ),
    (
        "tool-list",
        &[
            "browser4-cli tool list",
            "browser4-cli tool list --filter captcha",
            "browser4-cli tool list --json",
        ],
    ),
    // ------------------------------------------------------------------
    // The rest of the visible surface. The issue-#634 review found 92
    // visible commands whose help page carried an `Examples:`-less page
    // while still promising `--help --examples`; these entries are their
    // runnable starting points. `test_examples_only_use_real_commands_and_flags`
    // keeps every command name and every flag below honest.
    // ------------------------------------------------------------------
    (
        "upload",
        &[
            "browser4-cli upload e7 ./resume.pdf",
            "browser4-cli upload e7 ./a.png ./b.png --no-snapshot",
        ],
    ),
    (
        "snapshot-list",
        &[
            "browser4-cli snapshot list",
            "browser4-cli snapshot list --count 5",
            "browser4-cli snapshot list --all",
        ],
    ),
    (
        "snapshot-clean",
        &[
            "browser4-cli snapshot clean --keep 20 --dry-run",
            "browser4-cli snapshot clean --keep 20",
        ],
    ),
    (
        "diff-snapshot",
        &[
            "browser4-cli diff snapshot",
            "browser4-cli diff snapshot ./before.txt ./after.txt",
        ],
    ),
    (
        "dialog-status",
        &["browser4-cli dialog status"],
    ),
    (
        "dialog-accept",
        &[
            "browser4-cli dialog accept",
            "browser4-cli dialog accept \"Ada\"",
        ],
    ),
    (
        "dialog-dismiss",
        &["browser4-cli dialog dismiss"],
    ),
    (
        "resize",
        &["browser4-cli resize 1280 720"],
    ),
    (
        "delete-data",
        &["browser4-cli delete data"],
    ),
    (
        "go-back",
        &["browser4-cli go back"],
    ),
    (
        "go-forward",
        &["browser4-cli go forward"],
    ),
    (
        "reload",
        &["browser4-cli reload"],
    ),
    (
        "htmlsnapshot-capture",
        &["browser4-cli htmlsnapshot capture"],
    ),
    (
        "htmlsnapshot-export",
        &[
            "browser4-cli htmlsnapshot export --file snapshot.html",
            "browser4-cli htmlsnapshot export clean.html --clean",
            "browser4-cli htmlsnapshot export --file stored.html --expires 1d",
        ],
    ),
    (
        "htmlsnapshot-summary",
        &[
            "browser4-cli htmlsnapshot summary",
            "browser4-cli htmlsnapshot summary --stdout",
            "browser4-cli htmlsnapshot summary --stdout --verbose",
        ],
    ),
    (
        "htmlsnapshot-algorithms",
        &[
            "browser4-cli htmlsnapshot algorithms",
            "browser4-cli htmlsnapshot algorithms --json",
        ],
    ),
    (
        "htmlsnapshot-grep",
        &[
            "browser4-cli htmlsnapshot grep --ignore-case error",
            "browser4-cli htmlsnapshot grep --selector \"#main-content\" --after-context 3 price",
            "browser4-cli htmlsnapshot grep --count \"add to cart\"",
        ],
    ),
    (
        "htmlsnapshot-readability",
        &[
            "browser4-cli htmlsnapshot readability",
            "browser4-cli htmlsnapshot readability \"https://example.com/article\" --text-only",
        ],
    ),
    (
        "key",
        &[
            "browser4-cli key Enter",
            "browser4-cli key Escape e5",
            "browser4-cli key Tab \"#email\" --verify",
        ],
    ),
    (
        "keyboard",
        &[
            "browser4-cli keyboard Enter",
            "browser4-cli keyboard ArrowDown --no-snapshot",
        ],
    ),
    (
        "keydown",
        &["browser4-cli keydown Shift"],
    ),
    (
        "keyup",
        &["browser4-cli keyup Shift"],
    ),
    (
        "mousemove",
        &["browser4-cli mousemove 100 200"],
    ),
    (
        "mousedown",
        &["browser4-cli mousedown left"],
    ),
    (
        "mouseup",
        &["browser4-cli mouseup left"],
    ),
    (
        "mousewheel",
        &["browser4-cli mousewheel 0 300"],
    ),
    (
        "dblclick",
        &[
            "browser4-cli dblclick \"#row-1\"",
            "browser4-cli dblclick e5 --modifiers \"Control\"",
        ],
    ),
    (
        "drag",
        &[
            "browser4-cli drag e5 \"#done\"",
            "browser4-cli drag e5 e6 --at bottom",
        ],
    ),
    (
        "hover",
        &[
            "browser4-cli hover \"#menu\"",
            "browser4-cli hover e3 --no-snapshot",
        ],
    ),
    (
        "scrape",
        &[
            "browser4-cli scrape --formats \"markdown,links\"",
            "browser4-cli scrape --formats \"markdown,screenshot\" --output ./out",
        ],
    ),
    (
        "scrape-formats",
        &["browser4-cli scrape formats"],
    ),
    (
        "pdf",
        &["browser4-cli pdf --filename page.pdf"],
    ),
    (
        "window-new",
        &["browser4-cli window new \"https://example.com\""],
    ),
    (
        "frames",
        &["browser4-cli frames"],
    ),
    (
        "frame",
        &[
            "browser4-cli frame \"#pay-frame\"",
            "browser4-cli frame main",
        ],
    ),
    (
        "webdb-export",
        &["browser4-cli webdb export \"https://a.example,https://b.example\" ./pages"],
    ),
    (
        "webdb-normalize",
        &["browser4-cli webdb normalize \"https://Example.com/path?x=1\""],
    ),
    (
        "console",
        &[
            "browser4-cli console",
            "browser4-cli console error",
            "browser4-cli console --clear",
        ],
    ),
    (
        "errors",
        &[
            "browser4-cli errors",
            "browser4-cli errors --clear",
        ],
    ),
    (
        "cdp",
        &[
            "browser4-cli cdp Page.captureScreenshot",
            "browser4-cli cdp Runtime.evaluate --json '{\"expression\": \"document.title\"}'",
            "browser4-cli cdp Page.navigate --file params.json",
        ],
    ),
    (
        "profiler-start",
        &["browser4-cli profiler start"],
    ),
    (
        "profiler-stop",
        &[
            "browser4-cli profiler stop --file profile.cpuprofile",
            "browser4-cli profiler stop",
        ],
    ),
    (
        "vitals",
        &["browser4-cli vitals"],
    ),
    (
        "web-vitals",
        &["browser4-cli web vitals"],
    ),
    (
        "download",
        &[
            "browser4-cli download --dir ./downloads",
            "browser4-cli download --behavior deny",
        ],
    ),
    (
        "network-requests",
        &[
            "browser4-cli network requests",
            "browser4-cli network requests --type xhr,fetch --status 200",
            "browser4-cli network requests --method POST --filter /api/",
        ],
    ),
    (
        "network-request",
        &["browser4-cli network request 1234.5"],
    ),
    (
        "network-route",
        &[
            "browser4-cli network route \"**/api/users\" --body '{\"users\": []}' --content-type application/json",
            "browser4-cli network route \"**/analytics/**\" --abort",
        ],
    ),
    (
        "network-unroute",
        &[
            "browser4-cli network unroute \"**/api/users\"",
            "browser4-cli network unroute",
        ],
    ),
    (
        "network-routes",
        &["browser4-cli network routes"],
    ),
    (
        "har-start",
        &[
            "browser4-cli network har start",
            "browser4-cli network har start --content text",
        ],
    ),
    (
        "har-stop",
        &[
            "browser4-cli network har stop page.har",
            "browser4-cli network har stop",
        ],
    ),
    (
        "chat",
        &[
            "browser4-cli chat \"summarize this page\"",
            "browser4-cli chat \"summarize this page\" --async",
        ],
    ),
    (
        "chat-result",
        &["browser4-cli chat result 3f9c2a1e"],
    ),
    (
        "agent-cancel",
        &["browser4-cli agent cancel 3f9c2a1e"],
    ),
    (
        "experience-save",
        &[
            "browser4-cli experience save https://example.com/product/1 '{\"steps\":[]}' --intent \"extract product detail\"",
        ],
    ),
    (
        "experience-query",
        &[
            "browser4-cli experience query https://example.com/product/1",
            "browser4-cli experience query https://example.com/product/1 --intent \"extract product detail\"",
        ],
    ),
    (
        "experience-list",
        &[
            "browser4-cli experience list",
            "browser4-cli experience list --filter example.com",
        ],
    ),
    (
        "experience-deep-learn",
        &[
            "browser4-cli experience deep learn https://example.com/product/1 \"extract product detail\"",
            "browser4-cli experience deep learn https://example.com/product/1 \"extract product detail\" --force",
        ],
    ),
    (
        "profile-import",
        &[
            // Kebab on purpose: the spaced `profile import` spelling belongs to
            // the plugin-declared command, which resolves before the built-in.
            "browser4-cli profile-import --list-sources",
            "browser4-cli profile-import --source chrome --data bookmarks,history --into temp",
        ],
    ),
    (
        "close",
        &["browser4-cli close"],
    ),
    (
        "profiles-list",
        &["browser4-cli profiles list"],
    ),
    (
        "session-default",
        &["browser4-cli session default my-session"],
    ),
    (
        "close-all",
        &["browser4-cli close all"],
    ),
    (
        "kill-all",
        &["browser4-cli kill all"],
    ),
    (
        "stop",
        &["browser4-cli stop"],
    ),
    (
        "status",
        &[
            "browser4-cli status",
            "browser4-cli status --server http://127.0.0.1:18182",
        ],
    ),
    (
        "doctor",
        &[
            "browser4-cli doctor",
            "browser4-cli doctor --verbose",
        ],
    ),
    (
        "doctor-log",
        &[
            "browser4-cli doctor log",
            "browser4-cli doctor log pulsar --tail --lines 200",
            "browser4-cli doctor log pulsar grep error",
        ],
    ),
    (
        "doctor-metrics",
        &[
            "browser4-cli doctor metrics",
            "browser4-cli doctor metrics grep session",
        ],
    ),
    (
        "doctor-status",
        &[
            "browser4-cli doctor status",
            "browser4-cli doctor status --section llm --verbose",
        ],
    ),
    (
        "config",
        &["browser4-cli config"],
    ),
    (
        "config-get",
        &["browser4-cli config get server"],
    ),
    (
        "config-set",
        &[
            "browser4-cli config set server http://127.0.0.1:18182",
            "browser4-cli config set timeout 300",
        ],
    ),
    (
        "config-delete",
        &["browser4-cli config delete server"],
    ),
    (
        "webminer",
        &[
            "browser4-cli webminer install",
            "browser4-cli webminer all ./html",
        ],
    ),
    (
        "webminer-install",
        &[
            "browser4-cli webminer install",
            "browser4-cli webminer install v0.0.7 --force",
        ],
    ),
    (
        "webminer-update",
        &["browser4-cli webminer update"],
    ),
    (
        "webminer-version",
        &["browser4-cli webminer version"],
    ),
    (
        "webminer-uninstall",
        &["browser4-cli webminer uninstall"],
    ),
    (
        "webminer-run-example",
        &["browser4-cli webminer run example"],
    ),
    (
        "webminer-all",
        &[
            "browser4-cli webminer all ./html",
            "browser4-cli webminer all ./html --max-files 100 --output ./clusters",
        ],
    ),
    (
        "webminer-views",
        &["browser4-cli webminer views ./html-ml-output/kmeans-result/p20260101"],
    ),
    (
        "skill-list",
        &["browser4-cli skill list"],
    ),
    (
        "skill-info",
        &["browser4-cli skill info browser4-cli"],
    ),
    (
        "skill-install",
        &["browser4-cli skill install ./my-skill"],
    ),
    (
        "skill-uninstall",
        &["browser4-cli skill uninstall my-skill"],
    ),
    (
        "skill-reload",
        &["browser4-cli skill reload browser4-cli"],
    ),
    (
        "plugin-list",
        &["browser4-cli plugin list"],
    ),
    (
        "plugin-info",
        &["browser4-cli plugin info captcha"],
    ),
    (
        "plugin-install",
        &["browser4-cli plugin install browser4-plugins/browser4-captcha/target/*.jar"],
    ),
    (
        "plugin-remove",
        &["browser4-cli plugin remove captcha --yes"],
    ),
    (
        "star",
        &[
            "browser4-cli star",
            "browser4-cli star --gh",
            "browser4-cli star --check",
        ],
    ),
    (
        "relocate-data",
        &[
            "browser4-cli relocate data --target D:/Browser4-Data --dry-run",
            "browser4-cli relocate data --target D:/Browser4-Data --env-user",
            "browser4-cli relocate data --target D:/Browser4-Data --source C:/Users/me/.browser4",
            "browser4-cli relocate data --target E:/BigDisk --env-user --yes",
        ],
    ),
];

/// The bundled examples for a command, or `None` when it has no static list.
fn static_examples(command: &str) -> Option<&'static [&'static str]> {
    CLI_EXAMPLES
        .iter()
        .find(|(name, _)| *name == command)
        .map(|(_, examples)| *examples)
}

/// Insert a bullet into a help page's `Notes:` section, creating the section
/// when the page has none.
fn add_note_line(lines: &mut Vec<String>, note: &str) {
    let bullet = wrapped_lines(note, "  - ", 4);
    match lines.iter().position(|line| line == "Notes:") {
        Some(index) => {
            for (offset, line) in bullet.into_iter().enumerate() {
                lines.insert(index + 1 + offset, line);
            }
        }
        None => {
            lines.push(String::new());
            lines.push("Notes:".to_string());
            lines.extend(bullet);
        }
    }
}

/// Bundled reference documents worth pointing at from a command's help page.
///
/// Keys are command-name prefixes (longest match wins); values are file names
/// under `skills/browser4-cli/references/` — exactly the names
/// `browser4-cli skills get browser4-cli --full` prints in its
/// `--- browser4-cli/references/<name> ---` markers, so a reader can find the
/// document the page just recommended.
///
/// The reference documents carry the long-form material (X-SQL functions,
/// extraction scenarios, checkpoint/resume, quoting rules) that would drown a
/// help page; the page's job is to say where it lives.
const COMMAND_REFERENCES: &[(&str, &[&str])] = &[
    ("htmlsnapshot-query", &["htmlsnapshot.md", "x-sql.md", "x-sql-dom-load-select.md"]),
    ("htmlsnapshot-inspect", &["htmlsnapshot.md", "htmlsnapshot-scenarios-extraction.md"]),
    ("htmlsnapshot-grep", &["htmlsnapshot.md", "x-sql.md"]),
    ("htmlsnapshot", &["htmlsnapshot.md"]),
    ("scrape", &["scrape-formats.md"]),
    ("snapshot", &["snapshot.md", "quick-patterns.md"]),
    ("crawl", &["crawl.md", "load-options-guide.md"]),
    ("swarm", &["swarm.md"]),
    ("attach", &["attach.md", "browser-modes.md", "browser-state-import.md"]),
    ("auth-check", &["auth-check.md"]),
    ("open", &["browser-modes.md", "browser-state-import.md"]),
    ("set", &["emulation.md"]),
    ("loop", &["loop.md"]),
    ("frame", &["frames.md"]),
    ("tab-", &["tabs.md", "tab-management.md"]),
    ("window-", &["tabs.md", "tab-management.md"]),
    ("cookie", &["storage-state.md"]),
    ("localstorage", &["storage-state.md"]),
    ("sessionstorage", &["storage-state.md"]),
    ("state-", &["storage-state.md"]),
    ("webdb", &["webdb.md"]),
    ("upload", &["upload.md"]),
    ("network", &["network.md"]),
    ("skills", &["skills.md"]),
    ("config", &["config.md"]),
    ("agent", &["agent.md"]),
    ("extract", &["agent.md"]),
    ("summarize", &["agent.md"]),
    ("chat", &["agent.md"]),
    ("experience", &["agent.md"]),
    ("eval", &["eval.md", "power-dom.md", "shell-quoting.md"]),
    ("type", &["shell-quoting.md", "quick-patterns.md"]),
    ("goto", &["quick-patterns.md"]),
    ("fill", &["quick-patterns.md"]),
    ("click", &["quick-patterns.md", "css-selector-bridge.md"]),
    ("press", &["quick-patterns.md"]),
    ("select", &["quick-patterns.md", "css-selector-bridge.md"]),
    ("hover", &["quick-patterns.md"]),
    ("drag", &["quick-patterns.md"]),
    ("doctor", &["development-mode.md"]),
];

/// Reference documents for a command, or an empty slice when none apply.
///
/// Matching is by longest key prefix, so `htmlsnapshot-query` wins over the
/// broader `htmlsnapshot` entry for `browser4-cli --help htmlsnapshot query`.
fn references_for(command: &str) -> &'static [&'static str] {
    let mut best: Option<(usize, &'static [&'static str])> = None;
    for (prefix, docs) in COMMAND_REFERENCES {
        if command.starts_with(prefix) {
            let len = prefix.len();
            if best.is_none_or(|(best_len, _)| len > best_len) {
                best = Some((len, docs));
            }
        }
    }
    best.map(|(_, docs)| docs).unwrap_or(&[])
}

/// One family of hidden commands, e.g. the 24 `code …` helpers.
struct HiddenGroup {
    /// Public-name prefix that lists the family (`--help code`).
    prefix: String,
    count: usize,
}

/// Hidden commands grouped by the first word of their public name.
///
/// Hidden commands work like any other but are left out of the category list,
/// which used to make them undiscoverable: nothing in `--help` named `code`,
/// `act`, or the `skills get/path/unpack` set.
fn hidden_command_groups() -> Vec<HiddenGroup> {
    let mut groups: Vec<(String, usize)> = Vec::new();
    for cmd in all_commands().into_iter().filter(|c| c.hidden) {
        let public = public_command_name(cmd.name);
        let first = public.split(' ').next().unwrap_or(public).to_string();
        match groups.iter_mut().find(|(prefix, _)| *prefix == first) {
            Some((_, count)) => *count += 1,
            None => groups.push((first, 1)),
        }
    }
    groups.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    groups
        .into_iter()
        .map(|(prefix, count)| HiddenGroup { prefix, count })
        .collect()
}

/// The CLI's own examples for a command — exactly the lines its `--help` page
/// prints under `Examples:`.
///
/// They ship inside the binary, so `--help <command> --examples` can answer
/// without a backend. When the server is reachable the backend's MCP tool
/// arguments (titles, notes, snippets) are printed as a **second** section
/// instead of replacing these; see `build_command_examples` in `main.rs`.
///
/// The whole section is collected, not just its first group: several pages use
/// a blank line to separate example groups (`snapshot`, `htmlsnapshot`, `loop`,
/// `swarm submit`), and stopping at the first blank line silently dropped every
/// group after it — `snapshot --help` listed 12 groups while
/// `snapshot --help --examples` printed 1. The section ends only where the page
/// ends it: at the first non-empty line that is not an indented example
/// (a section header or the trailing prose).
pub fn command_examples(name: &str) -> Vec<String> {
    let Some(cmd) = all_commands().into_iter().find(|c| c.name == name) else {
        return Vec::new();
    };
    let help = generate_command_help(&cmd);
    let mut collected: Vec<String> = Vec::new();
    let mut in_examples = false;
    for line in help.lines() {
        if line == "Examples:" {
            in_examples = true;
            continue;
        }
        if !in_examples {
            continue;
        }
        if line.trim().is_empty() {
            // A blank line separates groups *inside* the section. Keep it as a
            // separator once something was collected, but never at the edges.
            if !collected.is_empty() {
                collected.push(String::new());
            }
            continue;
        }
        // Anything that is not an indented example line starts the next section.
        if !line.starts_with("  ") {
            break;
        }
        collected.push(line.to_string());
    }
    while collected.last().is_some_and(|line| line.trim().is_empty()) {
        collected.pop();
    }
    collected
}

/// Pointer appended to usage errors so the failing command's own help page is
/// one copy-paste away.
///
/// `Missing required argument: <ref>.` followed only by a usage line tells the
/// user what is missing but not where the rest of the command is documented.
pub fn help_hint(command: &str) -> String {
    format!(
        "Run `browser4-cli --help {}` for the options and examples.",
        public_command_name(command)
    )
}

/// Commands that are subcommands of `cmd`, in definition order.
///
/// A subcommand is any command whose public name starts with this command's
/// public name followed by a space (`crawl` → `crawl status`, `crawl result`,
/// …), matching how `--help <prefix>` groups them. The command itself is
/// excluded, so a command whose name is merely a prefix of its own spaced form
/// does not list itself.
///
/// Hidden subcommands are listed too: `config list` is a supported spelling of
/// `config`, but with hidden children filtered out the parent's page (the only
/// place a user who typed `config` looks) never named it.
fn subcommands_of(cmd: &CommandDef) -> Vec<CommandDef> {
    let parent = public_command_name(cmd.name);
    let prefix = format!("{parent} ");
    all_commands()
        .into_iter()
        .filter(|c| c.name != cmd.name && public_command_name(c.name).starts_with(&prefix))
        .collect()
}

/// Words a truncated summary must not end on: a cut that lands on one of these
/// leaves a sentence that reads like a runaway regex (`… then queried, so the …`
/// shipped on `htmlsnapshot query` for months).
const DANGLING_TAIL_WORDS: &[&str] = &[
    "a", "an", "the", "and", "or", "but", "nor", "of", "to", "in", "on", "at", "for",
    "from", "with", "by", "as", "so", "when", "while", "that", "which", "than", "then",
    "if", "its", "their", "is", "are", "was", "were", "be", "been", "being", "will",
    "would", "can", "could", "should", "may", "might", "must", "not", "no", "only",
    "also", "into", "over", "under", "via", "per", "this", "these", "those", "each",
    "every", "any", "some", "more", "most", "less", "least", "up", "out", "it",
];

/// End offsets (in characters) where `chars` may stop at a clause boundary.
///
/// Boundaries inside parentheses or backticked spans are skipped — cutting at
/// one produced summaries such as `… (title, byline, site name, excerpt,` and a
/// dangling `` `set ``. A closing `)` is itself a boundary, so a complete
/// parenthetical is a legal stopping point.
fn clause_boundaries(chars: &[char]) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    let mut depth = 0usize;
    let mut in_backtick = false;
    for (i, &c) in chars.iter().enumerate() {
        match c {
            '`' => in_backtick = !in_backtick,
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if !in_backtick && depth == 0 {
            let rest: String = chars[i..].iter().take(3).collect();
            if rest.starts_with(", ")
                || rest.starts_with("; ")
                || rest.starts_with(": ")
                || rest.starts_with(" — ")
                || rest.starts_with(" - ")
            {
                out.push(i);
            }
        }
        if c == ')' && !in_backtick {
            out.push(i + 1);
        }
    }
    out
}

/// Clean a candidate cut so it ends on a content word with balanced backticks.
fn clean_clause_cut(text: &str) -> String {
    let trim_tail = |value: &str| {
        value
            .trim_end()
            .trim_end_matches([',', ';', ':', '—', '–'])
            .trim_end()
            .to_string()
    };
    let mut out = trim_tail(text);
    // Back up over a dangling function word, up to a few words deep.
    for _ in 0..4 {
        let Some(space) = out.rfind(' ') else { break };
        let last = out[space + 1..].to_lowercase();
        if !DANGLING_TAIL_WORDS.contains(&last.as_str()) {
            break;
        }
        out = trim_tail(&out[..space]);
    }
    // Never emit an unclosed backtick: drop the partial item instead.
    if out.matches('`').count() % 2 == 1 {
        if let Some(open) = out.rfind('`') {
            let cleaned = trim_tail(&out[..open]);
            if !cleaned.is_empty() {
                out = cleaned;
            }
        }
    }
    out
}

/// Cut at the last word boundary that fits [`LISTING_DESC_WIDTH`].
fn word_boundary_cut(text: &str) -> String {
    let mut out = String::new();
    let mut width = 0;
    for word in text.split(' ') {
        let word_width = display_width(word);
        let next = if out.is_empty() { word_width } else { width + 1 + word_width };
        if next > LISTING_DESC_WIDTH {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
            width += 1;
        }
        out.push_str(word);
        width += word_width;
    }
    if out.is_empty() {
        // A single word wider than the budget (e.g. a long URL) — keep it.
        return text.to_string();
    }
    clean_clause_cut(&out)
}

/// Shorten a command description for a category listing.
///
/// Listings are meant to be scanned and compared, but the command descriptions
/// double as the MCP tool documentation: left whole, a single entry such as
/// `htmlsnapshot` (twice — it and its `capture` alias) or `scrape` swallowed
/// ten to twenty wrapped lines each and buried the commands around it.
/// Listings therefore show the first sentence, trimmed to
/// [`LISTING_DESC_WIDTH`]; `--help <command>` and `--help-json` keep the full
/// text.
///
/// The cut prefers a clause boundary inside the budget (`… page metadata —
/// URL, title, size, timestamps`), then a complete clause just past it when
/// cutting at the budget would leave a fragment, and only then a plain word
/// boundary. A summary that ends on a function word ("… so the …") is never
/// emitted: it tells the reader nothing the command name did not.
fn listing_description(description: &str) -> String {
    let first_line = description.split('\n').next().unwrap_or("").trim();
    // First sentence: a period followed by a space or the end of the text.
    let sentence = match first_line.find(". ") {
        Some(idx) => &first_line[..=idx],
        None => first_line,
    };
    if display_width(sentence) <= LISTING_DESC_WIDTH {
        return sentence.to_string();
    }

    let chars: Vec<char> = sentence.chars().collect();
    let width_at = |end: usize| {
        display_width(&chars[..end.min(chars.len())].iter().collect::<String>())
    };
    let boundaries = clause_boundaries(&chars);
    let within: Vec<usize> = boundaries
        .iter()
        .copied()
        .filter(|end| width_at(*end) <= LISTING_DESC_WIDTH)
        .collect();
    // A complete clause just past the budget is better than a fragment: it costs
    // one wrapped line and keeps the sentence readable.
    let just_past = boundaries.iter().copied().find(|end| {
        width_at(*end) > LISTING_DESC_WIDTH && width_at(*end) <= LISTING_DESC_WIDTH + 60
    });

    let cut = within
        .last()
        .copied()
        // Do not spend the row on a two-word lead-in ("Capture:").
        .filter(|end| width_at(*end) * 2 >= LISTING_DESC_WIDTH)
        .or(just_past)
        .or_else(|| within.last().copied());

    let candidate = match cut {
        Some(end) => clean_clause_cut(&chars[..end].iter().collect::<String>()),
        None => word_boundary_cut(sentence),
    };
    if candidate.is_empty() {
        return format!("{} …", word_boundary_cut(sentence));
    }
    format!("{candidate} …")
}

pub fn generate_help_entry(cmd: &CommandDef) -> String {
    let mut args_text = cmd
        .args
        .iter()
        .map(|a| {
            if a.optional {
                format!("[{}]", a.name)
            } else {
                format!("<{}>", a.name)
            }
        })
        .collect::<Vec<_>>()
        .join(" ");

    // Surface the --ref flag alongside the positional [ref] arg for discoverability
    if cmd.name == "eval" {
        args_text = args_text.replace(" [ref]", "");
        args_text = format!("{} [--ref <ref>]", args_text.trim_end());
    }

    // Surface the --guid option for tab commands so users discover the stable identifier
    if cmd.name == "tab-close" || cmd.name == "tab-select" {
        args_text = format!("{} [--guid <guid>]", args_text.trim_end());
    }

    // Surface key required options for swarm-query in the help summary
    if cmd.name == "swarm-query" {
        args_text = format!("{} --sql <query> [--seed-file <file>] [--wait]", args_text.trim_end());
    }

    // Surface key options for swarm-submit in the help summary
    if cmd.name == "swarm-submit" {
        args_text = format!("{} [--sql <query>] [--seed-file <file>] [--wait]", args_text.trim_end());
    }

    let public_name = public_command_name(cmd.name);
    // Mark high-frequency commands with a ★ so first-time users can
    // identify the most useful commands at a glance.
    let marker = if is_high_frequency_command(cmd.name) { "★ " } else { "  " };
    let prefix = format!("{}{} {}", marker, public_name, args_text);
    let prefix = prefix.trim_end();
    format_with_gap(prefix, &listing_description(cmd.description), 32)
}

/// Commands that appear in the Quick Start section or are among the most
/// commonly used. Marked with `★` in category listings for scannability.
fn is_high_frequency_command(name: &str) -> bool {
    matches!(
        name,
        "goto"
        | "open"
        | "snapshot"
        | "snapshot-grep"
        | "click"
        | "fill"
        | "type"
        | "press"
        | "eval"
        | "htmlsnapshot-get"
        | "htmlsnapshot-get-all"
        | "htmlsnapshot-query"
        | "extract"
        | "page-info"
        | "tab-list"
        | "tab-new"
        | "tab-select"
        | "screenshot"
        | "scroll"
    )
}

/// Word-wrap prose text so no output line exceeds `max_width`.
///
/// `first_line_prefix` is prepended to the first line only (e.g. `"  - "`).
/// `indent` is the column at which continuation lines start.
///
/// Existing newlines in `text` are preserved as paragraph breaks. Splitting
/// occurs at word boundaries only (spaces).
fn wrap_text(text: &str, first_line_prefix: &str, indent: usize) -> String {
    if text.is_empty() {
        return first_line_prefix.to_string();
    }
    let width = help_width();
    let prefix_len = display_width(first_line_prefix);
    let first_avail = width.saturating_sub(prefix_len);
    let cont_avail = width.saturating_sub(indent);
    let cont_pad = " ".repeat(indent);

    let mut output = String::new();
    let mut para_idx = 0;

    for paragraph in text.split('\n') {
        if para_idx > 0 {
            output.push('\n');
        }
        para_idx += 1;

        let words: Vec<&str> = paragraph.split(' ').collect();
        let mut para_lines: Vec<String> = Vec::new();
        let mut current_line = String::new();

        for word in words {
            let is_first = para_lines.is_empty();
            let limit = if is_first { first_avail } else { cont_avail };

            if current_line.is_empty() {
                current_line = word.to_string();
            } else if display_width(&current_line) + 1 + display_width(word) <= limit {
                current_line.push(' ');
                current_line.push_str(word);
            } else {
                para_lines.push(current_line);
                current_line = word.to_string();
            }
        }

        if !current_line.is_empty() || para_lines.is_empty() {
            para_lines.push(current_line);
        }

        for (i, line) in para_lines.iter().enumerate() {
            if i == 0 {
                output.push_str(first_line_prefix);
            } else {
                output.push_str(&cont_pad);
            }
            // Trailing spaces can reach a line end when the caller passes
            // double-space separators (the alias groups do) — drop them.
            output.push_str(line.trim_end());
            output.push('\n');
        }
    }

    // Trim trailing newline
    while output.ends_with('\n') {
        output.pop();
    }

    output
}

fn format_with_gap(prefix: &str, text: &str, threshold: usize) -> String {
    // Measure the prefix in display columns, not bytes: a multi-byte prefix
    // (the `★` marker) would otherwise eat into the gap and shift the whole
    // description column left.
    let width = help_width();
    let prefix_width = display_width(prefix);
    let gap = if prefix_width < threshold {
        threshold - prefix_width
    } else {
        2
    };

    // Fast path: everything fits on one line
    let full_line = format!("{}{}{}", prefix, " ".repeat(gap), text);
    if display_width(&full_line) <= width {
        return full_line;
    }

    // Where the description actually starts. Continuation lines align under it,
    // not under `threshold`: a command whose syntax is longer than the gutter
    // (`swarm query [url] --sql <query> …`) pushed its description right of the
    // gutter, and the fixed indent then hung every wrapped line to the LEFT of
    // the text it continues.
    let mut desc_col = prefix_width + gap;
    // When the command syntax leaves too little room, the summary starts on its
    // own line at the gutter instead of being squeezed into a sliver.
    let own_line = desc_col + 2 * MIN_DESCRIPTION_COLUMN > width;
    if own_line {
        desc_col = threshold;
    }

    let avail = width.saturating_sub(desc_col);
    let cont_indent = " ".repeat(desc_col);

    let words: Vec<&str> = text.split(' ').collect();
    let mut lines: Vec<String> = Vec::new();
    let mut current_line = String::new();
    for word in words {
        if current_line.is_empty() {
            current_line = word.to_string();
        } else if display_width(&current_line) + 1 + display_width(word) <= avail {
            current_line.push(' ');
            current_line.push_str(word);
        } else if word == "…" {
            // Keep the truncation marker with the word before it: pushing the
            // full line and starting a new one left an "…" alone under the row.
            match current_line.rfind(' ') {
                Some(pos) => {
                    let tail = current_line[pos + 1..].to_string();
                    current_line.truncate(pos);
                    lines.push(current_line);
                    current_line = format!("{tail} …");
                }
                None => {
                    lines.push(current_line);
                    current_line = word.to_string();
                }
            }
        } else {
            lines.push(current_line);
            current_line = word.to_string();
        }
    }
    if !current_line.is_empty() || lines.is_empty() {
        lines.push(current_line);
    }

    let mut result = if own_line {
        format!("{prefix}\n{cont_indent}")
    } else {
        format!("{prefix}{}", " ".repeat(gap))
    };
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            result.push('\n');
            result.push_str(&cont_indent);
        }
        result.push_str(line);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_generate_help_contains_commands() {
        let help = generate_help();
        assert!(help.contains("goto"));
        assert!(help.contains("click"));
        assert!(help.contains("snapshot"));
        assert!(help.contains("install"));
        assert!(help.contains("uninstall"));
        assert!(help.contains("upgrade"));
        assert!(help.contains("ArrowLeft"));
        assert!(help.contains("Evaluate JavaScript expression on page or element"));
        assert!(help.contains("[Core]"));
        // `batch` is deprecated: it still runs, but no listing may advertise it.
        assert!(!help.contains("batch"), "deprecated command must stay out of help");
        assert!(help.contains("console"));
        assert!(help.contains("extract"));
        assert!(help.contains("summarize"));
        assert!(help.contains("agent run"));
        assert!(help.contains("agent status"));
        assert!(help.contains("agent result"));
        assert!(help.contains("pdf"));
        // `act` is hidden: it must stay out of the category listing, but it is
        // named in the hidden-commands section (see
        // test_hidden_command_families_are_listed_and_reachable).
        let categories_end = help.find("── Hidden commands").unwrap_or(help.len());
        assert!(!help[..categories_end].contains("  act "));
        assert!(help.contains("swarm create"));
        assert!(help.contains("--json"));
        assert!(help.contains("suppresses tips, hints, and human-readable text"));
        assert!(help.contains("-q, --quiet"));
        assert!(help.contains("Suppress normal output"));
        assert!(help.contains("--help-json"));
        assert!(help.contains("Environment variables"));
        assert!(help.contains("BROWSER4_CLI_STATE_DIR"));
        assert!(help.contains("BROWSER4_RUNTIME_DIR"));
    }

    /// A deprecated command keeps working but is no longer advertised anywhere; its own
    /// `--help <command>` page is the only surface that still describes it, and that page
    /// must say what to use instead.
    #[test]
    fn test_deprecated_command_is_hidden_from_discovery_but_still_documented() {
        let help = generate_help();
        let quick_reference = generate_quick_reference();
        let core = commands_in_category("core");

        for (surface, text) in [
            ("generate_help", &help),
            ("generate_quick_reference", &quick_reference),
        ] {
            assert!(
                !text.contains("batch"),
                "{surface} must not advertise the deprecated `batch` command"
            );
        }
        assert!(
            !core.iter().any(|c| c.name == "batch"),
            "the category listing must not contain `batch`"
        );

        // `--help-json` is a machine-readable surface too: the command name must not appear in
        // the categories (the per-command `batch_supported` capability flag is unrelated).
        let catalog: serde_json::Value = serde_json::from_str(&generate_help_json(None)).unwrap();
        let listed_names: Vec<String> = catalog["categories"]
            .as_array()
            .expect("categories array")
            .iter()
            .flat_map(|category| category["commands"].as_array().cloned().unwrap_or_default())
            .filter_map(|command| command["name"].as_str().map(str::to_string))
            .chain(
                catalog["hidden_commands"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|command| command["name"].as_str().map(str::to_string)),
            )
            .collect();
        assert!(
            !listed_names.iter().any(|name| name == "batch"),
            "--help-json must not list the deprecated `batch` command: {listed_names:?}"
        );

        // Still reachable by name (alias resolution and the per-command page keep working),
        // because "deprecated" means "keep running", not "removed".
        assert_eq!(resolve_command_name("batch"), Some("batch"));
        let spec = all_commands().into_iter().find(|c| c.name == "batch").unwrap();
        let page = generate_command_help(&spec);
        assert!(page.contains("DEPRECATED"), "{page}");
        assert!(page.contains("write a script"), "{page}");

        // And the notice names the replacement, so a caller can act on the warning alone.
        let notice = deprecation_notice("batch").unwrap();
        assert!(notice.contains("deprecated"), "{notice}");
        assert!(notice.contains("script"), "{notice}");
        assert!(!crate::commands::is_deprecated("goto"));
        assert!(deprecation_notice("goto").is_none());
    }

    /// Column (0-based, in display columns) where a listing row's description
    /// starts, i.e. the first run of two or more spaces after the command text.
    fn description_column(line: &str) -> Option<usize> {
        let chars: Vec<char> = line.chars().collect();
        let mut i = 2;
        while i + 1 < chars.len() {
            if chars[i] == ' ' && chars[i + 1] == ' ' {
                // Skip the whole gap; the description starts right after it.
                let mut end = i;
                while end < chars.len() && chars[end] == ' ' {
                    end += 1;
                }
                let prefix: String = chars[..end].iter().collect();
                return Some(display_width(&prefix));
            }
            i += 1;
        }
        None
    }

    /// The `★` marker is one column wide but three bytes. Measuring it with
    /// `str::len()` pushed every starred row two columns left of the plain rows.
    #[test]
    fn test_starred_rows_align_with_plain_rows() {
        let help = generate_help();
        let starred: Vec<&str> = help.lines().filter(|l| l.starts_with('★')).collect();
        assert!(
            starred.len() > 5,
            "expected several starred rows, found {}",
            starred.len()
        );
        for line in &starred {
            let col = description_column(line)
                .unwrap_or_else(|| panic!("no description column in starred row: {line}"));
            assert!(
                col >= 32,
                "starred row starts its description at column {col}, before the 32-column gutter: {line}"
            );
        }

        // Rows with a short command must land exactly on the gutter.
        let snapshot_row = help
            .lines()
            .find(|l| l.starts_with("★ snapshot "))
            .expect("starred snapshot row");
        assert_eq!(description_column(snapshot_row), Some(32));

        // A plain (unstarred) short row must land on the same gutter. `loop` stands in for
        // the old `batch` row, which is no longer listed (deprecated).
        let plain_row = help
            .lines()
            .find(|l| l.starts_with("  loop "))
            .expect("plain loop row");
        assert_eq!(description_column(plain_row), Some(32));
    }

    /// The Quick Start box used to be drawn without a right border, with rows
    /// 71/73/75 columns wide and a one-column drift on the `fill` entry.
    #[test]
    fn test_quick_start_box_is_closed_and_padded() {
        let help = generate_help();
        let mut frame: Vec<&str> = Vec::new();
        for line in help.lines() {
            if line.starts_with('╔') {
                frame.push(line);
                continue;
            }
            if frame.is_empty() {
                continue;
            }
            frame.push(line);
            if line.starts_with('╚') {
                break;
            }
        }
        assert!(frame.len() >= 8, "Quick Start box not found:\n{help}");
        assert!(
            frame[0].starts_with("╔══ Quick Start "),
            "bad box header: {}",
            frame[0]
        );
        assert!(
            frame[0].ends_with('╗'),
            "box top border is not closed: {}",
            frame[0]
        );
        assert!(
            frame.last().unwrap().ends_with('╝'),
            "box bottom border is not closed: {}",
            frame.last().unwrap()
        );

        let width = display_width(frame[0]);
        for line in &frame {
            assert_eq!(
                display_width(line),
                width,
                "box rows must all be {width} columns wide: {line}"
            );
            assert!(
                line.starts_with('║') || line.starts_with('╔') || line.starts_with('╚'),
                "box row must open with a border: {line}"
            );
            assert!(
                line.ends_with('║') || line.ends_with('╗') || line.ends_with('╝'),
                "box row must close with a border: {line}"
            );
        }
    }

    #[test]
    fn test_help_output_respects_the_line_width_budget() {
        let budget = help_width();
        for (label, output) in [
            ("generate_help", generate_help()),
            ("generate_quick_reference", generate_quick_reference()),
        ] {
            for line in output.lines() {
                assert!(
                    display_width(line) <= budget,
                    "{label} line is {} columns wide (budget {budget}): {line}",
                    display_width(line)
                );
            }
        }
    }

    /// `COLUMNS` drives the help budget (it used to be ignored entirely: 145 of
    /// 377 reference lines were wider than 80 columns, so an 80-column terminal
    /// wrapped them and collapsed the aligned description column).
    #[test]
    fn test_help_width_follows_columns_and_clamps() {
        assert_eq!(width_from_columns(None), MAX_LINE_WIDTH);
        assert_eq!(width_from_columns(Some("garbage")), MAX_LINE_WIDTH);
        assert_eq!(width_from_columns(Some(" 110 ")), 110);
        // Below the floor the Quick Start box (76 columns) no longer fits.
        assert_eq!(width_from_columns(Some("40")), MIN_HELP_WIDTH);
        assert_eq!(width_from_columns(Some("9999")), MAX_HELP_WIDTH);
    }

    /// The quick reference is the surface a terminal user sees first, so it also
    /// has to fit the narrowest budget the renderer accepts.
    #[test]
    fn test_quick_reference_fits_the_narrowest_budget() {
        let narrowest = generate_quick_reference();
        // The quick reference is rendered at the active budget; every line must
        // stay inside `MIN_HELP_WIDTH` by construction, so a wide terminal only
        // changes the table columns, never the minimum.
        for line in narrowest.lines() {
            assert!(
                display_width(line) <= MAX_HELP_WIDTH,
                "quick-reference line exceeds the widest budget: {line}"
            );
        }
    }

    /// Every per-command page, not just the overview: hand-written note blocks
    /// were pushed as single un-wrapped strings, so `--help htmlsnapshot` had a
    /// 502-column line and `--help open` two over-wide ones.
    ///
    /// Example commands are exempt: an inline X-SQL payload cannot be wrapped
    /// into the budget without breaking the copy-paste one-liner the example
    /// exists to provide.
    #[test]
    fn test_every_command_help_respects_the_line_width_budget() {
        let budget = help_width();
        let mut offenders: Vec<String> = Vec::new();
        for cmd in all_commands() {
            let help = generate_command_help(&cmd);
            let mut in_examples = false;
            for line in help.lines() {
                if line == "Examples:" {
                    in_examples = true;
                    continue;
                }
                if in_examples {
                    // Examples run to the end of the section: indented lines
                    // and blank lines belong to it, anything else starts a
                    // new section.
                    if line.is_empty() || line.starts_with("  ") {
                        continue;
                    }
                    in_examples = false;
                }
                if display_width(line) > budget {
                    offenders.push(format!(
                        "'{}' ({} columns): {line}",
                        public_command_name(cmd.name),
                        display_width(line)
                    ));
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "help lines over the {budget}-column budget:\n  {}",
            offenders.join("\n  ")
        );
    }

    /// The category index and the alias table must agree with the sections that
    /// actually render: the printed help used to advertise `nav, extract,
    /// session, kb, agent, swarm`, of which `session` resolved to an arbitrary
    /// slice of the `sessionstorage-*` family (prefix match won over the alias).
    #[test]
    fn test_every_advertised_category_and_alias_resolves() {
        let index = category_index_lines().join("\n");
        for (name, _title) in CATEGORY_TITLES {
            if commands_in_category(name).is_empty() {
                continue;
            }
            assert!(
                index.contains(name),
                "category '{name}' has commands but is missing from the category index"
            );
        }

        for (alias, canonical) in CATEGORY_ALIASES {
            let resolved = resolve_category_alias(alias).expect("alias must resolve");
            assert_eq!(&resolved, canonical, "alias {alias} resolved to {resolved}");
            assert!(
                !commands_in_category(canonical).is_empty(),
                "alias '{alias}' points at category '{canonical}', which has no visible commands"
            );
        }
    }

    #[test]
    fn test_global_options_are_documented_in_help_and_json() {
        let help = generate_help();
        let json = generate_help_json(None);
        for opt in GLOBAL_OPTIONS {
            assert!(
                help.contains(opt.flags),
                "global option '{}' is missing from the printed help",
                opt.flags
            );
            assert!(
                json.contains(&format!("\"{}\"", opt.json_key)),
                "global option '{}' is missing from --help-json",
                opt.json_key
            );
        }
        // Options that had gone undocumented in one surface or the other.
        for flag in ["--pretty", "--proxy <url>", "-s, --session <name>", "-h, --help"] {
            assert!(help.contains(flag), "{flag} missing from the printed help");
        }
        for flag in ["--pretty", "--proxy", "-h, --help", "-v, --version"] {
            assert!(json.contains(flag), "{flag} missing from --help-json");
        }
    }

    #[test]
    fn test_listing_description_keeps_the_first_sentence_and_truncates() {
        assert_eq!(
            listing_description("Do a thing. Then do another thing."),
            "Do a thing."
        );
        assert_eq!(listing_description("No period here"), "No period here");
        // Trailing newlines / paragraphs are dropped
        assert_eq!(
            listing_description("First line. \nSecond paragraph."),
            "First line."
        );

        let long = format!("{} and then a tail.", "lorem ipsum dolor sit amet ".repeat(5));
        let short = listing_description(&long);
        assert!(short.ends_with('…'), "long text should be truncated: {short}");
        assert!(
            display_width(&short) <= LISTING_DESC_WIDTH + 2,
            "truncated description is {} columns wide: {short}",
            display_width(&short)
        );
        assert!(
            !short.contains("  …"),
            "truncation left a dangling space: {short}"
        );
    }

    /// The `set` summary used to truncate to a dangling "`set …", hiding
    /// `set media` and `set device` from the primary discovery surface.
    #[test]
    fn test_listing_description_never_cuts_inside_a_backticked_item() {
        let with_backticks = "Emulate browser capabilities via Chrome DevTools Protocol: \
                              `set geo`, `set offline`, `set headers`, `set media`, or `set device`";
        let short = listing_description(with_backticks);
        assert!(short.ends_with('…'), "expected truncation: {short}");
        assert_eq!(
            short.matches('`').count() % 2,
            0,
            "truncation left an unclosed backtick: {short}"
        );
        assert!(
            !short.trim_end_matches('…').trim_end().ends_with("`set"),
            "truncation left a partial item: {short}"
        );
    }

    #[test]
    fn test_set_summary_names_every_mode_within_the_listing_width() {
        let cmd = crate::commands::commands_map()
            .remove("set")
            .expect("set command");
        let summary = listing_description(cmd.description);
        for mode in ["geo", "offline", "headers", "media", "device"] {
            assert!(
                summary.contains(mode),
                "the `set` summary hides the '{mode}' mode: {summary}"
            );
        }
        assert!(
            !summary.ends_with('…'),
            "the `set` summary must survive the listing width untruncated: {summary}"
        );
    }

    /// `--help-json "is visible"` used to answer
    /// `{"error":"Unknown command: is visible"}` although `--help "is visible"`
    /// worked: the JSON path resolved only the internal hyphenated key.
    #[test]
    fn test_help_json_accepts_every_command_name_spelling() {
        for (typed, expected) in [
            ("is visible", "is-visible"),
            ("is-visible", "is-visible"),
            ("htmlsnapshot get", "htmlsnapshot-get"),
            ("network requests", "network-requests"),
            ("tab list", "tab-list"),
            ("tab-list", "tab-list"),
            ("cookie get", "cookie-get"),
            ("state save", "state-save"),
            ("SET", "set"),
        ] {
            assert_eq!(
                resolve_command_name(typed),
                Some(expected),
                "'{typed}' must resolve to '{expected}'"
            );
            let json = generate_help_json(Some(typed));
            assert!(
                !json.contains("\"error\""),
                "--help-json rejected '{typed}': {json}"
            );
            assert!(
                json.contains(&format!("\"name\": \"{expected}\"")),
                "--help-json '{typed}' returned the wrong command: {json}"
            );
        }
        // An unknown name still reports an error payload (exit code is main.rs's).
        assert!(generate_help_json(Some("no-such-command")).contains("\"error\""));
    }

    /// The advertised alias table must contain no dead entry: an alias whose
    /// name is also an exact command can never fire, because an exact command
    /// always wins when help resolves a target (`crawl=swarm` was one).
    #[test]
    fn test_every_category_alias_can_actually_fire() {
        let commands = crate::commands::commands_map();
        for (alias, canonical) in CATEGORY_ALIASES {
            assert!(
                !commands.contains_key(*alias),
                "alias '{alias}' is shadowed by the command of the same name, so it can never fire"
            );
            assert_eq!(
                resolve_category_alias(alias),
                Some(*canonical),
                "alias '{alias}' does not resolve to '{canonical}'"
            );
        }
        // The dead entry's removal must not orphan the advertised list.
        assert!(
            !CATEGORY_ALIASES.iter().any(|(alias, _)| *alias == "crawl"),
            "`crawl` is an exact command, so it cannot be a category alias"
        );
    }

    /// Git Bash users cannot discover the wrapper rule from the CLI itself: the
    /// top-level help never mentioned bash, MSYS or ./b4w.sh.
    #[test]
    fn test_top_level_help_documents_the_git_bash_wrapper() {
        let help = generate_help();
        assert!(help.contains("./b4w.sh"), "b4w.sh is not named in `help`");
        assert!(
            help.contains("MSYS2_ARG_CONV_EXCL"),
            "the env-var escape hatch is not named in `help`"
        );
        assert!(
            help.to_lowercase().contains("git bash"),
            "`help` never mentions Git Bash"
        );
    }

    /// `crawl --help` showed `-olp "/product/"`, the one shape that cannot run
    /// through ./b4w.ps1 from Git Bash.
    #[test]
    fn test_crawl_help_is_runnable_on_git_bash() {
        let cmd = crate::commands::commands_map()
            .remove("crawl")
            .expect("crawl command");
        let help = generate_command_help(&cmd);
        assert!(
            help.contains("./b4w.sh") && help.contains("MSYS2_ARG_CONV_EXCL"),
            "crawl help must carry the Git Bash note"
        );
        for line in help.lines() {
            if !line.trim_start().starts_with("browser4-cli crawl") {
                continue;
            }
            assert!(
                !line.contains("-olp \"/"),
                "this documented crawl command cannot run on Git Bash: {line}"
            );
        }
        assert!(
            help.contains("-olp \"product/\""),
            "the slash-free -olp form must appear as the runnable example"
        );
    }

    /// Every element command whose selectors the driver resolves inside the
    /// selected frame must say so in its own help page.
    #[test]
    fn test_frame_scoped_commands_document_their_scope() {
        let commands = crate::commands::commands_map();
        for name in FRAME_SCOPED_COMMANDS {
            let cmd = commands.get(*name).unwrap_or_else(|| panic!("{name} exists"));
            let help = generate_command_help(cmd);
            assert!(
                help.contains("frame selected by `frame`"),
                "`help {name}` never mentions frame scoping:\n{help}"
            );
        }
    }

    #[test]
    fn test_assertion_help_documents_the_exit_code_contract() {
        let commands = crate::commands::commands_map();
        for name in ["is-visible", "is-enabled", "is-checked"] {
            let cmd = commands.get(name).unwrap();
            let help = generate_command_help(cmd);
            assert!(
                help.contains("--fail-on-false"),
                "`help {name}` does not offer --fail-on-false:\n{help}"
            );
            assert!(
                help.contains("Exit code: 0 whether the result is true or false"),
                "`help {name}` does not document the exit-code contract:\n{help}"
            );
        }
    }

    /// The prose this round added must obey the help line budget.
    ///
    /// Only the new prose is checked: the pre-existing blocks and option
    /// descriptions wrap at the file's older 120-column budget, so tightening
    /// this test over every page would fail on text this round did not touch.
    #[test]
    fn test_new_help_prose_stays_within_the_line_width() {
        let commands = crate::commands::commands_map();

        // The `set` and assertion Notes sections are new in full.
        for name in ["set", "is-visible", "is-enabled", "is-checked"] {
            let cmd = commands.get(name).unwrap_or_else(|| panic!("{name} exists"));
            let help = generate_command_help(cmd);
            let mut in_notes = false;
            for line in help.lines() {
                if PROSE_SECTIONS.contains(&line) {
                    in_notes = line == "Notes:";
                    continue;
                }
                if !in_notes {
                    continue;
                }
                if !line.starts_with("  ") && !line.trim().is_empty() {
                    in_notes = false;
                    continue;
                }
                assert!(
                    display_width(line) <= 100,
                    "`help {name}` has a {}-column prose line: {line}",
                    display_width(line)
                );
            }
        }

        // The shared frame-scope bullet is one line on every scoped page.
        assert!(
            display_width(FRAME_SCOPE_NOTE) + 4 <= 100,
            "the frame-scope note does not fit the line budget: {FRAME_SCOPE_NOTE}"
        );

        // The Git Bash guidance is prose, so every line must fit the budget.
        for line in GIT_BASH_HELP_LINES {
            assert!(
                display_width(line) + 2 <= 100,
                "Git Bash guidance exceeds the line budget: {line}"
            );
        }
        for line in GIT_BASH_CRAWL_NOTE {
            assert!(
                display_width(line) <= 100,
                "Git Bash guidance exceeds the line budget: {line}"
            );
        }
        // ... and the crawl example must be the slash-free form.
        for line in generate_command_help(commands.get("crawl").unwrap()).lines() {
            if line.trim_start().starts_with("browser4-cli crawl") {
                assert!(
                    display_width(line) <= 100,
                    "a documented crawl example exceeds the line budget: {line}"
                );
            }
        }
    }

    /// The quick reference must use the real signatures: `scroll` takes a
    /// direction and a pixel count (not raw deltas), and `screenshot` takes an
    /// element ref while the output file goes to `-o`.
    #[test]
    fn test_quick_reference_matches_real_command_signatures() {
        let qr = generate_quick_reference();
        assert!(qr.contains("scroll <direction> <pixels>"), "{qr}");
        assert!(!qr.contains("<dx> <dy>"), "scroll is not a delta-x/delta-y command");
        assert!(qr.contains("screenshot [ref]"), "{qr}");
        assert!(!qr.contains("screenshot [file]"), "screenshot takes an element ref, not a file");
    }

    /// A parent command's page must list its family. `config` never mentioned
    /// `config get|set|delete`, `crawl` never mentioned `crawl resume` — the
    /// subcommands were only visible in the top-level reference, which is not
    /// where someone who already typed the parent command looks.
    #[test]
    fn test_parent_command_pages_list_their_subcommands() {
        let mut missing: Vec<String> = Vec::new();
        for cmd in all_commands() {
            if cmd.hidden {
                continue;
            }
            let subs = subcommands_of(&cmd);
            if subs.is_empty() {
                continue;
            }
            let help = generate_command_help(&cmd);
            let parent = public_command_name(cmd.name);
            if !help.contains("Subcommands:") {
                missing.push(format!("{parent} ({} subcommands)", subs.len()));
                continue;
            }
            for sub in subs {
                let name = public_command_name(sub.name);
                assert!(
                    help.contains(name),
                    "help for '{parent}' lists a Subcommands section but omits '{name}'"
                );
            }
        }
        assert!(
            missing.is_empty(),
            "parent commands whose help omits the subcommand family:\n  {}",
            missing.join("\n  ")
        );
    }

    /// The ★ commands are the ones a new user reaches for first, so each must
    /// carry at least one copy-pasteable example — nine of them used to have a
    /// usage line and nothing else.
    #[test]
    fn test_high_frequency_commands_show_examples() {
        let mut missing: Vec<String> = Vec::new();
        for cmd in all_commands() {
            if !is_high_frequency_command(cmd.name) {
                continue;
            }
            if !generate_command_help(&cmd).contains("Examples:") {
                missing.push(public_command_name(cmd.name).to_string());
            }
        }
        assert!(
            missing.is_empty(),
            "high-frequency commands without an Examples section: {}",
            missing.join(", ")
        );
    }

    #[test]
    fn test_help_hint_names_the_public_command() {
        assert_eq!(
            help_hint("crawl-status"),
            "Run `browser4-cli --help crawl status` for the options and examples."
        );
        assert!(help_hint("fill").contains("--help fill"));
        assert!(help_hint("htmlsnapshot-get").contains("--help htmlsnapshot get"));
        // A formerly hyphenated command points at its spaced spelling too.
        assert_eq!(
            help_hint("tab-list"),
            "Run `browser4-cli --help tab list` for the options and examples."
        );
        assert_eq!(
            help_hint("cookie-get"),
            "Run `browser4-cli --help cookie get` for the options and examples."
        );
    }

    /// The reference prints the public name, and every formerly hyphenated
    /// command now prints the spaced form there. The kebab spelling stays a
    /// working alias (`tab-list`), it is just no longer the recommended one.
    ///
    /// `profile-import` is the one deliberate exception: its spaced form
    /// `profile import` is a plugin-declared CLI command (`ToolSpec.cliName`),
    /// which the dispatcher resolves before the built-in, so advertising the
    /// built-in under that spelling would point at the declared command.
    #[test]
    fn test_public_command_names_are_spaced() {
        for cmd in all_commands() {
            let public = public_command_name(cmd.name);
            if cmd.name == "profile-import" {
                continue;
            }
            assert!(
                !public.contains('-'),
                "'{}' is still displayed with a hyphen: '{public}'",
                cmd.name
            );
        }
    }

    /// `--examples` answers from the binary when the backend is unavailable, so
    /// the extractor must return exactly what the help page prints.
    #[test]
    fn test_command_examples_extracts_the_help_page_examples() {
        let fill = command_examples("fill");
        assert_eq!(
            fill,
            vec![
                "  browser4-cli fill e3 \"ada@example.com\"",
                "  browser4-cli fill \"#search\" \"browser4\" --submit",
                "  browser4-cli fill e9 \"hello\" --verify",
            ]
        );
        assert!(
            command_examples("goto").iter().any(|l| l.contains("browser4-cli goto")),
            "goto ships built-in examples"
        );
        assert!(command_examples("no-such-command").is_empty());
        assert!(
            command_examples("table").is_empty(),
            "an unknown command must yield nothing"
        );
    }

    /// Example lines exactly as the rendered page prints them, group-separating
    /// blank lines included.
    ///
    /// Independent of [`command_examples`] on purpose: the extractor used to
    /// stop at the first blank line, so `snapshot --help` listed 12 example
    /// groups while `snapshot --help --examples` printed 1. Comparing against a
    /// fresh walk of the rendered page is what keeps those two in agreement.
    fn rendered_examples(page: &str) -> Vec<String> {
        let mut collected: Vec<String> = Vec::new();
        let mut in_examples = false;
        for line in page.lines() {
            if line == "Examples:" {
                in_examples = true;
                collected.clear(); // the last section on a page wins
                continue;
            }
            if !in_examples {
                continue;
            }
            if line.trim().is_empty() {
                if !collected.is_empty() {
                    collected.push(String::new());
                }
                continue;
            }
            if !line.starts_with("  ") {
                break;
            }
            collected.push(line.to_string());
        }
        while collected.last().is_some_and(|line| line.trim().is_empty()) {
            collected.pop();
        }
        collected
    }

    /// Extraction and rendering must not drift: every example line the page
    /// prints — all groups, not just the first — must come back from
    /// `command_examples`.
    #[test]
    fn test_command_examples_agree_with_the_rendered_pages() {
        let mut offenders: Vec<String> = Vec::new();
        for cmd in all_commands() {
            let page = generate_command_help(&cmd);
            let extracted = command_examples(cmd.name);
            let expected = rendered_examples(&page);
            if extracted != expected {
                offenders.push(format!(
                    "{}: extracted {} line(s), page renders {} ({extracted:?} vs {expected:?})",
                    public_command_name(cmd.name),
                    extracted.len(),
                    expected.len()
                ));
                continue;
            }
            for line in &extracted {
                if line.trim().is_empty() {
                    continue;
                }
                if !line.starts_with("  ") || line.trim() == "Examples:" {
                    offenders.push(format!(
                        "{}: bad example line {line:?}",
                        public_command_name(cmd.name)
                    ));
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "examples extraction drifted from the rendered help:\n  {}",
            offenders.join("\n  ")
        );
    }

    /// Every visible command ships examples: the issue-#634 review counted 92
    /// visible commands whose page had none while the page still promised
    /// `--help --examples`.
    #[test]
    fn test_every_visible_command_ships_examples() {
        let mut missing: Vec<String> = Vec::new();
        for cmd in all_commands() {
            if cmd.hidden {
                continue;
            }
            if command_examples(cmd.name).is_empty() {
                missing.push(public_command_name(cmd.name).to_string());
            }
        }
        assert!(
            missing.is_empty(),
            "visible commands whose help page has no Examples section: {}",
            missing.join(", ")
        );
    }

    /// A page either has examples and points at `--help --examples`, or says
    /// there are none. The pointer must never promise what the page lacks.
    #[test]
    fn test_examples_pointer_matches_the_page() {
        let mut offenders: Vec<String> = Vec::new();
        for cmd in all_commands() {
            let page = generate_command_help(&cmd);
            let has_examples = page_has_examples(&page.lines().map(str::to_string).collect::<Vec<_>>());
            let advertises = page.contains("Runnable examples:");
            let says_none = page.contains("No examples are bundled");
            if has_examples != advertises {
                offenders.push(format!(
                    "{}: examples={has_examples} but advertises={advertises}",
                    public_command_name(cmd.name)
                ));
            }
            if !has_examples && !says_none {
                offenders.push(format!(
                    "{}: no examples and no explanation",
                    public_command_name(cmd.name)
                ));
            }
        }
        assert!(
            offenders.is_empty(),
            "help pages that misdescribe their examples:\n  {}",
            offenders.join("\n  ")
        );
    }

    /// One section of each kind per page. `loop` used to print two `Notes:` and
    /// two `Examples:` blocks with overlapping content.
    #[test]
    fn test_command_pages_do_not_repeat_prose_sections() {
        let mut offenders: Vec<String> = Vec::new();
        for cmd in all_commands() {
            let page = generate_command_help(&cmd);
            for header in ["Examples:", "Notes:", "Arguments:", "Options:"] {
                let count = page.lines().filter(|line| *line == header).count();
                if count > 1 {
                    offenders.push(format!(
                        "{}: {header} appears {count} times",
                        public_command_name(cmd.name)
                    ));
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "help pages with a duplicated section:\n  {}",
            offenders.join("\n  ")
        );
    }

    /// `Arguments:` and `Options:` are separate blocks; without the blank line
    /// the first option reads as another argument (79 pages did this).
    #[test]
    fn test_arguments_and_options_are_separated_by_a_blank_line() {
        let mut offenders: Vec<String> = Vec::new();
        for cmd in all_commands() {
            let page = generate_command_help(&cmd);
            let lines: Vec<&str> = page.lines().collect();
            let Some(options_at) = lines.iter().position(|line| *line == "Options:") else {
                continue;
            };
            if !lines[..options_at].contains(&"Arguments:") {
                continue;
            }
            if lines.get(options_at.wrapping_sub(1)) != Some(&"") {
                offenders.push(public_command_name(cmd.name).to_string());
            }
        }
        assert!(
            offenders.is_empty(),
            "'Options:' is not separated from 'Arguments:' on: {}",
            offenders.join(", ")
        );
    }

    /// An example is a command a reader pastes as one line: it must start with
    /// `browser4-cli`, carry balanced quotes, and never be a wrapped
    /// continuation of the previous line.
    #[test]
    fn test_example_lines_are_complete_commands() {
        let mut offenders: Vec<String> = Vec::new();
        for cmd in all_commands() {
            let page = generate_command_help(&cmd);
            for line in example_command_lines(&page) {
                if !line.contains("browser4-cli ") {
                    offenders.push(format!(
                        "{}: example is not a browser4-cli invocation: {line}",
                        public_command_name(cmd.name)
                    ));
                }
                if unescaped_quote_count(&line, '"') % 2 != 0 {
                    offenders.push(format!(
                        "{}: unbalanced double quote (wrapped example?): {line}",
                        public_command_name(cmd.name)
                    ));
                }
                if unescaped_quote_count(&line, '\'') % 2 != 0 {
                    offenders.push(format!(
                        "{}: unbalanced single quote (wrapped example?): {line}",
                        public_command_name(cmd.name)
                    ));
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "example blocks that cannot be pasted:\n  {}",
            offenders.join("\n  ")
        );
    }

    /// Every command name and flag used in a documented example must exist:
    /// the issue-#634 review checked the 331 example lines by hand, this test
    /// keeps them honest.
    #[test]
    fn test_examples_only_use_real_commands_and_flags() {
        let mut offenders: Vec<String> = Vec::new();
        for cmd in all_commands() {
            for line in example_command_lines(&generate_command_help(&cmd)) {
                match resolve_example_command(&line) {
                    None => offenders.push(format!(
                        "{}: example names no known command: {line}",
                        public_command_name(cmd.name)
                    )),
                    Some(target) => {
                        for flag in example_flags(&line) {
                            if !example_flag_exists(&target, &flag) {
                                offenders.push(format!(
                                    "{}: example uses undeclared flag '{}': {line}",
                                    public_command_name(cmd.name),
                                    flag
                                ));
                            }
                        }
                    }
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "documented examples that would fail if pasted:\n  {}",
            offenders.join("\n  ")
        );
    }

    /// Every static example list belongs to a real command (a renamed command
    /// would otherwise ship examples nobody can reach).
    #[test]
    fn test_static_examples_target_real_commands() {
        let names: Vec<&str> = all_commands().iter().map(|cmd| cmd.name).collect();
        for (name, _) in CLI_EXAMPLES {
            assert!(
                names.contains(name),
                "CLI_EXAMPLES lists examples for unknown command '{name}'"
            );
        }
    }

    /// Split an example line into shell-like tokens: quoted values stay one
    /// token, and quote characters are dropped.
    fn example_tokens(line: &str) -> Vec<String> {
        let mut tokens: Vec<String> = Vec::new();
        let mut current = String::new();
        let mut quote: Option<char> = None;
        let mut escaped = false;
        for ch in line.chars() {
            if escaped {
                current.push(ch);
                escaped = false;
                continue;
            }
            match quote {
                Some(q) => {
                    if ch == '\\' && q == '"' {
                        escaped = true;
                    } else if ch == q {
                        quote = None;
                    } else {
                        current.push(ch);
                    }
                }
                None => {
                    if ch == '"' || ch == '\'' {
                        quote = Some(ch);
                    } else if ch.is_whitespace() {
                        if !current.is_empty() {
                            tokens.push(std::mem::take(&mut current));
                        }
                    } else {
                        current.push(ch);
                    }
                }
            }
        }
        if !current.is_empty() {
            tokens.push(current);
        }
        tokens
    }

    /// Global flags accepted on either side of the command, and whether they
    /// take a value (so resolution can skip the value too).
    fn global_flag_takes_value(flag: &str) -> Option<bool> {
        match flag {
            "-s" | "--session" | "--server" | "--timeout" | "--proxy" | "--help-json" => Some(true),
            "--json" | "-q" | "--quiet" | "--pretty" | "-tip" | "--show-tip" | "-h" | "--help"
            | "-v" | "--version" | "--examples" => Some(false),
            _ => None,
        }
    }

    /// The command an example line invokes, resolved by longest public-name
    /// match after any leading global flags.
    fn resolve_example_command(line: &str) -> Option<CommandDef> {
        let tokens = example_tokens(line);
        let start = tokens.iter().position(|token| token == "browser4-cli")? + 1;
        let mut rest = &tokens[start..];
        while let Some(flag) = rest.first() {
            match global_flag_takes_value(flag) {
                Some(takes_value) => {
                    rest = &rest[1..];
                    if takes_value {
                        rest = rest.get(1..).unwrap_or(&[]);
                    }
                }
                None => break,
            }
        }
        let words: Vec<&str> = rest.iter().map(String::as_str).collect();
        all_commands()
            .into_iter()
            .filter_map(|cmd| {
                let public = public_command_name(cmd.name);
                let public_words: Vec<&str> = public.split(' ').collect();
                if words.len() >= public_words.len() && words[..public_words.len()] == public_words[..] {
                    Some((public_words.len(), cmd))
                } else {
                    None
                }
            })
            .max_by_key(|(len, _)| *len)
            .map(|(_, cmd)| cmd)
    }

    /// The example lines of a page that are actual commands: group comments
    /// dropped, heredoc bodies skipped, trailing shell comments stripped.
    fn example_command_lines(page: &str) -> Vec<String> {
        let mut commands: Vec<String> = Vec::new();
        let mut heredoc: Option<String> = None;
        for line in rendered_examples(page) {
            let trimmed = line.trim();
            if let Some(delimiter) = &heredoc {
                if trimmed == delimiter {
                    heredoc = None;
                }
                continue;
            }
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some(delimiter) = heredoc_delimiter(trimmed) {
                heredoc = Some(delimiter);
                commands.push(trimmed.to_string());
                continue;
            }
            let command = strip_shell_comment(trimmed);
            if !command.trim().is_empty() {
                commands.push(command.trim().to_string());
            }
        }
        commands
    }

    /// The delimiter of a heredoc opened on this line (`<< 'EOF'`, `<<EOF`).
    fn heredoc_delimiter(line: &str) -> Option<String> {
        let at = line.find("<<")?;
        let rest = line[at + 2..].trim_start();
        let rest = rest.strip_prefix('-').unwrap_or(rest).trim_start();
        let rest = rest.trim_start_matches(['\'', '"']);
        let end = rest
            .find(|ch: char| ch.is_whitespace() || ch == '\'' || ch == '"')
            .unwrap_or(rest.len());
        (end > 0).then(|| rest[..end].to_string())
    }

    /// Drop a trailing shell comment (`# …`) that is not inside quotes, so a
    /// flag explained in an example's comment is not validated as if the
    /// command used it.
    fn strip_shell_comment(line: &str) -> String {
        let mut quote: Option<char> = None;
        let mut escaped = false;
        let mut previous_was_space = true;
        for (index, ch) in line.char_indices() {
            if escaped {
                escaped = false;
                previous_was_space = ch.is_whitespace();
                continue;
            }
            match quote {
                Some(q) => {
                    if ch == '\\' && q == '"' {
                        escaped = true;
                    } else if ch == q {
                        quote = None;
                    }
                }
                None => {
                    if ch == '"' || ch == '\'' {
                        quote = Some(ch);
                    } else if ch == '#' && previous_was_space {
                        return line[..index].to_string();
                    }
                }
            }
            previous_was_space = ch.is_whitespace();
        }
        line.to_string()
    }

    /// Long and short flags passed to `browser4-cli` itself: shell separators
    /// (a pipeline's `jq -c`) and the `--` separator excluded.
    fn example_flags(line: &str) -> Vec<String> {
        let tokens = example_tokens(line);
        let Some(start) = tokens.iter().position(|token| token == "browser4-cli") else {
            return Vec::new();
        };
        let mut flags: Vec<String> = Vec::new();
        for token in &tokens[start + 1..] {
            if matches!(
                token.as_str(),
                "|" | "||" | "&&" | ";" | ">" | ">>" | "<" | "&"
            ) {
                break;
            }
            // `--count=3` documents the `--count` option.
            let token = token.split('=').next().unwrap_or(token);
            let is_long = token.starts_with("--") && token != "--";
            let is_short = token.starts_with('-')
                && !token.starts_with("--")
                && token.len() == 2
                && token.as_bytes()[1].is_ascii_alphanumeric();
            if is_long || is_short {
                flags.push(token.to_string());
            }
        }
        flags
    }

    /// True when `flag` is declared by the command or is a global flag.
    fn example_flag_exists(cmd: &CommandDef, flag: &str) -> bool {
        let declared = cmd.options.iter().any(|option| {
            let name = option.name.split(' ').next().unwrap_or(option.name);
            let long = format!("--{name}");
            let short = option.short.map(|short| format!("-{short}"));
            flag == long || short.as_deref() == Some(flag)
        });
        if declared {
            return true;
        }
        GLOBAL_OPTIONS.iter().any(|option| {
            option
                .flags
                .split(',')
                .map(str::trim)
                .map(|part| part.split(' ').next().unwrap_or(part))
                .any(|declared| declared == flag)
        }) || flag == "--examples"
    }

    /// Count `quote` characters that are not backslash-escaped.
    fn unescaped_quote_count(text: &str, quote: char) -> usize {
        let mut count = 0;
        let mut escaped = false;
        for ch in text.chars() {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
            } else if ch == quote {
                count += 1;
            }
        }
        count
    }

    /// Every `See also:` document must actually ship inside the binary — a
    /// renamed or deleted reference would otherwise leave help pages pointing
    /// at a file `skills get --full` never prints.
    #[test]
    fn test_command_references_exist_in_the_bundled_skill() {
        let bundled: Vec<&str> = crate::skills::all_skill_files()
            .iter()
            .map(|f| f.rel_path)
            .collect();
        assert!(
            !bundled.is_empty(),
            "no skill files are bundled — build.rs did not embed skills/"
        );

        let mut missing: Vec<String> = Vec::new();
        for (command, docs) in COMMAND_REFERENCES {
            for doc in *docs {
                let wanted = format!("browser4-cli/references/{doc}");
                if !bundled.contains(&wanted.as_str()) {
                    missing.push(format!("{command} → {wanted}"));
                }
            }
        }
        assert!(
            missing.is_empty(),
            "help points at reference documents that are not bundled:\n  {}",
            missing.join("\n  ")
        );
    }

    /// The long form wins for nested commands: `htmlsnapshot query` must get
    /// the X-SQL documents, not just the generic htmlsnapshot one.
    #[test]
    fn test_references_render_on_the_command_page() {
        assert_eq!(
            references_for("htmlsnapshot-query"),
            &["htmlsnapshot.md", "x-sql.md", "x-sql-dom-load-select.md"]
        );
        assert_eq!(references_for("htmlsnapshot"), &["htmlsnapshot.md"]);
        assert!(references_for("goto").contains(&"quick-patterns.md"));
        assert!(references_for("no-such-command").is_empty());

        let cmds = all_commands();
        let snapshot = cmds.iter().find(|c| c.name == "snapshot").unwrap();
        let page = generate_command_help(snapshot);
        assert!(page.contains("See also: references/snapshot.md"), "{page}");
        assert!(
            page.contains("`browser4-cli skills get browser4-cli --full`"),
            "the pointer must say how to read them: {page}"
        );

        // A command without references must not grow an empty section.
        let reload = cmds.iter().find(|c| c.name == "reload").unwrap();
        assert!(!generate_command_help(reload).contains("See also:"));
    }

    /// Hidden commands have working help pages but are absent from the category
    /// list, so the reference has to name their families — otherwise nothing in
    /// `--help` ever mentions `code`, `act`, or `skills get`.
    #[test]
    fn test_hidden_command_families_are_listed_and_reachable() {
        let help = generate_help();
        let start = help
            .find("── Hidden commands")
            .unwrap_or_else(|| panic!("no hidden-commands section:\n{help}"));
        let section = &help[start..];

        let groups = hidden_command_groups();
        assert!(!groups.is_empty(), "the CLI has hidden commands to advertise");
        for group in &groups {
            // The pointer must be `hidden:<prefix>`: a bare `--help config` /
            // `--help skills` is answered by the *visible command* of that name,
            // so the advertised family listing never appeared.
            let pointer = format!("browser4-cli --help hidden:{}", group.prefix);
            assert!(
                section.contains(&pointer),
                "hidden family '{}' is not advertised:\n{section}",
                group.prefix
            );
            // ... and the advertised target must itself resolve to a listing.
            let family = classify_hidden_family(&group.prefix);
            assert!(
                family > 0,
                "'{}' would not list anything",
                pointer
            );
        }

        // Hidden commands stay out of the category listing itself.
        let categories_end = help.find("── Hidden commands").unwrap();
        let categories = &help[..categories_end];
        for cmd in all_commands().into_iter().filter(|c| c.hidden) {
            let public = public_command_name(cmd.name);
            assert!(
                !categories.contains(&format!("\n  {public} ")),
                "'{public}' is hidden but appears in the category listing"
            );
        }
    }

    /// Number of hidden commands `--help hidden:<prefix>` would list.
    fn classify_hidden_family(prefix: &str) -> usize {
        all_commands()
            .iter()
            .filter(|c| {
                c.hidden
                    && (public_command_name(c.name) == prefix
                        || public_command_name(c.name).starts_with(&format!("{prefix} ")))
            })
            .count()
    }

    /// `--help-json` and the printed reference must document the same
    /// environment variables: they used to be two hand-written lists of two
    /// entries, and neither named the defaults behind `-s` / `--server`.
    #[test]
    fn test_environment_variables_are_documented_in_help_and_json() {
        let help = generate_help();
        let json = generate_help_json(None);
        for var in ENVIRONMENT_VARIABLES {
            assert!(
                help.contains(var.name),
                "{} is missing from the printed help",
                var.name
            );
            assert!(
                json.contains(&format!("\"{}\"", var.name)),
                "{} is missing from --help-json",
                var.name
            );
        }
        for name in ["BROWSER4_CLI_SESSION", "BROWSER4_CLI_SERVER"] {
            assert!(help.contains(name), "{name} is not documented: it defaults the global flags");
        }
    }

    /// The `Dev mode:` line is a source-checkout hint. A released binary has no
    /// checkout to run from, so the line is not printed there.
    #[test]
    fn test_dev_mode_line_is_only_printed_for_a_checkout() {
        let line = dev_mode_line(true).expect("a checkout gets the hint");
        assert!(line.starts_with("Dev mode: cargo run"), "{line}");
        assert!(
            dev_mode_line(false).is_none(),
            "a released build must not tell users to run cargo"
        );
    }

    /// Shadowed category names are reachable through the explicit forms the
    /// reference advertises.
    #[test]
    fn test_category_index_advertises_the_explicit_forms() {
        let index = category_index_lines().join("\n");
        assert!(index.contains("--help category:<name>"), "{index}");
        assert!(index.contains("category:install"), "{index}");
    }

    /// A workflow comment moves to its own line instead of pushing the row past
    /// the terminal width.
    #[test]
    fn test_workflow_comment_wraps_instead_of_overflowing() {
        let short = workflow_lines(
            "fill <ref> \"<text>\" --submit",
            Some("fill + press Enter"),
        );
        assert_eq!(short.len(), 1, "{short:?}");
        assert!(short[0].contains("# fill + press Enter"), "{short:?}");

        let comment = "a click parked on a dialog (DIALOG_PENDING); then accept and continue with the workflow";
        let long = workflow_lines("OR click <ref>  →  dialog accept", Some(comment));
        assert!(long.len() >= 2, "the comment must move to its own line: {long:?}");
        assert!(long[1].trim_start().starts_with('#'), "{long:?}");
        for line in &long {
            assert!(
                display_width(line) <= help_width(),
                "workflow row overflows the budget: {line}"
            );
        }
    }

    /// Truncated summaries used to end on a function word (`… then queried, so
    /// the …`) or inside a parenthetical / backticked span. Every row must now
    /// stop at a complete clause.
    #[test]
    fn test_truncated_listing_summaries_end_on_a_complete_clause() {
        for cmd in all_commands() {
            let summary = listing_description(cmd.description);
            let Some(head) = summary.strip_suffix(" …") else {
                continue;
            };
            let last = head.rsplit(' ').next().unwrap_or("").to_lowercase();
            assert!(
                !DANGLING_TAIL_WORDS.contains(&last.as_str()),
                "'{}' summary ends on a dangling word: {summary}",
                public_command_name(cmd.name)
            );
            assert_eq!(
                head.matches('`').count() % 2,
                0,
                "'{}' summary leaves an unclosed backtick: {summary}",
                public_command_name(cmd.name)
            );
        }
    }

    /// A wrapped row's continuation lines up under its own description. The
    /// fixed 32-column indent used to hang the second line to the *left* of the
    /// text it continues whenever the command syntax was longer than the gutter
    /// (`swarm query …`, `htmlsnapshot get …`).
    #[test]
    fn test_wrapped_rows_align_under_their_own_description_column() {
        let help = generate_help();
        let commands_start = help.find("── Commands").expect("commands section");
        let commands_end = help.find("── Hidden commands").unwrap_or(help.len());
        let lines: Vec<&str> = help[commands_start..commands_end].lines().collect();

        let mut checked = 0;
        for (i, line) in lines.iter().enumerate() {
            // Rows start with the ★ marker or exactly two spaces; continuation
            // lines are indented to the description column (32+ spaces).
            let is_row = line.starts_with("★ ")
                || (line.starts_with("  ") && !line.starts_with("   "));
            if !is_row {
                continue;
            }
            let Some(next) = lines.get(i + 1) else { continue };
            if next.trim().is_empty() || !next.starts_with("  ") {
                continue;
            }
            let indent = next.len() - next.trim_start().len();
            // Anything indented less than the 32-column gutter is the next row,
            // not a continuation of this one.
            if indent < 32 {
                continue;
            }
            let Some(column) = description_column(line) else {
                continue;
            };
            assert_eq!(
                indent, column,
                "row continuation is indented to {indent}, description starts at {column}:\n{line}\n{next}"
            );
            checked += 1;
        }
        assert!(checked >= 10, "expected wrapped rows to check, saw {checked}");
    }

    #[test]
    fn test_generate_command_help_goto() {
        let cmds = all_commands();
        let goto = cmds.iter().find(|c| c.name == "goto").unwrap();
        let help = generate_command_help(goto);
        assert!(help.contains("browser4-cli goto <url>"));
        assert!(
            help.contains("Navigate to a URL, auto-opening or refreshing the session when needed")
        );
        assert!(help.contains("auto-opens a fresh one"));
        assert!(help.contains("backend had been stopped"));
    }

    #[test]
    fn test_generate_command_help_open() {
        let cmds = all_commands();
        let open = cmds.iter().find(|c| c.name == "open").unwrap();
        let help = generate_command_help(open);
        assert!(help.contains("browser4-cli open [url]"));
        assert!(help
            .contains("Open a browser session or reconnect to an existing one"));
        assert!(help.contains("backend still reports it as active"));
        assert!(help.contains("creates a new browser session"));
        // The post-navigation landing check is part of open's contract.
        assert!(help.contains("--expect-url"));
        assert!(help.contains("login/onboarding page"));
    }

    #[test]
    fn test_generate_command_help_install() {
        let cmds = all_commands();
        let install = cmds.iter().find(|c| c.name == "install").unwrap();
        let help = generate_command_help(install);
        assert!(help.contains("browser4-cli install"));
        assert!(help.contains("self-contained Browser4 runtime bundle"));
        assert!(help.contains("dependency jars, a minimal `jlink`-built JRE"));
        assert!(help.contains("browser4-cli install --tag v4.9.3"));
        assert!(help.contains("--force"));
        assert!(help.contains("configured download mirrors"));
        assert!(help.contains("download is skipped"));
        assert!(help.contains("re-download even when"));
    }

    #[test]
    fn test_generate_command_help_upgrade() {
        let cmds = all_commands();
        let upgrade = cmds.iter().find(|c| c.name == "upgrade").unwrap();
        let help = generate_command_help(upgrade);
        assert!(help.contains("browser4-cli upgrade"));
        assert!(help.contains("also upgrades the browser4-cli binary itself"));
        assert!(help.contains("restart the server"));
        assert!(help.contains("--tag"));
        assert!(help.contains("--force"));
        assert!(help.contains("mirror selection"));
    }

    #[test]
    fn test_generate_command_help_list() {
        let cmds = all_commands();
        let list = cmds.iter().find(|c| c.name == "list").unwrap();
        let help = generate_command_help(list);
        assert!(help.contains("browser4-cli list"));
        assert!(help.contains("status and next-open behavior"));
        assert!(help.contains("Active, Stale, or Unknown"));
        assert!(help.contains("Reuse the saved session or Refresh it"));
        // `--all` promises cross-workspace rows, so the help must state how
        // those unverifiable rows degrade and how they are marked.
        assert!(help.contains("Workspace column"));
        assert!(help.contains("workspace_current"));
        assert!(help.contains("browser4-cli list --all"));
    }

    #[test]
    fn test_generate_command_help_batch() {
        let cmds = all_commands();
        let batch = cmds.iter().find(|c| c.name == "batch").unwrap();
        let help = generate_command_help(batch);
        assert!(help.contains("browser4-cli batch [command...]"));
        assert!(help.contains("Execute multiple commands in one invocation"));
        // The page is reachable only by name now, so it has to say the command is going away
        // and what to write instead.
        assert!(help.contains("DEPRECATED"), "{}", help);
        assert!(help.contains("write a script"), "{}", help);
        assert!(help.contains("--bail"));
        assert!(help.contains("--json"));
        assert!(help.contains("Quote each subcommand"));
        assert!(help.contains("DOM operations"));
        assert!(help.contains("Session lifecycle commands"));
        assert!(help.contains("executed separately"));
        assert!(help.contains("browser4-cli batch \"goto https://browser4.io\" \"snapshot\""));
        assert!(help.contains("batch --json"));
        // The batch runs on the client: the help must say so, because "one
        // invocation" no longer means "one backend request".
        assert!(help.contains("Every step runs on the client"));
        assert!(help.contains("each step is its own backend call"));
        assert!(help.contains("Batch command N failed"));
        assert!(help.contains("Exit code 5"));
    }

    #[test]
    fn test_generate_command_help_extract() {
        let cmds = all_commands();
        let cmd = cmds.iter().find(|c| c.name == "extract").unwrap();
        let help = generate_command_help(cmd);
        assert!(help.contains("browser4-cli extract <instruction>"));
        assert!(help.contains("Extract structured data"));
        assert!(help.contains("--schema"));
        assert!(help.contains("natural-language instruction"));
        assert!(help.contains("--stdout (or --raw) to print to stdout"));
        assert!(help.contains("browser4-cli extract \"product name, price, ratings\""));
    }

    #[test]
    fn test_generate_command_help_summarize() {
        let cmds = all_commands();
        let cmd = cmds.iter().find(|c| c.name == "summarize").unwrap();
        let help = generate_command_help(cmd);
        assert!(help.contains("browser4-cli summarize"));
        assert!(help.contains("Summarize page content"));
        assert!(help.contains("--selector"));
    }

    #[test]
    fn test_generate_command_help_eval() {
        let cmds = all_commands();
        let cmd = cmds.iter().find(|c| c.name == "eval").unwrap();
        let help = generate_command_help(cmd);
        assert!(help.contains("browser4-cli eval [expression] [ref]"));
        assert!(help.contains("Evaluate JavaScript expression on page or element"));
        assert!(help.contains("browser4-cli eval \"document.title\""));
        assert!(help.contains("browser4-cli eval --file script.js e5"));
        assert!(help.contains("--file"));
        assert!(help.contains("Read JavaScript expression from a file"));
        assert!(help.contains("browser4-cli eval --file script.js"));
        assert!(help.contains("--base64"));
        assert!(help.contains("Use --base64 for short inline expressions"));
        assert!(help.contains("browser4-cli eval --base64 ZG9jdW1lbnQudGl0bGU="));
        assert!(help.contains("Objects and arrays are serialized as valid JSON"));
        assert!(help.contains("--json to JSON-wrap"));
        assert!(help.contains("browser4-cli eval --json \"document.title\""));
    }

    #[test]
    fn test_generate_command_help_agent_run() {
        let cmds = all_commands();
        let cmd = cmds.iter().find(|c| c.name == "agent-run").unwrap();
        let help = generate_command_help(cmd);
        // `task` is optional at the parser level so `agent run -i` can start an
        // empty session; the help shows it in the optional form for the same
        // reason.
        assert!(help.contains("browser4-cli agent run [task]"));
        assert!(help.contains("autonomous agent task"));
        assert!(help.contains("browser4-cli agent run"));
        assert!(help.contains("/stats reports the run's LLM rounds"), "{help}");
        // `--workspace` must be discoverable from the help alone: it changes where the
        // task writes, and an undocumented `--coding` in-place run would be a surprise.
        assert!(help.contains("--workspace <dir>"), "{help}");
        assert!(help.contains("--shared-workspace"), "{help}");
        assert!(help.contains("workspace.isolation=off"), "{help}");
        assert!(!help.contains("browser4-cli agent-run"));
    }

    #[test]
    fn test_generate_command_help_agent_status_and_result() {
        let cmds = all_commands();

        let status = cmds.iter().find(|c| c.name == "agent-status").unwrap();
        let status_help = generate_command_help(status);
        assert!(status_help.contains("browser4-cli agent status <id>"));
        assert!(status_help.contains("browser4-cli agent status agent-task-1"));
        assert!(!status_help.contains("browser4-cli agent-status"));

        let result = cmds.iter().find(|c| c.name == "agent-result").unwrap();
        let result_help = generate_command_help(result);
        assert!(result_help.contains("browser4-cli agent result <id>"));
        assert!(result_help.contains("browser4-cli agent result agent-task-1"));
        assert!(!result_help.contains("browser4-cli agent-result"));
    }

    #[test]
    fn test_generate_command_help_agent_list() {
        let cmds = all_commands();
        let cmd = cmds.iter().find(|c| c.name == "agent-list").unwrap();
        let help = generate_command_help(cmd);
        assert!(help.contains("browser4-cli agent list"));
        assert!(help.contains("ordered by submission time"));
        assert!(help.contains("--limit N"));
        assert!(help.contains("--offset N"));
        assert!(help.contains("--clear"));
        assert!(!help.contains("browser4-cli agent-list"));
    }

    #[test]
    fn test_generate_command_help_crawl_list() {
        let cmds = all_commands();
        let cmd = cmds.iter().find(|c| c.name == "crawl-list").unwrap();
        let help = generate_command_help(cmd);
        assert!(help.contains("browser4-cli crawl list"));
        assert!(help.contains("ordered by submission time"));
        assert!(help.contains("--limit N"));
        assert!(help.contains("--offset N"));
        assert!(help.contains("--clear"));
        assert!(!help.contains("browser4-cli crawl-list"));
    }

    #[test]
    fn test_generate_command_help_crawl_resume() {
        let cmds = all_commands();
        let cmd = cmds.iter().find(|c| c.name == "crawl-resume").unwrap();
        let help = generate_command_help(cmd);
        assert!(help.contains("browser4-cli crawl resume <id>"), "help:\n{help}");
        // What an interrupted task is, and that the checkpoint covers the
        // already-fetched URLs.
        assert!(help.contains("Interrupted"), "help:\n{help}");
        assert!(help.contains("NOT requested again"), "help:\n{help}");
        assert!(help.contains("--retry-failed"), "help:\n{help}");
        assert!(help.contains("--force"), "help:\n{help}");
        // --force lifts the "record says completed" refusal; it does not
        // re-crawl, so the help must not promise that it does.
        assert!(
            help.contains("URLs that already have a row are still skipped"),
            "help:\n{help}"
        );
        // Resumable state survives a plain clear but not `clear --all`, and
        // nothing resumes automatically on backend start.
        assert!(help.contains("crawl clear --all"), "help:\n{help}");
        assert!(help.contains("crawl.autoResume"), "help:\n{help}");
        assert!(help.contains("OFF by default"), "help:\n{help}");
        // Examples
        assert!(help.contains("browser4-cli crawl resume <task-id>"), "help:\n{help}");
        assert!(help.contains("browser4-cli crawl resume <task-id> --retry-failed"), "help:\n{help}");
        assert!(help.contains("browser4-cli crawl resume <task-id> --background"), "help:\n{help}");
        assert!(!help.contains("browser4-cli crawl-resume"), "help:\n{help}");
    }

    #[test]
    fn test_generate_command_help_swarm_create() {
        let cmds = all_commands();
        let cmd = cmds.iter().find(|c| c.name == "swarm-create").unwrap();
        let help = generate_command_help(cmd);
        assert!(help.contains("browser4-cli swarm create"));
        assert!(help.contains("swarm scrape session"));
        assert!(help.contains("--profile-mode"));
        assert!(help.contains("--max-open-tabs"));
        assert!(help.contains("--max-browser-contexts"));
        assert!(help.contains("--display-mode"));
        assert!(help.contains("fixed session ID `SWARM`"));
        assert!(help.contains("defaults to `SEQUENTIAL`"));
        assert!(help.contains("only supports `SEQUENTIAL` or `TEMPORARY`"));
        assert!(help.contains("browser4-cli swarm create\n"));
        assert!(help.contains("Display mode: GUI, HEADLESS, SUPERVISED"));
        assert!(!help.contains("browser4-cli swarm-create"));
    }

    #[test]
    fn test_generate_command_help_swarm_submit() {
        let cmds = all_commands();
        let cmd = cmds.iter().find(|c| c.name == "swarm-submit").unwrap();
        let help = generate_command_help(cmd);
        assert!(help.contains("browser4-cli swarm submit"));
        assert!(help.contains("--seed-file"));
        assert!(help.contains("--deadline"));
        assert!(help.contains("--expires"));
        assert!(help.contains("blank lines and lines beginning with `#` are ignored"));
        assert!(help.contains("submits each entry as a scrape job"));
        assert!(help.contains("SwarmController.submit(payload)"));
        assert!(help.contains("browser4-cli swarm submit https://example.com/direct"));
        assert!(!help.contains("browser4-cli swarm-submit"));
        // --sql flag documentation
        assert!(help.contains("SwarmController.query(query)"));
        assert!(help.contains("--sql"));
        assert!(help.contains("@url"));
        assert!(help.contains("DOM_LOAD_AND_SELECT"));
        assert!(help.contains("query.sql"));
    }

    #[test]
    fn test_generate_command_help_swarm_query() {
        let cmds = all_commands();
        let cmd = cmds.iter().find(|c| c.name == "swarm-query").unwrap();
        let help = generate_command_help(cmd);
        assert!(help.contains("browser4-cli swarm query"));
        assert!(help.contains("--sql"));
        assert!(help.contains("@url"));
        assert!(help.contains("SwarmController.query(query)"));
        assert!(help.contains("DOM_LOAD_AND_SELECT"));
        assert!(help.contains("query.sql"));
        assert!(help.contains("seed file"));
        assert!(help.contains("inline X-SQL"));
    }

    #[test]
    fn session_and_tab_help_document_the_diagnostics() {
        // 113230#4 / 114038#6: attach help carries the endpoint-verification
        // contract; 120433#4: open help documents the window diagnostic;
        // 134222#1/#4: tab help explains the index and the active marker.
        fn flat(text: &str) -> String {
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        }

        let cmds = all_commands();
        let help_for = |name: &str| {
            let cmd = cmds.iter().find(|c| c.name == name).unwrap();
            flat(&generate_command_help(cmd))
        };

        let attach = help_for("attach");
        for needle in [
            "ENDPOINT_UNREACHABLE",
            "ENDPOINT_NOT_CDP",
            "ENDPOINT_NO_PAGE_TARGETS",
            "re-read and compared",
            "ownedBySessionId",
            "One unnamed session at a time",
            "already attached under a named session",
        ] {
            assert!(attach.contains(needle), "attach help lacks '{needle}':\n{attach}");
        }

        let open = help_for("open");
        assert!(
            open.contains("Window verification"),
            "open help must document the window diagnostic:\n{open}"
        );
        assert!(
            open.contains("UNKNOWN is not a failure"),
            "open help must say UNKNOWN is not a failure:\n{open}"
        );

        let tab_new = help_for("tab-new");
        assert!(
            tab_new.contains("creation order"),
            "tab new help must explain the index:\n{tab_new}"
        );
        assert!(
            !tab_new.contains("platform"),
            "the platform-specific insertion claim is back:\n{tab_new}"
        );

        let tab_list = help_for("tab-list");
        assert!(tab_list.contains("▶"), "tab list help must document the marker:\n{tab_list}");
        assert!(
            tab_list.contains("`active` boolean"),
            "tab list help must document the JSON field:\n{tab_list}"
        );

        let tab_select = help_for("tab-select");
        assert!(
            tab_select.contains("creation order"),
            "tab select help must explain the index:\n{tab_select}"
        );
    }

    #[test]
    fn snapshot_help_matches_the_implemented_auto_diff_behaviour() {
        // The `--auto-diff` option description and the grep notes must state
        // what the command really prints (snapshot-mastery #4/#5/#9): a capture
        // followed by an appendix, not a filtered view; grep cannot see the
        // appendix unless it is asked for it with --diff.
        fn flat(text: &str) -> String {
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        }

        let cmds = all_commands();
        let help_for = |name: &str| {
            let cmd = cmds.iter().find(|c| c.name == name).unwrap();
            flat(&generate_command_help(cmd))
        };

        let snapshot = help_for("snapshot");
        assert!(
            snapshot.contains("this is not a filtered view"),
            "`snapshot --help` must not imply --auto-diff filters the tree:\n{snapshot}"
        );
        assert!(
            !snapshot.contains("show only what changed"),
            "the obsolete --auto-diff wording is back:\n{snapshot}"
        );
        assert!(
            snapshot.contains("can never see --auto-diff markers"),
            "`snapshot --help` must state the grep limitation next to the grep note:\n{snapshot}"
        );

        let grep = help_for("snapshot-grep");
        assert!(
            grep.contains("--diff Search the auto-diff report persisted by the last"),
            "snapshot grep --diff must be documented as a bare boolean option:\n{grep}"
        );
        assert!(
            grep.contains("grep (not `snapshot`) semantics"),
            "the short-flag collision must be documented:\n{grep}"
        );
        assert!(
            grep.contains("persisted by the last `snapshot --auto-diff`"),
            "the diff report must be described:\n{grep}"
        );
    }

    #[test]
    fn test_generate_command_help_options_show_value_placeholders() {
        // Value-taking options render with a placeholder (--max-files <n>,
        // --sql <query>) so they are visually distinct from boolean flags,
        // which stay bare (--resume, --refresh). Regression test for the
        // OptionDef name-text placeholder convention.
        let cmds = all_commands();
        let help_for = |name: &str| {
            let cmd = cmds.iter().find(|c| c.name == name).unwrap();
            generate_command_help(cmd)
        };

        let wm = help_for("webminer-all");
        assert!(wm.contains("  --max-files <n>"), "webminer-all help:\n{wm}");
        assert!(wm.contains("  --output <dir>"), "webminer-all help:\n{wm}");
        assert!(wm.contains("  --resume"), "boolean --resume must stay bare:\n{wm}");

        let crawl = help_for("crawl");
        assert!(crawl.contains("  -d, --depth <n>"), "crawl help:\n{crawl}");
        assert!(crawl.contains("  --seed-file <file>"), "crawl help:\n{crawl}");
        assert!(crawl.contains("  -o, --output <file>"), "crawl help:\n{crawl}");
        assert!(crawl.contains("  --refresh"), "boolean --refresh must stay bare:\n{crawl}");

        let swarm = help_for("swarm-query");
        assert!(swarm.contains("  --sql <query>"), "swarm-query help:\n{swarm}");
        assert!(swarm.contains("  --seed-file <file>"), "swarm-query help:\n{swarm}");

        let hg = help_for("htmlsnapshot-grep");
        assert!(hg.contains("  -e, --regexp <regex>"), "htmlsnapshot-grep help:\n{hg}");
        assert!(hg.contains("  --selector <css>"), "htmlsnapshot-grep help:\n{hg}");
        assert!(hg.contains("  -i, --ignore-case"), "boolean -i must stay bare:\n{hg}");

        // Short-option aliases resolve to the bare machine key, not the
        // display text with placeholder.
        let (short_map, _) = crate::args::build_short_option_map(&crawl_cmd(&cmds, "crawl").options);
        assert_eq!(short_map.get("o").map(String::as_str), Some("output"));
        assert_eq!(short_map.get("d").map(String::as_str), Some("depth"));
    }

    // helper kept local because `cmds` is borrowed in the test above
    fn crawl_cmd<'a>(cmds: &'a [crate::commands::CommandDef], name: &str) -> &'a crate::commands::CommandDef {
        cmds.iter().find(|c| c.name == name).unwrap()
    }

    #[test]
    fn test_generate_command_help_swarm_status_and_result() {
        let cmds = all_commands();

        let status = cmds.iter().find(|c| c.name == "swarm-status").unwrap();
        let status_help = generate_command_help(status);
        assert!(status_help.contains("browser4-cli swarm status <id>"));
        assert!(status_help.contains("scrape job status"));
        assert!(status_help.contains("SwarmController.getStatus(id)"));
        assert!(status_help.contains("browser4-cli swarm status <task-id>"));
        assert!(!status_help.contains("browser4-cli swarm-status"));

        let result = cmds.iter().find(|c| c.name == "swarm-result").unwrap();
        let result_help = generate_command_help(result);
        assert!(result_help.contains("browser4-cli swarm result <id>"));
        assert!(result_help.contains("scrape job result"));
        assert!(result_help.contains("SwarmController.getResult(id)"));
        assert!(result_help.contains("browser4-cli swarm result <task-id>"));
        assert!(!result_help.contains("browser4-cli swarm-result"));
    }

    #[test]
    fn test_generate_command_help_htmlsnapshot() {
        let cmds = all_commands();
        let cmd = cmds.iter().find(|c| c.name == "htmlsnapshot").unwrap();
        // Compare against the *unwrapped* page: the prose is re-flowed at the
        // active line budget (and the description column depends on the longest
        // command syntax), so asserting on raw lines pins the layout instead of
        // the content.
        let help = generate_command_help(cmd)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        // Header
        assert!(help.contains("browser4-cli htmlsnapshot"));
        assert!(help.contains("Capture: serialize the page the active tab is showing"));
        // Subcommands listing
        assert!(help.contains("Subcommands:"));
        assert!(help.contains("htmlsnapshot get <field> [selector] [name] [--page N] [--page-size N] [--all]"));
        // Help text is wrapped — search for individual line fragments
        assert!(help.contains("Extract elements from a FRESH snapshot"));
        assert!(help.contains("of the active page (the tab is captured first): text, textcontent,"));
        assert!(help.contains("htmlsnapshot get all <field> [selector] [name] [--offset N] [--limit N] [--page N] [--page-size N] [--all]"));
        assert!(help.contains("ALL matching elements from that fresh snapshot"));
        assert!(help.contains("querySelectorAll"));
        assert!(help.contains("htmlsnapshot query [url]"));
        assert!(help.contains("Run X-SQL"));
        assert!(help.contains("URL's stored page. Use --format table"));
        assert!(help.contains("htmlsnapshot export"));
        assert!(help.contains("Export that fresh snapshot's HTML to a local file"));
        assert!(help.contains("htmlsnapshot summary"));
        assert!(help.contains("Summarize: produce a compressed Web Page Summary Index (WPSI)"));
        // Notes
        assert!(help.contains("static HTML snapshot, stores it in Browser4's page storage, and returns"));
        assert!(help.contains("enriched metadata"));
        assert!(help.contains("CSS selectors only"));
        assert!(help.contains("@url"));
        assert!(help.contains("SQLTemplate handles escaping"));
        assert!(help.contains("@file.sql"));
        assert!(help.contains("--sql-stdin"));
        assert!(help.contains("pipe X-SQL queries directly from stdin"));
        assert!(help.contains("--sql-base64"));
        assert!(help.contains("decode the `--sql` value"));
        assert!(help.contains("--result-only"));
        assert!(help.contains("extract and print only the `resultSet`"));
        // Examples
        assert!(help.contains("browser4-cli htmlsnapshot"));
        assert!(help.contains("browser4-cli htmlsnapshot get text"));
        assert!(help.contains("browser4-cli htmlsnapshot get html \"#main-content\""));
        assert!(help.contains("browser4-cli htmlsnapshot get attr \"a.product-link\" href"));
        assert!(help.contains("browser4-cli htmlsnapshot get all text \"h2 a\""));
        assert!(help.contains("browser4-cli htmlsnapshot get all text \".result\" --limit 5 --offset 10"));
        assert!(help.contains("browser4-cli htmlsnapshot query --sql"));
        assert!(help.contains("browser4-cli htmlsnapshot query --sql @query.sql"));
        assert!(help.contains("browser4-cli htmlsnapshot query --sql-stdin < query.sql"));
        assert!(help.contains("browser4-cli htmlsnapshot query --sql-base64"));
        assert!(help.contains("browser4-cli htmlsnapshot query --sql @query.sql --result-only"));
        assert!(help.contains("browser4-cli htmlsnapshot export --file snapshot.html"));
        assert!(help.contains("browser4-cli htmlsnapshot export --file clean.html --clean"));
        assert!(help.contains("browser4-cli htmlsnapshot summary"));
        // grep and inspect
        assert!(help.contains("htmlsnapshot grep [OPTIONS] <pattern>"));
        assert!(help.contains("browser4-cli htmlsnapshot grep --selector main \"Submit\""));
        assert!(help.contains("browser4-cli htmlsnapshot grep --selector-all \".product_pod\" \"price_color\""));
        assert!(help.contains("htmlsnapshot inspect [selector] [--max N] [--depth D]"));
        assert!(help.contains("Analyze a fresh snapshot of the active page's DOM and discover"));
        // The readability subcommand must be listed, not silently missing
        assert!(help.contains("htmlsnapshot readability [url]"));
        assert!(help.contains("the active page, or that URL's stored copy"));
        assert!(help.contains("browser4-cli htmlsnapshot inspect \".product_pod\""));
        // enriched metadata
        assert!(help.contains("image/link counts"));
        assert!(help.contains("interactive elements with"));
        assert!(help.contains("tag/class/id/aria/bounding-box"));
        // pagination
        assert!(help.contains("Output from `get html` and `grep` is paginated"));
        assert!(help.contains("Use --page N for"));
        assert!(help.contains("subsequent pages"));
        assert!(help.contains("browser4-cli htmlsnapshot get html \"body\" --page 2"));
        assert!(help.contains("browser4-cli htmlsnapshot get all text \"p\" --page-size 200"));
        assert!(help.contains("browser4-cli htmlsnapshot get html --all"));
        assert!(help.contains("browser4-cli htmlsnapshot grep -i error --page 2 --page-size 200"));
        assert!(help.contains("browser4-cli htmlsnapshot grep --all \"TODOs\""));
        // get all independence note — steer users to X-SQL for correlated multi-field extraction
        assert!(help.contains("Each `get all` call runs independently against the whole document"));
        assert!(help.contains("use `htmlsnapshot query` with X-SQL's `DOM_LOAD_AND_SELECT`"));
        // correlated multi-field example
        assert!(help.contains("Correlated multi-field extraction: title, price, and link per product"));
        assert!(help.contains("DOM_FIRST_TEXT(DOM, '.title') AS title, DOM_FIRST_TEXT(DOM, '.price') AS"));
        assert!(help.contains("price, DOM_FIRST_HREF"));
        assert!(help.contains("FROM DOM_LOAD_AND_SELECT(@url, '.product')"));
    }

    #[test]
    fn test_generate_command_help_htmlsnapshot_get() {
        let cmds = all_commands();
        let cmd = cmds.iter().find(|c| c.name == "htmlsnapshot-get").unwrap();
        let help = generate_command_help(cmd);
        assert!(help.contains("browser4-cli htmlsnapshot get <field> [selector] [name]"));
        assert!(help.contains("Extract elements from a FRESH snapshot of the active tab's page (text, textcontent, html, outerhtml, attr)"));
        assert!(help.contains("What to extract: text, textcontent, html, outerhtml, or attr"));
        assert!(help.contains("Attribute name (required for attr field)"));
        assert!(!help.contains("browser4-cli htmlsnapshot-get"));
    }

    #[test]
    fn test_generate_command_help_htmlsnapshot_query() {
        let cmds = all_commands();
        let cmd = cmds.iter().find(|c| c.name == "htmlsnapshot-query").unwrap();
        let help = generate_command_help(cmd);
        assert!(help.contains("browser4-cli htmlsnapshot query [url]"));
        assert!(help.contains("The query serves a FRESH snapshot of the active page"));
        assert!(help.contains("A URL argument targets THAT url's stored page instead"));
        assert!(help.contains("cannot be captured"));
        assert!(help.contains("--sql"));
        assert!(help.contains("--sql-stdin"));
        assert!(help.contains("--sql-base64"));
        assert!(help.contains("--result-only"));
        assert!(help.contains("--format"));
        assert!(!help.contains("browser4-cli htmlsnapshot-query"));
        // Examples section
        assert!(help.contains("Examples:"));
        assert!(help.contains("--sql @query.sql"));
        assert!(help.contains("--sql-stdin < query.sql"));
        assert!(help.contains("--sql-base64 \"$(base64"));
        assert!(help.contains("--result-only"));
        assert!(help.contains("--format table"));
    }

    #[test]
    fn test_generate_command_help_htmlsnapshot_export() {
        let cmds = all_commands();
        let cmd = cmds.iter().find(|c| c.name == "htmlsnapshot-export").unwrap();
        let help = generate_command_help(cmd);
        assert!(help.contains("browser4-cli htmlsnapshot export"));
        assert!(help.contains("Export a FRESH snapshot of the active tab's page to a local file"));
        assert!(help.contains("--file"));
        assert!(help.contains("--clean"));
        assert!(!help.contains("browser4-cli htmlsnapshot-export"));
    }

    #[test]
    fn test_generate_command_help_htmlsnapshot_summary() {
        let cmds = all_commands();
        let cmd = cmds.iter().find(|c| c.name == "htmlsnapshot-summary").unwrap();
        let help = generate_command_help(cmd);
        assert!(help.contains("browser4-cli htmlsnapshot summary"));
        assert!(help.contains("Summarize: produce a compressed Web Page Summary Index (WPSI) from a FRESH snapshot"));
        assert!(!help.contains("browser4-cli htmlsnapshot-summary"));
    }

    #[test]
    fn test_generate_command_help_htmlsnapshot_get_all() {
        let cmds = all_commands();
        let cmd = cmds.iter().find(|c| c.name == "htmlsnapshot-get-all").unwrap();
        let help = generate_command_help(cmd);
        assert!(help.contains("browser4-cli htmlsnapshot get all <field> [selector] [name]"));
        assert!(help.contains("Extract ALL matching elements from a FRESH snapshot of the active tab's page (querySelectorAll semantics)"));
        assert!(help.contains("What to extract: text, textcontent, html, outerhtml, or attr"));
        assert!(help.contains("Attribute name (required for attr field)"));
        assert!(help.contains("--offset"));
        assert!(help.contains("--limit"));
        assert!(!help.contains("browser4-cli htmlsnapshot-get-all"));
    }

    #[test]
    fn test_generate_command_help_preserves_argument_casing() {
        let cmds = all_commands();

        let press = cmds.iter().find(|c| c.name == "press").unwrap();
        let press_help = generate_command_help(press);
        assert!(press_help.contains("`ArrowLeft`"));

        let eval = cmds.iter().find(|c| c.name == "eval").unwrap();
        let eval_help = generate_command_help(eval);
        assert!(eval_help.contains("JavaScript expression or function to evaluate"));
    }

    #[test]
    fn test_generate_command_help_attach() {
        let cmds = all_commands();
        let cmd = cmds.iter().find(|c| c.name == "attach").unwrap();
        let help = generate_command_help(cmd);
        assert!(help.contains("browser4-cli attach"));
        assert!(help.contains("CDP (Chrome DevTools Protocol)"));
        assert!(help.contains("--cdp"));
        assert!(help.contains("--endpoint"));
        assert!(help.contains("browser4-cli attach --cdp http://localhost:9222"));
        assert!(help.contains("browser4-cli attach --cdp chrome"));
        assert!(help.contains("browser4-cli attach --extension"));
        assert!(help.contains("browser4-cli attach --extension chrome-canary"));
        assert!(help.contains("browser4-cli attach --extension msedge"));
    }

    #[test]
    fn test_generate_command_help_crawl() {
        let cmds = all_commands();
        let cmd = cmds.iter().find(|c| c.name == "crawl").unwrap();
        let help = generate_command_help(cmd);
        assert!(help.contains("browser4-cli crawl [url]"));
        assert!(help.contains("Crawl a website starting from a URL or seed file"));
        // Modes section
        assert!(help.contains("Link discovery"));
        assert!(help.contains("Bulk fetch"));
        assert!(help.contains("X-SQL extraction"));
        // Core flags
        assert!(help.contains("--depth (-d)"));
        assert!(help.contains("--out-link-selector (-ol)"));
        assert!(help.contains("--out-link-pattern (-olp)"));
        assert!(help.contains("--top-links (-tl)"));
        // New features
        assert!(help.contains("--sql"));
        assert!(help.contains("--sql-stdin"));
        assert!(help.contains("--format"));
        assert!(help.contains("--output (-o)"));
        assert!(help.contains("--seed-file"));
        // Legacy flags
        assert!(help.contains("--expires"));
        assert!(help.contains("--priority"));
        // Examples
        assert!(help.contains("browser4-cli crawl https://example.com"));
        assert!(help.contains("--depth 3 --refresh -ol \"a[href]\""));
        assert!(help.contains("--seed-file urls.txt --depth 0"));
        assert!(help.contains("--sql \"@extract.sql\" --format csv -o results.csv"));
        assert!(help.contains("--sql-stdin --format table"));
    }

    #[test]
    fn test_generate_command_help_wait() {
        let cmds = all_commands();
        let cmd = cmds.iter().find(|c| c.name == "wait").unwrap();
        let help = generate_command_help(cmd);
        assert!(help.contains("browser4-cli wait [target]"));
        assert!(help.contains("Six wait modes"));
        assert!(help.contains("selector — wait for an element"));
        assert!(help.contains("time — wait a fixed number"));
        assert!(help.contains("text — wait until the given text"));
        assert!(help.contains("url — wait until the page URL"));
        assert!(help.contains("load — wait for a page-load state"));
        assert!(help.contains("fn — wait until a custom JavaScript"));
        assert!(help.contains("--timeout"));
        assert!(help.contains("browser4-cli wait --load networkidle"));
        assert!(help.contains("browser4-cli wait --fn"));
    }

    #[test]
    fn test_generate_command_help_get() {
        let cmds = all_commands();
        let cmd = cmds.iter().find(|c| c.name == "get").unwrap();
        let help = generate_command_help(cmd);
        assert!(help.contains("browser4-cli get <mode> <selector> [name]"));
        assert!(help.contains("six modes"));
        assert!(help.contains("text — returns the visible inner text"));
        assert!(help.contains("html — returns the inner HTML"));
        assert!(help.contains("box — returns the bounding box"));
        assert!(help.contains("styles — returns all computed CSS styles"));
        assert!(help.contains("property — returns a DOM property"));
        assert!(help.contains("attr — returns an HTML attribute"));
        assert!(help.contains("browser4-cli get text \".price\""));
        assert!(help.contains("browser4-cli get property \"input[name=email]\" value"));
    }

    #[test]
    fn test_generate_command_help_generate_locator() {
        let cmds = all_commands();
        let cmd = cmds.iter().find(|c| c.name == "generate-locator").unwrap();
        let help = generate_command_help(cmd);
        assert!(help.contains("browser4-cli generate locator <ref>"));
        assert!(help.contains("unique CSS selector path"));
        assert!(help.contains("survive page reloads"));
        assert!(help.contains("browser4-cli generate locator e5"));
        assert!(help.contains("browser4-cli generate locator backend:15"));
    }

    #[test]
    fn test_generate_command_help_skills() {
        let cmds = all_commands();
        let cmd = cmds.iter().find(|c| c.name == "skills").unwrap();
        let help = generate_command_help(cmd);
        assert!(help.contains("browser4-cli skills"));
        assert!(help.contains("List bundled skill names"));
        // Subcommands
        assert!(help.contains("Subcommands:"));
        assert!(help.contains("skills list"));
        assert!(help.contains("skills get <name>"));
        assert!(help.contains("skills get <name> --full"));
        assert!(help.contains("skills get --all"));
        assert!(help.contains("skills path [name]"));
        assert!(help.contains("skills unpack [dest]"));
        // Notes
        assert!(help.contains("BROWSER4_SKILLS_DIR"));
        assert!(help.contains("bundled into the browser4-cli binary"));
        // Examples
        assert!(help.contains("browser4-cli skills get browser4-cli"));
        assert!(help.contains("browser4-cli skills get browser4-cli --full"));
        assert!(help.contains("browser4-cli skills get --all"));
        assert!(help.contains("browser4-cli skills path"));
        assert!(help.contains("browser4-cli skills path browser4-cli"));
        assert!(help.contains("browser4-cli skills unpack"));
        assert!(help.contains("browser4-cli skills unpack /custom/path"));
        assert!(help.contains("BROWSER4_SKILLS_DIR=/custom/path"));
    }

    #[test]
    fn test_generate_help_no_empty_categories() {
        let help = generate_help();
        // These categories should NOT appear since no commands use them
        assert!(!help.contains("\nNetwork:"));
        assert!(!help.contains("\nConfiguration:"));
    }

    #[test]
    fn test_every_visible_command_belongs_to_exactly_one_help_section() {
        // Each visible command's category must resolve to exactly one
        // canonical entry in CATEGORY_TITLES, so no visible command can
        // silently disappear from (or appear twice in) the category
        // listing. Shared sections (different families in one category,
        // e.g. crawl-*/swarm-* → Swarm) are fine; a category without a
        // title entry is not.
        let cmds = crate::commands::all_commands();
        let mut missing: Vec<String> = Vec::new();
        for cmd in cmds.iter().filter(|c| !c.hidden) {
            let cat = cmd.category.as_str();
            let title_count = CATEGORY_TITLES
                .iter()
                .filter(|(name, _)| *name == cat)
                .count();
            if title_count != 1 {
                missing.push(format!("{} ({}) — {title_count} section title(s)", cmd.name, cat));
            }
        }
        assert!(
            missing.is_empty(),
            "Visible commands must map to exactly one help section:\n  {}",
            missing.join("\n  ")
        );
    }

    #[test]
    fn test_webminer_and_experience_have_dedicated_help_sections() {
        let help = generate_help();
        // webminer-* gets its own [WebMiner] section ...
        assert!(help.contains("  [WebMiner]"), "help should contain a [WebMiner] section:\n{help}");
        // ... and is no longer listed under [Skills], which only holds the
        // bundled-skill 'skills' command.
        let skills_start = help.find("  [Skills]").unwrap_or_else(|| panic!("no [Skills] section:\n{help}"));
        let skills_end = help[skills_start..]
            .find("  [Plugins]")
            .map(|i| skills_start + i)
            .unwrap_or(help.len());
        let skills_body = &help[skills_start..skills_end];
        assert!(
            !skills_body.contains("webminer") && !skills_body.contains("experience"),
            "[Skills] section must not list webminer/experience commands:\n{skills_body}"
        );
        // experience-* (progressive experience memory) belongs to [Agent].
        let agent_start = help.find("  [Agent]").unwrap_or_else(|| panic!("no [Agent] section:\n{help}"));
        let agent_end = help[agent_start..]
            .find("  [Swarm]")
            .map(|i| agent_start + i)
            .unwrap_or(help.len());
        let agent_body = &help[agent_start..agent_end];
        assert!(
            agent_body.contains("experience save") && agent_body.contains("experience deep learn"),
            "[Agent] section should list the experience-* commands:\n{agent_body}"
        );
        // The [WebMiner] section lists the full family in spaced form.
        let wm_start = help.find("  [WebMiner]").unwrap();
        let wm_end = help[wm_start..]
            .find("  [Skills]")
            .map(|i| wm_start + i)
            .unwrap_or(help.len());
        let wm_body = &help[wm_start..wm_end];
        for entry in [
            "webminer",
            "webminer install",
            "webminer update",
            "webminer version",
            "webminer uninstall",
            "webminer run example",
            "webminer all",
            "webminer views",
        ] {
            assert!(
                wm_body.contains(entry),
                "[WebMiner] section should list '{entry}':\n{wm_body}"
            );
        }
    }

    // ── Quick reference tests ──────────────────────────────────────

    #[test]
    fn test_generate_quick_reference_contains_key_commands() {
        let qr = generate_quick_reference();
        assert!(qr.contains("browser4-cli"));
        assert!(qr.contains("Usage:"));
        // Navigation & inspect
        assert!(qr.contains("goto <url>"));
        assert!(qr.contains("snapshot [-v <N>]"));
        assert!(qr.contains("click <ref>"));
        assert!(qr.contains("fill <ref>"));
        // Extract & query
        assert!(qr.contains("htmlsnapshot"));
        assert!(qr.contains("extract"));
        assert!(qr.contains("eval"));
        assert!(qr.contains("crawl <url>"));
        // Sessions
        assert!(qr.contains("open [url]"));
        assert!(qr.contains("close"));
        assert!(qr.contains("attach"));
        // Automation
        // `batch` is deprecated: the quick reference must not advertise it.
        assert!(!qr.contains("batch"), "deprecated command must stay out of the quick reference");
        assert!(qr.contains("agent run"));
        assert!(qr.contains("swarm create|submit"));
        // Global flags
        assert!(qr.contains("--json"));
        assert!(qr.contains("-s, --session <name>"));
        // Learn more pointers
        assert!(qr.contains("--help-json"));
        assert!(qr.contains("browser4-cli --help"));
    }

    /// The no-argument screen is the CLI's minimal usable manual, and this is
    /// its budget. Every limit has a reason (see the doc comment on
    /// `generate_quick_reference`) — the previous `<= 55` was a slack ceiling
    /// around whatever the screen happened to be when the test was written.
    #[test]
    fn test_generate_quick_reference_stays_within_its_budget() {
        let qr = generate_quick_reference();
        let lines: Vec<&str> = qr.lines().collect();

        // ~two and a half 24-line terminal screens.
        assert!(
            lines.len() <= 60,
            "quick reference is {} lines, budget is 60",
            lines.len()
        );
        // Every no-argument call pays this, so it caps the context an AI agent
        // spends before doing any work.
        assert!(
            qr.len() <= 6 * 1024,
            "quick reference is {} bytes, budget is 6 KB",
            qr.len()
        );

        // Scannability: few sections, none of them a wall of rows.
        let sections: Vec<&str> = lines
            .iter()
            .copied()
            .filter(|line| line.starts_with("── "))
            .collect();
        assert!(!sections.is_empty(), "the quick reference has no sections");
        assert!(
            sections.len() <= 7,
            "quick reference has {} sections (budget 7): {sections:?}",
            sections.len()
        );

        let mut per_section: Vec<(&str, usize)> = Vec::new();
        for line in &lines {
            if line.starts_with("── ") {
                per_section.push((line, 0));
            } else if !line.trim().is_empty() {
                if let Some(last) = per_section.last_mut() {
                    last.1 += 1;
                }
            }
        }
        for (title, rows) in per_section {
            assert!(
                rows <= 12,
                "section '{title}' has {rows} rows (budget 12) — point at `--help <category>` instead"
            );
        }
    }

    // ── JSON help tests ────────────────────────────────────────────

    #[test]
    fn test_generate_help_json_full_catalog() {
        let json = generate_help_json(None);
        assert!(json.contains("\"cli\": \"browser4-cli\""));
        assert!(json.contains("\"version\""));
        assert!(json.contains("\"usage\""));
        assert!(json.contains("\"global_options\""));
        assert!(json.contains("\"environment_variables\""));
        assert!(json.contains("\"BROWSER4_CLI_STATE_DIR\""));
        assert!(json.contains("\"BROWSER4_RUNTIME_DIR\""));
        assert!(json.contains("\"categories\""));
        assert!(json.contains("\"category_aliases\""));
        // Hidden commands are absent from the categories but must still be
        // discoverable by a machine consumer.
        assert!(json.contains("\"hidden_commands\""));
        assert!(json.contains("\"name\": \"code-read\""));
        // Should contain some well-known commands
        assert!(json.contains("\"name\": \"goto\""));
        assert!(json.contains("\"name\": \"snapshot\""));
        assert!(json.contains("\"name\": \"click\""));
        // Should be valid JSON
        let _: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
    }

    #[test]
    fn test_generate_help_json_specific_command() {
        let json = generate_help_json(Some("goto"));
        assert!(json.contains("\"name\": \"goto\""));
        assert!(json.contains("\"display_name\": \"goto\""));
        assert!(json.contains("Navigate to a URL"));
        assert!(json.contains("\"url\""));
        // Should be valid JSON
        let v: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
        assert!(v["command"].is_object());
    }

    #[test]
    fn test_generate_help_json_unknown_command() {
        let json = generate_help_json(Some("nonexistent-command"));
        assert!(json.contains("\"error\""));
        let v: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
        assert!(v["error"].as_str().unwrap().contains("Unknown command"));
    }

    #[test]
    fn test_generate_help_json_command_has_args_and_options() {
        // crawl has both args and options — good for testing the full schema
        let json = generate_help_json(Some("crawl"));
        let v: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
        let cmd = &v["command"];
        assert!(cmd["args"].is_array());
        assert!(cmd["options"].is_array());
        assert!(cmd["batch_supported"].as_bool().is_some());
        // crawl has url (optional positional) and many options
        let has_depth = cmd["options"].as_array().unwrap().iter()
            .any(|o| o["name"] == "depth");
        assert!(has_depth, "crawl should have a --depth option");
    }
}
