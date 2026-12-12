//! All CLI command definitions, mapping command names to MCP tool names and parameters.

use serde_json::{json, Value};
use std::collections::HashMap;

/// Command category used for grouping in help output.
#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
pub enum Category {
    Core,
    Navigation,
    Keyboard,
    Mouse,
    Export,
    Tabs,
    Storage,
    Network,
    DevTools,
    Browsers,
    Config,
    Install,
    Agent,
    Swarm,
    WebMiner,
    Snapshot,
    Skill,
    Skills,
    Plugins,
    Code,
}

impl Category {
    pub fn as_str(&self) -> &'static str {
        match self {
            Category::Core => "core",
            Category::Navigation => "navigation",
            Category::Keyboard => "keyboard",
            Category::Mouse => "mouse",
            Category::Export => "export",
            Category::Tabs => "tabs",
            Category::Storage => "storage",
            Category::Network => "network",
            Category::DevTools => "devtools",
            Category::Browsers => "browsers",
            Category::Config => "config",
            Category::Install => "install",
            Category::Agent => "agent",
            Category::Swarm => "swarm",
            Category::WebMiner => "webminer",
            Category::Snapshot => "snapshot",
            Category::Skill => "skill",
            Category::Skills => "skills",
            Category::Plugins => "plugins",
            Category::Code => "code",
        }
    }
}

/// Indicates whether a CLI command has end-to-end test coverage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum E2eCoverage {
    /// Command has one or more e2e test scenarios exercising it.
    Tested,
    /// Command is deliberately excluded from e2e testing.
    Excluded,
}

/// Describes a single positional argument for a command.
#[derive(Debug, Clone)]
pub struct ArgDef {
    pub name: &'static str,
    pub description: &'static str,
    pub optional: bool,
}

/// Describes a named option (`--key value`) for a command.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct OptionDef {
    /// Option text as shown in help. Value-taking options embed their
    /// placeholder directly in the display name, mirroring the global
    /// options convention (`--timeout <seconds>`, `--server <url>`):
    /// `"max-files <n>"`, `"output <dir>"`, `"sql <query>"`. Boolean
    /// flags keep a bare name. Use [`OptionDef::key`] whenever the
    /// machine-readable key (the text before the placeholder) is needed,
    /// e.g. for short-option resolution and `--help-json`.
    pub name: &'static str,
    pub description: &'static str,
    pub is_bool: bool,
    /// Optional short-form alias (e.g. `"y"` for `-y`).
    pub short: Option<&'static str>,
}

impl OptionDef {
    /// Machine key of the option: [`OptionDef::name`] without an embedded
    /// value placeholder (`"max-files <n>"` → `"max-files"`). Bare names
    /// (boolean flags and unhinted value options) are returned unchanged.
    pub fn key(&self) -> &'static str {
        self.name.split(' ').next().unwrap_or(self.name)
    }

    /// Whether this option's value may itself start with `-`
    /// (`allow_hyphen_values`).
    ///
    /// Parsing normally reads a hyphen-leading token as the next flag, which is
    /// right for almost every option — but `-a/--args` carries a raw
    /// LoadOptions string (`-nMaxRetry 5 -lazyFlush`) that always starts with
    /// `-`, so the space-separated form could never bind and the value was
    /// mistaken for a positional seed URL.
    #[allow(dead_code)] // consulted through HYPHEN_VALUE_OPTION_KEYS by args.rs
    pub fn allows_hyphen_values(&self) -> bool {
        HYPHEN_VALUE_OPTION_KEYS.contains(&self.key())
    }
}

/// Option keys whose value may start with `-`; see
/// [`OptionDef::allows_hyphen_values`]. `args::parse_raw_args` consumes the
/// next token for these options even when it looks like a flag.
pub const HYPHEN_VALUE_OPTION_KEYS: &[&str] = &["args"];

/// Shared `--fail-on-false` definition for the assertion commands.
///
/// The exit-code contract these commands were missing: by default `is visible`
/// prints `true`/`false` and exits 0 either way, so a false assertion is
/// scriptable only through the printed value. With `--fail-on-false` the
/// command exits 1 when the result is false or null, which is what a script
/// gate wants. It is a CLI-side switch: it must be read from the parsed
/// arguments, never sent as a tool argument (the backend validates the
/// assertion tools' arguments strictly and only `selector` is allowed).
const ASSERTION_EXIT_CODE_OPTION: OptionDef = OptionDef {
    name: "fail-on-false",
    description: "Exit 1 when the assertion is false or null (opt-in). Without it the command prints true/false and exits 0 either way.",
    is_bool: true,
    short: None,
};

/// A single CLI command definition.
#[derive(Debug, Clone)]
pub struct CommandDef {
    pub name: &'static str,
    pub description: &'static str,
    pub category: Category,
    pub hidden: bool,
    /// Whether this command can be used in batch mode.
    ///
    /// Decided per command, not per category: a batch step is a page/DOM action plus `goto`, so
    /// a command whose effect outlives the tab (a browser-level CDP call such as `download`, a
    /// session, harness or install command) stays `false` even when its category looks
    /// DOM-shaped. The same category can hold both (Core and Snapshot do); new commands default
    /// to `false` and are enabled only once the batch tests cover them.
    pub batch_supported: bool,
    /// Ordered list of positional argument definitions.
    pub args: &'static [ArgDef],
    /// Named option definitions.
    pub options: &'static [OptionDef],
    /// Whether this command has end-to-end test coverage.
    #[allow(dead_code)]
    pub e2e_coverage: E2eCoverage,
    /// Function that resolves the MCP tool name given parsed args+options.
    pub tool_name_fn: fn(&HashMap<String, Value>) -> String,
    /// Function that builds the JSON parameters for the MCP call.
    pub tool_params_fn: fn(&HashMap<String, Value>) -> Value,
}

// ---------------------------------------------------------------------------
// Helper macros and builders
// ---------------------------------------------------------------------------

fn get_str<'a>(map: &'a HashMap<String, Value>, key: &str) -> Option<&'a str> {
    map.get(key).and_then(|v| v.as_str())
}

/// Normalize a cookie/storage domain for Chrome: trim surrounding whitespace,
/// strip a leading dot (Chrome rejects ".example.com"), and reject values that
/// collapse to an empty host or still contain whitespace.  Returns None for
/// invalid domains so callers can skip the option or surface a clear error
/// instead of sending a bad value.
fn normalize_cookie_domain(domain: &str) -> Option<String> {
    let trimmed = domain.trim().trim_start_matches('.');
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace()) {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// True for a Windows drive-qualified path (`C:\x`, `C:/x`, `C:x`) on *any*
/// host.
///
/// `std::path::Path::is_absolute()` only answers for the host platform: on
/// Linux and macOS `C:/tmp/dl` parses as a relative path whose first component
/// merely looks like a drive, so joining it onto the CWD fabricates
/// `<cwd>/C:/tmp/dl` — a directory that cannot exist on either machine.  Keep
/// the drive form verbatim: the backend (and the Chrome it drives) may live on
/// a different OS than the CLI, which is exactly the case `download --dir` and
/// `webdb export --output-dir` are used for.
///
/// Drive-*relative* forms (`C:tmp`, bare `C:`) are kept verbatim too.  They
/// mean "the current directory on drive C", which the CLI cannot resolve for
/// another host, and `Path::join` is host-dependent here (it truncates on
/// Windows and prepends the CWD on POSIX), so resolving them client-side would
/// produce a different — and always wrong — directory per platform.
fn has_windows_drive_prefix(dir: &str) -> bool {
    let mut chars = dir.chars();
    matches!(
        (chars.next(), chars.next()),
        (Some(drive), Some(':')) if drive.is_ascii_alphabetic()
    )
}

/// Resolve a user-supplied output directory to an absolute path against the
/// CLI's current working directory.  Paths that are already absolute (native
/// drive/UNC forms, a Windows `C:\`/`C:/` path even when the CLI runs on
/// POSIX, or rooted with `/` or `\` like the POSIX-style `/tmp/x` the tests and
/// docs use) are returned unchanged, as is any other drive-qualified form.  A
/// path with no drive or root is joined onto `std::env::current_dir()` so the
/// backend writes exports where the caller expects instead of resolving them
/// against the backend's own CWD.
fn absolutize_local_dir(dir: &str) -> String {
    let path = std::path::Path::new(dir);
    if path.is_absolute()
        || dir.starts_with('/')
        || dir.starts_with('\\')
        || has_windows_drive_prefix(dir)
    {
        return dir.to_string();
    }
    match std::env::current_dir() {
        Ok(cwd) => cwd.join(dir).to_string_lossy().into_owned(),
        Err(_) => dir.to_string(),
    }
}

/// Expand a leading `~` against the user's home directory, leaving any other
/// path verbatim.
///
/// A native command never receives PowerShell/bash tilde expansion when the
/// token is quoted (`--add-dir "~/corpus"`), and an unexpanded `~` would be
/// absolutized against the CLI's CWD into a path that cannot exist
/// (`<cwd>/~/corpus`). Only a *leading* `~` is a home reference; `~user` forms
/// are not expanded because neither shell passes them through.
fn expand_home_dir(dir: &str) -> String {
    let trimmed = dir.trim();
    let rest = match trimmed.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') || rest.starts_with('\\') => rest,
        _ => return trimmed.to_string(),
    };
    let Some(home) = dirs::home_dir() else {
        return trimmed.to_string();
    };
    let rest = rest.trim_start_matches(['/', '\\']);
    if rest.is_empty() {
        home.to_string_lossy().into_owned()
    } else {
        home.join(rest).to_string_lossy().into_owned()
    }
}

/// Resolve one `--add-dir <dir>` value into the absolute path the backend is
/// given.
///
/// The backend's working directory is the runtime bundle, not the user's shell
/// directory, so a relative folder has to be resolved here — in the process the
/// user actually typed the command in — exactly like `--output-dir` values are
/// (see [`absolutize_local_dir`]). Whether the folder exists is decided on the
/// backend, which is the only side that can see its own file system.
///
/// Shared with the interactive session's `/add-dir` command, so a folder granted
/// mid-session names the same directory as `--add-dir` would.
pub(crate) fn resolve_add_dir(dir: &str) -> String {
    absolutize_local_dir(&expand_home_dir(dir))
}

fn get_opt_str<'a>(map: &'a HashMap<String, Value>, key: &str) -> Option<&'a str> {
    map.get(key).and_then(|v| v.as_str())
}

/// Values of a **repeatable** option, in the order the user passed them.
///
/// `parse_raw_args` collects repeated non-boolean options into a JSON array
/// (`-e PAT1 -e PAT2`), while a single occurrence stays a plain string. Both
/// shapes are read here so a repeatable option behaves the same whether it was
/// given once or many times. Blank values are dropped: `--add-dir ""` must not
/// reach the backend as a folder named "". A non-string value (a stray boolean)
/// is ignored for the same reason.
fn get_str_list(map: &HashMap<String, Value>, key: &str) -> Vec<String> {
    let raw: Vec<&Value> = match map.get(key) {
        Some(Value::Array(values)) => values.iter().collect(),
        Some(value) => vec![value],
        None => Vec::new(),
    };
    raw.into_iter()
        .filter_map(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn get_string_value(map: &HashMap<String, Value>, key: &str) -> Option<String> {
    map.get(key).and_then(|value| match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    })
}

fn get_bool(map: &HashMap<String, Value>, key: &str) -> Option<bool> {
    map.get(key).and_then(|v| v.as_bool())
}

fn get_number_value(map: &HashMap<String, Value>, key: &str) -> Option<Value> {
    map.get(key).filter(|v| v.is_number()).cloned()
}

/// The trimmed, non-empty `--space` value of `mousemove`, when one was given.
///
/// The option is only meaningful for coordinate actions, and its presence is
/// what selects the engine-side conversion tool (`mouse_move_at`) instead of
/// the plain viewport move — see the `mousemove` command definition.
fn mousemove_space<'a>(map: &'a HashMap<String, Value>) -> Option<&'a str> {
    get_opt_str(map, "space").map(str::trim).filter(|s| !s.is_empty())
}

/// True when a move needs `mouse_move_at` (coordinate-space conversion or
/// explicit pacing) instead of the plain `browser_mouse_move_xy` tool.
///
/// `--allow-outside` is deliberately absent: it is a CLI-side hint switch and
/// must not change which engine tool runs (nor its arguments).
fn mousemove_needs_engine_options(map: &HashMap<String, Value>) -> bool {
    mousemove_space(map).is_some()
        || get_opt_str(map, "steps").is_some()
        || get_opt_str(map, "duration").is_some()
}

fn raw_positionals(map: &HashMap<String, Value>) -> Vec<String> {
    match map.get("_") {
        Some(Value::Array(values)) => values
            .iter()
            .skip(1)
            .filter_map(|value| value.as_str().map(ToOwned::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

fn looks_like_selector_or_ref(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return false;
    }

    trimmed.starts_with('#')
        || trimmed.starts_with('.')
        || trimmed.starts_with('[')
        || trimmed.starts_with("//")
        || trimmed.starts_with("xpath:")
        || trimmed.starts_with("css:")
        || trimmed.starts_with("backend:")
        || trimmed.starts_with("text=")
        || (trimmed.starts_with('e') && trimmed[1..].chars().all(|ch| ch.is_ascii_digit()))
}

/// Returns true if the value is an element reference pattern (e.g. "e5", "backend:15")
/// that should be rejected by commands requiring CSS selectors only.
pub fn is_element_reference(value: &str) -> bool {
    let trimmed = value.trim();
    (trimmed.starts_with('e') && trimmed[1..].chars().all(|ch| ch.is_ascii_digit()))
        || trimmed.starts_with("backend:")
}

/// Returns true if the value is a bare CSS selector (e.g. "#id", ".class", "[attr]")
/// that does not already have a known prefix (`css:`, `backend:`, `xpath:`, `text=`).
/// These selectors need a `css:` prefix so the backend can distinguish them from
/// backend node references.
fn resolve_key_and_ref(map: &HashMap<String, Value>) -> (String, Option<String>) {
    let positionals = raw_positionals(map);
    match positionals.as_slice() {
        [single] => (
            single.clone(),
            get_opt_str(map, "ref").map(ToOwned::to_owned),
        ),
        [first, second, ..] => {
            if looks_like_selector_or_ref(first) && !looks_like_selector_or_ref(second) {
                (second.clone(), Some(first.clone()))
            } else {
                (first.clone(), Some(second.clone()))
            }
        }
        _ => (
            get_str(map, "key").unwrap_or_default().to_string(),
            get_opt_str(map, "ref").map(ToOwned::to_owned),
        ),
    }
}

fn resolve_text_and_ref(map: &HashMap<String, Value>) -> (String, Option<String>) {
    let positionals = raw_positionals(map);
    match positionals.as_slice() {
        [single] => (
            single.clone(),
            get_opt_str(map, "ref").map(ToOwned::to_owned),
        ),
        [first, second, ..] => {
            if looks_like_selector_or_ref(first) && !looks_like_selector_or_ref(second) {
                (second.clone(), Some(first.clone()))
            } else {
                (first.clone(), Some(second.clone()))
            }
        }
        _ => (
            get_str(map, "text").unwrap_or_default().to_string(),
            get_opt_str(map, "ref").map(ToOwned::to_owned),
        ),
    }
}

// ---------------------------------------------------------------------------
// Page-load wait helpers
// ---------------------------------------------------------------------------

/// Build the JavaScript expression for `wait --load <strategy>`.
///
/// Supported strategies:
/// - `domcontentloaded` — DOM is parsed, scripts executed
/// - `load` — all static resources (images, stylesheets, etc.) have loaded
/// - `networkidle` — static resources loaded AND no XHR/fetch activity for
///   at least 500 ms
///
/// `networkidle` is a network heuristic only: page JS can still be computing
/// results after the quiet window (or start a new request), so callers that
/// need rendered content should poll for the result element instead.
///
/// Returns an error for unknown strategy names so the CLI can fail early.
pub fn load_strategy_js(load: &str) -> Result<String, String> {
    match load.to_ascii_lowercase().as_str() {
        "domcontentloaded" => {
            // readyState transitions: loading → interactive (DOMContentLoaded)
            // → complete (load).  Waiting for "not loading" covers both
            // interactive and complete — i.e. DOMContentLoaded has fired.
            Ok("document.readyState !== 'loading'".to_string())
        }
        "load" => {
            // The load event has fired: all stylesheets, images, fonts, and
            // other sub-resources have finished downloading.
            Ok("document.readyState === 'complete'".to_string())
        }
        "networkidle" => Ok(NETWORK_IDLE_JS.to_string()),
        other => Err(format!(
            "invalid --load value: '{other}'. Expected one of: networkidle, domcontentloaded, load"
        )),
    }
}

/// Convert a `crawl --timeout` budget into milliseconds.
///
/// A plain integer means seconds (the same reading the LoadOptions use) and the
/// `ms`/`s`/`m`/`h`/`d` suffixes are honoured; `None` when the value is not a
/// duration at all, so a caller can refuse it instead of silently falling back
/// to the server default.
///
/// This is the canonical implementation of the `--timeout` reading.  `main.rs`
/// keeps a private copy (`crawl_timeout_to_millis`, used by
/// `build_crawl_server_params`/`validate_crawl_timeout`); it should delegate
/// here so the flag is validated and translated by one implementation.
#[allow(dead_code)] // used by the crawl `--timeout` tests; see the doc note above
pub fn crawl_timeout_to_millis(value: &str) -> Option<i64> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let (number, factor) = if let Some(number) = value.strip_suffix("ms") {
        (number, 1_i64)
    } else if let Some(number) = value.strip_suffix('s') {
        (number, 1_000)
    } else if let Some(number) = value.strip_suffix('m') {
        (number, 60_000)
    } else if let Some(number) = value.strip_suffix('h') {
        (number, 3_600_000)
    } else if let Some(number) = value.strip_suffix('d') {
        (number, 86_400_000)
    } else {
        (value, 1_000)
    };
    if number.is_empty() || !number.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    number.parse::<i64>().ok().map(|n| n * factor)
}

/// Whether a link-discovery crawl collected no page beyond the seed URLs.
///
/// A depth-1 round answers "what does this listing page link to", so the portal
/// page itself is not part of the result: zero collected pages is the only signal
/// that every discovered link resolved back to an already-visited URL.  At depth
/// 2+ the seed pages *are* part of the result, so only the pages beyond one per
/// seed are new.
pub fn crawl_collected_no_new_pages(
    depth: i64,
    links_discovered: i64,
    page_count: usize,
    seed_count: usize,
) -> bool {
    if links_discovered <= 0 {
        return false;
    }
    let seed_pages_in_result = if depth >= 2 { seed_count } else { 0 };
    page_count <= seed_pages_in_result
}

/// The duration spelling handed to the backend for a load option (`-expires`,
/// `-pageLoadTimeout`).
///
/// The backend's duration parser reads a bare number as *milliseconds*, while every
/// user-facing surface of this CLI (`--timeout`, the option help, `crawl.md`) reads it
/// as seconds. Attaching the unit here is what keeps `--page-load-timeout 30` at 30
/// seconds instead of 30 milliseconds — and keeps a single-digit value (`5`) off the
/// backend's "invalid duration" sentinel, which is always expired.
fn load_option_duration(value: &str) -> String {
    let value = value.trim();
    if !value.is_empty() && value.chars().all(|c| c.is_ascii_digit()) {
        format!("{value}s")
    } else {
        value.to_string()
    }
}

/// Key a `tool_params_fn` uses to report a CLI-side argument error instead of
/// emitting a tool call the backend can only reject with an internal message.
///
/// A params builder cannot return `Result`, so the failure travels as this
/// sentinel and the dispatch layer turns it into a usage error (exit 2) before
/// anything is sent — the same contract as the existing `_invalid_domain`
/// sentinel.  `set` uses it for an unknown mode, a malformed `--json` header
/// payload, and missing coordinates/dimensions, all of which used to reach the
/// backend as a meaningless CDP call.
///
/// `main.rs` must check it next to `_invalid_domain`:
/// `if let Some(message) = tool_params.get(commands::CLI_ERROR_SENTINEL)
/// .and_then(|v| v.as_str()) { return Err(CliError(ExitCode::Usage,
/// message.to_string())); }`
pub const CLI_ERROR_SENTINEL: &str = "_cli_error";

/// Build a [`CLI_ERROR_SENTINEL`] payload carrying a user-facing message.
///
/// The payload deliberately carries no `method`, so even before the dispatch
/// layer learns to translate it, the call cannot perform a partial or
/// destructive CDP action.
fn cli_error(message: impl Into<String>) -> Value {
    let mut map = serde_json::Map::new();
    map.insert(
        CLI_ERROR_SENTINEL.to_string(),
        Value::String(message.into()),
    );
    Value::Object(map)
}

/// The closest candidate to `input` (Levenshtein distance ≤ 2, or a candidate
/// that starts with it), used for "did you mean" hints on typos.
pub fn closest_match<'a>(input: &str, candidates: &[&'a str]) -> Option<&'a str> {
    let input = input.trim().to_ascii_lowercase();
    if input.is_empty() {
        return None;
    }
    let mut best: Option<(usize, &'a str)> = None;
    for candidate in candidates {
        let distance = levenshtein_distance(&input, candidate);
        let acceptable = distance <= 2 || input.starts_with(candidate) || candidate.starts_with(&input);
        if acceptable && best.is_none_or(|(best_distance, _)| distance < best_distance) {
            best = Some((distance, candidate));
        }
    }
    best.map(|(_, candidate)| candidate)
}

/// Levenshtein edit distance between two strings.
fn levenshtein_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    let mut current = vec![0usize; b.len() + 1];
    for (i, a_char) in a.iter().enumerate() {
        current[0] = i + 1;
        for (j, b_char) in b.iter().enumerate() {
            let cost = usize::from(a_char != b_char);
            current[j + 1] = (previous[j + 1] + 1)
                .min(current[j] + 1)
                .min(previous[j] + cost);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[b.len()]
}

/// Read a required decimal option, naming the flag in the error.
///
/// `set <mode>` used `unwrap_or(default)` for these, so a missing flag silently
/// applied a value nobody asked for (`set geo` pinned the position to 0,0 and
/// `set device` shrank the viewport to 390x844).
fn require_number(args: &HashMap<String, Value>, key: &str, mode: &str) -> Result<f64, String> {
    let pair = match key {
        "lat" => "lon",
        "lon" => "lat",
        _ => "",
    };
    let together = if pair.is_empty() {
        String::new()
    } else {
        format!(" Give --{key} together with --{pair}.")
    };
    match get_opt_str(args, key) {
        None => Err(format!(
            "set {mode} requires --{key} <number> (missing --{key}).{together}"
        )),
        Some(raw) => raw.trim().parse::<f64>().map_err(|_| {
            format!("--{key} must be a number, got '{raw}' (set {mode}).{together}")
        }),
    }
}

/// Read a required integer option, naming the flag in the error.
fn require_integer(args: &HashMap<String, Value>, key: &str, mode: &str) -> Result<i64, String> {
    let pair = match key {
        "width" => "height",
        "height" => "width",
        _ => "",
    };
    let together = if pair.is_empty() {
        String::new()
    } else {
        format!(" Give --{key} together with --{pair}.")
    };
    match get_opt_str(args, key) {
        None => Err(format!(
            "set {mode} requires --{key} <px> (missing --{key}).{together}"
        )),
        Some(raw) => raw.trim().parse::<i64>().map_err(|_| {
            format!("--{key} must be a whole number of pixels, got '{raw}' (set {mode}).{together}")
        }),
    }
}

/// Options that belong to one `set <mode>`, excluding the ones every mode
/// shares (`--json` selects the JSON output envelope, `state` is the offline
/// switch, `mode` is the positional).
fn set_mode_options(mode: &str) -> &'static [&'static str] {
    match mode {
        "geo" => &["lat", "lon", "accuracy"],
        "headers" => &["json"],
        "media" => &["color-scheme"],
        "device" => &["width", "height", "dpr", "mobile"],
        _ => &[],
    }
}

/// Reject an option that belongs to a different `set` mode.
fn set_mode_option_error(mode: &str, args: &HashMap<String, Value>) -> Option<String> {
    let allowed = set_mode_options(mode);
    for (key, value) in args {
        if matches!(key.as_str(), "_" | "_.dd" | "mode" | "state" | "json") {
            continue;
        }
        if !SET_OPTION_KEYS.contains(&key.as_str()) {
            // Not a `set` option at all — the command-level unknown-option
            // check owns that report, so this one stays silent.
            continue;
        }
        // A boolean flag the user did not pass is absent from the map; a value
        // option is present with its value.
        if value.is_null() || allowed.contains(&key.as_str()) {
            continue;
        }
        let listed: Vec<String> = allowed.iter().map(|name| format!("--{name}")).collect();
        let for_mode = if listed.is_empty() {
            format!("`set {mode}` takes no mode-specific options.")
        } else {
            format!("`set {mode}` accepts {}.", listed.join(", "))
        };
        return Some(format!(
            "--{key} does not apply to `set {mode}`: it was ignored. {for_mode}"
        ));
    }
    None
}

/// Every option the `set` command declares.  Kept next to the mode table so a
/// new option cannot be added without deciding which mode owns it.
const SET_OPTION_KEYS: &[&str] = &[
    "lat",
    "lon",
    "accuracy",
    "json",
    "color-scheme",
    "width",
    "height",
    "dpr",
    "mobile",
];

/// CDP payload that grants the geolocation permission for one origin.
///
/// `set geo` issues `Emulation.setGeolocationOverride`, but Chrome gates
/// `navigator.geolocation.getCurrentPosition()` on the geolocation
/// *permission*: without this call the emulated position is invisible to page
/// script and the promise never settles.  The origin is the current page's, so
/// the dispatch layer (which can read the session's URL) issues it — a params
/// builder has no session access.
#[allow(dead_code)] // wired by the dispatch layer (main.rs), pinned by a unit test here
pub fn geolocation_grant_params(origin: &str) -> Value {
    json!({
        "method": "Browser.grantPermissions",
        "params": { "permissions": ["geolocation"], "origin": origin },
    })
}

/// Marker that [NETWORK_IDLE_JS] installs on the page to hold the tracker
/// state.  The CLI also uses it to recognise a `networkidle` wait when it
/// formats the result (the strategy name is not part of the tool call), so the
/// marker and the JavaScript below must stay in sync — a unit test asserts it.
pub const NETWORK_IDLE_MARKER: &str = "__b4_ni";

/// JavaScript expression that monkey-patches `fetch` and `XMLHttpRequest`
/// to track in-flight requests, then waits until all of the following are true:
///
/// 1. `document.readyState === 'complete'` (static resources loaded)
/// 2. No pending XHR / fetch requests
/// 3. At least 500 ms have passed since the last request completed
///
/// The tracking is installed once (via the `window.__b4_ni` sentinel) and
/// reused across polling iterations.
const NETWORK_IDLE_JS: &str = r#"(function(){
var s=window.__b4_ni;
if(!s){
s=window.__b4_ni={p:0,t:Date.now()};
var _f=window.fetch;
window.fetch=function(){
s.p++;s.t=Date.now();
return _f.apply(this,arguments).finally(function(){s.p--;s.t=Date.now()})
};
var XHR=window.XMLHttpRequest;
window.XMLHttpRequest=function(){
var x=new XHR,_s=x.send;
x.send=function(){
s.p++;s.t=Date.now();
x.addEventListener('loadend',function(){s.p--;s.t=Date.now()});
return _s.apply(this,arguments)
};
return x
}
}
return document.readyState==='complete'&&s.p===0&&(Date.now()-s.t)>=500
})()"#;

/// JavaScript expression that injects the `web-vitals` library from the CDN
/// and reports the Core Web Vitals (LCP, CLS, INP, FCP, TTFB).  Evaluated
/// with `--await` (awaitPromise).  A 3 s cap avoids hanging on INP, which
/// only settles after user interaction.
const VITALS_JS: &str = r#"(async () => {
    const load = () => new Promise((resolve, reject) => {
        if (window.webVitals) { resolve(); return; }
        const s = document.createElement('script');
        s.src = 'https://unpkg.com/web-vitals@3.5.2/dist/web-vitals.iife.js';
        s.onload = resolve;
        s.onerror = () => reject(new Error('Failed to load web-vitals from CDN (network required)'));
        document.head.appendChild(s);
    });
    await load();
    const { onLCP, onCLS, onINP, onFCP, onTTFB } = window.webVitals;
    const results = {};
    await new Promise((resolve) => {
        let pending = 5;
        const done = () => { if (--pending === 0) resolve(); };
        onLCP((m) => { results.LCP = m.value; done(); }, { reportAllChanges: true });
        onFCP((m) => { results.FCP = m.value; done(); }, { reportAllChanges: true });
        onCLS((m) => { results.CLS = m.value; done(); }, { reportAllChanges: true });
        onTTFB((m) => { results.TTFB = m.value; done(); });
        onINP((m) => { results.INP = m.value; done(); }, { reportAllChanges: true });
        setTimeout(resolve, 3000);
    });
    return JSON.stringify(results);
})()"#;

// ---------------------------------------------------------------------------
// Command definitions (static)
// ---------------------------------------------------------------------------

pub fn all_commands() -> Vec<CommandDef> {
    vec![
        // ---- Core ----
        CommandDef {
            name: "open",
            description: "Open a browser session or reconnect to an existing one",
            category: Category::Browsers,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef { name: "url", description: "The URL to navigate to", optional: true }],
            options: &[
                OptionDef { name: "headed", description: "Run browser in headed (GUI) mode. Default is headless.", is_bool: true, short: None },
                OptionDef { name: "headless", description: "Run browser in headless mode (this is the default)", is_bool: true, short: None },
                OptionDef { name: "fresh", description: "Close the current session and start a new one instead of reconnecting", is_bool: true, short: None },
                OptionDef { name: "profile", description: "Path to browser profile directory", is_bool: false, short: None },
                OptionDef { name: "profile-mode", description: "Browser profile mode (temporary, sequential, default)", is_bool: false, short: None },
                OptionDef { name: "interact-level", description: "Interaction level for the new session (for example FASTEST, FAST, DEFAULT)", is_bool: false, short: None },
                OptionDef { name: "display-mode <mode>", description: "Display mode of the new session: GUI, HEADLESS (the default), or SUPERVISED. Fixed at session creation; it replaces --headed/--headless, so pass one of them, not both", is_bool: false, short: None },
                OptionDef { name: "channel <name>", description: "Browser channel to launch and manage: chrome (the default), brave, ego-lite, or cloakbrowser (CloakBrowser, whose binary you install yourself). Fixed at session creation", is_bool: false, short: None },
                OptionDef { name: "max-open-tabs <n>", description: "Maximum number of open tabs in the session's browser context (backend default when omitted)", is_bool: false, short: None },
                OptionDef { name: "expect-url <glob>", description: "Warn on stderr when the page the launch landed on does not match this glob (`*` = any run, `?` = one character, case-insensitive). Opt-in: catches redirects and login walls without treating them as failures. CLI-side only — never sent to the backend", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |args| {
                if args.get("url").and_then(|v| v.as_str()).map(|u| !u.is_empty()).unwrap_or(false) {
                    "browser_navigate".to_string()
                } else {
                    "browser_snapshot".to_string()
                }
            },
            tool_params_fn: |args| {
                let url = get_opt_str(args, "url").unwrap_or("about:blank");
                let mut params = json!({ "url": url });
                // Default to headless mode for privacy and resource efficiency.
                // --headed explicitly opts into a visible browser window.
                // --headless takes priority over --headed when both are passed.
                //
                // `headed` is only set when a flag is explicitly passed, so
                // the session-reconnect path can detect (and warn about) a
                // display-mode flag that is ignored because an existing
                // session is reused.  `build_open_session_capabilities`
                // defaults to headless when the key is absent.
                if let Some(true) = get_bool(args, "headless") {
                    params["headed"] = json!(false);
                } else if let Some(true) = get_bool(args, "headed") {
                    params["headed"] = json!(true);
                }
                if let Some(true) = get_bool(args, "fresh") {
                    params["fresh"] = json!(true);
                }
                if let Some(pf) = get_opt_str(args, "profile") {
                    params["profilePath"] = json!(pf);
                }
                if let Some(pm) = get_opt_str(args, "profile-mode") {
                    params["profileMode"] = json!(pm);
                }
                if let Some(interact_level) = get_opt_str(args, "interact-level") {
                    params["interactLevel"] = json!(interact_level);
                }
                // `--display-mode` is the backend's own spelling of the display
                // axis (the same capability `swarm create --display-mode` sets),
                // so it is forwarded verbatim and normalized to the backend's
                // upper-case enum.  `--max-open-tabs` caps the tab count of the
                // session's browser context.
                if let Some(display_mode) = get_opt_str(args, "display-mode") {
                    params["displayMode"] = json!(display_mode.trim().to_ascii_uppercase());
                }
                // `--channel` picks the browser binary the backend launches and
                // manages. Canonicalized here so the persisted session state and
                // the backend's `browser.channel` always carry the same spelling;
                // "chrome" is the default and is forwarded as-is (the backend
                // treats it as the default channel).
                if let Some(channel) = get_opt_str(args, "channel") {
                    let normalized = channel.trim().to_ascii_lowercase();
                    let canonical = match normalized.as_str() {
                        "chrome" | "google-chrome" | "google chrome" => "chrome",
                        "ego-lite" | "ego" | "ego lite" | "egolite" => "ego-lite",
                        "cloakbrowser" | "cloak-browser" | "cloak browser" | "cloak" => "cloakbrowser",
                        _ => normalized.as_str(),
                    };
                    params["channel"] = json!(canonical);
                }
                if let Some(max_open_tabs) = get_opt_str(args, "max-open-tabs") {
                    params["maxOpenTabs"] = json!(max_open_tabs.trim());
                }
                // `--expect-url` is a CLI-side assertion, not a backend
                // capability: `handle_open` reads it after navigation and warns
                // on a mismatch.  It is carried here (not forwarded) because
                // `handle_open` builds the navigate params itself, so the key
                // never reaches the server.
                if let Some(expected) = get_opt_str(args, "expect-url") {
                    params["expectUrl"] = json!(expected.trim());
                }
                params
            },
        },
        CommandDef {
            name: "profile-import",
            description: "Import browser personal data (bookmarks, history, passwords, cookies, extensions) from system Chrome/Edge/Safari into a Browser4-managed profile snapshot. Requires the browser4-profile-import plugin on the backend. Use --list-sources to discover installed browsers first.",
            category: Category::Browsers,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "list-sources", description: "List installed browsers (chrome, edge, safari) and their profiles", is_bool: true, short: None },
                OptionDef { name: "source", description: "Source browser: chrome, edge or safari", is_bool: false, short: None },
                OptionDef { name: "profile", description: "Source Chrome/Edge profile name or directory name (default: first profile); ignored for safari", is_bool: false, short: None },
                OptionDef { name: "data", description: "Comma-separated subset of bookmarks,history,passwords,cookies,extensions (default: all; passwords excluded unless profileimport.allow.passwords=true)", is_bool: false, short: None },
                OptionDef { name: "into", description: "Import landing: temp (snapshot dir, default), prototype (seed the prototype profile), default (replace the default profile dir)", is_bool: false, short: None },
                OptionDef { name: "json", description: "Print the raw JSON result", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |args| {
                if get_bool(args, "list-sources").unwrap_or(false) {
                    "profile_import_list_sources".to_string()
                } else {
                    "profile_import_import".to_string()
                }
            },
            tool_params_fn: |args| {
                let mut params = json!({});
                if let Some(v) = get_opt_str(args, "source") { params["source"] = json!(v); }
                if let Some(v) = get_opt_str(args, "profile") { params["profile"] = json!(v); }
                if let Some(v) = get_opt_str(args, "data") { params["data"] = json!(v); }
                if let Some(v) = get_opt_str(args, "into") { params["into"] = json!(v); }
                params
            },
        },
        CommandDef {
            name: "session-info",
            description: "Report whether the active session already has a bound browser (read-only; never launches one)",
            category: Category::Browsers,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| "browser_session_info".to_string(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "attach",
            description: "Attach to an existing browser via CDP endpoint, channel name, or Browser4 Extension",
            category: Category::Browsers,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef {
                    name: "list",
                    description: "List the local browsers started with --remote-debugging-port (family, port, profile directory, CDP identity, page count) and exit. Client-side only: no backend, no session, nothing attached — pass a printed port to --cdp",
                    is_bool: true,
                    short: None,
                },
                OptionDef {
                    name: "cdp",
                    description: "CDP endpoint URL (e.g. http://localhost:9222) or channel name. Supported channels: chrome, chrome-beta, chrome-dev, chrome-canary, msedge, msedge-beta, msedge-dev, msedge-canary, ego-lite. A channel is verified against the browser that answers: a different family fails the attach instead of driving the wrong browser. ego-lite is resolved from its own processes only (start it with ego --remote-debugging-port=<port>)",
                    is_bool: false,
                    short: None,
                },
                OptionDef {
                    name: "cdp-format",
                    description: "How a WebSocket --cdp value is classified: auto (default, infer from the path), browser (drive it as a browser-level socket with its path and query preserved) or page (reduce it to host:port and discover pages over GET /json). Use browser for a hosted provider whose browser-level socket is not under /devtools/browser/<id>",
                    is_bool: false,
                    short: None,
                },
                OptionDef {
                    name: "endpoint",
                    description: "Remote Browser4 server endpoint URL (e.g. http://browser4-server:18182). Alone, switches the CLI to that server; cannot be combined with --extension, and a channel name is refused unless the endpoint is loopback",
                    is_bool: false,
                    short: None,
                },
                OptionDef {
                    name: "extension",
                    description: "Connect via the Browser4 Chrome Extension. Optionally specify a channel: chrome (default), chrome-beta, chrome-dev, chrome-canary, msedge, msedge-beta, msedge-dev, msedge-canary. Opens the connect page in that channel's own browser and fails if another browser answers; cannot be combined with --cdp or --endpoint",
                    is_bool: false,
                    short: None,
                },
                OptionDef {
                    name: "create-tab",
                    description: "When the CDP endpoint is reachable but has no page target, open exactly one blank tab in it and attach instead of refusing. This is an explicit, visible change to a browser Browser4 does not own, so it is never implicit; ignored for --extension, which already opens its own session tab",
                    is_bool: true,
                    short: None,
                },
                OptionDef {
                    name: "cdp-format",
                    description: "How a WebSocket --cdp value is classified: auto (default, infer from the path), browser (drive it as a browser-level socket with its path and query preserved) or page (reduce it to host:port and discover pages over GET /json). Use browser for a hosted provider whose browser-level socket is not under /devtools/browser/<id>",
                    is_bool: false,
                    short: None,
                },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "attach_browser".to_string(),
            tool_params_fn: |args| {
                let mut params = json!({});
                if let Some(cdp) = get_opt_str(args, "cdp") {
                    params["cdp"] = json!(cdp);
                }
                if let Some(ep) = get_opt_str(args, "endpoint") {
                    params["endpoint"] = json!(ep);
                }
                if let Some(ext) = get_opt_str(args, "extension") {
                    params["extension"] = json!(true);
                    // If the value is not "true", treat it as a channel name
                    if ext != "true" {
                        params["channel"] = json!(ext);
                    }
                }
                params
            },
        },
        CommandDef {
            name: "close",
            // On an attached session `close` detaches: it releases the tab(s)
            // the session drove and never terminates the user's browser.  The
            // old "Close the browser" wording read like it would kill Edge.
            description: "Close the current session (attached browsers detach; the external browser keeps running)",
            category: Category::Browsers,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |_| json!({}),
        },
        // Hidden alias: the dispatcher has accepted `"close" | "disconnect"`
        // for a long time and attach.md promises the spelling in several
        // places, but without a registry entry the command lookup failed first
        // with "Unknown command: 'disconnect'" (114038#2).
        CommandDef {
            name: "disconnect",
            description: "Alias of close — close the browser session (attached sessions detach; the external browser keeps running)",
            category: Category::Browsers,
            hidden: true,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "install",
            description: "Install the self-contained Browser4 runtime bundle (dependency jars + bundled JRE + launcher scripts)",
            category: Category::Install,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef {
                    name: "tag",
                    description: "Release tag to install, e.g. v4.9.3 (defaults to latest release)",
                    is_bool: false,
                    short: None,
                },
                OptionDef {
                    name: "force",
                    description: "Force re-download even when the requested tagged runtime is already installed",
                    is_bool: true,
                    short: None,
                },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut params = json!({});
                if let Some(tag) = get_opt_str(args, "tag") {
                    params["tag"] = json!(tag);
                }
                if let Some(force) = get_bool(args, "force") {
                    params["force"] = json!(force);
                }
                params
            },
        },
        CommandDef {
            name: "uninstall",
            description: "Remove all globally installed browser4-cli (npm, cargo) and its runtime data",
            category: Category::Install,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef {
                    name: "yes",
                    description: "Skip confirmation prompts (non-interactive mode)",
                    is_bool: true,
                    short: Some("y"),
                },
                OptionDef {
                    name: "dry-run",
                    description: "Show what would be removed without actually removing anything",
                    is_bool: true,
                    short: None,
                },
            ],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut params = json!({});
                if let Some(yes) = get_bool(args, "yes") {
                    params["yes"] = json!(yes);
                }
                if let Some(dry) = get_bool(args, "dry-run") {
                    params["dry_run"] = json!(dry);
                }
                params
            },
        },
        // ---- Skills (bundled skill files) ----
        CommandDef {
            name: "skills",
            description: "List bundled skill names (AI agent instructions for browser4-cli)",
            category: Category::Skills,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "skills-list",
            description: "List available bundled skills",
            category: Category::Skills,
            hidden: true,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "skills-get",
            description: "Output a skill's full content",
            category: Category::Skills,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "name", description: "Skill name to retrieve (e.g. browser4-cli)", optional: true },
            ],
            options: &[
                OptionDef {
                    name: "full",
                    description: "Include references and extra documentation",
                    is_bool: true,
                    short: None,
                },
                OptionDef {
                    name: "all",
                    description: "Output every bundled skill",
                    is_bool: true,
                    short: None,
                },
            ],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut params = json!({});
                if let Some(name) = get_opt_str(args, "name") {
                    params["name"] = json!(name);
                }
                if let Some(full) = get_bool(args, "full") {
                    params["full"] = json!(full);
                }
                if let Some(all) = get_bool(args, "all") {
                    params["all"] = json!(all);
                }
                params
            },
        },
        CommandDef {
            name: "skills-path",
            description: "Print the skill directory path",
            category: Category::Skills,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "name", description: "Skill name (if given, prints path to that skill's directory)", optional: true },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut params = json!({});
                if let Some(name) = get_opt_str(args, "name") {
                    params["name"] = json!(name);
                }
                params
            },
        },
        CommandDef {
            name: "skills-unpack",
            description: "Unpack bundled skill files to a directory",
            category: Category::Skills,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef {
                    name: "dest",
                    description: "Destination directory (defaults to the skills directory)",
                    optional: true,
                },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut params = json!({});
                if let Some(dest) = get_opt_str(args, "dest") {
                    params["dest"] = json!(dest);
                }
                params
            },
        },
        // ---- webminer (WebMiner, bundled skill) ----
        CommandDef {
            name: "webminer",
            description: "Run webminer (WebMiner): cluster downloaded HTML pages into interactive views. Subcommands: install, update, version, uninstall, run example, all, views. Other commands are forwarded to scent-miner.jar (runs locally, no Browser4 server needed).",
            category: Category::WebMiner,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef {
                name: "command",
                description: "webminer subcommand or a JAR command to forward (e.g. all <html-dir>)",
                optional: true,
            }],
            options: &[],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "webminer-install",
            description: "Download and install the webminer release (scent-miner.jar) to ~/.scent/webminer, verifying the SHA-256 checksum (GitHub Releases with an OSS mirror fallback)",
            category: Category::WebMiner,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef {
                name: "version",
                description: "Release tag to install (e.g. v0.0.7); defaults to the latest release",
                optional: true,
            }],
            options: &[OptionDef {
                name: "force",
                description: "Reinstall even when the same version is already installed",
                is_bool: true,
                short: None,
            }],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut params = json!({});
                if let Some(version) = get_opt_str(args, "version") {
                    params["version"] = json!(version);
                }
                if let Some(force) = get_bool(args, "force") {
                    params["force"] = json!(force);
                }
                params
            },
        },
        CommandDef {
            name: "webminer-update",
            description: "Update webminer to the latest release",
            category: Category::WebMiner,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "webminer-version",
            description: "Show the installed and latest available webminer versions",
            category: Category::WebMiner,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "webminer-uninstall",
            description: "Remove the installed webminer release from ~/.scent/webminer",
            category: Category::WebMiner,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Excluded, // uninstall targets real ~/.scent via WinAPI home — not redirectable in e2e
            tool_name_fn: |_| String::new(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "webminer-run-example",
            description: "Download the sample dataset and run the full webminer pipeline on it (requires 7-Zip)",
            category: Category::WebMiner,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "webminer-all",
            description: "Run the full webminer pipeline (encode → cluster → views) on a directory of HTML files",
            category: Category::WebMiner,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef {
                name: "dir",
                description: "Directory containing the downloaded HTML files",
                optional: false,
            }],
            options: &[
                OptionDef {
                    name: "max-files <n>",
                    description: "Maximum number of HTML files to process (default: 40)",
                    is_bool: false,
                    short: None,
                },
                OptionDef {
                    name: "output <dir>",
                    description: "Where to write the clustered results (default: <html-dir>-ml-output)",
                    is_bool: false,
                    short: None,
                },
                OptionDef {
                    name: "resume",
                    description: "Resume a previous run (optionally with a project id)",
                    is_bool: true,
                    short: None,
                },
            ],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut params = json!({});
                if let Some(dir) = get_opt_str(args, "dir") {
                    params["dir"] = json!(dir);
                }
                if let Some(n) = get_opt_str(args, "max-files") {
                    params["maxFiles"] = json!(n);
                }
                if let Some(out) = get_opt_str(args, "output") {
                    params["output"] = json!(out);
                }
                if let Some(r) = get_bool(args, "resume") {
                    params["resume"] = json!(r);
                }
                params
            },
        },
        CommandDef {
            name: "webminer-views",
            description: "Rebuild the interactive views (<project>.html, xlsx, json) from an existing clustering result directory",
            category: Category::WebMiner,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef {
                name: "result-dir",
                description: "Clustering result directory (e.g. <html-dir>-ml-output/kmeans-result/p<timestamp>)",
                optional: false,
            }],
            options: &[],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut params = json!({});
                if let Some(dir) = get_opt_str(args, "result-dir") {
                    params["resultDir"] = json!(dir);
                }
                params
            },
        },
        CommandDef {
            name: "batch",
            description: "Execute multiple commands in one invocation",
            category: Category::Core,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef {
                name: "command...",
                description: "Quoted command strings to execute sequentially",
                optional: true,
            }],
            options: &[
                OptionDef {
                    name: "bail",
                    description: "Stop on the first command failure",
                    is_bool: true,
                    short: None,
                },
                OptionDef {
                    name: "json",
                    description: "Read commands as JSON from stdin",
                    is_bool: true,
                    short: None,
                },
            ],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "loop",
            description:
                "Execute a task repeatedly on an interval. Supports plain text commands, \
                 x-sql queries (auto-detected by the server), browser4-cli subcommands \
                 (after --), and shell commands (--shell). Progress is persisted to disk \
                 under a configurable --name and can be resumed after interruption. \
                 Use --pause [--name] to pause a running loop (or combine --pause with a \
                 task to start in paused state), --resume [--name] to resume, \
                 --pause-all/--resume-all/--stop-all for bulk operations, --list to see \
                 all loops, --status [--name] to inspect, --stop [--name] to clear.",
            category: Category::Core,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef {
                name: "task",
                description: "The task to execute, use -- for a browser4-cli subcommand, \
                              --shell for a shell command, or pass plain text/x-sql directly. \
                              Omit for control operations (--list, --stop, --status, --resume, etc.)",
                optional: true,
            }],
            options: &[
                OptionDef {
                    name: "name",
                    description: "Loop name for persistence (default: default). \
                                  Named loops are stored in ~/.browser4/loops/<name>.json. \
                                  Only letters, digits, dots, hyphens, and underscores allowed.",
                    is_bool: false,
                    short: None,
                },
                OptionDef {
                    name: "interval",
                    description: "Seconds between iterations (default: 3600 = 1 hour)",
                    is_bool: false,
                    short: Some("i"),
                },
                OptionDef {
                    name: "count",
                    description: "Number of iterations before stopping (default: infinite)",
                    is_bool: false,
                    short: Some("n"),
                },
                OptionDef {
                    name: "timeout",
                    description: "Maximum total duration in seconds (default: 604800 = 1 week)",
                    is_bool: false,
                    short: Some("t"),
                },
                OptionDef {
                    name: "shell",
                    description: "Execute the task as a shell command (cmd /C or sh -c)",
                    is_bool: true,
                    short: None,
                },
                OptionDef {
                    name: "list",
                    description: "List all persisted loops",
                    is_bool: true,
                    short: None,
                },
                OptionDef {
                    name: "pause",
                    description: "Without a task: pause a running loop at the next iteration \
                                  boundary. With a task: create the loop in paused state; \
                                  --resume alone starts execution (it changes the state to \
                                  running and spawns a background process immediately). \
                                  Optionally specify --name to target a named loop.",
                    is_bool: true,
                    short: None,
                },
                OptionDef {
                    name: "resume",
                    description: "Resume a paused loop (control op — cannot be combined \
                                  with a task). Optionally specify --name to target a named loop.",
                    is_bool: true,
                    short: None,
                },
                OptionDef {
                    name: "pause-all",
                    description: "Pause all running loops at once",
                    is_bool: true,
                    short: None,
                },
                OptionDef {
                    name: "resume-all",
                    description: "Resume all paused loops at once",
                    is_bool: true,
                    short: None,
                },
                OptionDef {
                    name: "stop",
                    description: "Stop a loop and clear its persisted state. \
                                  Optionally specify --name to target a named loop.",
                    is_bool: true,
                    short: None,
                },
                OptionDef {
                    name: "stop-all",
                    description: "Stop and clear all persisted loops at once",
                    is_bool: true,
                    short: None,
                },
                OptionDef {
                    name: "status",
                    description: "Show loop state and progress. \
                                  Optionally specify --name to target a named loop.",
                    is_bool: true,
                    short: None,
                },
                OptionDef {
                    name: "history",
                    description: "Show recently completed loops (up to 200 most recent)",
                    is_bool: true,
                    short: None,
                },
                OptionDef {
                    name: "keep-state",
                    description: "Preserve the loop state file after normal completion \
                                  (by default it is auto-cleaned)",
                    is_bool: true,
                    short: None,
                },
            ],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                json!({ "task": get_str(args, "task").unwrap_or_default() })
            },
        },
        CommandDef {
            name: "goto",
            description: "Navigate to a URL, auto-opening or refreshing the session when needed. Use --new-tab to open the URL in a new browser tab instead of the current tab.",
            category: Category::Navigation,
            hidden: false,
            batch_supported: true,
            args: &[ArgDef { name: "url", description: "The URL to navigate to", optional: false }],
            options: &[
                OptionDef { name: "new-tab", description: "Open the URL in a new browser tab instead of navigating the current tab", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_navigate".to_string(),
            tool_params_fn: |args| {
                let url = get_str(args, "url").unwrap_or_default();
                let mut p = json!({ "url": url });
                if let Some(true) = get_bool(args, "new-tab") { p["newTab"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "go-back",
            description: "Go back to the previous page",
            category: Category::Navigation,
            hidden: false,
            batch_supported: true,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_navigate_back".to_string(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "go-forward",
            description: "Go forward to the next page",
            category: Category::Navigation,
            hidden: false,
            batch_supported: true,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_navigate_forward".to_string(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "reload",
            description: "Reload the current page",
            category: Category::Navigation,
            hidden: false,
            batch_supported: true,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_reload".to_string(),
            tool_params_fn: |_| json!({}),
        },
        // ---- Keyboard ----
        CommandDef {
            name: "press",
            description: "Press a key on the focused element or an optional target ref, `a`, `ArrowLeft`",
            category: Category::Keyboard,
            hidden: false,
            batch_supported: true,
            args: &[
                ArgDef { name: "key", description: "Name of the key to press or a character to generate, such as `ArrowLeft` or `a`", optional: false },
                ArgDef { name: "ref", description: "Optional CSS selector or element reference to receive the key press", optional: true },
            ],
            options: &[
                OptionDef { name: "verify", description: "Verify the key press was applied by reading the element value", is_bool: true, short: None },
                OptionDef { name: "follow", description: "After pressing, detect and follow navigation to new tabs", is_bool: true, short: None },
                OptionDef { name: "no-snapshot", description: "Skip the automatic post-command accessibility tree snapshot", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_press_key".to_string(),
            tool_params_fn: |args| {
                let (key, reference) = resolve_key_and_ref(args);
                let mut params = json!({ "key": key });
                if let Some(reference) = reference {
                    params["ref"] = json!(reference);
                }
                params
            },
        },
        CommandDef {
            name: "key",
            description: "Press a key on the focused element or an optional target ref (alias of press), `a`, `ArrowLeft`",
            category: Category::Keyboard,
            hidden: false,
            batch_supported: true,
            args: &[
                ArgDef { name: "key", description: "Name of the key to press or a character to generate, such as `ArrowLeft` or `a`", optional: false },
                ArgDef { name: "ref", description: "Optional CSS selector or element reference to receive the key press", optional: true },
            ],
            options: &[
                OptionDef { name: "verify", description: "Verify the key press was applied by reading the element value", is_bool: true, short: None },
                OptionDef { name: "follow", description: "After pressing, detect and follow navigation to new tabs", is_bool: true, short: None },
                OptionDef { name: "no-snapshot", description: "Skip the automatic post-command accessibility tree snapshot", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_press_key".to_string(),
            tool_params_fn: |args| {
                let (key, reference) = resolve_key_and_ref(args);
                let mut params = json!({ "key": key });
                if let Some(reference) = reference {
                    params["ref"] = json!(reference);
                }
                params
            },
        },
        CommandDef {
            name: "keyboard",
            description: "Press a key on the focused element or an optional target ref (alias of press), `a`, `ArrowLeft`",
            category: Category::Keyboard,
            hidden: false,
            batch_supported: true,
            args: &[
                ArgDef { name: "key", description: "Name of the key to press or a character to generate, such as `ArrowLeft` or `a`", optional: false },
                ArgDef { name: "ref", description: "Optional CSS selector or element reference to receive the key press", optional: true },
            ],
            options: &[
                OptionDef { name: "verify", description: "Verify the key press was applied by reading the element value", is_bool: true, short: None },
                OptionDef { name: "follow", description: "After pressing, detect and follow navigation to new tabs", is_bool: true, short: None },
                OptionDef { name: "no-snapshot", description: "Skip the automatic post-command accessibility tree snapshot", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_press_key".to_string(),
            tool_params_fn: |args| {
                let (key, reference) = resolve_key_and_ref(args);
                let mut params = json!({ "key": key });
                if let Some(reference) = reference {
                    params["ref"] = json!(reference);
                }
                params
            },
        },
        CommandDef {
            name: "type",
            description: "Type text into the focused element or an optional target ref. Passing a ref is recommended for reliable targeting; without a ref, text may go nowhere if no element is currently focused. Long text (>150 chars) or multi-line text types in one bulk insert when a ref is given (method=exec/auto) instead of character by character.",
            category: Category::Keyboard,
            hidden: false,
            batch_supported: true,
            args: &[
                ArgDef { name: "text", description: "Text to type into the element", optional: false },
                ArgDef { name: "ref", description: "Optional CSS selector or element reference to type into", optional: true },
            ],
            options: &[
                OptionDef { name: "submit", description: "Whether to submit entered text (press Enter after)", is_bool: true, short: None },
                OptionDef { name: "verify", description: "Verify text was correctly typed after completion (advisory CLI-side report on stderr; the strict driver read-back is available to tool callers via the verify argument)", is_bool: true, short: None },
                OptionDef { name: "method", description: "Insertion strategy with a ref: auto (default; per-character for short text, one execCommand('insertText') bulk insert for long/multi-line text), chars (always per-character), exec (always bulk insert)", is_bool: false, short: None },
                OptionDef { name: "focus", description: "Click the target element to focus it before typing, ensuring the element is in an interactive state", is_bool: true, short: None },
                OptionDef { name: "timeout", description: "Max seconds to wait for the element to become interactable (default: 30)", is_bool: false, short: None },
                OptionDef { name: "no-snapshot", description: "Skip the automatic post-command accessibility tree snapshot", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_press_sequentially".to_string(),
            tool_params_fn: |args| {
                let (text, reference) = resolve_text_and_ref(args);
                let mut p = json!({ "text": text });
                if let Some(reference) = reference {
                    p["ref"] = json!(reference);
                }
                if let Some(submit) = get_bool(args, "submit") {
                    p["submit"] = json!(submit);
                }
                if let Some(method) = get_opt_str(args, "method") {
                    p["method"] = json!(method);
                }
                if let Some(timeout) = get_opt_str(args, "timeout") {
                    if let Ok(secs) = timeout.parse::<u64>() {
                        p["timeoutMillis"] = json!(secs * 1000);
                    }
                }
                p
            },
        },
        CommandDef {
            name: "keydown",
            description: "Press a key down on the keyboard",
            category: Category::Keyboard,
            hidden: false,
            batch_supported: true,
            args: &[ArgDef { name: "key", description: "Name of the key to press", optional: false }],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_keydown".to_string(),
            tool_params_fn: |args| json!({ "key": get_str(args, "key").unwrap_or_default() }),
        },
        CommandDef {
            name: "keyup",
            description: "Press a key up on the keyboard",
            category: Category::Keyboard,
            hidden: false,
            batch_supported: true,
            args: &[ArgDef { name: "key", description: "Name of the key to press", optional: false }],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_keyup".to_string(),
            tool_params_fn: |args| json!({ "key": get_str(args, "key").unwrap_or_default() }),
        },
        // ---- Mouse ----
        CommandDef {
            name: "mousemove",
            description: "Move mouse to a given position",
            category: Category::Mouse,
            hidden: false,
            batch_supported: true,
            args: &[
                ArgDef { name: "x", description: "X coordinate in main-frame viewport CSS pixels", optional: false },
                ArgDef { name: "y", description: "Y coordinate in main-frame viewport CSS pixels", optional: false },
            ],
            options: &[
                OptionDef { name: "no-snapshot", description: "Skip the automatic post-command accessibility tree snapshot", is_bool: true, short: None },
                OptionDef { name: "space", description: "Coordinate space of <x>/<y>: 'viewport' (default, main-frame viewport CSS pixels) or 'document' (absolute page pixels, the space of snapshot/htmlsnapshot boxes — converted by the engine right before the move)", is_bool: false, short: None },
                OptionDef { name: "steps", description: "Number of mouse-move events to emit (default: the driver's distance-derived human-like path)", is_bool: false, short: None },
                OptionDef { name: "duration", description: "Total movement duration in milliseconds (default: the driver's human-like pace)", is_bool: false, short: None },
                OptionDef { name: "allow-outside", description: "Do not hint when the coordinate is outside the viewport; the dispatch itself is unchanged", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |args| {
                // A document-space coordinate must be converted by the engine at
                // dispatch time: the CLI cannot do it, because it would have to
                // read scrollY in an earlier round trip and the page can scroll
                // (click/hover scroll into view) in between. Explicit pacing
                // lives on the same tool because the engine owns the mouse.
                if mousemove_needs_engine_options(args) {
                    "mouse_move_at".to_string()
                } else {
                    "browser_mouse_move_xy".to_string()
                }
            },
            tool_params_fn: |args| {
                // A non-numeric coordinate used to fall back to 0, so
                // `mousemove abc 200` silently parked the pointer in the
                // top-left corner and exited 0.  Report it as a usage error
                // before the tool call is sent (the dispatch layer turns this
                // sentinel into exit code 2), matching the batch path.
                let mut params = serde_json::Map::new();
                for axis in ["x", "y"] {
                    match get_number_value(args, axis) {
                        Some(value) => {
                            params.insert(axis.to_string(), value);
                        }
                        None => {
                            return cli_error(format!(
                                "Invalid {} for mousemove: expected a number (e.g. 'mousemove 120 240').",
                                axis
                            ));
                        }
                    }
                }
                if let Some(space) = mousemove_space(args) {
                    let normalized = space.to_ascii_lowercase();
                    if normalized != "document" && normalized != "viewport" {
                        return cli_error(format!(
                            "Invalid space '{space}' for mousemove: expected 'document' or 'viewport'."
                        ));
                    }
                    params.insert("space".to_string(), json!(normalized));
                }
                for (option, field) in [("steps", "steps"), ("duration", "durationMillis")] {
                    let Some(raw) = get_opt_str(args, option) else {
                        continue;
                    };
                    match raw.trim().parse::<i64>() {
                        Ok(value) if value > 0 => {
                            params.insert(field.to_string(), json!(value));
                        }
                        _ => {
                            return cli_error(format!(
                                "Invalid --{option} for mousemove: expected a positive integer, got '{raw}'."
                            ));
                        }
                    }
                }
                Value::Object(params)
            },
        },
        CommandDef {
            name: "mousedown",
            description: "Press mouse down",
            category: Category::Mouse,
            hidden: false,
            batch_supported: true,
            args: &[ArgDef { name: "button", description: "Button to press, defaults to left", optional: true }],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_mouse_down".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(b) = get_opt_str(args, "button") { p["button"] = json!(b); }
                p
            },
        },
        CommandDef {
            name: "mouseup",
            description: "Press mouse up",
            category: Category::Mouse,
            hidden: false,
            batch_supported: true,
            args: &[ArgDef { name: "button", description: "Button to press, defaults to left", optional: true }],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_mouse_up".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(b) = get_opt_str(args, "button") { p["button"] = json!(b); }
                p
            },
        },
        CommandDef {
            name: "mousewheel",
            description: "Scroll mouse wheel",
            category: Category::Mouse,
            hidden: false,
            batch_supported: true,
            args: &[
                ArgDef { name: "dx", description: "Horizontal scroll delta (deltaX)", optional: false },
                ArgDef { name: "dy", description: "Vertical scroll delta (deltaY)", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_mouse_wheel".to_string(),
            tool_params_fn: |args| {
                json!({
                    "deltaX": get_number_value(args, "dx").unwrap_or_else(|| json!(0)),
                    "deltaY": get_number_value(args, "dy").unwrap_or_else(|| json!(0)),
                })
            },
        },
        CommandDef {
            name: "scroll",
            description: "Scroll the page in a given direction by the specified number of pixels (relative to current position). Output shows direction, amount, and new scroll position.",
            category: Category::Mouse,
            hidden: false,
            batch_supported: true,
            args: &[
                ArgDef { name: "direction", description: "Scroll direction: up, down, left, or right", optional: false },
                ArgDef { name: "pixels", description: "Number of pixels to scroll", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |args| {
                let direction = get_str(args, "direction").unwrap_or_default().to_ascii_lowercase();
                match direction.as_str() {
                    "left" | "right" => "browser_mouse_wheel".to_string(),
                    _ => "scroll_by".to_string(),
                }
            },
            tool_params_fn: |args| {
                let direction = get_str(args, "direction").unwrap_or_default().to_ascii_lowercase();
                let pixels = get_number_value(args, "pixels")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                match direction.as_str() {
                    "down" => json!({ "pixels": pixels }),
                    "up" => json!({ "pixels": -pixels }),
                    "right" => json!({ "deltaX": pixels, "deltaY": 0.0 }),
                    "left" => json!({ "deltaX": -pixels, "deltaY": 0.0 }),
                    _ => json!({ "pixels": pixels }),
                }
            },
        },
        // ---- Core interactions ----
        CommandDef {
            name: "click",
            description: "Perform click on a web page",
            category: Category::Mouse,
            hidden: false,
            batch_supported: true,
            args: &[
                ArgDef { name: "ref", description: "Target element: snapshot ref (e5, backend:15) or CSS selector (#id, .class, tag[attr])", optional: false },
                ArgDef { name: "button", description: "Button to click: left (default), right, or middle", optional: true },
            ],
            options: &[
                OptionDef { name: "count <n>", description: "Click this many times (2 = double click, 3 = triple click). Each press carries an increasing clickCount, which is what turns a triple click into a text selection; combines with --button but not with --modifiers", is_bool: false, short: None },
                OptionDef { name: "modifiers", description: "Modifier key held during the click: Control, Shift, Alt, or Meta (one key; use `keydown`/`keyup` to hold a key across commands)", is_bool: false, short: None },
                OptionDef { name: "follow", description: "After clicking, detect and follow navigation to new tabs", is_bool: true, short: None },
                OptionDef { name: "no-snapshot", description: "Skip the automatic post-command accessibility tree snapshot", is_bool: true, short: None },
                OptionDef { name: "auto-dismiss-dialogs", description: "Auto-accept any native JavaScript dialog (alert/confirm/prompt) triggered by the click", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_click".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({ "ref": get_str(args, "ref").unwrap_or_default() });
                if let Some(b) = get_opt_str(args, "button") { p["button"] = json!(b); }
                // `tab.click(selector, count)` drives CDP clickCount, so the CLI
                // forwards an integer.  An unparsable value is forwarded as-is:
                // the backend then rejects it loudly ("Parameter 'count' must
                // be Int") instead of the CLI silently clicking once.
                if let Some(raw) = get_opt_str(args, "count") {
                    let raw = raw.trim();
                    match raw.parse::<i64>() {
                        Ok(count) => p["count"] = json!(count),
                        Err(_) => p["count"] = json!(raw),
                    }
                }
                if let Some(m) = args.get("modifiers") { p["modifiers"] = m.clone(); }
                if args.contains_key("auto-dismiss-dialogs") { p["autoDismissDialogs"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "dblclick",
            description: "Perform double click on a web page",
            category: Category::Mouse,
            hidden: false,
            batch_supported: true,
            args: &[
                ArgDef { name: "ref", description: "Target element: snapshot ref (e5, backend:15) or CSS selector (#id, .class, tag[attr])", optional: false },
                ArgDef { name: "button", description: "Button to click: left (default), right, or middle", optional: true },
            ],
            options: &[
                OptionDef { name: "modifiers", description: "Modifier key held during the double click: Control, Shift, Alt, or Meta (one key)", is_bool: false, short: None },
                OptionDef { name: "follow", description: "After clicking, detect and follow navigation to new tabs", is_bool: true, short: None },
                OptionDef { name: "no-snapshot", description: "Skip the automatic post-command accessibility tree snapshot", is_bool: true, short: None },
                OptionDef { name: "auto-dismiss-dialogs", description: "Auto-accept any native JavaScript dialog (alert/confirm/prompt) triggered by the double-click", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_click".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({
                    "ref": get_str(args, "ref").unwrap_or_default(),
                    "doubleClick": true,
                });
                if let Some(b) = get_opt_str(args, "button") { p["button"] = json!(b); }
                if let Some(m) = args.get("modifiers") { p["modifiers"] = m.clone(); }
                if args.contains_key("auto-dismiss-dialogs") { p["autoDismissDialogs"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "drag",
            description: "Perform drag and drop between two elements",
            category: Category::Mouse,
            hidden: false,
            batch_supported: true,
            args: &[
                ArgDef { name: "startRef", description: "Exact source element reference from the page snapshot", optional: false },
                ArgDef { name: "endRef", description: "Target element: snapshot ref (e5, backend:15) or CSS selector (#id, .class, tag[attr])", optional: false },
            ],
            options: &[
                OptionDef { name: "at", description: "Where on the target to drop: center (default), top, or bottom. top/bottom pin the drop point to the target edge so list reorder drops land before/after the target deterministically", is_bool: false, short: None },
                OptionDef { name: "no-snapshot", description: "Skip the automatic post-command accessibility tree snapshot", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_drag".to_string(),
            tool_params_fn: |args| {
                json!({
                    "startRef": get_str(args, "startRef").unwrap_or_default(),
                    "endRef": get_str(args, "endRef").unwrap_or_default(),
                    "at": get_str(args, "at").unwrap_or_else(|| "center"),
                })
            },
        },
        CommandDef {
            name: "fill",
            description: "Fill text into editable element, replacing its content. Works on framework-controlled inputs (React/Vue value trackers) and rich-text contenteditable editors (Draft.js/ProseMirror/Lexical): the write goes through the native value setter / one editor insert transaction and is read back, so a page that drops it fails loudly instead of reporting success.",
            category: Category::Keyboard,
            hidden: false,
            batch_supported: true,
            args: &[
                ArgDef { name: "ref", description: "Target element: snapshot ref (e5, backend:15) or CSS selector (#id, .class, tag[attr])", optional: false },
                ArgDef { name: "text", description: "Text to fill into the element", optional: false },
            ],
            options: &[
                OptionDef { name: "submit", description: "Whether to submit entered text (press Enter after)", is_bool: true, short: None },
                OptionDef { name: "verify", description: "Fail when the element's content after the write does not match the text (otherwise only a write the page dropped entirely fails)", is_bool: true, short: None },
                OptionDef { name: "timeout", description: "Max seconds to wait for the element to become interactable (default: 30)", is_bool: false, short: None },
                OptionDef { name: "no-snapshot", description: "Skip the automatic post-command accessibility tree snapshot", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_type".to_string(),
            tool_params_fn: |args| {
                // get_string_value (not get_str): build_command_args stores
                // numeric-looking positionals as JSON numbers, so `fill "#el" 42`
                // would otherwise lose the text ("42" → Number → "" via get_str).
                let mut p = json!({
                    "ref": get_str(args, "ref").unwrap_or_default(),
                    "text": get_string_value(args, "text").unwrap_or_default(),
                });
                if let Some(submit) = get_bool(args, "submit") {
                    p["submit"] = json!(submit);
                }
                // `--verify` used to document a read-back that was never wired
                // through: the tool call carried no verify argument, so the
                // option exited 0 without checking anything. Forward it.
                if let Some(verify) = get_bool(args, "verify") {
                    p["verify"] = json!(verify);
                }
                if let Some(timeout) = get_opt_str(args, "timeout") {
                    if let Ok(secs) = timeout.parse::<u64>() {
                        p["timeoutMillis"] = json!(secs * 1000);
                    }
                }
                p
            },
        },
        CommandDef {
            name: "hover",
            description: "Hover over element on page",
            category: Category::Mouse,
            hidden: false,
            batch_supported: true,
            args: &[ArgDef { name: "ref", description: "Target element: snapshot ref (e5, backend:15) or CSS selector (#id, .class, tag[attr])", optional: false }],
            options: &[
                OptionDef { name: "no-snapshot", description: "Skip the automatic post-command accessibility tree snapshot", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_hover".to_string(),
            tool_params_fn: |args| json!({ "ref": get_str(args, "ref").unwrap_or_default() }),
        },
        CommandDef {
            name: "select",
            description: "Select an option in a dropdown",
            category: Category::Core,
            hidden: false,
            batch_supported: true,
            args: &[
                ArgDef { name: "ref", description: "Target element: snapshot ref (e5, backend:15) or CSS selector (#id, .class, tag[attr])", optional: false },
                ArgDef { name: "val", description: "Option value or visible label to select (case-insensitive)", optional: false },
            ],
            options: &[
                OptionDef { name: "verify", description: "Verify the selection after the fact: accepts the option value or its visible label (case-insensitive); a genuine mismatch exits non-zero", is_bool: true, short: None },
                OptionDef { name: "no-snapshot", description: "Skip the automatic post-command accessibility tree snapshot", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_select_option".to_string(),
            tool_params_fn: |args| {
                let value = get_str(args, "val").unwrap_or_default();
                json!({ "ref": get_str(args, "ref").unwrap_or_default(), "values": [value] })
            },
        },
        CommandDef {
            name: "upload",
            description: "Upload one or multiple local files to a file input on the page: upload <ref> <file> [file...]. Files must be readable by the browser process on the host running the backend (local mode: the same machine). Use --no-snapshot to skip the automatic post-command accessibility tree snapshot.",
            category: Category::Core,
            hidden: false,
            batch_supported: true,
            args: &[
                ArgDef { name: "ref", description: "CSS selector or element reference for the file input", optional: false },
                ArgDef { name: "file", description: "Absolute path of a file to upload (repeatable: multiple file paths upload together)", optional: false },
            ],
            options: &[
                OptionDef { name: "no-snapshot", description: "Skip the automatic post-command accessibility tree snapshot", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_file_upload".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({ "ref": get_str(args, "ref").unwrap_or_default() });
                // The upload-specific arg builder (build_upload_args) provides
                // `paths` as a JSON array of every file positional.  Fall back
                // to the single `file` value for direct tool_params_fn callers
                // (unit tests, batch compilation).
                let paths: Vec<String> = args
                    .get("paths")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                    .filter(|a: &Vec<String>| !a.is_empty())
                    .unwrap_or_else(|| {
                        vec![get_str(args, "file").unwrap_or_default().to_string()]
                    });
                p["paths"] = json!(paths);
                p
            },
        },
        CommandDef {
            name: "check",
            description: "Check a checkbox or radio button",
            category: Category::Core,
            hidden: false,
            batch_supported: true,
            args: &[ArgDef { name: "ref", description: "Target element: snapshot ref (e5, backend:15) or CSS selector (#id, .class, tag[attr])", optional: false }],
            options: &[
                OptionDef { name: "no-snapshot", description: "Skip the automatic post-command accessibility tree snapshot", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_check".to_string(),
            tool_params_fn: |args| json!({ "ref": get_str(args, "ref").unwrap_or_default() }),
        },
        CommandDef {
            name: "uncheck",
            description: "Uncheck a checkbox or radio button",
            category: Category::Core,
            hidden: false,
            batch_supported: true,
            args: &[ArgDef { name: "ref", description: "Target element: snapshot ref (e5, backend:15) or CSS selector (#id, .class, tag[attr])", optional: false }],
            options: &[
                OptionDef { name: "no-snapshot", description: "Skip the automatic post-command accessibility tree snapshot", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_uncheck".to_string(),
            tool_params_fn: |args| json!({ "ref": get_str(args, "ref").unwrap_or_default() }),
        },
        CommandDef {
            name: "wait",
            description: "Wait for a condition: element, time, text, URL pattern, page load, or JS expression",
            category: Category::Core,
            hidden: false,
            batch_supported: true,
            args: &[
                ArgDef { name: "target", description: "Element selector (e.g. e1) or wait duration in milliseconds", optional: true },
            ],
            options: &[
                OptionDef { name: "text", description: "Wait until this text appears on the page", is_bool: false, short: None },
                OptionDef { name: "url", description: "Wait until the URL matches this glob pattern (e.g. **/checkout*, */login)", is_bool: false, short: None },
                OptionDef { name: "load", description: "Wait for page load state: networkidle, domcontentloaded, or load (networkidle only settles the network — poll `wait <result-selector>` for late-rendered results)", is_bool: false, short: None },
                OptionDef { name: "fn", description: "Wait until this JavaScript expression returns true", is_bool: false, short: None },
                OptionDef { name: "download", description: "Wait until a download in the given directory completes (polls for .crdownload files)", is_bool: true, short: None },
                OptionDef { name: "dir", description: "Download directory to watch (with --download; default: ./downloads)", is_bool: false, short: None },
                OptionDef { name: "timeout", description: "Maximum time to wait in milliseconds (default: 30000)", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |args| {
                if get_bool(args, "download").unwrap_or(false) {
                    String::new() // local poll — handled in main.rs
                } else if get_opt_str(args, "text").is_some() || get_opt_str(args, "fn").is_some() || get_opt_str(args, "load").is_some() {
                    "wait_for_function".to_string()
                } else if get_opt_str(args, "url").is_some() {
                    "wait_for_page".to_string()
                } else if get_number_value(args, "target").is_some() {
                    "delay".to_string()
                } else {
                    "wait_for_selector".to_string()
                }
            },
            tool_params_fn: |args| {
                // --download is a local poll handled in main.rs — pass through
                // dir/timeout verbatim so the handler can read them.
                if get_bool(args, "download").unwrap_or(false) {
                    let mut p = json!({ "download": true });
                    if let Some(d) = get_opt_str(args, "dir") { p["dir"] = json!(d); }
                    if let Some(t) = get_opt_str(args, "timeout") { p["timeout"] = json!(t); }
                    return p;
                }
                // Resolve --timeout, defaulting to 30 000 ms
                let timeout_millis: i64 = get_opt_str(args, "timeout")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(30000);

                if let Some(text) = get_opt_str(args, "text") {
                    let escaped = serde_json::to_string(text)
                        .unwrap_or_else(|_| format!("{:?}", text));
                    let expr = format!("document.body.innerText.includes({})", escaped);
                    json!({ "pageFunction": expr, "timeoutMillis": timeout_millis })
                } else if let Some(fn_expr) = get_opt_str(args, "fn") {
                    json!({ "pageFunction": fn_expr, "timeoutMillis": timeout_millis })
                } else if let Some(load) = get_opt_str(args, "load") {
                    let expr = load_strategy_js(load)
                        .unwrap_or_else(|e| panic!("{e}"));
                    json!({ "pageFunction": expr, "timeoutMillis": timeout_millis })
                } else if let Some(url) = get_opt_str(args, "url") {
                    json!({ "url": url, "timeoutMillis": timeout_millis })
                } else if let Some(millis) = get_number_value(args, "target") {
                    json!({ "millis": millis })
                } else {
                    json!({ "selector": get_str(args, "target").unwrap_or_default(), "timeoutMillis": timeout_millis })
                }
            },
        },
        CommandDef {
            name: "get",
            description: "Extract data from a page element: text, html, box, styles, property, or attr",
            category: Category::Core,
            hidden: false,
            batch_supported: true,
            args: &[
                ArgDef { name: "mode", description: "What to extract: text, html, box, styles, property, or attr", optional: false },
                ArgDef { name: "selector", description: "Snapshot ref (e5) or CSS selector (e.g. .price, #main). Refs resolve most reliably; CSS selector support varies by mode (see Notes)", optional: false },
                ArgDef { name: "name", description: "Property or attribute name (required for property and attr modes)", optional: true },
            ],
            options: &[
                OptionDef { name: "raw", description: "Text mode only: return the text exactly as stored in the DOM, without whitespace normalization", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |args| {
                let mode = get_str(args, "mode").unwrap_or_default().to_ascii_lowercase();
                match mode.as_str() {
                    "html" | "styles" => "browser_evaluate".to_string(),
                    "box" => "bounding_box".to_string(),
                    "property" => "select_first_property_value_or_null".to_string(),
                    "attr" => "select_first_attribute_or_null".to_string(),
                    _ => "select_first_text_or_null".to_string(),
                }
            },
            tool_params_fn: |args| {
                let mode = get_str(args, "mode").unwrap_or_default().to_ascii_lowercase();
                let selector = get_str(args, "selector").unwrap_or_default();
                let name = get_str(args, "name").unwrap_or_default();
                match mode.as_str() {
                    "html" => json!({ "expression": "element => element.innerHTML", "ref": selector }),
                    "styles" => {
                        let expr = "element => { const s = getComputedStyle(element); const o = {}; for (let i = 0; i < s.length; i++) { const k = s[i]; o[k] = s.getPropertyValue(k); } return o; }";
                        json!({ "expression": expr, "ref": selector })
                    },
                    "box" => json!({ "selector": selector }),
                    "property" => json!({ "selector": selector, "propName": name }),
                    "attr" => json!({ "selector": selector, "attrName": name }),
                    _ => {
                        let mut p = json!({ "selector": selector });
                        if args.contains_key("raw") { p["raw"] = json!(true); }
                        p
                    }
                }
            },
        },
        CommandDef {
            name: "snapshot",
            description: "Capture page snapshot to obtain element refs. Run 'help snapshot' for the filtering, scoping, and output options.",
            category: Category::Core,
            hidden: false,
            batch_supported: true,
            args: &[],
            options: &[
                OptionDef { name: "filename", description: "Save snapshot to file instead of returning it in the response — a bare name is written to the snapshot directory with a .yml extension", is_bool: false, short: None },
                OptionDef { name: "boxes", description: "Include each element's bounding box as [box=x,y,width,height] (enabled by default). Boxes are document-absolute, the space of the htmlsnapshot `vi` boxes.", is_bool: true, short: None },
                OptionDef { name: "no-boxes", description: "Disable bounding boxes in snapshot output", is_bool: true, short: None },
                OptionDef { name: "viewport-boxes", description: "Render each [box=...] in viewport coordinates (subtract the current scrollY) instead of the default document-absolute space — the space `mousemove` consumes", is_bool: true, short: None },
                OptionDef { name: "interactive", description: "Interactive-only rendering: keeps the interactive nodes (pointer/role) and merges their inner text into the names, so each ref line reads as a self-contained target; non-interactive nodes (li[draggable] wrappers, tooltip spans) are dropped. Combine with -v <n> (e.g. -i -v 0) to bound a long page, and with --stdout to see the refs inline.", is_bool: true, short: Some("i") },
                OptionDef { name: "urls", description: "Include href URLs for link elements", is_bool: true, short: Some("u") },
                OptionDef { name: "compact", description: "Remove empty structural elements (enabled by default)", is_bool: true, short: Some("c") },
                OptionDef { name: "no-compact", description: "Disable compact mode; include all structural nodes", is_bool: true, short: None },
                OptionDef { name: "depth", description: "Limit tree depth to n levels (default: unlimited)", is_bool: false, short: Some("d") },
                OptionDef { name: "selector", description: "Scope snapshot to a CSS selector (use --selector; -s is reserved for --session globally). Note: root-to-leaf ancestor elements outside the matched scope are included for tree-path context.", is_bool: false, short: None },
                OptionDef { name: "raw", description: "Strip page info and return only snapshot content (alias for --stdout)", is_bool: true, short: None },
                OptionDef { name: "stdout", description: "Print snapshot content to stdout instead of saving to file. Large trees are paginated (default 2000 lines/page) — when truncated, a hint is appended to stdout (and the full footer goes to stderr). Use --all or --page-size 0 to print the complete tree.", is_bool: true, short: None },
                OptionDef { name: "viewport", description: "Capture specific screen-height page chunks (viewports). Each chunk = one screen height (~viewport height px). Indices are scroll-relative: 0 = current visible screen, 1 = one below, -1 = one above. Formats: single index (3), comma list (0,2,4), range (1-3), or mixed (0,2-4,7). Example: -v 1-3 captures the 2nd through 4th screen-heights.", is_bool: false, short: Some("v") },
                OptionDef { name: "auto-diff", description: "Capture, then append a diff appendix against the previous deliberate snapshot: `### Diff` with `## Removed` / `## Modified` / `## Added` sections, each line `+|-|~ role \"name\" [ref=…] [box=…]`. The full current tree is printed first — this is not a filtered view, so read the appendix (or redirect and grep it, or use `snapshot grep --diff`). The report is also persisted next to the capture as <capture>.diff.txt. Note: after page navigation (goto/open), all elements appear as changed because the entire DOM is new.", is_bool: true, short: None },
                OptionDef { name: "page", short: None, is_bool: false, description: "Page number for paginated snapshot output (1-based, default: 1)" },
                OptionDef { name: "page-size", short: None, is_bool: false, description: "Lines per page for snapshot output (default: 2000; 0 = unlimited)" },
                OptionDef { name: "all", short: None, is_bool: true, description: "Show all output, disabling pagination" },
                OptionDef { name: "brief", short: Some("b"), is_bool: true, description: "Output only page URL and title (skip the accessibility tree). Useful for quick 'am I on the right page?' checks without the full snapshot output." },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_snapshot".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(f) = get_opt_str(args, "filename") { p["filename"] = json!(f); }
                if let Some(true) = get_bool(args, "no-boxes") { p["boxes"] = json!(false); }
                else if let Some(true) = get_bool(args, "boxes") { p["boxes"] = json!(true); }
                if let Some(true) = get_bool(args, "viewport-boxes") { p["viewportBoxes"] = json!(true); }
                if let Some(true) = get_bool(args, "interactive") { p["interactive"] = json!(true); }
                if let Some(true) = get_bool(args, "urls") { p["urls"] = json!(true); }
                if let Some(true) = get_bool(args, "no-compact") { p["compact"] = json!(false); }
                else if let Some(true) = get_bool(args, "compact") { p["compact"] = json!(true); }
                if let Some(d) = get_opt_str(args, "depth") {
                    if let Ok(n) = d.parse::<i32>() { p["depth"] = json!(n); }
                }
                if let Some(s) = get_opt_str(args, "selector") { p["selector"] = json!(s); }
                if let Some(v) = get_opt_str(args, "viewport") { p["viewports"] = json!(v); }
                // Pass through CLI-side flags so the handler can check them
                // (they are stripped from server-bound args in handle_snapshot).
                if let Some(true) = get_bool(args, "raw") { p["raw"] = json!(true); }
                if let Some(true) = get_bool(args, "stdout") { p["stdout"] = json!(true); }
                if let Some(true) = get_bool(args, "auto-diff") { p["auto-diff"] = json!(true); }
                if let Some(true) = get_bool(args, "brief") { p["brief"] = json!(true); }
                // Pagination flags (CLI-side, not sent to server)
                if let Some(true) = get_bool(args, "all") { p["all"] = json!(true); }
                if let Some(pg) = get_opt_str(args, "page") { p["page"] = json!(pg); }
                if let Some(ps) = get_opt_str(args, "page-size") { p["page-size"] = json!(ps); }
                p
            },
        },
        CommandDef {
            name: "snapshot-grep",
            description: "Search snapshot YAML content using regex patterns with grep-style output",
            category: Category::Core,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "pattern", description: "Regex or literal pattern to search for. Use | for alternation (e.g. 'price|rating|stars') — an escaped \\| is also accepted and converted. Rust regex dialect: ^ and $ anchor the start/end of a line, so write a literal dollar as [$] (e.g. '[$][0-9]+'); \\$ also compiles as an escaped dollar, but [$] survives every shell. Use -F to match plain text", optional: true },
            ],
            options: &[
                OptionDef { name: "ignore-case", short: Some("i"), is_bool: true, description: "Case-insensitive matching" },
                OptionDef { name: "regexp", short: Some("e"), is_bool: false, description: "Additional regex pattern (repeatable). Use -e PATTERN for alternation, e.g. -e price -e rating -e stars" },
                OptionDef { name: "no-line-number", short: None, is_bool: true, description: "Suppress line numbers in output" },
                OptionDef { name: "line-number", short: Some("n"), is_bool: true, description: "GNU grep -n compatibility — line numbers are printed by default, so -n is a no-op here; use --no-line-number to suppress them" },
                OptionDef { name: "after-context", short: Some("A"), is_bool: false, description: "Show N lines after each match" },
                OptionDef { name: "before-context", short: Some("B"), is_bool: false, description: "Show N lines before each match" },
                OptionDef { name: "context", short: Some("C"), is_bool: false, description: "Show N lines before and after each match" },
                OptionDef { name: "invert-match", short: Some("v"), is_bool: true, description: "Select non-matching lines" },
                OptionDef { name: "count", short: Some("c"), is_bool: true, description: "Print only the count of matching LINES — a minified one-line page counts once, however many times the pattern occurs. For the number of OCCURRENCES use -o <pattern> and count its output lines (`... grep -o '[$][0-9.]+' | wc -l`)" },
                OptionDef { name: "files-with-matches", short: Some("l"), is_bool: true, description: "Print only whether matches exist" },
                OptionDef { name: "fixed-strings", short: Some("F"), is_bool: true, description: "Treat pattern as a literal string, not regex" },
                OptionDef { name: "word-regexp", short: Some("w"), is_bool: true, description: "Match only whole words" },
                OptionDef { name: "only-matching", short: Some("o"), is_bool: true, description: "Print only the matched parts of each line (grep -o), one match per line — the way to harvest a value such as [$][0-9.]+ from the surrounding markup, and to count OCCURRENCES (`| wc -l`) where -c counts matching lines" },
                OptionDef { name: "extended-regexp", short: Some("E"), is_bool: true, description: "Extended regex (ERE) — already the default. Accepted for compatibility with grep -E." },
                OptionDef { name: "selector", short: None, is_bool: false, description: "CSS selector to scope the search to" },
                OptionDef { name: "diff", short: None, is_bool: true, description: "Search the auto-diff report persisted by the last `snapshot --auto-diff` (next to its capture as <capture>.diff.txt) instead of a freshly captured tree — the only way to find its `## Added` / `## Removed` / `+ ` / `- ` lines, which never appear in a live tree" },
                OptionDef { name: "page", short: None, is_bool: false, description: "Page number (1-based, default: 1)" },
                OptionDef { name: "page-size", short: None, is_bool: false, description: "Lines per page (default: 2000)" },
                OptionDef { name: "all", short: None, is_bool: true, description: "Show all output, disabling pagination" },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_snapshot".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                for (k, v) in args {
                    if k != "_" {
                        p[k] = v.clone();
                    }
                }
                p
            },
        },
        CommandDef {
            name: "snapshot-list",
            description: "List saved snapshot files with timestamps and sizes",
            category: Category::Core,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "count", short: Some("n"), is_bool: false, description: "Show only the most recent N snapshots (default: 20)" },
                OptionDef { name: "all", short: None, is_bool: true, description: "Show all snapshots including archived ones" },
            ],
            e2e_coverage: E2eCoverage::Excluded, // filesystem-only, no backend
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut p = json!({});
                for (k, v) in args {
                    if k != "_" { p[k] = v.clone(); }
                }
                p
            },
        },
        CommandDef {
            name: "snapshot-clean",
            description: "Remove old snapshot files from the snapshot directory",
            category: Category::Core,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "keep", short: Some("k"), is_bool: false, description: "Keep the most recent N snapshots, delete the rest (default: 100)" },
                OptionDef { name: "all", short: None, is_bool: true, description: "Remove all snapshot files (including archive)" },
                OptionDef { name: "dry-run", short: None, is_bool: true, description: "Show what would be deleted without actually deleting" },
            ],
            e2e_coverage: E2eCoverage::Excluded, // filesystem-only, no backend
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut p = json!({});
                for (k, v) in args {
                    if k != "_" { p[k] = v.clone(); }
                }
                p
            },
        },
        CommandDef {
            name: "diff-snapshot",
            description: "Diff two saved accessibility-tree snapshot files. With one path, diffs it against the previous snapshot; with none, diffs the two most recent snapshots.",
            category: Category::Snapshot,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "before", description: "First snapshot file path (optional — defaults to the previous snapshot)", optional: true },
                ArgDef { name: "after", description: "Second snapshot file path (optional — defaults to the most recent snapshot)", optional: true },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested, // filesystem-only, covered by mock scenario
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut p = json!({});
                for (k, v) in args {
                    if k != "_" { p[k] = v.clone(); }
                }
                p
            },
        },
        CommandDef {
            name: "eval",
            description: "Evaluate JavaScript expression on page or element. The result goes to stdout: there is NO --output option, so write it to a file with the shell (`eval --file x.js > out.json`) when it is large. Prefer --file or --stdin on Windows to avoid shell quoting issues. Use --await for async code (fetch, Promises) — one evaluate cannot exceed the driver's fixed 30s page-evaluate deadline (--timeout does not widen it; use `wait --fn` or `wait <ms>` for a longer wait). Use --wait-selector for pages that render content asynchronously (React/SPA). Objects and arrays are serialized as JSON; use --json to JSON-wrap scalar results.",
            category: Category::Core,
            hidden: false,
            batch_supported: true,
            args: &[
                ArgDef { name: "expression", description: "JavaScript expression or function to evaluate", optional: true },
                ArgDef { name: "ref", description: "CSS selector or snapshot ref to scope evaluation to an element. Expression must be an arrow function: element => element.property", optional: true },
            ],
            options: &[
                OptionDef { name: "ref", description: "CSS selector or snapshot ref to scope evaluation. Expression must be an arrow function: element => element.property", is_bool: false, short: None },
                OptionDef { name: "file", description: "Read JavaScript expression from a file instead of the command line (RECOMMENDED on Windows to avoid shell quoting)", is_bool: false, short: None },
                OptionDef { name: "stdin", description: "Read JavaScript expression from stdin (useful for piping multi-line scripts without shell quoting)", is_bool: true, short: None },
                OptionDef { name: "js", description: "Shorthand for --stdin: read JavaScript expression from stdin", is_bool: true, short: None },
                OptionDef { name: "base64", description: "Decode the expression argument as base64 before execution (avoids shell quoting issues on Windows)", is_bool: true, short: None },
                OptionDef { name: "json", description: "Serialize the result as JSON with native types: strings stay quoted strings; numbers/booleans/null/objects/arrays keep their JSON types", is_bool: true, short: None },
                OptionDef { name: "await", description: "Wait for the evaluated expression's Promise to resolve before returning the result (one evaluate cannot exceed the driver's fixed 30s page-evaluate deadline — --timeout does not widen it; use `wait --fn`/`wait <ms>` for longer waits)", is_bool: true, short: None },
                OptionDef { name: "wait-selector", description: "Wait for a CSS selector to appear in the DOM before evaluating (use for async-rendered content like React/SPA pages)", is_bool: false, short: None },
                OptionDef { name: "wait-timeout", description: "Max time in ms to wait for --wait-selector (default: 30000)", is_bool: false, short: None },
                OptionDef { name: "world", description: "JavaScript world to evaluate in: main (default) = the page's own world, where page-defined globals like window.myApp resolve; isolated = the driver's runtime world (__browser4_runtime__), which page scripts cannot see or modify", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_evaluate".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({ "expression": get_str(args, "expression").unwrap_or_default() });
                if let Some(r) = get_opt_str(args, "ref") { p["ref"] = json!(r); }
                // --file, --stdin, and --base64 are carried through tool_params so the
                // dispatch logic in main.rs can detect them and read/decode the
                // expression content. They are stripped before the server call.
                if let Some(f) = get_opt_str(args, "file") { p["file"] = json!(f); }
                if get_bool(args, "stdin").unwrap_or(false) { p["stdin"] = json!(true); }
                if get_bool(args, "js").unwrap_or(false) { p["stdin"] = json!(true); }
                if get_bool(args, "base64").unwrap_or(false) { p["base64"] = json!(true); }
                if get_bool(args, "json").unwrap_or(false) { p["json"] = json!(true); }
                if get_bool(args, "await").unwrap_or(false) { p["awaitPromise"] = json!(true); }
                if let Some(sel) = get_opt_str(args, "wait-selector") { p["waitSelector"] = json!(sel); }
                if let Some(t) = get_opt_str(args, "wait-timeout") { p["waitTimeout"] = json!(t); }
                // Which JavaScript world the script sees.  Passed through verbatim:
                // the backend validates the value (main|isolated) so a typo is
                // refused instead of silently evaluating in the other world.
                if let Some(w) = get_opt_str(args, "world") { p["world"] = json!(w); }
                p
            },
        },
        CommandDef {
            name: "console",
            description: "List console messages",
            category: Category::DevTools,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "min-level", description: "Level of the console messages to return. Defaults to \"info\"", optional: true },
            ],
            options: &[
                OptionDef { name: "clear", description: "Whether to clear the console list", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |args| {
                if get_bool(args, "clear").unwrap_or(false) {
                    "browser_console_clear".to_string()
                } else {
                    "browser_console_messages".to_string()
                }
            },
            tool_params_fn: |args| {
                if get_bool(args, "clear").unwrap_or(false) {
                    json!({})
                } else {
                    let mut p = json!({});
                    if let Some(l) = get_opt_str(args, "min-level") { p["level"] = json!(l); }
                    p
                }
            },
        },
        CommandDef {
            name: "errors",
            description: "List console error messages (alias of `console --min-level error`)",
            category: Category::DevTools,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "clear", description: "Whether to clear the console list", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |args| {
                if get_bool(args, "clear").unwrap_or(false) {
                    "browser_console_clear".to_string()
                } else {
                    "browser_console_messages".to_string()
                }
            },
            tool_params_fn: |args| {
                if get_bool(args, "clear").unwrap_or(false) {
                    json!({})
                } else {
                    json!({ "level": "error" })
                }
            },
        },
        CommandDef {
            name: "cdp",
            description: "Send an arbitrary Chrome DevTools Protocol (CDP) command and print the JSON result. For advanced browser interactions not covered by standard WebDriver commands. CDP method names use dot notation (e.g. \"Page.captureScreenshot\", \"Runtime.evaluate\", \"DOM.getDocument\"). Optional params can be passed as a JSON object via --json.",
            category: Category::DevTools,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "method", description: "CDP method name, e.g. \"Page.captureScreenshot\", \"Runtime.evaluate\"", optional: false },
            ],
            options: &[
                OptionDef { name: "json", description: "Params as a JSON object string, e.g. '{\"format\": \"jpeg\"}'", is_bool: false, short: None },
                OptionDef { name: "file", description: "Read params from a JSON file instead of --json", is_bool: false, short: None },
                OptionDef { name: "stdin", description: "Read params as JSON from stdin", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "execute_cdp_command".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({ "method": get_str(args, "method").unwrap_or_default() });
                if let Some(js) = get_opt_str(args, "json") { p["json"] = json!(js); }
                if let Some(f) = get_opt_str(args, "file") { p["file"] = json!(f); }
                if get_bool(args, "stdin").unwrap_or(false) { p["stdin"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "profiler-start",
            description: "Start the V8 CPU profiler (CDP Profiler domain) so the next page interactions are recorded",
            category: Category::DevTools,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested, // live profiler session scenario
            tool_name_fn: |_| String::new(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "profiler-stop",
            description: "Stop the V8 CPU profiler and save the profile as a .cpuprofile file (Chrome DevTools / speedscope compatible)",
            category: Category::DevTools,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "file", description: "Output .cpuprofile file path (default: profiler-<timestamp>.cpuprofile in the current directory)", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested, // live profiler session scenario
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(f) = get_opt_str(args, "file") { p["file"] = json!(f); }
                p
            },
        },
        CommandDef {
            name: "download",
            description: "Configure the browser to allow downloads into a directory (CDP Browser.setDownloadBehavior). Downloads then land in the given folder instead of the browser default. Relative --dir values are resolved against the CLI's working directory, so `download` and `wait --download` always watch the same folder.",
            category: Category::Network,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "dir", description: "Download directory — a relative path (including the default: downloads) is resolved against the CLI's current directory and sent as an absolute path", is_bool: false, short: None },
                OptionDef { name: "behavior", description: "Download behavior: allow (default) or deny", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested, // real download flow via download fixture
            tool_name_fn: |_| "execute_cdp_command".to_string(),
            tool_params_fn: |args| {
                // Resolve client-side: Chrome resolves `downloadPath` against the
                // *browser* process's working directory, while `wait --download`
                // resolves the same spelling against the CLI's — so a relative
                // default made the two watch different folders, and the
                // eventual file landed somewhere nobody was looking.
                let dir = absolutize_local_dir(get_opt_str(args, "dir").unwrap_or("downloads"));
                let behavior = get_opt_str(args, "behavior").unwrap_or("allow");
                json!({
                    "method": "Browser.setDownloadBehavior",
                    "params": { "behavior": behavior, "downloadPath": dir },
                })
            },
        },
        CommandDef {
            name: "network-requests",
            description: "List network requests tracked for the current tab, with optional filters (URL substring, resource type, HTTP method, status). Network tracking is enabled on first use; requests are kept in a bounded in-memory buffer. The default output is a compact table (method, status, type, URL); --json prints the raw envelope.",
            category: Category::Network,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "filter", description: "Only requests whose URL contains this text (case-insensitive)", is_bool: false, short: None },
                OptionDef { name: "type", description: "Comma-separated resource types, e.g. xhr,fetch", is_bool: false, short: None },
                OptionDef { name: "method", description: "HTTP method, e.g. POST", is_bool: false, short: None },
                OptionDef { name: "status", description: "Status filter: 200, 2xx, or a range like 400-499", is_bool: false, short: None },
                OptionDef { name: "limit <n>", description: "Print only the newest <n> requests (default: the whole tracked buffer). Applied by the CLI's table renderer; the header reports the total and the buffer window.", is_bool: false, short: None },
                OptionDef { name: "clear", description: "Drop all tracked requests first", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_network_requests".to_string(),
            tool_params_fn: |args| {
                // Only the filters the backend declares are sent: its
                // `networkRequests` arguments are validated strictly, so a
                // CLI-side key such as `limit` must stay in the parsed map for
                // the printer to read rather than travelling to the tool.
                let mut p = json!({});
                if let Some(f) = get_opt_str(args, "filter") { p["filter"] = json!(f); }
                if let Some(t) = get_opt_str(args, "type") { p["type"] = json!(t); }
                if let Some(m) = get_opt_str(args, "method") { p["method"] = json!(m); }
                if let Some(s) = get_opt_str(args, "status") { p["status"] = json!(s); }
                if get_bool(args, "clear").unwrap_or(false) { p["clear"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "network-request",
            description: "Fetch the full detail of one tracked network request: request/response headers, timing, and the response body (fetched on demand).",
            category: Category::Network,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "requestId", description: "The network request id shown by `network requests`", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_network_request".to_string(),
            tool_params_fn: |args| {
                // Request ids can look numeric (CDP ids are strings but some
                // sources emit plain digits); get_string_value keeps them as
                // text instead of dropping them like as_str does.
                json!({ "requestId": get_string_value(args, "requestId").unwrap_or_default() })
            },
        },
        CommandDef {
            name: "network-route",
            description: "Route matching requests to a mock response or abort them (CDP Fetch interception). URL patterns: \"*\" matches all; plain text matches URLs containing it; \"*\" globs are supported (e.g. **/api/users). Provide exactly one action: --abort or --body.",
            category: Category::Network,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "urlPattern", description: "URL pattern to intercept (e.g. **/api/users, or * for every request)", optional: false },
            ],
            options: &[
                OptionDef { name: "abort", description: "Fail matching requests instead of sending them", is_bool: true, short: None },
                OptionDef { name: "body", description: "Mock response body (e.g. a JSON string)", is_bool: false, short: None },
                OptionDef { name: "content-type", description: "Content-Type for the mock response (e.g. application/json)", is_bool: false, short: None },
                OptionDef { name: "resource-type", description: "Only intercept these CDP resource types (comma-separated, e.g. xhr,fetch)", is_bool: false, short: None },
                OptionDef { name: "type", description: "Alias of --resource-type", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_network_route".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({ "urlPattern": get_str(args, "urlPattern").unwrap_or_default() });
                if get_bool(args, "abort").unwrap_or(false) { p["abort"] = json!(true); }
                if let Some(b) = get_opt_str(args, "body") { p["body"] = json!(b); }
                if let Some(c) = get_opt_str(args, "content-type") { p["contentType"] = json!(c); }
                if let Some(t) = get_opt_str(args, "resource-type").or_else(|| get_opt_str(args, "type")) { p["resourceType"] = json!(t); }
                p
            },
        },
        CommandDef {
            name: "network-unroute",
            description: "Remove request routes; without a URL pattern every route is removed and Fetch interception is disabled.",
            category: Category::Network,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "urlPattern", description: "The exact URL pattern to unroute (omit to remove all routes)", optional: true },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_network_unroute".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(u) = get_opt_str(args, "urlPattern") { p["urlPattern"] = json!(u); }
                p
            },
        },
        CommandDef {
            name: "network-routes",
            description: "List the request routes currently registered on the tab, in registration order (pattern, action, mock content type, resource types). Read-only: inspecting the active routes no longer means removing them first.",
            category: Category::Network,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_network_routes".to_string(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "har-start",
            description: "Start a HAR recording session on the current tab. Response bodies are captured per --content mode once recording is active; stop with `network har stop [path]`.",
            category: Category::Network,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "content", description: "Which response bodies to embed: none (default), text (text-like MIME types), or all (binary base64)", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_har_start".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(c) = get_opt_str(args, "content") { p["contentMode"] = json!(c); }
                p
            },
        },
        CommandDef {
            name: "har-stop",
            description: "Stop the active HAR recording and print the HAR 1.2 document to stdout, or save it to a .har file when a path is given.",
            category: Category::Network,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "path", description: "Output .har file path (agent-browser compatible positional); omit to print the HAR JSON to stdout", optional: true },
            ],
            options: &[
                OptionDef { name: "path", description: "Output .har file path (alias of the positional path); omit to print the HAR JSON to stdout", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_har_stop".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(f) = get_opt_str(args, "path") { p["path"] = json!(f); }
                p
            },
        },
        CommandDef {
            name: "tool-call",
            description: "Invoke any MCP tool by name (generic passthrough) and print the JSON result. Use this for plugin-provided agent tools that have no dedicated CLI command, e.g. `tool call captcha_detect`, `tool call captcha_get_balance`. Tool names use snake_case (captcha.detect -> captcha_detect); list them with `tool list` (or GET /mcp/tools), and see a plugin domain's methods with `plugin <domain> --help`. Arguments can be passed as a JSON object via --json.",
            category: Category::DevTools,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "name", description: "MCP tool name in snake_case, e.g. \"captcha_detect\", \"captcha_solve\"", optional: false },
            ],
            options: &[
                OptionDef { name: "json", description: "Tool arguments as a JSON object string, e.g. '{\"type\": \"RECAPTCHA_V2\", \"siteKey\": \"...\"}'", is_bool: false, short: None },
                OptionDef { name: "fail-on-error", description: "Exit non-zero when the tool reports a failure in its payload (success:false, isError:true, a non-empty error field, or a leading PERMISSION_DENIED refusal), so shell scripts can branch on the exit code", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |args| get_str(args, "name").unwrap_or_default().to_string(),
            tool_params_fn: |args| {
                let mut p = json!({ "name": get_str(args, "name").unwrap_or_default() });
                if let Some(js) = get_opt_str(args, "json") { p["json"] = json!(js); }
                if let Some(true) = get_bool(args, "fail-on-error") { p["failOnError"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "tool-list",
            description: "List the MCP tool names the running backend advertises (GET /mcp/tools), one per line. Use --filter to narrow the list, and `tool call <name>` to invoke one. `plugin list` lists installed plugin JARs; this lists the callable tools they contribute.",
            category: Category::DevTools,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "filter", description: "Only print tool names containing this substring (case-insensitive), e.g. --filter captcha", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(f) = get_opt_str(args, "filter") { p["filter"] = json!(f); }
                p
            },
        },
        CommandDef {
            name: "dialog-accept",
            description: "Accept a dialog",
            category: Category::Core,
            hidden: false,
            batch_supported: true,
            args: &[ArgDef { name: "prompt", description: "The text of the prompt in case of a prompt dialog", optional: true }],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_handle_dialog".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({ "accept": true });
                if let Some(t) = get_opt_str(args, "prompt") { p["promptText"] = json!(t); }
                p
            },
        },
        CommandDef {
            name: "dialog-dismiss",
            description: "Dismiss a dialog",
            category: Category::Core,
            hidden: false,
            batch_supported: true,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_handle_dialog".to_string(),
            tool_params_fn: |_| json!({ "accept": false }),
        },
        CommandDef {
            name: "dialog-status",
            description: "Query whether a native JavaScript dialog (alert/confirm/prompt) is pending and, if so, its type and message",
            category: Category::Core,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_dialog_status".to_string(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "focus",
            description: "Focus the element identified by a CSS selector or element reference",
            category: Category::Core,
            hidden: false,
            batch_supported: true,
            args: &[
                ArgDef { name: "selector", description: "CSS selector or element reference (e.g. e5, #search, input[name=q])", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_focus".to_string(),
            tool_params_fn: |args| json!({ "selector": get_str(args, "selector").unwrap_or_default() }),
        },
        CommandDef {
            name: "is-visible",
            description: "Check whether the element matched by a selector is visible",
            category: Category::Core,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "selector", description: "CSS selector or element reference (e.g. e5, #search)", optional: false },
            ],
            options: &[ASSERTION_EXIT_CODE_OPTION],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_is_visible".to_string(),
            tool_params_fn: |args| json!({ "selector": get_str(args, "selector").unwrap_or_default() }),
        },
        CommandDef {
            name: "is-enabled",
            description: "Check whether the element matched by a selector is enabled (not disabled and not read-only)",
            category: Category::Core,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "selector", description: "CSS selector or element reference (e.g. e5, #submit)", optional: false },
            ],
            options: &[ASSERTION_EXIT_CODE_OPTION],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_is_enabled".to_string(),
            tool_params_fn: |args| json!({ "selector": get_str(args, "selector").unwrap_or_default() }),
        },
        CommandDef {
            name: "is-checked",
            description: "Check whether the checkbox or radio matched by a selector is checked",
            category: Category::Core,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "selector", description: "CSS selector or element reference (e.g. e5, #agree)", optional: false },
            ],
            options: &[ASSERTION_EXIT_CODE_OPTION],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_is_checked".to_string(),
            tool_params_fn: |args| json!({ "selector": get_str(args, "selector").unwrap_or_default() }),
        },
        CommandDef {
            name: "scrollintoview",
            description: "Scroll the element matched by a selector into the center of the viewport",
            category: Category::Core,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "selector", description: "CSS selector or element reference (e.g. e5, #results)", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_evaluate".to_string(),
            tool_params_fn: |args| {
                let selector = get_str(args, "selector").unwrap_or_default();
                json!({
                    "expression": "element => { element.scrollIntoView({ behavior: 'auto', block: 'center', inline: 'center' }); return 'scrolled'; }",
                    "ref": selector,
                })
            },
        },
        CommandDef {
            name: "pushstate",
            description: "Push a new history entry via history.pushState without reloading the page",
            category: Category::Core,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "url", description: "The URL to push onto the history stack (relative or absolute)", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_evaluate".to_string(),
            tool_params_fn: |args| {
                let url = get_str(args, "url").unwrap_or_default();
                let url_literal = serde_json::to_string(url).unwrap_or_else(|_| format!("\"{}\"", url));
                json!({
                    "expression": format!("() => {{ history.pushState({{}}, '', {}); return location.href; }}", url_literal),
                })
            },
        },
        CommandDef {
            name: "highlight",
            description: "Visually highlight the element matched by a selector with an outline overlay and scroll it into view. The previous highlight is cleared first, so only one element carries the marker at a time.",
            category: Category::Core,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "selector", description: "CSS selector or element reference (e.g. e5, #price)", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_evaluate".to_string(),
            tool_params_fn: |args| {
                let selector = get_str(args, "selector").unwrap_or_default();
                // The outline is an inline style on the page's own element, so it
                // survives until it is taken back off. Each call therefore clears
                // the previous marker (tagged with data-b4-highlight) before
                // applying the new one: outlines used to accumulate on every
                // element ever highlighted, and nothing could remove them.
                json!({
                    "expression": r#"element => {
                        for (const previous of document.querySelectorAll('[data-b4-highlight]')) {
                            previous.style.outline = '';
                            previous.style.outlineOffset = '';
                            previous.removeAttribute('data-b4-highlight');
                        }
                        element.scrollIntoView({ behavior: 'smooth', block: 'center' });
                        element.style.outline = '3px solid #ff5722';
                        element.style.outlineOffset = '2px';
                        element.setAttribute('data-b4-highlight', '1');
                        return 'highlighted';
                    }"#,
                    "ref": selector,
                })
            },
        },
        CommandDef {
            name: "vitals",
            description: "Measure Core Web Vitals (LCP, CLS, INP, FCP, TTFB) by injecting the web-vitals library. Requires network access to load the library from the CDN.",
            category: Category::DevTools,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested, // dispatch covered by mock scenario (metrics need CDN)
            tool_name_fn: |_| "browser_evaluate".to_string(),
            tool_params_fn: |_| {
                json!({
                    "expression": VITALS_JS,
                    "awaitPromise": true,
                })
            },
        },
        CommandDef {
            name: "web-vitals",
            description: "Measure Core Web Vitals (alias of `vitals`): LCP, CLS, INP, FCP, TTFB",
            category: Category::DevTools,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested, // alias of vitals, covered by mock scenario
            tool_name_fn: |_| "browser_evaluate".to_string(),
            tool_params_fn: |_| {
                json!({
                    "expression": VITALS_JS,
                    "awaitPromise": true,
                })
            },
        },
        CommandDef {
            name: "set",
            description: "Emulate geo, offline, headers, media, or device (Chrome DevTools Protocol). Values apply to the current tab and stay in effect until changed or the session closes.",
            category: Category::DevTools,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "mode", description: "What to emulate: geo, offline, headers, media, or device", optional: false },
                ArgDef { name: "state", description: "For offline: on or off (default: on)", optional: true },
            ],
            options: &[
                OptionDef { name: "lat", description: "Latitude in degrees, -90 to 90 (geo, required; give --lat together with --lon)", is_bool: false, short: None },
                OptionDef { name: "lon", description: "Longitude in degrees, -180 to 180 (geo, required; give --lon together with --lat)", is_bool: false, short: None },
                OptionDef { name: "accuracy", description: "Position accuracy in meters (geo, default: 1)", is_bool: false, short: None },
                OptionDef { name: "json <headers>", description: "Headers as a JSON object string, e.g. '{\"X-Api-Key\": \"abc\"}' (headers, required). A malformed payload is refused instead of clearing the active headers.", is_bool: false, short: None },
                OptionDef { name: "color-scheme", description: "Emulated prefers-color-scheme: light, dark, or no-preference (media; no-preference resets it)", is_bool: false, short: None },
                OptionDef { name: "width", description: "Viewport width in px (device, required; give --width together with --height)", is_bool: false, short: None },
                OptionDef { name: "height", description: "Viewport height in px (device, required; give --height together with --width)", is_bool: false, short: None },
                OptionDef { name: "dpr", description: "Device scale factor (device, default: 1)", is_bool: false, short: None },
                OptionDef { name: "mobile", description: "Enable mobile (touch) emulation (device). Touch metrics only — the user agent is left unchanged.", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "execute_cdp_command".to_string(),
            tool_params_fn: |args| {
                let mode = get_str(args, "mode").unwrap_or_default().to_ascii_lowercase();
                // Reject a mode-specific option that does not belong to this
                // mode (e.g. `set geo --dpr 2`) instead of applying the mode and
                // silently dropping half of what the user asked for.
                if let Some(err) = set_mode_option_error(&mode, args) {
                    return cli_error(err);
                }
                match mode.as_str() {
                    "geo" => {
                        let (lat, lon) = match (require_number(args, "lat", "geo"), require_number(args, "lon", "geo")) {
                            (Ok(lat), Ok(lon)) => (lat, lon),
                            (Err(err), _) | (_, Err(err)) => return cli_error(err),
                        };
                        let accuracy = match get_opt_str(args, "accuracy") {
                            Some(raw) => match raw.trim().parse::<f64>() {
                                Ok(value) => value,
                                Err(_) => {
                                    return cli_error(format!(
                                        "--accuracy must be a number of meters, got '{raw}'."
                                    ))
                                }
                            },
                            None => 1.0,
                        };
                        // The override is only observable to the page once the
                        // geolocation permission has been granted for its
                        // origin; without it `getCurrentPosition()` never
                        // settles. The origin lives with the session (see
                        // `geolocation_grant_params`), so the dispatch layer
                        // issues that call — the CLI cannot read the current URL
                        // from a pure params builder.
                        json!({
                            "method": "Emulation.setGeolocationOverride",
                            "params": { "latitude": lat, "longitude": lon, "accuracy": accuracy },
                        })
                    }
                    "offline" => {
                        let state = get_str(args, "state").unwrap_or("on").to_ascii_lowercase();
                        let offline = !matches!(state.as_str(), "off" | "false" | "0");
                        json!({
                            "method": "Network.emulateNetworkConditions",
                            "params": { "offline": offline, "latency": 0, "downloadThroughput": -1, "uploadThroughput": -1 },
                        })
                    }
                    "headers" => {
                        let headers_json = get_opt_str(args, "json").unwrap_or("{}");
                        // A malformed payload must NOT be replaced by `{}`:
                        // Network.setExtraHTTPHeaders replaces the whole header
                        // set, so swallowing the parse error both reports
                        // success and destroys the headers already configured.
                        let headers = match serde_json::from_str::<Value>(headers_json) {
                            Ok(Value::Object(map)) => Value::Object(map),
                            Ok(_) => {
                                return cli_error(format!(
                                    "set headers --json must be a JSON object of header names to \
                                     values, got '{headers_json}'. Example: --json \
                                     '{{\"X-Api-Key\":\"abc\"}}'. Nothing was changed."
                                ))
                            }
                            Err(err) => {
                                return cli_error(format!(
                                    "set headers --json is not valid JSON ({err}). Nothing was \
                                     changed — pass an object such as \
                                     '{{\"X-Api-Key\":\"abc\"}}'."
                                ))
                            }
                        };
                        json!({
                            "method": "Network.setExtraHTTPHeaders",
                            "params": { "headers": headers },
                        })
                    }
                    "media" => {
                        let scheme = get_opt_str(args, "color-scheme").unwrap_or("no-preference");
                        json!({
                            "method": "Emulation.setEmulatedMedia",
                            "params": { "features": [ { "name": "prefers-color-scheme", "value": scheme } ] },
                        })
                    }
                    "device" => {
                        let (width, height) = match (
                            require_integer(args, "width", "device"),
                            require_integer(args, "height", "device"),
                        ) {
                            (Ok(width), Ok(height)) => (width, height),
                            (Err(err), _) | (_, Err(err)) => return cli_error(err),
                        };
                        let dpr = match get_opt_str(args, "dpr") {
                            Some(raw) => match raw.trim().parse::<f64>() {
                                Ok(value) => value,
                                Err(_) => {
                                    return cli_error(format!(
                                        "--dpr must be a device scale factor such as 2, got '{raw}'."
                                    ))
                                }
                            },
                            None => 1.0,
                        };
                        let mobile = get_bool(args, "mobile").unwrap_or(false);
                        json!({
                            "method": "Emulation.setDeviceMetricsOverride",
                            "params": { "width": width, "height": height, "deviceScaleFactor": dpr, "mobile": mobile },
                        })
                    }
                    other => {
                        let suggestion = closest_match(other, &["geo", "offline", "headers", "media", "device"])
                            .map(|name| format!(" Did you mean '{name}'?"))
                            .unwrap_or_default();
                        cli_error(format!(
                            "Unknown set mode '{other}'. Valid modes: geo, offline, headers, media, \
                             device.{suggestion} Run `browser4-cli --help set` for each mode's \
                             options."
                        ))
                    }
                }
            },
        },
        CommandDef {
            name: "resize",
            description: "Resize the browser window",
            category: Category::Core,
            hidden: false,
            batch_supported: true,
            args: &[
                ArgDef { name: "w", description: "Width of the browser window", optional: false },
                ArgDef { name: "h", description: "Height of the browser window", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_resize".to_string(),
            tool_params_fn: |args| {
                json!({
                    "width": get_number_value(args, "w").unwrap_or_else(|| json!(0)),
                    "height": get_number_value(args, "h").unwrap_or_else(|| json!(0)),
                })
            },
        },
        CommandDef {
            name: "delete-data",
            description: "Delete session data",
            category: Category::Core,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |_| json!({}),
        },
        // ---- Storage ----
        CommandDef {
            name: "state-save",
            description: "Save cookies and localStorage to a JSON file",
            category: Category::Storage,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef {
                name: "filename",
                description: "Optional file path. Defaults to storage-state-<timestamp>.json in the CLI snapshot directory (.browser4-cli/snapshot/)",
                optional: true,
            }],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_save_storage_state".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(filename) = get_opt_str(args, "filename") {
                    p["filename"] = json!(filename);
                }
                p
            },
        },
        CommandDef {
            name: "state-load",
            description: "Load cookies and localStorage from a JSON file",
            category: Category::Storage,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef {
                name: "filename",
                description: "Path to a storage-state JSON file",
                optional: false,
            }],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_load_storage_state".to_string(),
            tool_params_fn: |args| {
                json!({
                    "filename": get_str(args, "filename").unwrap_or_default()
                })
            },
        },
        CommandDef {
            name: "cookie-list",
            description: "List browser cookies",
            category: Category::Storage,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "domain", description: "Only include cookies with the exact domain (e.g. example.com — a subdomain is a different cookie)", is_bool: false, short: None },
                OptionDef { name: "path", description: "Only include cookies with the exact path (must start with '/', e.g. /checkout)", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_save_storage_state".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(domain) = get_opt_str(args, "domain") {
                    match normalize_cookie_domain(domain) {
                        Some(normalized) => { p["domain"] = json!(normalized); }
                        None => { p["_invalid_domain"] = json!(domain); }
                    }
                }
                if let Some(path) = get_opt_str(args, "path") {
                    p["path"] = json!(path);
                }
                p
            },
        },
        CommandDef {
            name: "cookie-get",
            description: "Get a cookie's value by name",
            category: Category::Storage,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef {
                name: "name",
                description: "Cookie name",
                optional: false,
            }],
            options: &[
                OptionDef { name: "domain", description: "Restrict the lookup to cookies with the exact domain (preferred when several cookies share the name)", is_bool: false, short: None },
                OptionDef { name: "full", description: "Print the whole cookie object (all attributes) instead of the bare value", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_save_storage_state".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({
                    "name": get_string_value(args, "name").unwrap_or_default()
                });
                if let Some(domain) = get_opt_str(args, "domain") {
                    match normalize_cookie_domain(domain) {
                        Some(normalized) => { p["domain"] = json!(normalized); }
                        None => { p["_invalid_domain"] = json!(domain); }
                    }
                }
                if get_bool(args, "full").unwrap_or(false) {
                    p["full"] = json!(true);
                }
                p
            },
        },
        CommandDef {
            name: "cookie-set",
            description: "Set a browser cookie",
            category: Category::Storage,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "name", description: "Cookie name", optional: false },
                ArgDef { name: "value", description: "Cookie value", optional: false },
            ],
            options: &[
                OptionDef { name: "domain", description: "Cookie domain (defaults to current page domain if omitted)", is_bool: false, short: None },
                OptionDef { name: "path", description: "Cookie path — must start with '/' (default: '/', i.e. the whole site)", is_bool: false, short: None },
                OptionDef { name: "expires", description: "Cookie expiry: Unix timestamp, relative duration (e.g. 7d, 1w, 30m — s/m/h/d/w), or RFC 3339 datetime", is_bool: false, short: None },
                OptionDef { name: "httpOnly", description: "Mark the cookie as HttpOnly", is_bool: true, short: None },
                OptionDef { name: "secure", description: "Mark the cookie as Secure", is_bool: true, short: None },
                OptionDef { name: "sameSite", description: "Cookie SameSite policy (Strict, Lax, None — case-sensitive)", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_load_storage_state".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({
                    "name": get_string_value(args, "name").unwrap_or_default(),
                    "value": get_string_value(args, "value").unwrap_or_default(),
                });
                if let Some(domain) = get_opt_str(args, "domain") {
                    match normalize_cookie_domain(domain) {
                        Some(normalized) => { p["domain"] = json!(normalized); }
                        None => { p["_invalid_domain"] = json!(domain); }
                    }
                }
                if let Some(path) = get_opt_str(args, "path") {
                    p["path"] = json!(path);
                }
                if let Some(expires) = get_opt_str(args, "expires") {
                    p["expires"] = json!(expires);
                }
                if let Some(http_only) = get_bool(args, "httpOnly") {
                    p["httpOnly"] = json!(http_only);
                }
                if let Some(secure) = get_bool(args, "secure") {
                    p["secure"] = json!(secure);
                }
                if let Some(same_site) = get_opt_str(args, "sameSite") {
                    p["sameSite"] = json!(same_site);
                }
                p
            },
        },
        CommandDef {
            name: "cookie-delete",
            description: "Delete a browser cookie by name",
            category: Category::Storage,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef {
                name: "name",
                description: "Cookie name",
                optional: false,
            }],
            options: &[
                OptionDef { name: "domain", description: "Cookie domain (defaults to current page domain if omitted)", is_bool: false, short: None },
                OptionDef { name: "path", description: "Delete only the cookie stored at this exact path — must start with '/' (omit to match the cookie by name regardless of path)", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "delete_cookies".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({
                    "name": get_string_value(args, "name").unwrap_or_default()
                });
                if let Some(domain) = get_opt_str(args, "domain") {
                    match normalize_cookie_domain(domain) {
                        Some(normalized) => { p["domain"] = json!(normalized); }
                        None => { p["_invalid_domain"] = json!(domain); }
                    }
                }
                if let Some(path) = get_opt_str(args, "path") {
                    p["path"] = json!(path);
                }
                p
            },
        },
        CommandDef {
            name: "cookie-clear",
            description: "Clear all browser cookies",
            category: Category::Storage,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "clear_browser_cookies".to_string(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "localstorage-list",
            description: "List localStorage entries",
            category: Category::Storage,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_evaluate".to_string(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "localstorage-get",
            description: "Get a localStorage value by key",
            category: Category::Storage,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef {
                name: "key",
                description: "localStorage key",
                optional: false,
            }],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_evaluate".to_string(),
            tool_params_fn: |args| {
                json!({
                    "key": get_string_value(args, "key").unwrap_or_default()
                })
            },
        },
        CommandDef {
            name: "localstorage-set",
            description: "Set a localStorage value",
            category: Category::Storage,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "key", description: "localStorage key", optional: false },
                ArgDef { name: "value", description: "Value to store", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_evaluate".to_string(),
            tool_params_fn: |args| {
                json!({
                    "key": get_string_value(args, "key").unwrap_or_default(),
                    "value": get_string_value(args, "value").unwrap_or_default(),
                })
            },
        },
        CommandDef {
            name: "localstorage-delete",
            description: "Delete a localStorage entry",
            category: Category::Storage,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef {
                name: "key",
                description: "localStorage key",
                optional: false,
            }],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_evaluate".to_string(),
            tool_params_fn: |args| {
                json!({
                    "key": get_string_value(args, "key").unwrap_or_default()
                })
            },
        },
        CommandDef {
            name: "localstorage-clear",
            description: "Clear localStorage",
            category: Category::Storage,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_evaluate".to_string(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "sessionstorage-list",
            description: "List sessionStorage entries",
            category: Category::Storage,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_evaluate".to_string(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "sessionstorage-get",
            description: "Get a sessionStorage value by key",
            category: Category::Storage,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef {
                name: "key",
                description: "sessionStorage key",
                optional: false,
            }],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_evaluate".to_string(),
            tool_params_fn: |args| {
                json!({
                    "key": get_string_value(args, "key").unwrap_or_default()
                })
            },
        },
        CommandDef {
            name: "sessionstorage-set",
            description: "Set a sessionStorage value",
            category: Category::Storage,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "key", description: "sessionStorage key", optional: false },
                ArgDef { name: "value", description: "Value to store", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_evaluate".to_string(),
            tool_params_fn: |args| {
                json!({
                    "key": get_string_value(args, "key").unwrap_or_default(),
                    "value": get_string_value(args, "value").unwrap_or_default(),
                })
            },
        },
        CommandDef {
            name: "sessionstorage-delete",
            description: "Delete a sessionStorage entry",
            category: Category::Storage,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef {
                name: "key",
                description: "sessionStorage key",
                optional: false,
            }],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_evaluate".to_string(),
            tool_params_fn: |args| {
                json!({
                    "key": get_string_value(args, "key").unwrap_or_default()
                })
            },
        },
        CommandDef {
            name: "sessionstorage-clear",
            description: "Clear sessionStorage",
            category: Category::Storage,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_evaluate".to_string(),
            tool_params_fn: |_| json!({}),
        },
        // ---- Page scrape ----
        CommandDef {
            name: "scrape",
            description: "Scrape the session's current page once and return every requested output in ONE document — markdown, html, rawHtml, links, images, attributes, deterministicJson, readability, screenshot, pdf. Asking for three outputs this way costs one page load instead of three, and because every field comes from that single capture they cannot disagree about what the page said. There is no URL argument: every read in this family targets the active page, so 'open <url>' first is how you choose the page. Run 'scrape formats' to see what this build can deliver. screenshot and pdf are files rather than text, so pass --output <dir> to get them onto this machine.",
            category: Category::Export,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef {
                    name: "formats <list>",
                    description: "The outputs to produce, in request order: a comma-separated list (\"markdown,links\"), a JSON array ('[\"markdown\",{\"type\":\"screenshot\",\"fullPage\":true}]'), or a single name. Omit for markdown. Quote a comma list — in PowerShell an unquoted a,b,c is three arguments and only the first reaches --formats",
                    is_bool: false,
                    short: Some("f"),
                },
                OptionDef {
                    name: "no-main-content",
                    description: "Derive markdown from the whole cleaned page instead of the readable article",
                    is_bool: true,
                    short: None,
                },
                OptionDef {
                    name: "output <dir>",
                    description: "Fetch the files this request produced (screenshot, pdf) into <dir> and name the local copies in the document. Without it a binary format can only report the backend's own path, which is of no use to a caller on another machine",
                    is_bool: false,
                    short: Some("o"),
                },
                OptionDef {
                    name: "strict",
                    description: "Fail instead of degrading when a requested format cannot be delivered — exit non-zero with the reason and the code to act on (unavailable here / ran and failed / not honourable). Without it the field is omitted, named in `warning`, and everything else still comes back",
                    is_bool: true,
                    short: None,
                },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "page_scrape".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                // Passed through as text on purpose: the backend accepts a list, a
                // comma-separated string and a JSON array, and re-spelling the value
                // here would only add a second place for the three forms to drift.
                if let Some(v) = get_opt_str(args, "formats") { p["formats"] = json!(v); }
                // Sent only when the flag is present: the backend's default is true,
                // and sending a value the caller did not ask for would freeze it.
                if let Some(true) = get_bool(args, "no-main-content") { p["onlyMainContent"] = json!(false); }
                // Same rule: only send `strict` when it was asked for, so the default
                // (degrade with a warning) stays the server's decision to make.
                if let Some(true) = get_bool(args, "strict") { p["strict"] = json!(true); }
                // Client-side only: a destination on *this* machine is nothing the
                // server could act on. The handler reads it and strips it before the
                // call, which is also why the dispatch arm for it is guarded.
                if let Some(v) = get_opt_str(args, "output") { p["output"] = json!(v); }
                p
            },
        },
        CommandDef {
            name: "scrape-formats",
            description: "List every output format 'scrape' accepts, whether this build can deliver it right now, and why not when it cannot. 'available' is a configuration answer, not a promise: a registered contributor whose service is running can still fail at call time, and that failure is reported per request in the document's 'warning'.",
            category: Category::Export,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "page_formats".to_string(),
            tool_params_fn: |_| json!({}),
        },
        // ---- Export ----
        CommandDef {
            name: "webdb-export",
            description: "Export pages from the web database to a local directory. URLs must be comma-separated — a space-separated list is rejected with an error (it would silently export only the first page)",
            category: Category::Storage,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef {
                    name: "urls",
                    description: "Comma-separated URLs to export",
                    optional: false,
                },
                ArgDef {
                    name: "output-dir",
                    description: "Directory to save the exported page content",
                    optional: false,
                },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "webdb_export".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(urls) = get_str(args, "urls") { p["urls"] = json!(urls); }
                if let Some(dir) = get_str(args, "output-dir") {
                    // Resolve relative output directories against the CLI's own
                    // working directory.  The backend otherwise resolves them
                    // against its own process CWD (e.g. the runtime bundle dir),
                    // so in production exports would land somewhere the user
                    // cannot find.
                    p["outputDir"] = json!(absolutize_local_dir(dir));
                }
                p
            },
        },
        // ---- Normalize ----
        CommandDef {
            name: "webdb-normalize",
            description: "Normalize a URL for use as a web database key",
            category: Category::Storage,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef {
                    name: "url",
                    description: "URL to normalize",
                    optional: false,
                },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "webdb_normalize".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(url) = get_str(args, "url") { p["url"] = json!(url); }
                p
            },
        },
        // ---- Export ----
        CommandDef {
            name: "screenshot",
            description: "Screenshot of the current page or element",
            category: Category::Export,
            hidden: false,
            batch_supported: true,
            args: &[ArgDef { name: "ref", description: "Target element: snapshot ref (e5, backend:15) or CSS selector (#id, .class, tag[attr])", optional: true }],
            options: &[
                OptionDef { name: "filename", description: "File name or path to save the screenshot to. The extension selects the image format (.png default, .jpg/.jpeg for JPEG). Bare filenames are saved to the snapshot directory; paths (containing / or \\) are resolved relative to the current directory.", is_bool: false, short: Some("o") },
                OptionDef { name: "full-page", description: "When true, takes a screenshot of the full scrollable page (PNG by default, matching the viewport capture)", is_bool: true, short: None },
                OptionDef { name: "viewport", description: "Capture a specific viewport by index (0 = current visible screen). Same semantics as snapshot -v.", is_bool: false, short: Some("v") },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_take_screenshot".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(r) = get_opt_str(args, "ref") { p["ref"] = json!(r); }
                if let Some(f) = get_opt_str(args, "filename") { p["filename"] = json!(f); }
                if let Some(fp) = get_bool(args, "full-page") { p["fullPage"] = json!(fp); }
                if let Some(v) = get_opt_str(args, "viewport") {
                    if let Ok(n) = v.parse::<i32>() { p["viewport"] = json!(n); }
                }
                p
            },
        },
        CommandDef {
            name: "pdf",
            description: "Save page as PDF",
            category: Category::Export,
            hidden: false,
            batch_supported: true,
            args: &[],
            options: &[
                OptionDef { name: "filename", description: "File name or path to save the PDF to. Bare filenames are saved to the snapshot directory; paths (containing / or \\) are resolved relative to the current directory.", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_pdf_save".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(f) = get_opt_str(args, "filename") { p["filename"] = json!(f); }
                p
            },
        },
        // ---- Tabs ----
        CommandDef {
            name: "tab-list",
            description: "List all tabs with live URLs and titles from the browser",
            category: Category::Tabs,
            hidden: false,
            batch_supported: true,
            args: &[],
            options: &[
                OptionDef { name: "refresh", description: "Force re-query of live tab state (URLs and titles are always fetched from the browser)", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_tabs".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({ "action": "list" });
                if let Some(_refresh) = get_bool(args, "refresh") {
                    p["refresh"] = json!(true);
                }
                p
            },
        },
        CommandDef {
            name: "tab-new",
            description: "Create a new tab",
            category: Category::Tabs,
            hidden: false,
            batch_supported: true,
            args: &[ArgDef { name: "url", description: "The URL to navigate to in the new tab", optional: true }],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_tabs".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({ "action": "new" });
                // Always include url — default to about:blank when omitted so the
                // backend's paramString default-value path is exercised correctly.
                let url = get_opt_str(args, "url").unwrap_or("about:blank");
                p["url"] = json!(url);
                p
            },
        },
        CommandDef {
            name: "window-new",
            description: "Create an additional tab (a new browser target) and make it the active one, then navigate it to <url>. Managed and headless sessions model every target as a tab, so this is what `tab new` does plus the selection; `tab list`/`tab select` switch between tabs, and popups opened by the page (window.open / target=_blank) appear in the same tab list.",
            category: Category::Tabs,
            hidden: false,
            batch_supported: true,
            args: &[ArgDef { name: "url", description: "The URL to navigate to in the new tab (default: about:blank)", optional: true }],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_tabs".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({ "action": "new" });
                let url = get_opt_str(args, "url").unwrap_or("about:blank");
                p["url"] = json!(url);
                p
            },
        },
        CommandDef {
            name: "tab-close",
            description: "Close a browser tab",
            category: Category::Tabs,
            hidden: false,
            batch_supported: true,
            args: &[ArgDef { name: "index", description: "Zero-based tab index from tab list output. If omitted, current tab is closed.", optional: true }],
            options: &[
                OptionDef { name: "guid", description: "Close by GUID instead of index (from tab list output)", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_tabs".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({ "action": "close" });
                if let Some(index) = args.get("index") { p["index"] = index.clone(); }
                if let Some(guid) = args.get("guid") {
                    let raw = guid.as_str().unwrap_or("");
                    p["tabId"] = json!(raw.strip_prefix("chrome:").unwrap_or(raw));
                }
                p
            },
        },
        CommandDef {
            name: "tab-select",
            description: "Select a browser tab",
            category: Category::Tabs,
            hidden: false,
            batch_supported: true,
            args: &[ArgDef { name: "index", description: "Zero-based tab index", optional: true }],
            options: &[
                OptionDef { name: "guid", description: "Select by GUID instead of index (from tab list output)", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_tabs".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({ "action": "select" });
                if let Some(index) = args.get("index") { p["index"] = index.clone(); }
                if let Some(guid) = args.get("guid") {
                    let raw = guid.as_str().unwrap_or("");
                    p["tabId"] = json!(raw.strip_prefix("chrome:").unwrap_or(raw));
                }
                p
            },
        },
        // ---- Frames ----
        CommandDef {
            name: "frames",
            description: "List the frames of the current page (frame tree with names and URLs; the active frame is marked)",
            category: Category::Tabs,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "frame_list".to_string(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "frame",
            description: "Switch the frame that subsequent element commands (click/fill/type/isVisible/...) resolve against. Use 'frame main' to return to the main frame. Target forms: an element ref from a snapshot (e.g. e12 or backend:123), a CSS selector of an <iframe> (e.g. #pay-frame), frame name, frame id, or URL fragment (from 'frames' output). The scope resets automatically on navigation.",
            category: Category::Tabs,
            hidden: false,
            batch_supported: true,
            args: &[
                ArgDef { name: "target", description: "'main', or the frame target: element ref (e12/backend:123), CSS selector (#pay-frame), frame name, frame id, or URL fragment", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |args| {
                if get_str(args, "target").unwrap_or_default().trim() == "main" {
                    "frame_main".to_string()
                } else {
                    "frame_switch".to_string()
                }
            },
            tool_params_fn: |args| {
                let target = get_str(args, "target").unwrap_or_default();
                if target.trim() == "main" {
                    json!({})
                } else {
                    json!({ "frame": target })
                }
            },
        },
        // ---- Page Info ----
        CommandDef {
            name: "page-info",
            description: "Show current page identity — title, URL, and key metadata without the full accessibility tree",
            category: Category::Navigation,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "browser_tabs".to_string(),
            tool_params_fn: |_| json!({ "action": "list" }),
        },
        // ---- Browsers / Sessions ----
        CommandDef {
            name: "discover",
            description: "One-shot browser discovery for external agents: enumerates every local CDP browser, every Browser4-managed session, the browser-family inventory, and prints a recommended channel per task type (minimize user disturbance by effective tier, not by which browser happens to be listed first). Client-side sections (CDP browsers, browser inventory) work with no backend; the managed-sessions section skips cleanly when the backend is down",
            category: Category::Browsers,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef {
                    name: "no-recommend",
                    description: "Skip the recommendation section when the caller already has a policy in place and only wants the raw inventory",
                    is_bool: true,
                    short: None,
                },
                OptionDef {
                    name: "refresh",
                    description: "Re-scan instead of reusing a client-side scan from the last 15s (BROWSER4_CLI_DISCOVER_CACHE_TTL_SECS, 0 disables the cache)",
                    is_bool: true,
                    short: None,
                },
                OptionDef {
                    name: "for-host",
                    description: "Prefer a running CDP browser that already has this host open; repeat it for a multi-site task to find one browser that covers all of them",
                    is_bool: false,
                    short: None,
                },
                OptionDef {
                    name: "no-urls",
                    description: "Omit page and session URLs from the output (paths can identify documents and accounts)",
                    is_bool: true,
                    short: None,
                },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut params = json!({});
                if let Some(true) = get_bool(args, "no-recommend") {
                    params["no_recommend"] = json!(true);
                }
                if let Some(true) = get_bool(args, "refresh") {
                    params["refresh"] = json!(true);
                }
                if let Some(true) = get_bool(args, "no-urls") {
                    params["no_urls"] = json!(true);
                }
                let hosts = get_str_list(args, "for-host");
                if let Some(host) = hosts.first() {
                    // Kept for callers written against the single-host form.
                    params["for_host"] = json!(host);
                }
                if !hosts.is_empty() {
                    params["for_hosts"] = json!(hosts);
                }
                params
            },
        },
        CommandDef {
            name: "auth-check",
            description: "Read-only login-state probe for the session's already-bound browser: L0 reads the open page, L1 reads cookie metadata (never cookie values). Prints a JSON verdict; it never navigates, reloads or launches a browser",
            category: Category::Browsers,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "url <url>", description: "Target page URL; its host is the login scope", is_bool: false, short: None },
                OptionDef { name: "level <auto|l0|l1|l2>", description: "Highest verification level (default auto: L0, L1, and L2 only when --probe-url is given)", is_bool: false, short: None },
                OptionDef { name: "probe-url <path>", description: "Opt-in L2: a same-origin read-only GET path (for example /api/me) fetched from the open page", is_bool: false, short: None },
                OptionDef { name: "full", description: "Run every available level and combine, instead of stopping at the first decisive verdict", is_bool: true, short: None },
                OptionDef { name: "refresh", description: "Bypass the short-lived result cache", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| "browser_auth_check".to_string(),
            tool_params_fn: |args| {
                let mut params = json!({});
                if let Some(url) = get_opt_str(args, "url") {
                    params["url"] = json!(url);
                }
                if let Some(level) = get_opt_str(args, "level") {
                    params["level"] = json!(level);
                }
                if let Some(probe_url) = get_opt_str(args, "probe-url") {
                    params["probe_url"] = json!(probe_url);
                }
                if let Some(true) = get_bool(args, "full") {
                    params["full"] = json!(true);
                }
                if let Some(true) = get_bool(args, "refresh") {
                    params["refresh"] = json!(true);
                }
                params
            },
        },
        CommandDef {
            name: "list",
            description: "List browser sessions with their status and next-open behavior",
            category: Category::Browsers,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "all", description: "Also list the sessions persisted by every other workspace on this machine (adds a Workspace column)", is_bool: true, short: None },
                OptionDef { name: "verbose", description: "Show full page URLs and session IDs without column width truncation", is_bool: true, short: None },
                OptionDef { name: "browsers", description: "List every browser family Browser4 cares about (chrome, edge, firefox, ego-lite) with installed / running / debug port / reachability / CDP identity state, whether the Browser4 Extension is installed for attach --extension, and where the DEFAULT / SEQUENTIAL profile modes keep their data instead of sessions. Client-side only — no backend, no session required", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            // `list` is handled entirely CLI-side (no MCP tool call), so these
            // parameters only carry the three flags into the handler — without
            // them the dispatcher's `tool_params.get(...)` lookups always miss
            // and all flags would silently do nothing.
            tool_params_fn: |args| {
                let mut params = json!({});
                if let Some(true) = get_bool(args, "all") {
                    params["all"] = json!(true);
                }
                if let Some(true) = get_bool(args, "verbose") {
                    params["verbose"] = json!(true);
                }
                if let Some(true) = get_bool(args, "browsers") {
                    params["browsers"] = json!(true);
                }
                params
            },
        },
        CommandDef {
            name: "profiles-list",
            description: "List browser profile (context) directories under the Browser4 data dir (~/.browser4/browser/chrome)",
            category: Category::Browsers,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested, // filesystem-only, covered by mock scenario
            tool_name_fn: |_| String::new(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "session-default",
            description: "Set a named session as the DEFAULT (unnamed) session so it can be targeted without -s",
            category: Category::Browsers,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef {
                    name: "name",
                    optional: false,
                    description: "The name of the session to make the default",
                },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
                json!({ "name": name })
            },
        },
        CommandDef {
            name: "close-all",
            description: "Close all browser sessions without stopping the Browser4 backend",
            category: Category::Browsers,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "kill-all",
            description: "Forcefully stop the Browser4 backend and kill Browser4 browser processes",
            category: Category::Browsers,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |_| json!({}),
        },
        // ---- Server Admin ----
        CommandDef {
            name: "upgrade",
            description: "Upgrade browser4-cli and the Browser4 runtime to the latest version (or a specified release tag). Uses npm when available, otherwise the platform install script",
            category: Category::Install,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef {
                    name: "tag",
                    description: "Release tag to upgrade to, e.g. v4.11.0 (defaults to latest release)",
                    is_bool: false,
                    short: None,
                },
                OptionDef {
                    name: "force",
                    description: "Force re-download even when the requested version is already installed",
                    is_bool: true,
                    short: None,
                },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut params = json!({});
                if let Some(tag) = get_opt_str(args, "tag") {
                    params["tag"] = json!(tag);
                }
                if let Some(force) = get_bool(args, "force") {
                    params["force"] = json!(force);
                }
                params
            },
        },
        CommandDef {
            name: "stop",
            // Development mode force-stops this checkout's backends (not a
            // graceful drain) and then closes the browsers they launched;
            // production keeps the graceful notify + global browser sweep.
            description: "Stop this workspace's backend and the browsers it launched",
            category: Category::Browsers,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "status",
            description: "Show Browser4 server status (version, port, health)",
            category: Category::Browsers,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef {
                    name: "server",
                    description: "Server URL to check (defaults to the saved server, or this checkout's dev port)",
                    is_bool: false,
                    short: None,
                },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut params = json!({});
                if let Some(server) = get_opt_str(args, "server") {
                    params["server"] = json!(server);
                }
                params
            },
        },
        CommandDef {
            name: "star",
            description: "Star the Browser4 repository as yourself. With the GitHub CLI (`gh`) signed in, the star is written through the GitHub REST API after one confirmation — `--gh` skips the confirmation (for scripts you drive), `--no-gh` never uses the CLI. Without a signed-in `gh` it opens the repository in the browser you are already logged into: the attached browser when there is one, otherwise (after asking) a local browser started with --remote-debugging-port, otherwise your default browser, where you click Star yourself. `star --check` asks the API, or re-reads a tab that already shows the repository, and never opens one.",
            category: Category::Browsers,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "check", description: "Report the current state instead of opening anything: whether you are signed in and whether the repository is already starred. Uses the GitHub CLI API when it is signed in; otherwise reloads a tab that already shows the repository. Never opens one.", is_bool: true, short: None },
                OptionDef { name: "gh", description: "Star through the GitHub CLI REST API without asking first (requires `gh auth login`). Interactive runs confirm once instead; this flag is the explicit opt-in for scripts.", is_bool: true, short: None },
                OptionDef { name: "no-gh", description: "Never use the GitHub CLI: open the repository in the browser and leave the Star click to you", is_bool: true, short: None },
                OptionDef { name: "no-open", description: "Do not touch any browser or the GitHub API: print the URL and the commands that would star it", is_bool: true, short: None },
                OptionDef { name: "wait <seconds>", description: "How long to wait for your click in the attached browser (default: 60, 0 = return immediately, max: 600)", is_bool: false, short: None },
                OptionDef { name: "dismiss", description: "Turn the periodic star reminder off permanently (same as BROWSER4_NO_PROMO=1)", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "doctor",
            description: "Run system diagnostics: build info, LLM status, and auto-clean stale daemon files. Use --verbose to include logs and metrics, --fix for destructive repairs.",
            category: Category::Browsers,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef {
                    name: "fix",
                    short: None,
                    is_bool: true,
                    description: "Run destructive repairs: reinstall Chrome, purge old state, clean temp files",
                },
                OptionDef {
                    name: "verbose",
                    short: Some("v"),
                    is_bool: true,
                    description: "Show backend logs and metrics inline (hidden by default — use 'doctor log' and 'doctor metrics' subcommands for more control)",
                },
                OptionDef {
                    name: "server",
                    description: "Server URL to check (defaults to the saved server, or this checkout's dev port)",
                    is_bool: false,
                    short: None,
                },
                OptionDef {
                    name: "file",
                    description: "Backend log file to tail (default: pulsar). Available logs: pulsar, pulsar.api, pulsar.s, pulsar.hv, pulsar.bs, pulsar.pg, pulsar.m, pulsar.c, pulsar.sql, pulsar.dc",
                    is_bool: false,
                    short: None,
                },
                OptionDef {
                    name: "lines",
                    description: "Number of recent log lines to show (default: 50, max: 500)",
                    is_bool: false,
                    short: None,
                },
                OptionDef {
                    name: "log-filter",
                    description: "Filter log lines by substring or regex pattern (case-insensitive). Applied server-side before returning results.",
                    is_bool: false,
                    short: None,
                },
                OptionDef {
                    name: "metric-filter",
                    description: "Filter metric names by substring or regex pattern (case-insensitive). Applied server-side before returning results.",
                    is_bool: false,
                    short: None,
                },
                OptionDef {
                    name: "recursive-sizes",
                    short: None,
                    is_bool: true,
                    description: "Show recursive (full) directory sizes for each data-path subsystem. Expensive — walks every file under every data directory.",
                },
            ],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut params = json!({});
                if let Some(true) = get_bool(args, "fix") { params["fix"] = json!(true); }
                if let Some(true) = get_bool(args, "verbose") { params["verbose"] = json!(true); }
                if let Some(server) = get_opt_str(args, "server") {
                    params["server"] = json!(server);
                }
                if let Some(file) = get_opt_str(args, "file") {
                    params["file"] = json!(file);
                }
                if let Some(lines) = get_opt_str(args, "lines") {
                    params["lines"] = json!(lines);
                }
                if let Some(log_filter) = get_opt_str(args, "log-filter") {
                    params["log_filter"] = json!(log_filter);
                }
                if let Some(metric_filter) = get_opt_str(args, "metric-filter") {
                    params["metric_filter"] = json!(metric_filter);
                }
                params
            },
        },
        // ---- doctor-log ----
        CommandDef {
            name: "doctor-log",
            description: "List, view, or search log files. Use 'doctor log' for list, 'doctor log <name>' to view, 'doctor log <name> --tail' for recent lines, 'doctor log <name> grep <pattern>' to search.",
            category: Category::Browsers,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "name", description: "Log file name without .log extension (e.g. 'pulsar', 'pulsar.m'). Use 'list' or omit to show available log files.", optional: true },
            ],
            options: &[
                OptionDef { name: "tail", short: None, is_bool: true, description: "Show only the last lines of the log file (default: last 200 lines, overridable with --lines)" },
                OptionDef { name: "lines", short: None, is_bool: false, description: "Number of log lines to show (default: 50000 for full view, 200 for --tail)" },
                OptionDef { name: "grep", short: None, is_bool: false, description: "Search pattern for grep mode. Use 'doctor log <name> grep <pattern>' syntax for compatibility with snapshot grep / htmlsnapshot grep." },
                // grep options (compatible with snapshot grep / htmlsnapshot grep)
                OptionDef { name: "ignore-case", short: Some("i"), is_bool: true, description: "Case-insensitive matching (grep mode)" },
                OptionDef { name: "regexp", short: Some("e"), is_bool: false, description: "Additional regex pattern — repeatable (grep mode)" },
                OptionDef { name: "no-line-number", short: None, is_bool: true, description: "Suppress line numbers in output (grep mode)" },
                OptionDef { name: "after-context", short: Some("A"), is_bool: false, description: "Show N lines after each match (grep mode)" },
                OptionDef { name: "before-context", short: Some("B"), is_bool: false, description: "Show N lines before each match (grep mode)" },
                OptionDef { name: "context", short: Some("C"), is_bool: false, description: "Show N lines before and after each match (grep mode)" },
                OptionDef { name: "invert-match", short: Some("v"), is_bool: true, description: "Select non-matching lines (grep mode)" },
                OptionDef { name: "count", short: Some("c"), is_bool: true, description: "Print only the count of matching lines (grep mode)" },
                OptionDef { name: "files-with-matches", short: Some("l"), is_bool: true, description: "Print only whether matches exist (grep mode)" },
                OptionDef { name: "fixed-strings", short: Some("F"), is_bool: true, description: "Treat pattern as a literal string, not regex (grep mode)" },
                OptionDef { name: "word-regexp", short: Some("w"), is_bool: true, description: "Match only whole words (grep mode)" },
                OptionDef { name: "extended-regexp", short: Some("E"), is_bool: true, description: "Extended regex (ERE) — already the default. Accepted for compatibility with grep -E." },
            ],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut params = json!({});
                if let Some(name) = get_opt_str(args, "name") { params["name"] = json!(name); }
                if let Some(true) = get_bool(args, "tail") { params["tail"] = json!(true); }
                if let Some(lines) = get_opt_str(args, "lines") { params["lines"] = json!(lines); }
                if let Some(grep) = get_opt_str(args, "grep") { params["grep"] = json!(grep); }
                // Pass through grep-related options
                for grep_key in &[
                    "ignore-case", "regexp", "no-line-number",
                    "after-context", "before-context", "context",
                    "invert-match", "count", "files-with-matches",
                    "fixed-strings", "word-regexp", "extended-regexp",
                ] {
                    if let Some(val) = args.get(*grep_key) {
                        params[grep_key] = val.clone();
                    }
                }
                params
            },
        },
        // ---- doctor-metrics ----
        CommandDef {
            name: "doctor-metrics",
            description: "List, view, or search backend metrics. Use 'doctor metrics' for overview, 'doctor metrics <filter>' to filter by name, 'doctor metrics grep <pattern>' to search.",
            category: Category::Browsers,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "filter", description: "Filter metric names by substring or regex (server-side). Omit to show overview, or use 'grep' keyword for client-side grep.", optional: true },
            ],
            options: &[
                OptionDef { name: "grep", short: None, is_bool: false, description: "Search pattern for grep mode. Use 'doctor metrics grep <pattern>' syntax for compatibility with snapshot grep / htmlsnapshot grep." },
                // grep options (compatible with snapshot grep / htmlsnapshot grep / doctor log)
                OptionDef { name: "ignore-case", short: Some("i"), is_bool: true, description: "Case-insensitive matching (grep mode)" },
                OptionDef { name: "regexp", short: Some("e"), is_bool: false, description: "Additional regex pattern — repeatable (grep mode)" },
                OptionDef { name: "no-line-number", short: None, is_bool: true, description: "Suppress line numbers in output (grep mode)" },
                OptionDef { name: "after-context", short: Some("A"), is_bool: false, description: "Show N lines after each match (grep mode)" },
                OptionDef { name: "before-context", short: Some("B"), is_bool: false, description: "Show N lines before each match (grep mode)" },
                OptionDef { name: "context", short: Some("C"), is_bool: false, description: "Show N lines before and after each match (grep mode)" },
                OptionDef { name: "invert-match", short: Some("v"), is_bool: true, description: "Select non-matching lines (grep mode)" },
                OptionDef { name: "count", short: Some("c"), is_bool: true, description: "Print only the count of matching lines (grep mode)" },
                OptionDef { name: "files-with-matches", short: Some("l"), is_bool: true, description: "Print only whether matches exist (grep mode)" },
                OptionDef { name: "fixed-strings", short: Some("F"), is_bool: true, description: "Treat pattern as a literal string, not regex (grep mode)" },
                OptionDef { name: "word-regexp", short: Some("w"), is_bool: true, description: "Match only whole words (grep mode)" },
                OptionDef { name: "extended-regexp", short: Some("E"), is_bool: true, description: "Extended regex (ERE) — already the default. Accepted for compatibility with grep -E." },
            ],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut params = json!({});
                if let Some(filter) = get_opt_str(args, "filter") { params["filter"] = json!(filter); }
                if let Some(grep) = get_opt_str(args, "grep") { params["grep"] = json!(grep); }
                // Pass through grep-related options
                for grep_key in &[
                    "ignore-case", "regexp", "no-line-number",
                    "after-context", "before-context", "context",
                    "invert-match", "count", "files-with-matches",
                    "fixed-strings", "word-regexp", "extended-regexp",
                ] {
                    if let Some(val) = args.get(*grep_key) {
                        params[grep_key] = val.clone();
                    }
                }
                params
            },
        },
        // ---- doctor-status ----
        CommandDef {
            name: "doctor-status",
            description: "Show the aggregated status panel report from the running backend (health, build, runtime, LLM, sessions, browsers, plugins, skills, metrics, logs). Default shows the summary layer; --verbose adds full detail, --section <name> drills into one report, --json emits machine-readable JSON.",
            category: Category::Browsers,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "section", short: None, is_bool: false, description: "Show only one report section in full detail. One of: health, build, runtime, llm, sessions, pulsar-sessions, swarm, url-pool, browsers, drivers, privacy, plugins, skills, metrics, logs" },
                OptionDef { name: "verbose", short: Some("v"), is_bool: true, description: "Show the full detail layer of every report section (default: summary layer only)" },
                OptionDef { name: "server", short: None, is_bool: false, description: "Server URL to check (defaults to saved or http://127.0.0.1:18182)" },
            ],
            e2e_coverage: E2eCoverage::Tested, // mock /api/system/status scenario
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut params = json!({});
                if let Some(section) = get_opt_str(args, "section") { params["section"] = json!(section); }
                if let Some(true) = get_bool(args, "verbose") { params["verbose"] = json!(true); }
                if let Some(server) = get_opt_str(args, "server") { params["server"] = json!(server); }
                params
            },
        },
        // ---- relocate-data ----
        CommandDef {
            name: "relocate-data",
            description: "Move Browser4's data directory (Chrome profiles, WebDB, crawl checkpoints, agent logs, knowledge store) to another disk. Uses robocopy to copy, keeps the source intact until you confirm. Run with --dry-run first.",
            category: Category::Browsers,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "target", short: Some("t"), is_bool: false, description: "Target directory for the data root (e.g. D:/Browser4-Data). Required." },
                OptionDef { name: "source", short: Some("s"), is_bool: false, description: "Source directory. Defaults to the resolved data root (detected via /api/doctor/data-paths). Override only if you know the root is wrong." },
                OptionDef { name: "env-user", short: None, is_bool: true, description: "Write -Dbrowser4.data.root=<target> into the User-level BROWSER4_SERVER_OPTS environment variable on Windows. The CLI daemon reads this when launching the backend." },
                OptionDef { name: "env-system", short: None, is_bool: true, description: "Write -Dbrowser4.data.root=<target> into the System-level BROWSER4_SERVER_OPTS environment variable (needs admin on Windows)." },
                OptionDef { name: "dry-run", short: Some("n"), is_bool: true, description: "Print what would happen but do not execute anything — safe preview of the migration plan." },
                OptionDef { name: "skip-stop", short: None, is_bool: true, description: "Skip stopping the backend first (use only when the backend is not running)." },
                OptionDef { name: "skip-start", short: None, is_bool: true, description: "Do not restart the backend after migration — you can start it manually later." },
                OptionDef { name: "verify", short: None, is_bool: true, description: "After copying, run robocopy again to verify 0 differences between source and target (adds time)." },
                OptionDef { name: "delete-source", short: None, is_bool: true, description: "DELETE the source directory after a successful copy (DANGEROUS — default is copy-only)." },
                OptionDef { name: "yes", short: Some("y"), is_bool: true, description: "Skip the interactive Y/N confirmation gate. For CI and scripts only — you are promising the plan was already reviewed upstream." },
            ],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(t) = get_opt_str(args, "target") { p["target"] = json!(t); }
                if let Some(s) = get_opt_str(args, "source") { p["source"] = json!(s); }
                if let Some(true) = get_bool(args, "env-user") { p["env_user"] = json!(true); }
                if let Some(true) = get_bool(args, "env-system") { p["env_system"] = json!(true); }
                if let Some(true) = get_bool(args, "dry-run") { p["dry_run"] = json!(true); }
                if let Some(true) = get_bool(args, "skip-stop") { p["skip_stop"] = json!(true); }
                if let Some(true) = get_bool(args, "skip-start") { p["skip_start"] = json!(true); }
                if let Some(true) = get_bool(args, "verify") { p["verify"] = json!(true); }
                if let Some(true) = get_bool(args, "delete-source") { p["delete_source"] = json!(true); }
                if let Some(true) = get_bool(args, "yes") { p["yes"] = json!(true); }
                p
            },
        },
        // ---- Agent ----
        CommandDef {
            name: "extract",
            description: "Extract structured data from the current page",
            category: Category::Agent,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef { name: "instruction", description: "What data to extract, e.g. 'product name, price, ratings'", optional: false }],
            options: &[
                OptionDef { name: "schema", description: "JSON Schema or {fields:[...]} format to constrain extracted data.  Supports @file.json to avoid shell quoting.", is_bool: false, short: None },
                OptionDef { name: "filename", description: "Write the extracted content to this path instead of the timestamped default file (relative to the working directory; default: .browser4-cli/snapshot/). Use --stdout/--raw to print instead of saving", is_bool: false, short: None },
                OptionDef { name: "raw", description: "Print extracted content directly to stdout (alias for --stdout)", is_bool: true, short: None },
                OptionDef { name: "stdout", description: "Print extracted content directly to stdout", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "agent_extract".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({ "instruction": get_str(args, "instruction").unwrap_or_default() });
                if let Some(s) = get_opt_str(args, "schema") { p["schema"] = json!(s); }
                if let Some(f) = get_opt_str(args, "filename") { p["filename"] = json!(f); }
                if let Some(true) = get_bool(args, "raw") { p["raw"] = json!(true); }
                if let Some(true) = get_bool(args, "stdout") { p["stdout"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "summarize",
            description: "Summarize page content using AI",
            category: Category::Agent,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef { name: "instruction", description: "Summarization instruction, e.g. 'summarize the product reviews'", optional: true }],
            options: &[
                OptionDef { name: "selector", description: "CSS selector to limit the scope of summarization", is_bool: false, short: None },
                OptionDef { name: "filename", description: "Write the summary to this path instead of the timestamped default file (relative to the working directory; default: .browser4-cli/snapshot/). Use --stdout/--raw to print instead of saving", is_bool: false, short: None },
                OptionDef { name: "raw", description: "Print summary directly to stdout (alias for --stdout)", is_bool: true, short: None },
                OptionDef { name: "stdout", description: "Print summary directly to stdout", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "agent_summarize".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(i) = get_opt_str(args, "instruction") { p["instruction"] = json!(i); }
                if let Some(s) = get_opt_str(args, "selector") { p["selector"] = json!(s); }
                if let Some(f) = get_opt_str(args, "filename") { p["filename"] = json!(f); }
                if let Some(true) = get_bool(args, "raw") { p["raw"] = json!(true); }
                if let Some(true) = get_bool(args, "stdout") { p["stdout"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "chat",
            description: "Chat with AI without any auto-appended context. Requires: OPENROUTER_API_KEY (or equivalent LLM API key) configured in the environment.",
            category: Category::Agent,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef { name: "prompt", description: "Message to send to the AI", optional: false }],
            options: &[
                OptionDef {
                    name: "async",
                    description: "Submit asynchronously and return a task ID for later polling",
                    is_bool: true,
                    short: None,
                },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(prompt) = get_opt_str(args, "prompt") { p["prompt"] = json!(prompt); }
                if let Some(true) = get_bool(args, "async") { p["async"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "chat-result",
            description: "Get the result of an async chat task",
            category: Category::Agent,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef { name: "id", description: "Task ID returned by chat --async", optional: false }],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(id) = get_opt_str(args, "id") { p["id"] = json!(id); }
                p
            },
        },
        CommandDef {
            name: "agent-run",
            description: "Run an autonomous agent task (async, returns task ID). With --follow it streams the task's steps; with -i it opens an interactive session",
            category: Category::Agent,
            hidden: false,
            batch_supported: false,
            // Optional because `-i` may start an empty session (tasks then come
            // from stdin); the non-interactive form still rejects a missing task
            // with "Task description is required.".
            args: &[ArgDef { name: "task", description: "Natural language task for the agent to execute (optional when starting with -i)", optional: true }],
            options: &[
                OptionDef { name: "wait", description: "Block until the agent task completes (default timeout: 600s)", is_bool: true, short: None },
                OptionDef { name: "wait-timeout", description: "Max seconds to block with --wait (default: 600) or to follow with --follow (default: no cap). The task keeps running server-side after a timeout", is_bool: false, short: None },
                OptionDef { name: "noop-limit", description: "Override the consecutive no-op abort threshold (default: 5; long coding tasks benefit from 8-10). Passing --coding is the explicit way to mark an agent task as a coding task", is_bool: false, short: None },
                OptionDef { name: "coding", description: "Mark the task as a coding task (plain file/build work; no browser page, no page navigation, no screenshots). Everything else — including any URL or page interaction — stays a browser task, which is the default: task type is never auto-detected", is_bool: true, short: None },
                OptionDef { name: "fresh-workspace", description: "Deprecated compatibility switch: every task now runs in its own workspace directory, so this is a no-op. Use --shared-workspace for the opposite", is_bool: true, short: None },
                OptionDef { name: "shared-workspace", description: "Run this task in the shared workspace (the old default) instead of its own per-task workspace, so it sees and mutates previous tasks' files. --resume still uses the interrupted task's workspace", is_bool: true, short: None },
                OptionDef { name: "workspace <dir>", description: "Run this task in the given directory, in place: an existing folder on the backend machine becomes the task's workspace, so the agent reads and writes there directly instead of in a per-task copy. Nothing is isolated, merged, archived or swept, --coding included (the backend's own coding checkout is refused: drop --workspace or have the operator set -Dbrowser4.agent.workspace.isolation=off). A relative path resolves against the current shell directory and ~ expands to the home directory. Cannot be combined with --resume or --shared-workspace", is_bool: false, short: None },
                OptionDef { name: "access", description: "Access preset for this task's coding tools: full (default), write (no shell), read-build (read + project build, no shell, no file mutation), read. Omit to use the server-wide browser4.agent.access default. Reset when the task ends", is_bool: false, short: None },
                OptionDef { name: "add-dir <dir>", description: "Grant this task's agent an extra folder besides its workspace: readable, writable and usable as a shell working directory. Repeatable (one flag per folder); relative paths resolve against the current shell directory and ~ expands to the home directory. The folder must already exist on the backend machine, and the OS credential stores (~/.ssh, ~/.aws, ~/.gnupg, ~/.config/gcloud) stay refused. The grant lasts for this task only and is reset when it ends", is_bool: false, short: None },
                OptionDef { name: "unrestricted", description: "Run this task with the current OS user's own permissions: full preset, external access, network, destructive commands, no protected rails, no OS sandbox, and the shell's command allow-list is off too (inline scripts and PowerShell cmdlets run as written; shapes the checker cannot decompose are handed to the platform shell in every mode). The OS credential stores (~/.ssh, ~/.aws, ~/.gnupg, ~/.config/gcloud) stay refused, as do the commands that would kill or rebuild this backend. Opt-in per task, audited, inherited by --resume; with -i it applies to every task of the session", is_bool: true, short: None },
                OptionDef { name: "resume", description: "Resume an interrupted task by id: the new run is seeded with that task's instruction, workspace and files already written (the checkpoint must exist on the same backend). The task description may be omitted. After a budget abort, pass a larger --token-budget too, otherwise the run stops at the same cap", is_bool: false, short: None },
                OptionDef { name: "rewind", description: "Rewind this session's CONVERSATION to the point where the given task began, then run the new task from there: what the abandoned branch tried is summarized and carried along, so the next task does not repeat it. Needs the live session on the same backend (the conversation is in memory); use --resume <task-id> instead when the backend restarted. Cannot be combined with --resume", is_bool: false, short: None },
                OptionDef { name: "token-budget", description: "Cache-miss token budget for THIS task (uncached prompt + output; prompt-cache reads do not count), overriding agent.token.budget.total for this run only (0 = unlimited). A per-run override, never a process-wide config change; the next task keeps the configured default", is_bool: false, short: None },
                OptionDef { name: "engine", description: "Deprecated compatibility option: the CLI tool loop is the only agent engine. `cli` is accepted; the removed `observe-act` engine is rejected", is_bool: false, short: None },
                OptionDef { name: "follow", description: "Stream the task's steps (tool calls, model text, failures) while waiting, then print the result. Implies waiting; a slow tool or failure is always reported, successful fast tools are not", is_bool: true, short: None },
                OptionDef { name: "ndjson", description: "With --follow: emit one JSON object per step (NDJSON) for machine consumption instead of human-readable lines", is_bool: true, short: None },
                OptionDef { name: "interactive", description: "Open an interactive session: run tasks one after another, steer a running task by typing, and use /status, /stats, /cancel, /result, /new, /help. Pass an initial task to run it immediately", is_bool: true, short: Some("i") },
                OptionDef { name: "continue", description: "With -i: resume the session the last interactive run recorded, so its conversation continues (the backend keeps it for browser4.agent.session.contextTtlMinutes, 12h by default). Cannot be combined with -s; the banner prints the session id to pass as -s instead", is_bool: true, short: None },
                OptionDef { name: "provider", description: "Override the LLM provider for this task (e.g. `deepseek`, `openrouter`, `openai`, `anthropic`, `moonshot`). Omit to use the server's default provider (browser4.agent.llm.defaultProvider, or the first provider with an API key). In -i mode: every task of the session uses this provider until changed with /provider or reset", is_bool: false, short: None },
                OptionDef { name: "model", description: "Override the LLM model name for this task (e.g. `deepseek-v4-flash`, `gpt-5.6-sol`, `claude-sonnet-4-6`). Omit to use the selected provider's defaultModel. In -i mode: every task uses this model until changed with /model or reset", is_bool: false, short: None },
                OptionDef { name: "effort", description: "Reasoning effort / thinking intensity for this task: `low`, `medium`, `high`, or `off`. Only affects models that support it; unsupported values are ignored silently. Controls how much hidden reasoning the provider performs (and charges for). In -i mode: every task uses this until changed with /effort or reset", is_bool: false, short: None },
                OptionDef { name: "require-login <url>", description: "Declare that this task depends on an existing login on <url>. The channel-selection step runs one read-only `auth check` after binding and reports AUTH_UNVERIFIED (not measured) or AUTH_INSUFFICIENT (confirmed absent). It never logs in or types credentials", is_bool: false, short: None },
                OptionDef { name: "strict-login", description: "With --require-login: refuse to unlock the browser-channel gate unless the login is verified. A warning-free verified state is required; unknown/absent keeps the gate closed", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "command_run".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({ "task": get_str(args, "task").unwrap_or_default() });
                if get_bool(args, "wait").unwrap_or(false) {
                    p["wait"] = json!(true);
                }
                if let Some(v) = get_opt_str(args, "wait-timeout") {
                    if let Ok(secs) = v.parse::<u64>() {
                        p["waitTimeout"] = json!(secs);
                    }
                }
                if let Some(n) = get_opt_str(args, "noop-limit") {
                    if let Ok(limit) = n.parse::<i64>() {
                        p["noopLimit"] = json!(limit);
                    }
                }
                // Only forward when set: the payload key itself is the opt-in
                // signal (absent ⇒ browser task, the default).
                if get_bool(args, "coding").unwrap_or(false) {
                    p["coding"] = json!(true);
                }
                if get_bool(args, "fresh-workspace").unwrap_or(false) {
                    p["freshWorkspace"] = json!(true);
                }
                if get_bool(args, "shared-workspace").unwrap_or(false) {
                    p["sharedWorkspace"] = json!(true);
                }
                // `--workspace <dir>`: the caller names the task's workspace, which is then used in
                // place. Resolved to an absolute path here for the same reason as `--add-dir` (the
                // backend runs in the runtime bundle, so a relative path would name a different
                // directory there); the backend owns the "exists, is a directory, not a credential
                // store, not the coding checkout" decision, because only it knows the machine.
                if let Some(dir) = get_opt_str(args, "workspace") {
                    // A blank value is not a directory: checking before `resolve_add_dir` matters,
                    // because an empty path collapses to the current directory and would silently
                    // run the task in the shell's cwd.
                    if !dir.trim().is_empty() {
                        p["workspace"] = json!(resolve_add_dir(&dir));
                    }
                }
                if let Some(access) = get_opt_str(args, "access") {
                    p["access"] = json!(access);
                }
                // `--add-dir <dir>` (repeatable): extra folders this task's agent may read,
                // write and execute in. Forwarded only when at least one was given, so an
                // absent key keeps the workspace-only boundary. Each value is resolved to an
                // absolute path here (the backend runs in the runtime bundle, not the user's
                // shell directory); existence is checked on the backend.
                let add_dirs: Vec<String> = get_str_list(args, "add-dir")
                    .iter()
                    .map(|dir| resolve_add_dir(dir))
                    .collect();
                if !add_dirs.is_empty() {
                    p["addDirs"] = json!(add_dirs);
                }
                // `--unrestricted`: opt in, for THIS task, to running with the current OS
                // user's own permissions. Only `true` is forwarded: an absent key keeps the
                // server-wide policy, so the flag can never switch itself on.
                if get_bool(args, "unrestricted").unwrap_or(false) {
                    p["unrestricted"] = json!(true);
                }
                // Backend-side resume: forwarded as-is. A blank value must not
                // become a checkpoint id, so only a non-blank one is sent.
                if let Some(id) = get_opt_str(args, "resume")
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                {
                    p["resumeTaskId"] = json!(id);
                }
                // Per-task token budget. A negative or non-numeric value is not a
                // budget; it is surfaced here (as `tokenBudgetInvalid`) and rejected
                // by handle_agent_run instead of silently becoming "unlimited".
                if let Some(raw) = get_opt_str(args, "token-budget") {
                    match raw.trim().parse::<i64>() {
                        Ok(value) if value >= 0 => p["tokenBudget"] = json!(value),
                        _ => p["tokenBudgetInvalid"] = json!(raw),
                    }
                }
                // CLI-side modes: consumed by handle_agent_run, never sent to
                // the backend (`command.run` rejects undeclared arguments).
                if get_bool(args, "follow").unwrap_or(false) {
                    p["follow"] = json!(true);
                }
                if get_bool(args, "ndjson").unwrap_or(false) {
                    p["ndjson"] = json!(true);
                }
                if get_bool(args, "interactive").unwrap_or(false) {
                    p["interactive"] = json!(true);
                }
                // `--continue` reuses the last interactive session id instead of
                // starting a new one; forwarded only when set (the key is the opt-in).
                if get_bool(args, "continue").unwrap_or(false) {
                    p["continueSession"] = json!(true);
                }
                // LLM overrides: providerName, modelName, reasoningEffort.
                // Blank values keep the server defaults (not forwarded).
                if let Some(v) = get_opt_str(args, "provider").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                    p["providerName"] = json!(v);
                }
                if let Some(v) = get_opt_str(args, "model").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                    p["modelName"] = json!(v);
                }
                if let Some(v) = get_opt_str(args, "effort").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                    p["reasoningEffort"] = json!(v);
                }
                // Task-level login requirement: the backend applies it when the model calls
                // selectChannel without its own requireLogin. Forward only when named.
                if let Some(v) = get_opt_str(args, "require-login").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                    p["requireLogin"] = json!(v);
                }
                if get_bool(args, "strict-login").unwrap_or(false) {
                    p["strictLogin"] = json!(true);
                }
                p["engine"] = json!(get_opt_str(args, "engine").unwrap_or("cli"));
                p
            },
        },
        CommandDef {
            name: "agent-status",
            description: "Check the status of a running agent task",
            category: Category::Agent,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef { name: "id", description: "Task ID returned by agent run", optional: false }],
            options: &[
                OptionDef { name: "json", description: "Wrap the shared status envelope (taskId, status, statusCode, message, processed, error) in a JSON result instead of printing it alone", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "command_status".to_string(),
            tool_params_fn: |args| {
                json!({ "id": get_str(args, "id").unwrap_or_default() })
            },
        },
        CommandDef {
            name: "agent-answer",
            description: "Answer the question a running agent task is waiting on (see agent status `pendingQuestion`)",
            category: Category::Agent,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "id", description: "Task ID returned by agent run", optional: false },
                ArgDef { name: "text", description: "The answer; must be one of the question's options when it is a choice question", optional: false },
            ],
            options: &[
                OptionDef { name: "question-id", description: "The question being answered (`pendingQuestion.questionId`); when supplied it must match the live question, so a late answer cannot land on a newer one", is_bool: false, short: None },
                OptionDef { name: "json", description: "Print the server's {taskId, answered, questionId, reason} reply instead of a status line", is_bool: true, short: None },
            ],
            // REST direct (`POST /api/commands/{id}/answer`), like agent-cancel: answering
            // must work from a plain CLI/supervisor without an MCP session in the loop.
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut p = json!({
                    "id": get_str(args, "id").unwrap_or_default(),
                    "text": get_str(args, "text").unwrap_or_default(),
                });
                if let Some(v) = get_opt_str(args, "question-id") {
                    p["questionId"] = json!(v);
                }
                p
            },
        },
        CommandDef {
            name: "agent-supervise",
            description: "Supervise an agent task: progress vs file changes, gate and verify verdicts, repair rounds and pending approvals in one view",
            category: Category::Agent,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef { name: "id", description: "Task ID returned by agent run", optional: false }],
            options: &[
                OptionDef { name: "json", description: "Emit the same facts as one JSON object (stats, window, gate, verdict, repair, access) instead of the panel", is_bool: true, short: None },
            ],
            // Agent console endpoints removed in main refactor; command kept for back-compat.
            e2e_coverage: E2eCoverage::Excluded,
            // A read-only aggregation over command_status + /stats + /events + /access:
            // no single MCP tool answers "is it converging, and will it be judged done".
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                json!({ "id": get_str(args, "id").unwrap_or_default() })
            },
        },
        CommandDef {
            name: "agent-trace",
            description: "List an agent task's trace artifacts, or page one (the full audit trail: exact prompts, complete tool payloads, usage, page timeline)",
            category: Category::Agent,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef { name: "id", description: "Task ID returned by agent run", optional: false }],
            options: &[
                OptionDef { name: "file", description: "Artifact to read, as listed without this option (e.g. cli-tool-trace.jsonl, cli-prompt/1.request.json)", is_bool: false, short: None },
                OptionDef { name: "offset", description: "First line of the artifact to print (0-based; continue with the offset the page reports)", is_bool: false, short: None },
                OptionDef { name: "limit", description: "Lines per page (default 200, server cap 2000)", is_bool: false, short: None },
                OptionDef { name: "json", description: "Print the served envelope (listing or page) instead of the panel", is_bool: true, short: None },
            ],
            // Trace endpoints removed in main refactor; command kept for back-compat.
            e2e_coverage: E2eCoverage::Excluded,
            // A read-only projection of GET /api/commands/{id}/trace[/file]: the step log is the
            // summary, the trace is the audit trail behind it (issue #652, gap 5).
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut params = json!({
                    "id": get_str(args, "id").unwrap_or_default(),
                    "file": get_str(args, "file"),
                });
                // Options arrive as strings; the handler accepts either shape, but sending a
                // number keeps this command consistent with every other numeric option.
                if let Some(v) = get_str(args, "offset").and_then(|s| s.trim().parse::<u64>().ok()) {
                    params["offset"] = json!(v);
                }
                if let Some(v) = get_str(args, "limit").and_then(|s| s.trim().parse::<usize>().ok()) {
                    params["limit"] = json!(v);
                }
                params
            },
        },
        CommandDef {
            name: "agent-result",
            description: "Get the result of a completed agent task",
            category: Category::Agent,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef { name: "id", description: "Task ID returned by agent run", optional: false }],
            options: &[
                OptionDef { name: "json", description: "Emit the envelope and its payload as one JSON object instead of printing them as text", is_bool: true, short: None },
                OptionDef { name: "allow-failed", description: "Exit 0 even when the task failed or was cancelled. Without it, a failed task makes the command exit non-zero after printing the payload, so a pipeline can tell a completed run from an aborted one", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "command_result".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({ "id": get_str(args, "id").unwrap_or_default() });
                // CLI-side flag: consumed by handle_agent_result, never sent to the
                // backend (`command.result` declares only `id`).
                if get_bool(args, "allow-failed").unwrap_or(false) {
                    p["allowFailed"] = json!(true);
                }
                p
            },
        },
        CommandDef {
            name: "agent-list",
            description: "List all tracked agent tasks and their status",
            category: Category::Agent,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "clear", description: "Remove terminal (completed/failed/cancelled) tracked agent tasks; unfinished tasks are kept unless --all is given", is_bool: true, short: None },
                OptionDef { name: "all", description: "With --clear, also remove unfinished tasks, which keep running server-side", is_bool: true, short: None },
                OptionDef { name: "limit", description: "Show at most N tasks (default: all)", is_bool: false, short: None },
                OptionDef { name: "offset", description: "Skip the first N tasks (useful for pagination)", is_bool: false, short: None },
                OptionDef { name: "json", description: "Emit the cleared/kept counts as a JSON object (with --clear) instead of the human summary", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(b) = get_bool(args, "clear") { p["clear"] = json!(b); }
                if let Some(b) = get_bool(args, "all") { p["all"] = json!(b); }
                if let Some(v) = get_str(args, "limit").and_then(|s| s.parse::<usize>().ok()) { p["limit"] = json!(v); }
                if let Some(v) = get_str(args, "offset").and_then(|s| s.parse::<usize>().ok()) { p["offset"] = json!(v); }
                p
            },
        },
        CommandDef {
            name: "agent-channels",
            description: "Aggregate browser channel selections and login verdicts across tracked agent tasks (read-only)",
            category: Category::Agent,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| "browser_channel_stats".to_string(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "agent-cancel",
            description: "Cancel a running or queued agent task (interrupts the agent loop and marks the task failed)",
            category: Category::Agent,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "id", description: "Task ID returned by agent run", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested, // mock cancel endpoint scenario
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                json!({ "id": get_str(args, "id").unwrap_or_default() })
            },
        },
        CommandDef {
            name: "swarm-create",
            description: "Create a swarm scrape session with parallel browser contexts",
            category: Category::Swarm,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "profile-mode <mode>", description: "Browser profile mode (default: SEQUENTIAL; supported: SEQUENTIAL or TEMPORARY)", is_bool: false, short: None },
                OptionDef { name: "max-open-tabs <n>", description: "Maximum open tabs per browser context (default: 8)", is_bool: false, short: None },
                OptionDef { name: "max-browser-contexts <n>", description: "Number of isolated browser environments (default: 2)", is_bool: false, short: None },
                OptionDef { name: "display-mode <mode>", description: "Display mode: GUI, HEADLESS, SUPERVISED", is_bool: false, short: None },
                OptionDef { name: "channel <name>", description: "Browser channel the swarm should drive (e.g. chrome, moli). The shared swarm pool is created from the backend's browser.channel, so a mismatching channel is refused instead of silently ignored (issue #664)", is_bool: false, short: None },
                OptionDef { name: "clear-stale", description: "Clear stale swarm tasks from prior sessions before creating the new session", is_bool: true, short: None },
                OptionDef { name: "session <name>", description: "Session whose browser profile the swarm contexts should read the site with (its dedicated profile directory is reused). Forces one browser context: a Chrome user-data directory can only be used by one browser process at a time. Mutually exclusive with --profile", is_bool: false, short: None },
                OptionDef { name: "profile <path>", description: "Chrome user-data directory the swarm browser should launch on, instead of a profile from the managed pool. Forces one browser context. Mutually exclusive with --session", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "open_session".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                let profile_mode = get_opt_str(args, "profile-mode")
                    .map(|value| value.trim().to_ascii_uppercase())
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| "SEQUENTIAL".to_string());
                p["profileMode"] = json!(profile_mode);
                if let Some(v) = get_opt_str(args, "max-open-tabs") { p["maxOpenTabs"] = json!(v); }
                if let Some(v) = get_opt_str(args, "max-browser-contexts") { p["maxBrowserContexts"] = json!(v); }
                if let Some(v) = get_opt_str(args, "display-mode") { p["displayMode"] = json!(v); }
                // Forwarded so the backend can refuse a channel the shared pool cannot honour;
                // without this the session silently ran the backend's default engine (#664).
                if let Some(v) = get_opt_str(args, "channel") { p["channel"] = json!(v); }
                if let Some(b) = get_bool(args, "clear-stale") { p["clearStale"] = json!(b); }
                // The swarm browser reads the site in the profile the live session warmed:
                // a named session pins that profile directory, an explicit --profile names
                // one.  Both force a single browser context — a Chrome user-data directory
                // can only be used by one browser process at a time.
                if let Some(v) = get_opt_str(args, "session") { p["profileSession"] = json!(v); }
                if let Some(v) = get_opt_str(args, "profile") { p["profilePath"] = json!(v); }
                p
            },
        },
        CommandDef {
            name: "swarm-submit",
            description: "Submit URL(s) or X-SQL payloads as scrape jobs. Without --sql, each URL is fetched but no data columns are extracted — the resultSet contains a single url row per page. Use swarm query for structured extraction.",
            category: Category::Swarm,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef { name: "url", description: "URL or X-SQL payload to submit", optional: true }],
            options: &[
                OptionDef { name: "seed-file <file>", description: "File containing URLs to submit, one per line", is_bool: false, short: None },
                OptionDef { name: "sql <query>", description: "X-SQL query to execute against the page. Use @url as placeholder for the target URL. Prefix with @ to read from file (e.g. --sql @query.sql)", is_bool: false, short: None },
                OptionDef { name: "deadline <iso>", description: "Deadline for task completion (ISO 8601, e.g. 2026-02-24T23:59:59Z)", is_bool: false, short: None },
                OptionDef { name: "expires <dur>", description: "Cache expiration duration (e.g. 1d, 1h)", is_bool: false, short: None },
                OptionDef { name: "refresh", description: "Force a fresh fetch, ignoring cache", is_bool: true, short: None },
                OptionDef { name: "parse", description: "Parse page immediately after fetching", is_bool: true, short: None },
                OptionDef { name: "load-options <opts>", description: "Extra LoadOptions appended verbatim (e.g. --load-options \"-requireNotBlank '#productTitle' -nMaxRetry 3 -expires 1d\"): page quality gates, cache freshness and retry control", is_bool: false, short: None },
                OptionDef { name: "batch-id <id>", description: "Batch id stamped on every task of this submission (generated when omitted). Track the submission later with `swarm list --batch <id>`", is_bool: false, short: None },
                OptionDef { name: "wait", description: "Block until all submitted jobs complete", is_bool: true, short: None },
                OptionDef { name: "wait-timeout <secs>", description: "Max seconds to block with --wait (default: 300). Jobs keep running server-side after a timeout", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "swarm_submit".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(v) = get_opt_str(args, "url") { p["url"] = json!(v); }
                if let Some(v) = get_opt_str(args, "seed-file") { p["seedFile"] = json!(v); }
                if let Some(v) = get_opt_str(args, "sql") { p["sql"] = json!(v); }
                if let Some(v) = get_opt_str(args, "deadline") { p["deadline"] = json!(v); }
                if let Some(v) = get_opt_str(args, "expires") { p["expires"] = json!(v); }
                if let Some(b) = get_bool(args, "refresh") { p["refresh"] = json!(b); }
                if let Some(b) = get_bool(args, "parse") { p["parse"] = json!(b); }
                if let Some(v) = get_opt_str(args, "load-options") { p["loadOptions"] = json!(v); }
                if let Some(v) = get_opt_str(args, "batch-id") { p["batchId"] = json!(v); }
                if let Some(b) = get_bool(args, "wait") { p["wait"] = json!(b); }
                if let Some(v) = get_opt_str(args, "wait-timeout") {
                    if let Ok(secs) = v.parse::<u64>() {
                        p["waitTimeout"] = json!(secs);
                    }
                }
                p
            },
        },
        CommandDef {
            name: "swarm-query",
            description: "Submit an X-SQL query to extract structured data from a loaded webpage",
            category: Category::Swarm,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef { name: "url", description: "Target page URL to load and run the query against (optional when --seed-file is used)", optional: true }],
            options: &[
                OptionDef { name: "sql <query>", description: "X-SQL query to execute. Use @url as placeholder for the target URL. Prefix with @ to read from file (e.g. --sql @query.sql)", is_bool: false, short: None },
                OptionDef { name: "sql-stdin", description: "Read X-SQL query from stdin (avoids shell quoting issues on Windows)", is_bool: true, short: None },
                OptionDef { name: "sql-base64 <base64>", description: "Base64-encoded X-SQL query (avoids shell quoting issues on Windows). Both shapes work: `--sql-base64 <base64>` supplies the query itself, and a bare `--sql-base64` (a flag, no value) decodes the --sql/stdin value.", is_bool: false, short: None },
                OptionDef { name: "seed-file <file>", description: "File containing URLs to submit, one per line (direct path, no @ prefix). When provided, the URL positional arg can be omitted", is_bool: false, short: None },
                OptionDef { name: "deadline <iso>", description: "Deadline for task completion (ISO 8601, e.g. 2026-02-24T23:59:59Z)", is_bool: false, short: None },
                OptionDef { name: "expires <dur>", description: "Cache expiration duration (e.g. 1d, 1h)", is_bool: false, short: None },
                OptionDef { name: "refresh", description: "Force a fresh fetch, ignoring cache", is_bool: true, short: None },
                OptionDef { name: "load-options <opts>", description: "Extra LoadOptions appended verbatim (e.g. --load-options \"-requireNotBlank '#productTitle' -nMaxRetry 3 -expires 1d\"): page quality gates, cache freshness and retry control", is_bool: false, short: None },
                OptionDef { name: "batch-id <id>", description: "Batch id stamped on every task of this submission (generated when omitted). Track the submission later with `swarm list --batch <id>`", is_bool: false, short: None },
                OptionDef { name: "wait", description: "Block until all submitted jobs complete", is_bool: true, short: None },
                OptionDef { name: "wait-timeout <secs>", description: "Max seconds to block with --wait (default: 300). Jobs keep running server-side after a timeout", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| "swarm_query".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(v) = get_opt_str(args, "url") { p["url"] = json!(v); }
                if let Some(v) = get_opt_str(args, "sql") { p["sql"] = json!(v); }
                // --sql-stdin and --sql-base64 are handled in main.rs dispatch
                if get_bool(args, "sql-stdin").unwrap_or(false) { p["sqlStdin"] = json!(true); }
                if let Some(v) = get_opt_str(args, "sql-base64") { p["sqlBase64"] = json!(v); }
                else if get_bool(args, "sql-base64").unwrap_or(false) { p["sqlBase64"] = json!(true); }
                if let Some(v) = get_opt_str(args, "seed-file") { p["seedFile"] = json!(v); }
                if let Some(v) = get_opt_str(args, "deadline") { p["deadline"] = json!(v); }
                if let Some(v) = get_opt_str(args, "expires") { p["expires"] = json!(v); }
                if let Some(b) = get_bool(args, "refresh") { p["refresh"] = json!(b); }
                if let Some(v) = get_opt_str(args, "load-options") { p["loadOptions"] = json!(v); }
                if let Some(v) = get_opt_str(args, "batch-id") { p["batchId"] = json!(v); }
                if let Some(b) = get_bool(args, "wait") { p["wait"] = json!(b); }
                if let Some(v) = get_opt_str(args, "wait-timeout") {
                    if let Ok(secs) = v.parse::<u64>() {
                        p["waitTimeout"] = json!(secs);
                    }
                }
                p
            },
        },
        CommandDef {
            name: "swarm-status",
            description: "Check the status of a scrape job",
            category: Category::Swarm,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef { name: "id", description: "Task ID returned by swarm submit", optional: false }],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "swarm_status".to_string(),
            tool_params_fn: |args| {
                json!({ "id": get_str(args, "id").unwrap_or_default() })
            },
        },
        CommandDef {
            name: "swarm-result",
            description: "Get the result of a completed scrape job",
            category: Category::Swarm,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef { name: "id", description: "Task ID returned by swarm submit", optional: false }],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "swarm_result".to_string(),
            tool_params_fn: |args| {
                json!({ "id": get_str(args, "id").unwrap_or_default() })
            },
        },
        CommandDef {
            name: "swarm-list",
            description: "List all tracked swarm tasks and their status",
            category: Category::Swarm,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "clear", description: "Remove all tracked swarm tasks from the list", is_bool: true, short: None },
                OptionDef { name: "batch <id>", description: "Show only the tasks of one batch submission (the id printed by `swarm submit`)", is_bool: false, short: None },
                OptionDef { name: "status <state>", description: "Show only tasks in a lifecycle state: queued, processing, completed, failed, pending, or all (default: all)", is_bool: false, short: None },
                OptionDef { name: "json", description: "Emit a machine-readable JSON envelope instead of the table (includes batch_id and duration_ms)", is_bool: true, short: None },
                OptionDef { name: "limit <n>", description: "Show at most N tasks (default: all)", is_bool: false, short: None },
                OptionDef { name: "offset <n>", description: "Skip the first N tasks (useful for pagination)", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(b) = get_bool(args, "clear") { p["clear"] = json!(b); }
                if let Some(v) = get_opt_str(args, "batch") { p["batch"] = json!(v); }
                if let Some(v) = get_opt_str(args, "status") { p["status"] = json!(v); }
                if let Some(b) = get_bool(args, "json") { p["json"] = json!(b); }
                if let Some(v) = get_str(args, "limit").and_then(|s| s.parse::<usize>().ok()) { p["limit"] = json!(v); }
                if let Some(v) = get_str(args, "offset").and_then(|s| s.parse::<usize>().ok()) { p["offset"] = json!(v); }
                p
            },
        },
        CommandDef {
            name: "swarm-close",
            description: "Close the swarm session and release browser resources",
            category: Category::Swarm,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "crawl",
            description: "Crawl a website starting from a URL or seed file, following links up to a configurable depth. Use --seed-file for bulk URL lists, --sql for X-SQL data extraction from crawled pages.",
            category: Category::Swarm,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef {
                name: "url",
                description: "The starting URL for a crawl — an absolute http(s) URL or a file:/// path (omit if using --seed-file)",
                optional: true,
            }],
            options: &[
                OptionDef { name: "depth <n>", description: "Maximum crawl depth (default: 1). Use 0 to fetch pages without link discovery.", is_bool: false, short: Some("d") },
                OptionDef { name: "seed-file <file>", description: "File containing URLs to crawl, one per line — each line must be an absolute http(s) URL or a file:/// path (lines starting with # are ignored)", is_bool: false, short: None },
                OptionDef { name: "sql <query>", description: "X-SQL query to extract structured data from each crawled page. Use @url as the page URL placeholder. Prefix with @ to read from file (e.g. --sql @query.sql)", is_bool: false, short: None },
                OptionDef { name: "sql-stdin", description: "Read X-SQL query from stdin (avoids shell quoting issues on Windows)", is_bool: true, short: None },
                OptionDef { name: "sql-base64 <base64>", description: "Base64-encoded X-SQL query (avoids shell quoting issues on Windows). Both shapes work: `--sql-base64 <base64>` supplies the query itself, and a bare `--sql-base64` (a flag, no value) decodes the --sql/stdin value.", is_bool: false, short: None },
                OptionDef { name: "format <fmt>", description: "Output format for X-SQL extracted data (requires --sql): json, csv, or table (default: table). Without --sql it only warns on stdout, but combined with --output the CLI refuses (exit 1, writes nothing) because the file would carry the plain-text listing under a csv/json name. For a JSON page listing of a plain crawl use the global --json flag BEFORE the command — it needs no --sql.", is_bool: false, short: None },
                OptionDef { name: "output <file>", description: "Write results to a file instead of stdout", is_bool: false, short: Some("o") },
                OptionDef { name: "out-link-selector <css>", description: "CSS selector to extract links from each page", is_bool: false, short: Some("ol") },
                OptionDef { name: "out-link-pattern <regex>", description: "Regex to filter extracted links — matched as a substring of the link URL (default: .+). An invalid regex filters nothing. Git Bash/MSYS: a value starting with '/' is rewritten into a Windows path before the CLI starts — run `./b4w.sh` (or export MSYS2_ARG_CONV_EXCL='*'), or drop the leading slash (write -olp \"product/\")", is_bool: false, short: Some("olp") },
                OptionDef { name: "top-links <n>", description: "Maximum links to extract per page (default: 20)", is_bool: false, short: Some("tl") },
                OptionDef { name: "args <opts>", description: "Additional LoadOptions passed through verbatim — a raw option string split quote-aware (a double-quoted value stays one token), not JSON (e.g. -a \"-nMaxRetry 5 -lazyFlush\"). Quote it so it stays one value; a leading '-' is accepted for this option. Prefix with @ to read from a file (e.g. -a @loadopts.txt). Use --args-stdin to pipe from stdin.", is_bool: false, short: Some("a") },
                OptionDef { name: "args-stdin", description: "Read LoadOptions args from stdin (avoids shell quoting issues on Windows)", is_bool: true, short: None },
                OptionDef { name: "refresh", description: "Force a fresh fetch, ignoring cache", is_bool: true, short: None },
                OptionDef { name: "parse", description: "Parse each page immediately after fetching", is_bool: true, short: None },
                OptionDef { name: "expires <dur>", description: "Cache expiration duration (e.g. 1d, 1h, 30m; a bare number is seconds). Only takes effect with --readonly: a fetching crawl always fetches every page fresh, and the CLI notes the no-op when --expires is used without it", is_bool: false, short: None },
                OptionDef { name: "priority <n>", description: "Queue priority (non-negative integer, lower = higher priority)", is_bool: false, short: Some("p") },
                OptionDef { name: "page-load-timeout <dur>", description: "Maximum time to wait per page load: seconds number or duration such as 30s, 1m (a bare number is seconds, the same reading as --timeout)", is_bool: false, short: None },
                OptionDef { name: "ignore-url-query", description: "Remove query parameters from discovered out-link hrefs before loading (no effect on seed URLs in depth-0 bulk fetch)", is_bool: true, short: None },
                OptionDef { name: "no-norm", description: "Disable URL normalization of discovered out-link hrefs (no effect on seed URLs in depth-0 bulk fetch)", is_bool: true, short: None },
                OptionDef { name: "readonly", description: "Non-destructive mode: loads may be served from the page store and are never written back; wins over --refresh", is_bool: true, short: None },
                OptionDef { name: "parallel <n>", description: "Run up to <n> crawl units at the same time (default: 4, 1 = sequential). A unit is one seed URL's fetch-and-extract round, and each unit in flight uses its own browser tab; links discovered inside a unit are fetched from the shared tab pool. A single-seed crawl therefore peaks at 1 unit by design — the completion report's 'peak N unit(s) in flight' counts those units, not pages", is_bool: false, short: None },
                OptionDef { name: "timeout <dur>", description: "Maximum time the crawl may run before the server cancels it: seconds, or a duration such as 30s, 10m, 1h (default: 10m; max 1h). A crawl that runs out of budget reports the pages it never started instead of being cut off silently", is_bool: false, short: None },
                OptionDef { name: "session <name>", description: "Session whose browser the pages are fetched with (default: the session this command runs in, i.e. the DEFAULT session). Cookies live in the browser profile, so this is what pins the crawl to the profile you browsed and warmed — locale, currency, delivery location, login. Accepts a session name, a session id, or DEFAULT. Mutually exclusive with --profile", is_bool: false, short: None },
                OptionDef { name: "profile <path>", description: "Chrome user-data directory the crawl should launch its own browser on, instead of borrowing a session's browser. The crawl owns and closes that browser, so do not point it at a directory a live session is using — name that session with --session instead. Mutually exclusive with --session", is_bool: false, short: None },
                OptionDef { name: "background", description: "Submit crawl and return immediately; use 'crawl list' to track progress", is_bool: true, short: Some("bg") },
                OptionDef { name: "verbose", description: "Show per-URL processing status in crawl results", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "crawl_submit".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(v) = get_opt_str(args, "url") { p["url"] = json!(v); }
                if let Some(true) = get_bool(args, "background") { p["background"] = json!(true); }

                // Seed file (CLI-side resolution, pass through for server)
                if let Some(v) = get_opt_str(args, "seed-file") {
                    p["seedFile"] = json!(v);
                }
                // X-SQL extraction (resolved in main.rs dispatch)
                if let Some(v) = get_opt_str(args, "sql") {
                    p["sql"] = json!(v);
                }
                if get_bool(args, "sql-stdin").unwrap_or(false) {
                    p["sqlStdin"] = json!(true);
                }
                if let Some(v) = get_opt_str(args, "sql-base64") { p["sqlBase64"] = json!(v); }
                else if get_bool(args, "sql-base64").unwrap_or(false) { p["sqlBase64"] = json!(true); }
                // Output options (CLI-side, not sent to server)
                if let Some(v) = get_opt_str(args, "format") {
                    p["format"] = json!(v);
                }
                if let Some(v) = get_opt_str(args, "output") {
                    p["output"] = json!(v);
                }

                // Which browser the pages are fetched with. `fetchSession` (not
                // `sessionId`) is deliberate: the MCP layer stamps the calling session
                // into `sessionId` for every tool call, so only a field of its own can
                // express "fetch through THAT session, not the one I am talking to".
                // Cookies live in the browser profile, so this is what pins a crawl to
                // the profile the user browsed and warmed.
                if let Some(v) = get_opt_str(args, "session") { p["fetchSession"] = json!(v); }
                if let Some(v) = get_opt_str(args, "profile") { p["profile"] = json!(v); }

                // Build the LoadOptions args string from individual flags
                let mut load_opts = Vec::new();
                if let Some(v) = get_opt_str(args, "out-link-selector") {
                    // The backend LoadOptions tokenizer only honors
                    // double-quoted tokens and does NOT unescape, so an embedded
                    // `"` can neither be backslash-escaped (it would survive as
                    // a literal `\"` and break the CSS parser) nor wrapped in
                    // single quotes (single quotes are not token delimiters).
                    // CSS attribute values accept `'` and `"` interchangeably,
                    // so rewrite [x="y"] into [x='y'] to pass the selector
                    // intact — otherwise a[href*="catalogue"] was truncated to
                    // a[href*= and silently matched zero elements.
                    let selector = v.replace('"', "'");
                    load_opts.push(format!("-outLink \"{}\"", selector));
                    // Store in tool_params so main.rs can check for it in the
                    // warning about "no --out-link-selector".
                    p["out-link-selector"] = json!(selector);
                }
                if let Some(v) = get_opt_str(args, "out-link-pattern") {
                    load_opts.push(format!("-outLinkPattern \"{}\"", v));
                    // Store in tool_params so main.rs can echo the effective
                    // pattern in crawl completion output — a mangled pattern
                    // (e.g. MSYS path conversion) otherwise filters every link
                    // with no visible trace.
                    p["out-link-pattern"] = json!(v);
                }
                if let Some(v) = get_opt_str(args, "top-links") {
                    load_opts.push(format!("-topLinks {}", v));
                }
                if let Some(v) = get_opt_str(args, "expires") {
                    load_opts.push(format!("-expires {}", load_option_duration(&v)));
                }
                if let Some(v) = get_opt_str(args, "page-load-timeout") {
                    load_opts.push(format!("-pageLoadTimeout {}", load_option_duration(&v)));
                }
                if let Some(v) = get_opt_str(args, "priority") {
                    load_opts.push(format!("-priority {}", v));
                }
                if let Some(true) = get_bool(args, "refresh") {
                    load_opts.push("-refresh".to_string());
                }
                if let Some(true) = get_bool(args, "parse") {
                    load_opts.push("-parse".to_string());
                }
                if let Some(true) = get_bool(args, "ignore-url-query") {
                    load_opts.push("-ignoreUrlQuery".to_string());
                }
                if let Some(true) = get_bool(args, "no-norm") {
                    load_opts.push("-noNorm".to_string());
                }
                if let Some(true) = get_bool(args, "readonly") {
                    load_opts.push("-readonly".to_string());
                }
                // Append raw args passthrough (allows any LoadOptions field)
                if let Some(v) = get_opt_str(args, "args") {
                    load_opts.push(v.to_string());
                }
                // Flag for stdin-based args (CLI-side resolution in main.rs)
                if get_bool(args, "args-stdin").unwrap_or(false) {
                    p["argsStdin"] = json!(true);
                }
                // Always include args, even when empty — the backend's
                // CrawlRequest.args must not be null (Kotlin non-null).
                p["args"] = json!(load_opts.join(" "));

                // Depth: kept as the typed string, like `parallel` and `timeout`, so
                // main.rs can refuse a value instead of silently replacing it with 1
                // (an invalid depth used to become 1, and a negative one was clamped
                // by the backend into the same branch as "follow one link level").
                // build_crawl_server_params turns it back into the server's Int.
                if let Some(v) = get_opt_str(args, "depth") {
                    p["depth"] = json!(v);
                } else {
                    p["depth"] = json!("1");
                }

                // Parallelism budget: how many pages/tabs this crawl may collect
                // at the same time.  Sent as-is; main.rs validates it and the
                // backend reports the budget it actually applied.
                if let Some(v) = get_opt_str(args, "parallel") {
                    p["parallel"] = json!(v);
                }

                // Task budget: how long the whole crawl may run.  Sent as the
                // duration the user typed (`30m`, `900`); main.rs validates it
                // (validate_crawl_timeout) and translates it into the backend's
                // `taskTimeoutMillis` (build_crawl_server_params).  Keeping the
                // raw string here is what makes `--timeout` reach either of
                // them: without it the flag was declared, documented, and
                // silently dropped, so every crawl ran on the server default.
                if let Some(v) = get_opt_str(args, "timeout") {
                    p["timeout"] = json!(v);
                }

                // Per-page processing status is printed by the completion
                // report in main.rs, which reads this CLI-side flag back out of
                // the params.  Like `out-link-selector`/`out-link-pattern` it is
                // carried in the map it was read from.
                if let Some(true) = get_bool(args, "verbose") {
                    p["verbose"] = json!(true);
                }

                p
            },
        },
        CommandDef {
            name: "crawl-status",
            description: "Check status of a crawl task by its ID",
            category: Category::Swarm,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "id", description: "Task ID", optional: false },
            ],
            options: &[
                OptionDef { name: "json", description: "Emit a JSON envelope with the task record under \"record\" instead of the human summary (the record alone already goes to stdout; the summary moves to stderr when this flag is set)", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(v) = get_opt_str(args, "id") { p["id"] = json!(v); }
                if let Some(true) = get_bool(args, "json") { p["json"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "crawl-result",
            description: "Get the result of a completed crawl task by its ID",
            category: Category::Swarm,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "id", description: "Task ID", optional: false },
            ],
            options: &[
                OptionDef { name: "verbose", description: "Also print each page with its provenance (fetched by this run vs restored from a checkpoint)", is_bool: true, short: None },
                OptionDef { name: "json", description: "Emit a JSON envelope with the task record under \"record\" instead of the human summary (the record alone already goes to stdout; the summary moves to stderr when this flag is set)", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(v) = get_opt_str(args, "id") { p["id"] = json!(v); }
                if let Some(true) = get_bool(args, "verbose") { p["verbose"] = json!(true); }
                if let Some(true) = get_bool(args, "json") { p["json"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "crawl-cancel",
            description: "Cancel a running crawl task by its ID",
            category: Category::Swarm,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "id", description: "Task ID", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(v) = get_opt_str(args, "id") { p["id"] = json!(v); }
                p
            },
        },
        CommandDef {
            name: "crawl-clear",
            description: "Remove all terminal-state crawl tasks from the task store",
            category: Category::Swarm,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "all", description: "Also cancel and clear actively-running crawl tasks", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                // `handle_crawl_clear` reads this back out of the params, so an
                // unwired flag would make `crawl clear --all` a plain clear.
                let mut p = json!({});
                if let Some(true) = get_bool(args, "all") {
                    p["all"] = json!(true);
                }
                p
            },
        },
        CommandDef {
            name: "crawl-list",
            description: "List all tracked crawl tasks and their status",
            category: Category::Swarm,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "clear", description: "Remove all tracked crawl tasks from the list", is_bool: true, short: None },
                OptionDef { name: "limit <n>", description: "Show at most N tasks (default: 20)", is_bool: false, short: None },
                OptionDef { name: "offset <n>", description: "Skip the first N tasks (useful for pagination)", is_bool: false, short: None },
                OptionDef { name: "status <status>", description: "Filter by status: completed, running, interrupted, failed, queued, or 'not found'", is_bool: false, short: None },
                OptionDef { name: "since <time>", description: "Show only tasks submitted since a relative time (e.g. 1h, 30m, 1d)", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(b) = get_bool(args, "clear") { p["clear"] = json!(b); }
                if let Some(v) = get_str(args, "limit").and_then(|s| s.parse::<usize>().ok()) { p["limit"] = json!(v); }
                if let Some(v) = get_str(args, "offset").and_then(|s| s.parse::<usize>().ok()) { p["offset"] = json!(v); }
                if let Some(v) = get_str(args, "status") { p["status"] = json!(v); }
                if let Some(v) = get_str(args, "since") { p["since"] = json!(v); }
                p
            },
        },
        CommandDef {
            name: "crawl-resume",
            description: "Continue an interrupted crawl task from its checkpoint; URLs it already fetched are not requested again",
            category: Category::Swarm,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "id", description: "Task ID", optional: false },
            ],
            options: &[
                OptionDef { name: "force", description: "Attempt a resume even when the task's record says it completed successfully (still a no-op if nothing is left to fetch; combine with --retry-failed to fetch the URLs it lost)", is_bool: true, short: Some("f") },
                OptionDef { name: "retry-failed", description: "Re-submit the URLs that failed terminally before, instead of keeping them failed", is_bool: true, short: None },
                OptionDef { name: "background", description: "Start the resumed run and return immediately; use 'crawl list' to track progress", is_bool: true, short: Some("bg") },
                OptionDef { name: "verbose", description: "List each page the resumed run records, marked fetched-by-this-run vs restored from the checkpoint", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(v) = get_opt_str(args, "id") { p["id"] = json!(v); }
                if let Some(true) = get_bool(args, "force") { p["force"] = json!(true); }
                if let Some(true) = get_bool(args, "retry-failed") { p["retryFailed"] = json!(true); }
                if let Some(true) = get_bool(args, "background") { p["background"] = json!(true); }
                if let Some(true) = get_bool(args, "verbose") { p["verbose"] = json!(true); }
                p
            },
        },
        // ---- HtmlSnapshot ----
        CommandDef {
            name: "htmlsnapshot",
            description: "Capture: serialize the page the active tab is showing, store it in Browser4's page store, and return page metadata — URL, title, size, timestamps, and interactive elements (tag, class, id, aria, bounding box). Every htmlsnapshot command works on a fresh snapshot of the active page: this one returns the snapshot's metadata, while the reads (`get`, `get all`, `inspect`, `summary`, `grep`, `export`, `query`, `readability`) capture the active page first and then operate on that snapshot — so a read already sees the tab as it is now (form results, SPA updates, `eval` mutations). The capture is always keyed by the active tab's own normalized URL, so a read aimed at another URL never captures it. Short form of `htmlsnapshot capture`.",
            category: Category::Snapshot,
            hidden: false,
            batch_supported: true,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "html_snapshot_capture".to_string(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "htmlsnapshot-capture",
            description: "Capture: serialize the page the active tab is showing and return its metadata — the long form of `htmlsnapshot`, which runs the very same capture. Run `browser4-cli --help htmlsnapshot` for the full description.",
            category: Category::Snapshot,
            hidden: false,
            batch_supported: true,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "html_snapshot_capture".to_string(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "htmlsnapshot-get",
            description: "Extract elements from a FRESH snapshot of the active tab's page (text, textcontent, html, outerhtml, attr). The live tab is captured first, then read, so changes that exist only in the tab (forms, SPA updates, `eval`) are visible without a separate capture. Use --expires <dur> to serve the snapshot already in the store instead when it is younger than <dur>, which reads the previous snapshot version without touching the tab. Supports batch mode for multi-step workflows.",
            category: Category::Snapshot,
            hidden: false,
            batch_supported: true,
            args: &[
                ArgDef { name: "field", description: "What to extract: text, textcontent, html, outerhtml, or attr. text = whitespace-normalized inner text; textcontent = the raw textContent (whitespace and newlines kept); html = the element's INNER markup; outerhtml = the element ITSELF (`<article class=\"product_pod\">…</article>`). Neither text field is a rendered-text read, so CSS overflow does not clip them, and neither recovers text already truncated in the page's own HTML — use attr (e.g. the title attribute) for that", optional: false },
                ArgDef { name: "selector", description: "CSS selector (defaults to :root; required for attr)", optional: true },
                ArgDef { name: "name", description: "Attribute name (required for attr field)", optional: true },
            ],
            options: &[
                OptionDef { name: "page <n>", short: None, is_bool: false, description: "Page number (1-based, default: 1)" },
                OptionDef { name: "page-size <n>", short: None, is_bool: false, description: "Lines per page (default: 2000)" },
                OptionDef { name: "all", short: None, is_bool: true, description: "Show all output, disabling pagination" },
                OptionDef { name: "expires <dur>", short: Some("expires"), is_bool: false, description: "Max age of the stored snapshot a read may serve (e.g. 0s, 30s, 10m, 2h, 1d): 0s (default) captures the live page, a positive value reads the stored snapshot while it is younger than the window, without touching the tab" },
                OptionDef { name: "absolute", short: None, is_bool: true, description: "With field=attr, resolve URL-valued attributes (href, src, …) against the page URL and return absolute URLs; without it the raw (often relative) attribute value is returned" },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "html_snapshot_scrape".to_string(),
            tool_params_fn: |args| {
                let field = get_str(args, "field").unwrap_or_default();
                let selector = get_opt_str(args, "selector").unwrap_or(":root");
                let mut p = json!({ "field": field, "selector": selector });
                if let Some(name) = get_opt_str(args, "name") { p["attrName"] = json!(name); }
                if let Some(v) = get_opt_str(args, "expires") { p["expires"] = json!(v); }
                if get_bool(args, "absolute") == Some(true) { p["absoluteUrls"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "htmlsnapshot-get-all",
            description: "Extract ALL matching elements from a FRESH snapshot of the active tab's page (querySelectorAll semantics): the live tab is captured first, then read, so changes that exist only in the tab are visible without a separate capture; supports --offset and --limit for pagination. Use --expires <dur> to serve the stored snapshot instead when it is younger than <dur>. Supports batch mode.",
            category: Category::Snapshot,
            hidden: false,
            batch_supported: true,
            args: &[
                ArgDef { name: "field", description: "What to extract: text, textcontent, html, outerhtml, or attr. text = whitespace-normalized inner text; textcontent = the raw textContent (whitespace and newlines kept); html = the element's INNER markup; outerhtml = the element ITSELF (`<article class=\"product_pod\">…</article>`). Neither text field is a rendered-text read, so CSS overflow does not clip them, and neither recovers text already truncated in the page's own HTML — use attr (e.g. the title attribute) for that", optional: false },
                ArgDef { name: "selector", description: "CSS selector (defaults to :root; required for attr)", optional: true },
                ArgDef { name: "name", description: "Attribute name (required for attr field)", optional: true },
            ],
            options: &[
                OptionDef { name: "offset <n>", description: "Skip the first n results (0-based)", is_bool: false, short: None },
                OptionDef { name: "limit <n>", description: "Return at most n results", is_bool: false, short: None },
                OptionDef { name: "page <n>", short: None, is_bool: false, description: "Page number for paginated output (default: 1)" },
                OptionDef { name: "page-size <n>", short: None, is_bool: false, description: "Lines per page (default: 2000)" },
                OptionDef { name: "all", short: None, is_bool: true, description: "Show all output, disabling pagination" },
                OptionDef { name: "expires <dur>", short: Some("expires"), is_bool: false, description: "Max age of the stored snapshot a read may serve (e.g. 0s, 30s, 10m, 2h, 1d): 0s (default) captures the live page, a positive value reads the stored snapshot while it is younger than the window, without touching the tab" },
                OptionDef { name: "absolute", short: None, is_bool: true, description: "With field=attr, resolve URL-valued attributes (href, src, …) against the page URL and return absolute URLs; without it the raw (often relative) attribute value is returned" },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "html_snapshot_scrape_all".to_string(),
            tool_params_fn: |args| {
                let field = get_str(args, "field").unwrap_or_default();
                let selector = get_opt_str(args, "selector").unwrap_or(":root");
                let mut p = json!({ "field": field, "selector": selector });
                if let Some(name) = get_opt_str(args, "name") { p["attrName"] = json!(name); }
                if get_bool(args, "absolute") == Some(true) { p["absoluteUrls"] = json!(true); }
                if let Some(off) = get_opt_str(args, "offset") {
                    if let Ok(n) = off.parse::<i32>() { p["offset"] = json!(n); }
                }
                if let Some(lim) = get_opt_str(args, "limit") {
                    if let Ok(n) = lim.parse::<i32>() { p["limit"] = json!(n); }
                }
                if let Some(v) = get_opt_str(args, "expires") { p["expires"] = json!(v); }
                p
            },
        },
        CommandDef {
            name: "htmlsnapshot-query",
            description: "Run X-SQL against a FRESH snapshot of the active page: the live tab is captured first, then queried, so the query sees the document as the tab shows it now (login state, SPA updates, `eval` mutations). With an explicit URL the query targets THAT url's stored page instead, because a url the tab does not show cannot be captured. IMPORTANT: CSS selectors in X-SQL must use single quotes (SQL syntax); double quotes mean SQL identifiers.",
            category: Category::Snapshot,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "url", description: "URL to run the query against. Defaults to the current session's page URL", optional: true },
            ],
            options: &[
                OptionDef {
                    name: "sql <query>",
                    description: "X-SQL query. Use @url as placeholder (unquoted — SQLTemplate handles escaping). Prefix with @ to read from file",
                    is_bool: false,
                    short: None,
                },
                OptionDef {
                    name: "sql-stdin",
                    description: "Read X-SQL query from stdin (avoids shell quoting issues on Windows)",
                    is_bool: true,
                    short: None,
                },
                OptionDef {
                    name: "sql-base64 <base64>",
                    description: "Base64-encoded X-SQL query (avoid shell quoting issues on Windows)",
                    is_bool: false,
                    short: None,
                },
                OptionDef {
                    name: "result-only",
                    description: "Extract and print only the resultSet object from the response JSON, omitting wrapper metadata",
                    is_bool: true,
                    short: None,
                },
                OptionDef {
                    name: "output-file <file>",
                    description: "Write output to a file instead of stdout",
                    is_bool: false,
                    short: Some("o"),
                },
                OptionDef {
                    name: "format <fmt>",
                    description: "Output format: json, csv, or table (default: json — the raw scrape response envelope; use --format table for readable output, or --result-only for the bare resultSet)",
                    is_bool: false,
                    short: None,
                },
                OptionDef { name: "expires <dur>", short: Some("expires"), is_bool: false, description: "Max age of the stored snapshot a read may serve (e.g. 0s, 30s, 10m, 2h, 1d): 0s (default) captures the live page, a positive value reads the stored snapshot while it is younger than the window, without touching the tab" },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "html_snapshot_query".to_string(),
            tool_params_fn: |args| {
                let sql = get_opt_str(args, "sql").unwrap_or_default();
                let url = get_opt_str(args, "url").unwrap_or("");
                let mut p = json!({ "sql": sql, "url": url });
                // Pass through CLI-side flags (--sql-stdin and --sql-base64 are handled in main.rs dispatch)
                if get_bool(args, "sql-stdin").unwrap_or(false) { p["sqlStdin"] = json!(true); }
                if let Some(v) = get_opt_str(args, "sql-base64") { p["sqlBase64"] = json!(v); }
                else if get_bool(args, "sql-base64").unwrap_or(false) { p["sqlBase64"] = json!(true); }
                if let Some(true) = get_bool(args, "result-only") { p["resultOnly"] = json!(true); }
                if let Some(f) = get_opt_str(args, "output-file") { p["outputFile"] = json!(f); }
                if let Some(f) = get_opt_str(args, "format") { p["format"] = json!(f); }
                if let Some(v) = get_opt_str(args, "expires") { p["expires"] = json!(v); }
                p
            },
        },
        CommandDef {
            name: "htmlsnapshot-export",
            description: "Export a FRESH snapshot of the active tab's page to a local file: the live tab is captured first, so the export is the page as it is right now. The file path can be passed as a positional argument or via --file. The artifact is an ANNOTATED serialization, not the page's View-Source: every element carries vi=\"x y w h\" (plus tv0/tv1 text-node rects) and <head> gains synthetic <link rel=\"normalizedURI\">/<link rel=\"href\"> elements that exist only in the serialized output — filter link[rel=\"normalizedURI\"], link[rel=\"href\"] when the head must be pristine.",
            category: Category::Snapshot,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "file", description: "Path to save the HTML file (or use --file); without either, a timestamped .html file is written to the snapshot directory", optional: true },
            ],
            options: &[
                OptionDef {
                    name: "file <file>",
                    description: "Path to save the HTML file (default: a timestamped .html file in the snapshot directory)",
                    is_bool: false,
                    short: None,
                },
                OptionDef {
                    name: "filename <file>",
                    description: "Alias for --file (accepted for compatibility)",
                    is_bool: false,
                    short: None,
                },
                OptionDef {
                    name: "clean",
                    description: "Strip <script>, <style>, comments and non-standard attributes (keeps 'vi', aria-*, data-*, role, and standard HTML5 attrs). The injected <link rel=\"normalizedURI\">/<link rel=\"href\"> head elements stay: they are standard markup, not non-standard attributes",
                    is_bool: true,
                    short: None,
                },
                OptionDef { name: "expires <dur>", short: Some("expires"), is_bool: false, description: "Max age of the stored snapshot a read may serve (e.g. 0s, 30s, 10m, 2h, 1d): 0s (default) captures the live page, a positive value reads the stored snapshot while it is younger than the window, without touching the tab" },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "html_snapshot_export".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                // Accept file as --file option (takes precedence) or --filename alias or positional arg
                if let Some(f) = get_opt_str(args, "file") { p["file"] = json!(f); }
                else if let Some(f) = get_opt_str(args, "filename") { p["file"] = json!(f); }
                if let Some(true) = get_bool(args, "clean") { p["clean"] = json!(true); }
                if let Some(v) = get_opt_str(args, "expires") { p["expires"] = json!(v); }
                p
            },
        },
        CommandDef {
            name: "htmlsnapshot-summary",
            description: "Summarize: produce a compressed Web Page Summary Index (WPSI) from a FRESH snapshot of the active tab's page — preserves page structure, key nodes, and stats in a fraction of the original HTML size (ratio varies with page structure; dense listing pages compress far less). The live tab is captured first, so the summary is the page as it is right now, with no prior `htmlsnapshot` capture needed.",
            category: Category::Snapshot,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "raw", description: "Print summary content directly to stdout (alias for --stdout)", is_bool: true, short: None },
                OptionDef { name: "stdout", description: "Print summary content directly to stdout", is_bool: true, short: None },
                OptionDef { name: "verbose", short: Some("v"), description: "Show internal scoring details and score legend", is_bool: true },
                OptionDef { name: "expires <dur>", short: Some("expires"), is_bool: false, description: "Max age of the stored snapshot a read may serve (e.g. 0s, 30s, 10m, 2h, 1d): 0s (default) captures the live page, a positive value reads the stored snapshot while it is younger than the window, without touching the tab" },
                OptionDef { name: "algorithm", short: None, description: "Summary algorithm id (default: the server-configured default, wpsi unless overridden). List installed algorithms with 'browser4-cli htmlsnapshot algorithms'; plugins can contribute additional ids", is_bool: false },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "html_snapshot_summary".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(true) = get_bool(args, "raw") { p["raw"] = json!(true); }
                if let Some(true) = get_bool(args, "stdout") { p["stdout"] = json!(true); }
                // Pass through CLI-side flag for outline rendering in main.rs handler
                if let Some(true) = get_bool(args, "verbose") { p["verbose"] = json!(true); }
                if let Some(v) = get_opt_str(args, "expires") { p["expires"] = json!(v); }
                // Server-side algorithm selection (stripped from CLI-side flags below in main.rs)
                if let Some(a) = get_opt_str(args, "algorithm") {
                    if !a.is_empty() { p["algorithm"] = json!(a); }
                }
                p
            },
        },
        CommandDef {
            name: "htmlsnapshot-algorithms",
            description: "List page summary algorithms available to 'htmlsnapshot summary'. The built-in wpsi algorithm is always listed; plugins contribute additional algorithm ids.",
            category: Category::Snapshot,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "json", description: "Print the raw JSON array returned by the server", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "html_snapshot_algorithms".to_string(),
            tool_params_fn: |_args| json!({}),
        },
        CommandDef {
            name: "htmlsnapshot-grep",
            description: "Search a FRESH snapshot of the active tab's page using regex patterns with grep-style output. The live tab is captured first, so the search sees the page as it is right now. It searches the captured HTML text — an annotated serialization (vi=\"…\" boxes, synthetic head links), not the page's View-Source — so a pattern can match tool-generated markup as well; script/style content is skipped unless --raw-html is given.",
            category: Category::Snapshot,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "pattern", description: "Regex or literal pattern to search for. Use | for alternation (e.g. 'price|rating|stars') — an escaped \\| is also accepted and converted. Rust regex dialect: ^ and $ anchor the start/end of a line, so write a literal dollar as [$] (e.g. '[$][0-9]+'); \\$ also compiles as an escaped dollar, but [$] survives every shell. Use -F to match plain text", optional: true },
            ],
            options: &[
                OptionDef { name: "ignore-case", short: Some("i"), is_bool: true, description: "Case-insensitive matching" },
                OptionDef { name: "regexp <regex>", short: Some("e"), is_bool: false, description: "Additional regex pattern (repeatable). Use -e PATTERN for alternation, e.g. -e price -e rating -e stars" },
                OptionDef { name: "no-line-number", short: None, is_bool: true, description: "Suppress line numbers in output" },
                OptionDef { name: "line-number", short: Some("n"), is_bool: true, description: "GNU grep -n compatibility — line numbers are printed by default, so -n is a no-op here; use --no-line-number to suppress them" },
                OptionDef { name: "after-context <n>", short: Some("A"), is_bool: false, description: "Show N lines after each match" },
                OptionDef { name: "before-context <n>", short: Some("B"), is_bool: false, description: "Show N lines before each match" },
                OptionDef { name: "context <n>", short: Some("C"), is_bool: false, description: "Show N lines before and after each match" },
                OptionDef { name: "invert-match", short: Some("v"), is_bool: true, description: "Select non-matching lines" },
                OptionDef { name: "count", short: Some("c"), is_bool: true, description: "Print only the count of matching LINES — a minified one-line page counts once, however many times the pattern occurs. For the number of OCCURRENCES use -o <pattern> and count its output lines (`... grep -o '[$][0-9.]+' | wc -l`)" },
                OptionDef { name: "files-with-matches", short: Some("l"), is_bool: true, description: "Print only whether matches exist" },
                OptionDef { name: "fixed-strings", short: Some("F"), is_bool: true, description: "Treat pattern as a literal string, not regex" },
                OptionDef { name: "word-regexp", short: Some("w"), is_bool: true, description: "Match only whole words" },
                OptionDef { name: "only-matching", short: Some("o"), is_bool: true, description: "Print only the matched parts of each line (grep -o), one match per line — the way to harvest a value such as [$][0-9.]+ from the surrounding markup, and to count OCCURRENCES (`| wc -l`) where -c counts matching lines" },
                OptionDef { name: "extended-regexp", short: Some("E"), is_bool: true, description: "Extended regex (ERE) — already the default. Accepted for compatibility with grep -E." },
                OptionDef { name: "selector <css>", short: None, is_bool: false, description: "CSS selector to scope the search to (querySelector semantics: first match only). Use --selector-all to search across all matching elements. Searches the captured (annotated) HTML, so patterns can match the injected vi boxes and head links." },
                OptionDef { name: "selector-all <css>", short: None, is_bool: false, description: "CSS selector to scope the search to all matching elements (querySelectorAll semantics). Each element's inner HTML is searched independently, and results are annotated with the element index." },
                OptionDef { name: "page <n>", short: None, is_bool: false, description: "Page number (1-based, default: 1)" },
                OptionDef { name: "page-size <n>", short: None, is_bool: false, description: "Lines per page (default: 2000)" },
                OptionDef { name: "all", short: None, is_bool: true, description: "Show all output, disabling pagination" },
                OptionDef { name: "raw-html", short: None, is_bool: true, description: "Also search the <script> and <style> CONTENT of the captured HTML. By default script/style tags are stripped to avoid false positives from JavaScript code. This widens what is searched — it does not switch to the site's View-Source." },
                OptionDef { name: "expires <dur>", short: Some("expires"), is_bool: false, description: "Max age of the stored snapshot a read may serve (e.g. 0s, 30s, 10m, 2h, 1d): 0s (default) searches the live page, a positive value searches the stored snapshot while it is younger than the window, without touching the tab" },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "html_snapshot_export".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                for (k, v) in args {
                    if k != "_" {
                        p[k] = v.clone();
                    }
                }
                p
            },
        },
        // ---- Skill Management ----
        CommandDef {
            name: "skill-list",
            description: "List all installed skills",
            category: Category::Skill,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| "skill_list".to_string(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "skill-info",
            description: "Show detailed information about a skill",
            category: Category::Skill,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef { name: "id", description: "Skill identifier", optional: false }],
            options: &[],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| "skill_info".to_string(),
            tool_params_fn: |args| {
                let id = get_str(args, "id").unwrap_or_default();
                json!({ "id": id })
            },
        },
        CommandDef {
            name: "skill-install",
            description: "Install a skill from a directory containing SKILL.md",
            category: Category::Skill,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef { name: "path", description: "Path to skill directory", optional: false }],
            options: &[
                OptionDef {
                    name: "overwrite",
                    description: "Overwrite existing skill with the same ID",
                    is_bool: true,
                    short: None,
                },
            ],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| "skill_install".to_string(),
            tool_params_fn: |args| {
                let path = get_str(args, "path").unwrap_or_default();
                let mut p = json!({ "path": path });
                if let Some(ow) = get_bool(args, "overwrite") {
                    p["overwrite"] = json!(ow.to_string());
                }
                p
            },
        },
        CommandDef {
            name: "skill-uninstall",
            description: "Uninstall a skill by ID",
            category: Category::Skill,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef { name: "id", description: "Skill identifier", optional: false }],
            options: &[],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| "skill_uninstall".to_string(),
            tool_params_fn: |args| {
                let id = get_str(args, "id").unwrap_or_default();
                json!({ "id": id })
            },
        },
        CommandDef {
            name: "skill-reload",
            description: "Reload a skill from its source directory",
            category: Category::Skill,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef { name: "id", description: "Skill identifier", optional: false }],
            options: &[],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| "skill_reload".to_string(),
            tool_params_fn: |args| {
                let id = get_str(args, "id").unwrap_or_default();
                json!({ "id": id })
            },
        },
        // ---- Plugins ----
        CommandDef {
            name: "plugin-list",
            description: "List all installed Browser4 plugins in the server's plugins directory. This lists plugin JARs, not the tools they expose — run `tool list` (or GET /mcp/tools) for the callable MCP tool names.",
            category: Category::Plugins,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "plugin-info",
            description: "Show details for a single installed plugin. Accepts the manifest name, the JAR file name, or the plugin's short name (e.g. 'captcha' for browser4-captcha-<version>.jar); an unknown name reports the installed plugins instead of a bare 404.",
            category: Category::Plugins,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "name", description: "Plugin name (manifest name, JAR file name, or short name such as 'captcha')", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                json!({ "name": get_str(args, "name").unwrap_or_default() })
            },
        },
        CommandDef {
            name: "plugin-install",
            description: "Install a Browser4 plugin from a local JAR file (requires server restart to activate). Pass exactly one JAR; a shell wildcard that expands to several files is rejected with the candidate list, and a literal wildcard is expanded by the CLI.",
            category: Category::Plugins,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "file", description: "Path to the plugin JAR file (exactly one, e.g. browser4-plugins/browser4-captcha/target/browser4-captcha-4.14.1-SNAPSHOT.jar); wildcards are supported", optional: false },
            ],
            options: &[
                OptionDef { name: "replace", description: "Overwrite an existing plugin with the same name", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut p = json!({ "file": get_str(args, "file").unwrap_or_default() });
                if let Some(r) = get_bool(args, "replace") { p["replace"] = json!(r); }
                p
            },
        },
        CommandDef {
            name: "plugin-remove",
            description: "Remove a Browser4 plugin by name (beans remain in context until next restart)",
            category: Category::Plugins,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "name", description: "Plugin name (manifest name or JAR file name)", optional: false },
            ],
            options: &[
                OptionDef { name: "yes", description: "Skip confirmation prompt", is_bool: true, short: Some("y") },
            ],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let mut p = json!({ "name": get_str(args, "name").unwrap_or_default() });
                if let Some(y) = get_bool(args, "yes") { p["yes"] = json!(y); }
                p
            },
        },
        CommandDef {
            name: "htmlsnapshot-inspect",
            description: "Inspect: analyze a FRESH snapshot of the active tab's page and discover CSS selectors for recurring patterns (product cards, prices, titles). The live tab is captured first, so the inspection is the page as it is right now.",
            category: Category::Snapshot,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "selector", description: "CSS selector to scope inspection (default: :root; use e.g. .product-card for recurring pattern detection). Prefix with @ to read from file (e.g. @selector.txt). Use --stdin to pipe or --selector-base64 for encoded selectors.", optional: true },
            ],
            options: &[
                OptionDef { name: "max <n>", description: "Max matching elements to analyze (default: 20)", is_bool: false, short: None },
                OptionDef { name: "depth <n>", description: "Max descendant depth for selector suggestions (default: 5). If the DOM under the selector is shallower than --depth, the actual DOM depth is used and output is identical for higher depth values.", is_bool: false, short: None },
                OptionDef { name: "stdin", description: "Read the CSS selector from stdin instead of an inline argument (avoids shell quoting issues on Windows)", is_bool: true, short: None },
                OptionDef { name: "selector-base64 <base64>", description: "Base64-encoded CSS selector (avoids shell quoting issues on Windows)", is_bool: false, short: None },
                OptionDef { name: "expires <dur>", short: Some("expires"), is_bool: false, description: "Max age of the stored snapshot a read may serve (e.g. 0s, 30s, 10m, 2h, 1d): 0s (default) inspects the live page, a positive value inspects the stored snapshot while it is younger than the window, without touching the tab" },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "html_snapshot_inspect".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(s) = get_opt_str(args, "selector") { p["selector"] = json!(s); }
                if let Some(m) = get_opt_str(args, "max") {
                    if let Ok(n) = m.parse::<i32>() { p["max"] = json!(n); }
                }
                if let Some(d) = get_opt_str(args, "depth") {
                    if let Ok(n) = d.parse::<i32>() { p["depth"] = json!(n); }
                }
                // Pass through CLI-side flags for selector resolution in main.rs dispatch
                if get_bool(args, "stdin").unwrap_or(false) { p["stdin"] = json!(true); }
                if let Some(v) = get_opt_str(args, "selector-base64") { p["selectorBase64"] = json!(v); }
                if let Some(v) = get_opt_str(args, "expires") { p["expires"] = json!(v); }
                p
            },
        },
        CommandDef {
            name: "htmlsnapshot-readability",
            description: "Readability: extract the main article content (title, byline, site name, excerpt, cleaned HTML, plain text) with a Readability-style heuristic (deterministic, no LLM). Without a URL it reads a FRESH snapshot of the active page (the live tab is captured first); with a URL it reads THAT url's own stored page (or loads it read-only on the shared scrape session — your tab is never navigated), because a url the tab does not show cannot be captured — the tab's document is never filed under it.",
            category: Category::Snapshot,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "url", description: "URL to extract from. Defaults to the active page, which is captured fresh before the read (a url the tab does not show reads that url's own stored copy instead)", optional: true },
            ],
            options: &[
                OptionDef { name: "text-only", short: None, is_bool: true, description: "Print only the extracted plain text, without the metadata header" },
                OptionDef { name: "page", short: None, is_bool: false, description: "Page number (1-based, default: 1)" },
                OptionDef { name: "page-size", short: None, is_bool: false, description: "Lines per page (default: 2000)" },
                OptionDef { name: "all", short: None, is_bool: true, description: "Show all output, disabling pagination" },
                OptionDef { name: "expires <dur>", short: Some("expires"), is_bool: false, description: "Max age of the stored snapshot a read may serve (e.g. 0s, 30s, 10m, 2h, 1d): 0s (default) reads the live page, a positive value reads the stored snapshot while it is younger than the window, without touching the tab" },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "html_snapshot_readability".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(url) = get_opt_str(args, "url") { p["url"] = json!(url); }
                if let Some(v) = get_opt_str(args, "expires") { p["expires"] = json!(v); }
                p
            },
        },
        CommandDef {
            name: "generate-locator",
            description: "Generate the best CSS selector (id, class, or nth-of-type path) for a snapshot ref or CSS selector",
            category: Category::Core,
            hidden: false,
            batch_supported: false,
            args: &[ArgDef { name: "ref", description: "Element reference (e5, backend:15) or CSS selector", optional: false }],
            options: &[],
            e2e_coverage: E2eCoverage::Excluded,
            tool_name_fn: |_| "browser_generate_locator".to_string(),
            tool_params_fn: |args| {
                let r = get_str(args, "ref").unwrap_or_default();
                json!({ "ref": r })
            },
        },
        // ---- Experience ----
        CommandDef {
            name: "experience-save",
            description: "Save a task execution trace to the progressive experience memory. Records the steps taken, selectors used, and outcome so future tasks on the same domain can replay them. Optionally pass --facts @file.json (or inline JSON) to merge retrospective knowledge (selectors, interaction_hints, known_blockers, anti_patterns) into the domain's facts entry.",
            category: Category::Agent,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "url", description: "The URL the task operated on", optional: false },
                ArgDef { name: "trace", description: "JSON-encoded execution trace (steps, selectors, extraction results)", optional: false },
            ],
            options: &[
                OptionDef { name: "outcome", description: "Task outcome: success (default) or failure", is_bool: false, short: None },
                OptionDef { name: "intent", description: "Free-text description of what the task was trying to do", is_bool: false, short: None },
                OptionDef { name: "task-type", description: "Canonical task type (e.g. extract_product_detail, search, navigate, publish_post)", is_bool: false, short: None },
                OptionDef { name: "facts", description: "Retrospective knowledge patch: inline JSON or @file.json with selectors/interaction_hints/known_blockers/anti_patterns (merged into the domain facts entry; refused when VERIFIED)", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "experience_save".to_string(),
            tool_params_fn: |args| {
                let trace_str = get_str(args, "trace").unwrap_or_default();
                let mut params = json!({ "url": get_str(args, "url").unwrap_or_default(), "trace": trace_str });
                if let Some(outcome) = get_opt_str(args, "outcome") { params["outcome"] = json!(outcome); }
                if let Some(intent) = get_opt_str(args, "intent") { params["intent"] = json!(intent); }
                if let Some(task_type) = get_opt_str(args, "task-type") { params["task_type"] = json!(task_type); }
                if let Some(facts) = get_opt_str(args, "facts") { params["facts"] = json!(facts); }
                params
            },
        },
        CommandDef {
            name: "experience-query",
            description: "Query the progressive experience memory for stored knowledge about a domain. Returns selectors, blockers, interaction hints, and confidence tier. Called automatically before every agent task.",
            category: Category::Agent,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "url", description: "The target URL to query knowledge for", optional: false },
            ],
            options: &[
                OptionDef { name: "intent", description: "Free-text intent description for classification", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "experience_query".to_string(),
            tool_params_fn: |args| {
                let mut params = json!({ "url": get_str(args, "url").unwrap_or_default() });
                if let Some(intent) = get_opt_str(args, "intent") { params["intent"] = json!(intent); }
                params
            },
        },
        CommandDef {
            name: "experience-list",
            description: "List stored knowledge entries from the progressive experience memory. Filter by domain or intent to inspect what the system has learned.",
            category: Category::Agent,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "filter", description: "Filter by domain (partial case-insensitive match)", is_bool: false, short: None },
                OptionDef { name: "intent-filter", description: "Filter by intent (partial case-insensitive match)", is_bool: false, short: None },
                OptionDef { name: "page", description: "Page number (default: 1)", is_bool: false, short: None },
                OptionDef { name: "page-size", description: "Results per page (default: 20, max: 100)", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "experience_list".to_string(),
            tool_params_fn: |args| {
                let mut params = json!({});
                if let Some(filter) = get_opt_str(args, "filter") { params["filter"] = json!(filter); }
                if let Some(intent_filter) = get_opt_str(args, "intent-filter") { params["intent_filter"] = json!(intent_filter); }
                if let Some(page) = get_opt_str(args, "page") { params["page"] = json!(page); }
                if let Some(page_size) = get_opt_str(args, "page-size") { params["page_size"] = json!(page_size); }
                params
            },
        },
        CommandDef {
            name: "experience-deep-learn",
            description: "Re-derive the (domain, intent) knowledge entry from the traces and stats already stored, and promote it when the confidence and visit thresholds are met. It opens no page and runs no analysis tools (no htmlsnapshot/inspect, no LLM): selectors enter the knowledge base through 'experience save --facts'. Use --force to bypass the confidence >= 0.90 sampling check.",
            category: Category::Agent,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef { name: "url", description: "The target URL to analyze", optional: false },
                ArgDef { name: "intent", description: "Free-text intent description for classification", optional: false },
            ],
            options: &[
                OptionDef { name: "force", description: "Force deep learning even if confidence is already high", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested,
            tool_name_fn: |_| "experience_deep_learn".to_string(),
            tool_params_fn: |args| {
                let mut params = json!({
                    "url": get_str(args, "url").unwrap_or_default(),
                    "intent": get_str(args, "intent").unwrap_or_default(),
                });
                if let Some(force) = get_bool(args, "force") { params["force"] = json!(force); }
                params
            },
        },
        // ---- Config ----
        CommandDef {
            name: "config",
            description: "List all CLI configuration values",
            category: Category::Config,
            hidden: false,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested, // config command family mock scenario
            tool_name_fn: |_| String::new(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "config-list",
            description: "List all CLI configuration values",
            category: Category::Config,
            hidden: true,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested, // config command family mock scenario
            tool_name_fn: |_| String::new(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "config-get",
            description: "Get a CLI configuration value",
            category: Category::Config,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef {
                    name: "key",
                    optional: false,
                    description: "The config key to get (server, timeout, proxy, session, extension_id) or a server-side key (agent.llm.maxRequestTokens, agent.token.budget.total)",
                },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested, // config command family mock scenario
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let key = args.get("key").and_then(|v| v.as_str()).unwrap_or("");
                json!({ "key": key })
            },
        },
        CommandDef {
            name: "config-set",
            description: "Set a CLI configuration value",
            category: Category::Config,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef {
                    name: "key",
                    optional: false,
                    description: "The config key to set (server, timeout, proxy, session, extension_id) or a server-side key (agent.llm.maxRequestTokens, agent.token.budget.total)",
                },
                ArgDef {
                    name: "value",
                    optional: false,
                    description: "The value to set",
                },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested, // config command family mock scenario
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let key = args.get("key").and_then(|v| v.as_str()).unwrap_or("");
                let value = get_string_value(args, "value").unwrap_or_default();
                json!({ "key": key, "value": value })
            },
        },
        CommandDef {
            name: "config-delete",
            description: "Remove a CLI configuration value, resetting it to default",
            category: Category::Config,
            hidden: false,
            batch_supported: false,
            args: &[
                ArgDef {
                    name: "key",
                    optional: false,
                    description: "The config key to delete (server, timeout, proxy, session, extension_id) or a server-side key (agent.llm.maxRequestTokens, agent.token.budget.total)",
                },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested, // config command family mock scenario
            tool_name_fn: |_| String::new(),
            tool_params_fn: |args| {
                let key = args.get("key").and_then(|v| v.as_str()).unwrap_or("");
                json!({ "key": key })
            },
        },
        // ---- Code (session-independent coding tools) ----
        // The whole `code-*` family stays `hidden`: it is documented by
        // skills/browser4-coding/SKILL.md, not by the browser4-cli skill, so it must not appear
        // in `browser4-cli help` listings or in the browser4-cli skill's command map.
        // `code_family_stays_hidden` locks that in — do not flip `hidden` without updating both.
        CommandDef {
            name: "code-read",
            description: "Read a file's content. Binary files show metadata only.",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "path", description: "Path to the file to read", optional: false },
            ],
            options: &[
                OptionDef { name: "start-line", description: "Start line (1-based, default: 1)", is_bool: false, short: None },
                OptionDef { name: "end-line", description: "End line (1-based, default: last line)", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_read".to_string(),
            tool_params_fn: |args| {
                let path = get_str(args, "path").unwrap_or_default();
                let mut p = json!({ "path": path });
                if let Some(s) = get_opt_str(args, "start-line") {
                    if let Ok(n) = s.parse::<i32>() { p["startLine"] = json!(n); }
                }
                if let Some(e) = get_opt_str(args, "end-line") {
                    if let Ok(n) = e.parse::<i32>() { p["endLine"] = json!(n); }
                }
                p
            },
        },
        CommandDef {
            name: "code-write",
            description: "Write content to a file (creates parent directories, overwrites existing). Use --stdin or --file on Windows to avoid shell quoting issues.",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "path", description: "Path to the file to write", optional: false },
                ArgDef { name: "content", description: "Content to write (use --stdin or --file for multi-line)", optional: true },
            ],
            options: &[
                OptionDef { name: "file", description: "Read content from a file instead of the command line argument", is_bool: false, short: None },
                OptionDef { name: "stdin", description: "Read content from stdin", is_bool: true, short: None },
                OptionDef { name: "base64", description: "Decode the content argument as base64 before writing", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_write".to_string(),
            tool_params_fn: |args| {
                let path = get_str(args, "path").unwrap_or_default();
                let content = get_str(args, "content").unwrap_or_default();
                let mut p = json!({ "path": path, "content": content });
                if let Some(f) = get_opt_str(args, "file") { p["file"] = json!(f); }
                if get_bool(args, "stdin").unwrap_or(false) { p["stdin"] = json!(true); }
                if get_bool(args, "base64").unwrap_or(false) { p["base64"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "code-append",
            description: "Append content to a file (coding_write with mode=append). Use --stdin or --file for multi-line content.",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "path", description: "Path to the file to append to", optional: false },
                ArgDef { name: "content", description: "Content to append", optional: true },
            ],
            options: &[
                OptionDef { name: "file", description: "Read content from a file", is_bool: false, short: None },
                OptionDef { name: "stdin", description: "Read content from stdin", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_write".to_string(),
            tool_params_fn: |args| {
                let path = get_str(args, "path").unwrap_or_default();
                let content = get_str(args, "content").unwrap_or_default();
                let mut p = json!({ "path": path, "content": content, "mode": "append" });
                if let Some(f) = get_opt_str(args, "file") { p["file"] = json!(f); }
                if get_bool(args, "stdin").unwrap_or(false) { p["stdin"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "code-replace",
            description: "Replace text occurrences in a file. Use --stdin for newStr to avoid quoting issues.",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "path", description: "Path to the file", optional: false },
                ArgDef { name: "old", description: "Text to find (old string)", optional: false },
                ArgDef { name: "new", description: "Replacement text (new string)", optional: true },
            ],
            options: &[
                OptionDef { name: "count", description: "Max replacements (-1 = replace all, default: -1)", is_bool: false, short: None },
                OptionDef { name: "stdin", description: "Read newStr from stdin (useful for multi-line replacements)", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_replace".to_string(),
            tool_params_fn: |args| {
                let path = get_str(args, "path").unwrap_or_default();
                let old_str = get_str(args, "old").unwrap_or_default();
                let new_str = get_str(args, "new").unwrap_or_default();
                let mut p = json!({ "path": path, "oldStr": old_str, "newStr": new_str });
                if let Some(c) = get_opt_str(args, "count") {
                    if let Ok(n) = c.parse::<i32>() { p["count"] = json!(n); }
                }
                if get_bool(args, "stdin").unwrap_or(false) { p["stdin"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "code-delete",
            description: "Delete a file or directory",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "path", description: "Path to the file or directory to delete", optional: false },
            ],
            options: &[
                OptionDef { name: "recursive", description: "Delete directories recursively", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_delete".to_string(),
            tool_params_fn: |args| {
                let path = get_str(args, "path").unwrap_or_default();
                let mut p = json!({ "path": path });
                if get_bool(args, "recursive").unwrap_or(false) { p["recursive"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "code-copy",
            description: "Copy a file or directory",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "source", description: "Source path", optional: false },
                ArgDef { name: "dest", description: "Destination path", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_copy".to_string(),
            tool_params_fn: |args| {
                let source = get_str(args, "source").unwrap_or_default();
                let dest = get_str(args, "dest").unwrap_or_default();
                json!({ "source": source, "dest": dest })
            },
        },
        CommandDef {
            name: "code-move",
            description: "Move or rename a file or directory",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "source", description: "Source path", optional: false },
                ArgDef { name: "dest", description: "Destination path", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_move".to_string(),
            tool_params_fn: |args| {
                let source = get_str(args, "source").unwrap_or_default();
                let dest = get_str(args, "dest").unwrap_or_default();
                json!({ "source": source, "dest": dest })
            },
        },
        CommandDef {
            name: "code-list",
            description: "List directory contents",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "path", description: "Directory path (default: workspace root)", optional: true },
            ],
            options: &[
                OptionDef { name: "depth", description: "Max depth (default: 1)", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_listDir".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(path) = get_opt_str(args, "path") { p["path"] = json!(path); }
                if let Some(d) = get_opt_str(args, "depth") {
                    if let Ok(n) = d.parse::<i32>() { p["maxDepth"] = json!(n); }
                }
                p
            },
        },
        CommandDef {
            name: "code-stat",
            description: "Get file or directory metadata",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "path", description: "Path to the file or directory", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_stat".to_string(),
            tool_params_fn: |args| {
                let path = get_str(args, "path").unwrap_or_default();
                json!({ "path": path })
            },
        },
        CommandDef {
            name: "code-glob",
            description: "Find files matching a glob pattern (e.g., 'src/**/*.kt')",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "pattern", description: "Glob pattern", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_glob".to_string(),
            tool_params_fn: |args| {
                let pattern = get_str(args, "pattern").unwrap_or_default();
                json!({ "pattern": pattern })
            },
        },
        CommandDef {
            name: "code-grep",
            description: "Search file contents for a regex pattern (like grep -r)",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "pattern", description: "Regex pattern to search for", optional: false },
                ArgDef { name: "path", description: "Directory to search in (default: workspace root)", optional: true },
            ],
            options: &[
                OptionDef { name: "file-pattern", description: "File name glob (default: *), or a path glob below PATH when it contains a separator (src/**/*.kt)", is_bool: false, short: None },
                OptionDef { name: "ignore-case", description: "Case-insensitive search", is_bool: true, short: None },
                OptionDef { name: "limit", description: "Maximum matches to collect (default 100; the scan stops when it is reached)", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_grep".to_string(),
            tool_params_fn: |args| {
                let pattern = get_str(args, "pattern").unwrap_or_default();
                let mut p = json!({ "pattern": pattern });
                if let Some(path) = get_opt_str(args, "path") { p["path"] = json!(path); }
                if let Some(fp) = get_opt_str(args, "file-pattern") { p["filePattern"] = json!(fp); }
                if get_bool(args, "ignore-case").unwrap_or(false) { p["ignoreCase"] = json!(true); }
                if let Some(lim) = get_opt_str(args, "limit") {
                    if let Ok(n) = lim.parse::<i32>() { p["limit"] = json!(n); }
                }
                p
            },
        },
        CommandDef {
            name: "code-mkdir",
            description: "Create a directory and any missing parents",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "path", description: "Directory path to create", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_mkdir".to_string(),
            tool_params_fn: |args| {
                let path = get_str(args, "path").unwrap_or_default();
                json!({ "path": path })
            },
        },
        CommandDef {
            name: "code-diff",
            description: "Show unified diff between snapshot and current content of a file",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "path", description: "Path to the file", optional: false },
            ],
            options: &[
                OptionDef { name: "algorithm", description: "Diff algorithm: 'myers' (default) or 'patience'", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_diff".to_string(),
            tool_params_fn: |args| {
                let path = get_str(args, "path").unwrap_or_default();
                let mut p = json!({ "path": path });
                if let Some(a) = get_opt_str(args, "algorithm") { p["algorithm"] = json!(a); }
                p
            },
        },
        CommandDef {
            name: "code-changes",
            description: "Show summary of all file changes since tracking started",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_changeSummary".to_string(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "code-shell",
            description: "Execute a shell command (git, cargo, mvn, npm, python, node, etc.). Use --stdin for complex commands.",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "command", description: "Shell command to execute", optional: true },
            ],
            options: &[
                OptionDef { name: "timeout", description: "Timeout in seconds (default: 120)", is_bool: false, short: None },
                OptionDef { name: "cwd", description: "Working directory for the command", is_bool: false, short: None },
                OptionDef { name: "stdin", description: "Read command from stdin (for complex multi-line commands)", is_bool: true, short: None },
                OptionDef { name: "script", description: "Inline script source to write to a file and run as a whole. Use instead of the command argument for multi-line or large scripts: no command-line length limit, and Windows no longer runs only the first line. Mutually exclusive with the command argument", is_bool: false, short: None },
                OptionDef { name: "script-file", description: "Read the script source from a local file into --script (recommended on Windows to avoid quoting)", is_bool: false, short: None },
                OptionDef { name: "script-path", description: "Workspace path to write the script to (default: .b4scratch/shell-<id>.<sh|cmd>). The extension selects the interpreter", is_bool: false, short: None },
                OptionDef { name: "interpreter", description: "Interpreter command prefix for --script (e.g. 'python' or 'pwsh -NoProfile -File'); default derives from the file extension", is_bool: false, short: None },
                OptionDef { name: "background", description: "Start the command and return its session id immediately instead of waiting for it (long builds, tests, dev servers). Poll with 'code-shell-output <sessionId> --offset N' / 'code-shell-status', then stop it with 'code-shell-kill' or block on 'code-shell-wait'. The timeout is then the process's maximum lifetime (up to 3600s). Not combinable with --script", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_shell".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                let command = get_str(args, "command").unwrap_or_default();
                // An absent positional must not arrive as `command: ""` next to `script`:
                // the backend treats the two parameters as mutually exclusive.
                if !command.is_empty() {
                    p["command"] = json!(command);
                }
                if let Some(t) = get_opt_str(args, "timeout") {
                    if let Ok(n) = t.parse::<i64>() { p["timeoutSeconds"] = json!(n); }
                }
                if let Some(wd) = get_opt_str(args, "cwd") { p["workingDir"] = json!(wd); }
                if let Some(script) = get_opt_str(args, "script") { p["script"] = json!(script); }
                if let Some(path) = get_opt_str(args, "script-path") { p["scriptPath"] = json!(path); }
                if let Some(interpreter) = get_opt_str(args, "interpreter") { p["interpreter"] = json!(interpreter); }
                if let Some(file) = get_opt_str(args, "script-file") { p["scriptFile"] = json!(file); }
                if get_bool(args, "stdin").unwrap_or(false) { p["stdin"] = json!(true); }
                if get_bool(args, "background").unwrap_or(false) { p["background"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "code-shell-output",
            description: "Read the output of a code shell session. For a background session pass --offset with the nextOffset from the previous read to get only new output",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "sessionId", description: "Session id printed by 'code shell --background'", optional: false },
            ],
            options: &[
                OptionDef { name: "offset", description: "Byte offset to resume from (background sessions only; defaults to 0)", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_shellOutput".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({ "sessionId": get_str(args, "sessionId").unwrap_or_default() });
                if let Some(o) = get_opt_str(args, "offset") {
                    if let Ok(n) = o.parse::<i64>() { p["offset"] = json!(n); }
                }
                p
            },
        },
        CommandDef {
            name: "code-shell-status",
            description: "Show the state of a code shell session (state, exit code, pid, duration, stream sizes) without reading its output",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "sessionId", description: "Session id printed by 'code shell'", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_shellStatus".to_string(),
            tool_params_fn: |args| {
                json!({ "sessionId": get_str(args, "sessionId").unwrap_or_default() })
            },
        },
        CommandDef {
            name: "code-shell-kill",
            description: "Terminate a shell session started with 'code shell --background' (kills the process tree; a finished session is answered, not killed again)",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "sessionId", description: "Session id printed by 'code shell --background'", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_shellKill".to_string(),
            tool_params_fn: |args| {
                json!({ "sessionId": get_str(args, "sessionId").unwrap_or_default() })
            },
        },
        CommandDef {
            name: "code-shell-wait",
            description: "Block until a background shell session finishes (or the timeout elapses) and print its output tail. A timeout does not kill the process",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "sessionId", description: "Session id printed by 'code shell --background'", optional: false },
            ],
            options: &[
                OptionDef { name: "timeout", description: "Maximum seconds to wait (default: 120)", is_bool: false, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_shellWait".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({ "sessionId": get_str(args, "sessionId").unwrap_or_default() });
                if let Some(t) = get_opt_str(args, "timeout") {
                    if let Ok(n) = t.parse::<i64>() { p["timeoutSeconds"] = json!(n); }
                }
                p
            },
        },
        CommandDef {
            name: "code-scaffold",
            description: "Generate a scaffold template for a Browser4 plugin, skill, JS script, or shell script. type: 'plugin' | 'skill' | 'js' | 'script'. Use --dir to materialize the files into a directory (plugin type).",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "type", description: "Scaffold type: 'plugin' | 'skill' | 'js' | 'script'", optional: false },
            ],
            options: &[
                OptionDef { name: "dir", description: "Materialize the scaffold into this directory (plugin type only; e.g. browser4-plugins/browser4-myplugin)", is_bool: false, short: None },
                OptionDef { name: "name", description: "Plugin name (for plugin), skill name (for skill), or script name (for js/script)", is_bool: false, short: None },
                OptionDef { name: "domain", description: "Tool domain (for plugin)", is_bool: false, short: None },
                OptionDef { name: "package", description: "Base package (for plugin)", is_bool: false, short: None },
                OptionDef { name: "method", description: "Tool method name (for plugin)", is_bool: false, short: None },
                OptionDef { name: "desc", description: "Tool description (for plugin) or skill description", is_bool: false, short: None },
                OptionDef { name: "triggers", description: "Comma-separated triggers (for skill)", is_bool: false, short: None },
                OptionDef { name: "tools", description: "Comma-separated tools (for skill)", is_bool: false, short: None },
                OptionDef { name: "purpose", description: "JS script purpose: 'extract' | 'inject' | 'interact'", is_bool: false, short: None },
                OptionDef { name: "script-type", description: "Script type: 'build' | 'deploy' | 'run'", is_bool: false, short: None },
                OptionDef { name: "shell", description: "Shell type for scripts: 'ps1' | 'bash'", is_bool: false, short: None },
                OptionDef { name: "verify", description: "Run validation after scaffolding (with --dir)", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |args| {
                if get_opt_str(args, "dir").is_some() {
                    "coding_scaffoldToDir".to_string()
                } else {
                    "coding_scaffold".to_string()
                }
            },
            tool_params_fn: |args| {
                let scaffold_type = get_str(args, "type").unwrap_or_default();
                let mut p = json!({ "type": scaffold_type });
                if let Some(v) = get_opt_str(args, "dir") { p["dir"] = json!(v); }
                if let Some(v) = get_opt_str(args, "name") { p["name"] = json!(v); }
                if let Some(v) = get_opt_str(args, "domain") { p["domain"] = json!(v); }
                if let Some(v) = get_opt_str(args, "package") { p["basePackage"] = json!(v); }
                if let Some(v) = get_opt_str(args, "method") { p["toolMethod"] = json!(v); }
                if let Some(v) = get_opt_str(args, "desc") { p["toolDescription"] = json!(v); }
                if let Some(v) = get_opt_str(args, "triggers") { p["triggers"] = json!(v); }
                if let Some(v) = get_opt_str(args, "tools") { p["tools"] = json!(v); }
                if let Some(v) = get_opt_str(args, "purpose") { p["purpose"] = json!(v); }
                if let Some(v) = get_opt_str(args, "script-type") { p["scriptType"] = json!(v); }
                if let Some(v) = get_opt_str(args, "shell") { p["shell"] = json!(v); }
                if get_bool(args, "verify").unwrap_or(false) { p["verify"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "code-validate",
            description: "Validate a Browser4 plugin, skill, JS file, script, or repo consistency. type: 'plugin' | 'skill' | 'js' | 'script' | 'repo-consistency'.",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "type", description: "Validation type: 'plugin' | 'skill' | 'js' | 'script' | 'repo-consistency'", optional: false },
                ArgDef { name: "path", description: "Path to plugin dir or file (not needed for repo-consistency)", optional: true },
            ],
            options: &[
                OptionDef { name: "json", description: "Return the validation result as machine-readable JSON", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_validate".to_string(),
            tool_params_fn: |args| {
                let vtype = get_str(args, "type").unwrap_or_default();
                let mut p = json!({ "type": vtype });
                if let Some(path) = get_opt_str(args, "path") { p["path"] = json!(path); }
                if get_bool(args, "json").unwrap_or(false) { p["json"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "code-mvn",
            description: "Build a Browser4 Maven module and return structured Kotlin/Java compiler diagnostics.",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "module", description: "Maven module path (e.g. 'browser4-rest' or 'browser4-plugins/browser4-seo')", optional: false },
            ],
            options: &[
                OptionDef { name: "goals", description: "Maven goals (default: 'compile')", is_bool: false, short: None },
                OptionDef { name: "skip-tests", description: "Skip tests (default: true)", is_bool: true, short: None },
                OptionDef { name: "timeout", description: "Timeout in seconds (default: 300)", is_bool: false, short: None },
                OptionDef { name: "json", description: "Return the build result as machine-readable JSON", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_mvnBuild".to_string(),
            tool_params_fn: |args| {
                let module = get_str(args, "module").unwrap_or_default();
                let mut p = json!({ "module": module });
                if let Some(g) = get_opt_str(args, "goals") { p["goals"] = json!(g); }
                if get_bool(args, "skip-tests").unwrap_or(true) { p["skipTests"] = json!(true); }
                if let Some(t) = get_opt_str(args, "timeout") {
                    if let Ok(n) = t.parse::<i64>() { p["timeoutSeconds"] = json!(n); }
                }
                if get_bool(args, "json").unwrap_or(false) { p["json"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "code-run",
            description: "Run code in a sandboxed subprocess. Languages: kotlin, js, ts, python, bash.",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "language", description: "Language: 'kotlin' | 'js' | 'ts' | 'python' | 'bash'", optional: false },
                ArgDef { name: "code", description: "Code to execute (use --stdin for multi-line)", optional: true },
            ],
            options: &[
                OptionDef { name: "timeout", description: "Timeout in seconds (default: 30)", is_bool: false, short: None },
                OptionDef { name: "stdin", description: "Read code from stdin", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_runCode".to_string(),
            tool_params_fn: |args| {
                let language = get_str(args, "language").unwrap_or_default();
                let code = get_str(args, "code").unwrap_or_default();
                let mut p = json!({ "language": language, "code": code });
                if let Some(t) = get_opt_str(args, "timeout") {
                    if let Ok(n) = t.parse::<i64>() { p["timeoutSeconds"] = json!(n); }
                }
                if get_bool(args, "stdin").unwrap_or(false) { p["stdin"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "code-devtask",
            description: "High-level development task entry point for Browser4 self-development.",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "task", description: "Development task description", optional: false },
            ],
            options: &[
                OptionDef { name: "verify", description: "Run validation after task", is_bool: true, short: None },
                OptionDef { name: "run-tests", description: "Run tests after task", is_bool: true, short: None },
                OptionDef { name: "execute", description: "Execute the generated dev-task plan steps (writes files and runs builds/tests)", is_bool: true, short: None },
                OptionDef { name: "json", description: "Return the verification verdict as machine-readable JSON", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_devTask".to_string(),
            tool_params_fn: |args| {
                let task = get_str(args, "task").unwrap_or_default();
                let mut p = json!({ "task": task });
                if get_bool(args, "verify").unwrap_or(false) { p["verify"] = json!(true); }
                if get_bool(args, "run-tests").unwrap_or(false) { p["runTests"] = json!(true); }
                if get_bool(args, "execute").unwrap_or(false) { p["execute"] = json!(true); }
                if get_bool(args, "json").unwrap_or(false) { p["json"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "code-resume",
            description: "Resume a crashed or failed `code devtask --execute` run from its checkpoint \
                          (completed steps are skipped). The checkpoint id is printed by every execute run.",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "task_id", description: "Checkpoint id printed by the interrupted run (e.g. dt-20261021190300123)", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Excluded, // needs a real workspace + backend
            tool_name_fn: |_| "coding_resumeDevTask".to_string(),
            tool_params_fn: |args| {
                let task_id = get_str(args, "task_id").unwrap_or_default();
                json!({ "taskId": task_id })
            },
        },
        CommandDef {
            name: "code-verify",
            description: "Run the deterministic verification gate for a dev task and return a structured verdict \
                          (compile / test / repo-consistency / trapCheck). Exits non-zero when the verdict fails.",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[],
            options: &[
                OptionDef { name: "module", description: "Maven module (or 'browser4-cli' for the Rust crate)", is_bool: false, short: None },
                OptionDef { name: "checks", description: "Comma-separated subset: compile,test,repo-consistency,trapCheck", is_bool: false, short: None },
                OptionDef { name: "run-tests", description: "Also run the module's test suite", is_bool: true, short: None },
                OptionDef { name: "test", description: "Test-class filter (-Dtest=...)", is_bool: false, short: None },
                OptionDef { name: "file", description: "Browser-driver file to trap-check (repeatable, comma-separated)", is_bool: false, short: None },
                OptionDef { name: "timeout", description: "Per-check timeout in seconds (default: 300)", is_bool: false, short: None },
                OptionDef { name: "json", description: "Print the verdict as pure JSON", is_bool: true, short: None },
            ],
            e2e_coverage: E2eCoverage::Excluded, // needs a real backend (compile/test)
            tool_name_fn: |_| "coding_verify".to_string(),
            tool_params_fn: |args| {
                let mut p = json!({});
                if let Some(module) = get_opt_str(args, "module") { p["module"] = json!(module); }
                if let Some(checks) = get_opt_str(args, "checks") { p["checks"] = json!(checks); }
                if get_bool(args, "run-tests").unwrap_or(false) { p["runTests"] = json!(true); }
                if let Some(test) = get_opt_str(args, "test") { p["testClasses"] = json!(test); }
                if let Some(file) = get_opt_str(args, "file") { p["files"] = json!(file); }
                if let Some(t) = get_opt_str(args, "timeout") {
                    if let Ok(n) = t.parse::<i64>() { p["timeoutSeconds"] = json!(n); }
                }
                if get_bool(args, "json").unwrap_or(false) { p["json"] = json!(true); }
                p
            },
        },
        CommandDef {
            name: "code-impact",
            description: "Analyze the impact of changing a file in the Browser4 repo: owning module, dependents, and suggested test commands.",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "path", description: "Path to the file to analyze", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_impact".to_string(),
            tool_params_fn: |args| {
                let path = get_str(args, "path").unwrap_or_default();
                json!({ "path": path })
            },
        },
        CommandDef {
            name: "code-workspace",
            description: "Get the workspace root directory path",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[],
            options: &[],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_workspaceRoot".to_string(),
            tool_params_fn: |_| json!({}),
        },
        CommandDef {
            name: "code-javap",
            description: "Inspect a class on the backend classpath: superclass chain and public method signatures (reflection-based; for external library APIs like ImmutableConfig)",
            category: Category::Code,
            hidden: true,
            batch_supported: false,
            args: &[
                ArgDef { name: "class", description: "Fully-qualified class name (e.g. ai.platon.pulsar.common.config.ImmutableConfig)", optional: false },
            ],
            options: &[],
            e2e_coverage: E2eCoverage::Tested, // coding tool family mock scenario
            tool_name_fn: |_| "coding_classInfo".to_string(),
            tool_params_fn: |args| {
                let class_name = get_str(args, "class").unwrap_or_default();
                json!({ "class": class_name })
            },
        },
    ]
}

/// Build a lookup map from command name to command definition.
pub fn commands_map() -> HashMap<String, CommandDef> {
    all_commands()
        .into_iter()
        .map(|cmd| (cmd.name.to_string(), cmd))
        .collect()
}

// ---------------------------------------------------------------------------
// Deprecated commands
// ---------------------------------------------------------------------------

/// Commands kept for compatibility that are no longer advertised anywhere.
///
/// A deprecated command still runs (its behaviour and its tests are unchanged), but every
/// discovery surface filters it out: the `browser4-cli --help` category listing, the
/// `--help-json` command map, the quick reference and the per-command reference-doc
/// pointer. Invoking one prints [`deprecation_notice`] on stderr, and its own
/// `--help <command>` page carries a `DEPRECATED` banner.
///
/// `batch` is the first entry: a multi-command sequence is better expressed as a script
/// (or as the standalone commands themselves) — a model that can write a script does not
/// need a second command-line dialect with its own allowlist, `--json` stdin channel and
/// exit-code contract. Everything `batch` supported keeps working until it is removed.
pub const DEPRECATED_COMMANDS: &[&str] = &["batch"];

/// True when [name] is kept for compatibility but no longer advertised.
pub fn is_deprecated(name: &str) -> bool {
    DEPRECATED_COMMANDS.contains(&name)
}

/// What to tell a user who invokes the deprecated [name], or `None` when it is current.
///
/// One line, with the replacement: the point of the notice is that the caller can act on
/// it without another round (`browser4-cli batch --help` used to be the only way to learn
/// what to write instead).
pub fn deprecation_notice(name: &str) -> Option<&'static str> {
    match name {
        "batch" => Some(
            "'batch' is deprecated and will be removed in a future release — write a script \
             (or run the commands one by one) instead",
        ),
        _ => None,
    }
}

/// The commands that define an option, as `(command, long option key)` pairs in
/// registry order.
///
/// Used to tell a misplaced subcommand option apart from a mistyped command:
/// `browser4-cli --headed open <url>` puts an option of `open` where the command
/// belongs, and the useful answer is "`--headed` is an option of `open`", not
/// "there is no command called `--headed`".  `option` may be written with or
/// without leading dashes, and may be a short alias (`-o` resolves to the long
/// key it belongs to).
///
/// The result is deterministic (registry order, not map order) so the message it
/// feeds is stable and testable.
pub fn commands_defining_option(option: &str) -> Vec<(&'static str, &'static str)> {
    let key = option.trim().trim_start_matches('-');
    if key.is_empty() {
        return Vec::new();
    }

    all_commands()
        .into_iter()
        .filter_map(|cmd| {
            cmd.options
                .iter()
                .find_map(|def| {
                    if def.key() == key || def.short == Some(key) {
                        Some((cmd.name, def.key()))
                    } else {
                        None
                    }
                })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_all_commands_unique_names() {
        let cmds = all_commands();
        let mut names = std::collections::HashSet::new();
        for cmd in &cmds {
            assert!(
                names.insert(cmd.name),
                "Duplicate command name: {}",
                cmd.name
            );
        }
    }

    #[test]
    fn discover_forwards_host_privacy_and_refresh_flags() {
        let cmd = commands_map()
            .remove("discover")
            .expect("discover command must be registered");
        let args = HashMap::from([
            ("no-recommend".to_string(), json!(true)),
            ("refresh".to_string(), json!(true)),
            ("no-urls".to_string(), json!(true)),
            ("for-host".to_string(), json!("www.zhipin.com")),
        ]);
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["no_recommend"], json!(true));
        assert_eq!(params["refresh"], json!(true));
        assert_eq!(params["no_urls"], json!(true));
        assert_eq!(params["for_host"], json!("www.zhipin.com"));
        assert_eq!(params["for_hosts"], json!(["www.zhipin.com"]));
        // Absent flags stay absent, so `discover` keeps scanning and printing URLs.
        assert_eq!((cmd.tool_params_fn)(&HashMap::new()), json!({}));

        // `--for-host` repeats: a task that posts to two sites must keep both.
        let repeated = HashMap::from([(
            "for-host".to_string(),
            json!(["weibo.com", "x.com"]),
        )]);
        let params = (cmd.tool_params_fn)(&repeated);
        assert_eq!(params["for_hosts"], json!(["weibo.com", "x.com"]));
        assert_eq!(params["for_host"], json!("weibo.com"));
    }

    #[test]
    fn agent_run_forwards_the_task_level_login_requirement() {
        let cmd = commands_map()
            .remove("agent-run")
            .expect("agent-run command must be registered");
        let args = HashMap::from([
            ("task".to_string(), json!("open the account page")),
            ("require-login".to_string(), json!("https://x.com/home")),
            ("strict-login".to_string(), json!(true)),
        ]);
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["requireLogin"], json!("https://x.com/home"));
        assert_eq!(params["strictLogin"], json!(true));
    }

    #[test]
    fn session_info_maps_to_browser_session_info() {
        let cmd = commands_map()
            .remove("session-info")
            .expect("session-info command must be registered");
        assert_eq!((cmd.tool_name_fn)(&HashMap::new()), "browser_session_info");
        assert_eq!((cmd.tool_params_fn)(&HashMap::new()), json!({}));
    }

    #[test]
    fn agent_channels_maps_to_browser_channel_stats() {
        let cmd = commands_map()
            .remove("agent-channels")
            .expect("agent-channels command must be registered");
        assert_eq!((cmd.tool_name_fn)(&HashMap::new()), "browser_channel_stats");
        assert_eq!((cmd.tool_params_fn)(&HashMap::new()), json!({}));
    }

    #[test]
    fn auth_check_maps_to_the_dispatcher_alias() {        let cmd = commands_map()
            .remove("auth-check")
            .expect("auth-check command must be registered");
        let args = HashMap::from([
            ("url".to_string(), json!("https://example.com/home")),
            ("level".to_string(), json!("l2")),
            ("probe-url".to_string(), json!("/api/me")),
            ("full".to_string(), json!(true)),
            ("refresh".to_string(), json!(true)),
        ]);
        assert_eq!((cmd.tool_name_fn)(&args), "browser_auth_check");
        assert_eq!(
            (cmd.tool_params_fn)(&args),
            json!({
                "url": "https://example.com/home",
                "level": "l2",
                "probe_url": "/api/me",
                "full": true,
                "refresh": true
            })
        );
    }

    #[test]
    fn code_family_stays_hidden() {
        // The `code-*` commands belong to skills/browser4-coding/SKILL.md. They stay out of
        // `browser4-cli help` listings and out of the browser4-cli skill's command map.
        for cmd in all_commands() {
            if cmd.name.starts_with("code-") {
                assert!(
                    cmd.hidden,
                    "code command '{}' must stay hidden (owned by skills/browser4-coding)",
                    cmd.name
                );
            }
        }
    }

    #[test]
    fn disconnect_is_a_registered_alias_of_close() {
        // The dispatcher accepts `"close" | "disconnect"` (and attach.md
        // documents the spelling in several places), so the registry must know
        // the name too — otherwise the lookup fails first with
        // "Unknown command: 'disconnect'" (114038#2).
        let map = commands_map();
        let close = map.get("close").expect("close is registered");
        let disconnect = map.get("disconnect").expect("disconnect alias is registered");

        assert!(disconnect.hidden, "the alias stays out of `help` listings");
        assert_eq!(disconnect.category, close.category);
        let no_args: HashMap<String, Value> = HashMap::new();
        assert_eq!(
            (disconnect.tool_name_fn)(&no_args),
            (close.tool_name_fn)(&no_args)
        );
    }

    #[test]
    fn test_code_scaffold_prints_template_without_dir() {
        let map = commands_map();
        let cmd = map.get("code-scaffold").unwrap();
        let mut args = HashMap::new();
        args.insert("type".to_string(), json!("plugin"));
        args.insert("name".to_string(), json!("browser4-demo"));
        args.insert("domain".to_string(), json!("demo"));

        // Without --dir the scaffold is printed to stdout (coding_scaffold).
        assert_eq!((cmd.tool_name_fn)(&args), "coding_scaffold");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["type"], "plugin");
        assert_eq!(params["name"], "browser4-demo");
        assert_eq!(params["domain"], "demo");
        assert!(params.get("dir").is_none());
    }

    #[test]
    fn test_code_scaffold_materializes_to_dir_with_verify() {
        let map = commands_map();
        let cmd = map.get("code-scaffold").unwrap();
        let mut args = HashMap::new();
        args.insert("type".to_string(), json!("plugin"));
        args.insert("name".to_string(), json!("browser4-demo"));
        args.insert("dir".to_string(), json!("browser4-plugins/browser4-demo"));
        args.insert("package".to_string(), json!("ai.platon.pulsar.demo"));
        args.insert("method".to_string(), json!("doAction"));
        args.insert("desc".to_string(), json!("Demo plugin"));
        args.insert("verify".to_string(), json!(true));

        // With --dir the CLI materializes files via coding_scaffoldToDir.
        assert_eq!((cmd.tool_name_fn)(&args), "coding_scaffoldToDir");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["type"], "plugin");
        assert_eq!(params["dir"], "browser4-plugins/browser4-demo");
        assert_eq!(params["basePackage"], "ai.platon.pulsar.demo");
        assert_eq!(params["toolMethod"], "doAction");
        assert_eq!(params["toolDescription"], "Demo plugin");
        assert_eq!(params["verify"], true);
    }

    #[test]
    fn test_code_scaffold_skill_uses_scaffold_tool() {
        let map = commands_map();
        let cmd = map.get("code-scaffold").unwrap();
        let mut args = HashMap::new();
        args.insert("type".to_string(), json!("skill"));
        args.insert("name".to_string(), json!("my-skill"));
        args.insert("triggers".to_string(), json!("hello,world"));

        assert_eq!((cmd.tool_name_fn)(&args), "coding_scaffold");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["type"], "skill");
        assert_eq!(params["triggers"], "hello,world");
    }

    #[test]
    fn test_code_devtask_maps_execute_flag() {
        let map = commands_map();
        let cmd = map.get("code-devtask").unwrap();
        let mut args = HashMap::new();
        args.insert("task".to_string(), json!("scaffold a plugin"));
        args.insert("execute".to_string(), json!(true));

        assert_eq!((cmd.tool_name_fn)(&args), "coding_devTask");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["task"], "scaffold a plugin");
        assert_eq!(params["execute"], true);
    }

    #[test]
    fn test_commands_map_contains_expected() {
        let map = commands_map();
        for expected in &[
            "open",
            "close",
            "install",
            "uninstall",
            "doctor",
            "batch",
            "chat",
            "chat-result",
            "loop",
            "goto",
            "click",
            "type",
            "fill",
            "state-save",
            "state-load",
            "cookie-list",
            "cookie-get",
            "cookie-set",
            "cookie-delete",
            "cookie-clear",
            "localstorage-list",
            "localstorage-get",
            "localstorage-set",
            "localstorage-delete",
            "localstorage-clear",
            "sessionstorage-list",
            "sessionstorage-get",
            "sessionstorage-set",
            "sessionstorage-delete",
            "sessionstorage-clear",
            "webdb-export",
            "webdb-normalize",
            "snapshot",
            "screenshot",
            "extract",
            "summarize",
            "scroll",
            "wait",
            "agent-run",
            "agent-status",
            "agent-result",
            "swarm-create",
            "swarm-submit",
            "swarm-query",
            "swarm-status",
            "swarm-result",
            "crawl",
            "skill-list",
            "skill-info",
            "skill-install",
            "skill-uninstall",
            "skill-reload",
            "plugin-list",
            "plugin-info",
            "plugin-install",
            "plugin-remove",
            "config",
            "config-list",
            "config-get",
            "config-set",
            "config-delete",
            "experience-save",
            "experience-query",
            "experience-list",
            "experience-deep-learn",
            "focus",
            "is-visible",
            "is-enabled",
            "is-checked",
            "errors",
            "key",
            "keyboard",
            "scrollintoview",
            "pushstate",
            "highlight",
            "vitals",
            "web-vitals",
            "set",
            "window-new",
            "diff-snapshot",
            "dialog-status",
            "profiles-list",
            "profiler-start",
            "profiler-stop",
            "download",
        ] {
            assert!(map.contains_key(*expected), "Missing command: {}", expected);
        }
    }

    #[test]
    fn test_open_tool_name_with_url() {
        let map = commands_map();
        let cmd = map.get("open").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        assert_eq!((cmd.tool_name_fn)(&args), "browser_navigate");
    }

    #[test]
    fn test_open_tool_name_without_url() {
        let map = commands_map();
        let cmd = map.get("open").unwrap();
        let args = HashMap::new();
        assert_eq!((cmd.tool_name_fn)(&args), "browser_snapshot");
    }

    #[test]
    fn test_batch_command_is_help_only() {
        let map = commands_map();
        let cmd = map.get("batch").unwrap();
        let args = HashMap::new();
        assert!((cmd.tool_name_fn)(&args).is_empty());
        assert_eq!((cmd.tool_params_fn)(&args), json!({}));
    }

    #[test]
    fn test_profile_import_tool_name_for_import() {
        let map = commands_map();
        let cmd = map.get("profile-import").unwrap();
        let args = HashMap::new();
        assert_eq!((cmd.tool_name_fn)(&args), "profile_import_import");
    }

    #[test]
    fn test_profile_import_tool_name_for_list_sources() {
        let map = commands_map();
        let cmd = map.get("profile-import").unwrap();
        let mut args = HashMap::new();
        args.insert("list-sources".to_string(), json!(true));
        assert_eq!((cmd.tool_name_fn)(&args), "profile_import_list_sources");
    }

    #[test]
    fn test_profile_import_params_map_to_camel_case() {
        let map = commands_map();
        let cmd = map.get("profile-import").unwrap();
        let mut args = HashMap::new();
        args.insert("source".to_string(), json!("chrome"));
        args.insert("profile".to_string(), json!("Work"));
        args.insert("data".to_string(), json!("bookmarks,cookies"));
        args.insert("into".to_string(), json!("prototype"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["source"], "chrome");
        assert_eq!(params["profile"], "Work");
        assert_eq!(params["data"], "bookmarks,cookies");
        assert_eq!(params["into"], "prototype");
        // CLI-only flags are not forwarded as tool params
        assert!(params.get("json").is_none());
    }

    #[test]
    fn test_profile_import_is_not_batch_supported() {
        let map = commands_map();
        let cmd = map.get("profile-import").unwrap();
        assert!(!cmd.batch_supported);
    }

    #[test]
    fn test_install_params_capture_tag_and_force() {
        let map = commands_map();
        let cmd = map.get("install").unwrap();
        let mut args = HashMap::new();
        args.insert("tag".to_string(), json!("4.9.3"));
        args.insert("force".to_string(), json!(true));

        let params = (cmd.tool_params_fn)(&args);
        assert!(params.get("tag").is_some());
        assert_eq!(params["tag"], "4.9.3");
        assert_eq!(params["force"], true);
        assert!((cmd.tool_name_fn)(&args).is_empty());
    }

    #[test]
    fn test_press_params_use_key_first_order() {
        let map = commands_map();
        let cmd = map.get("press").unwrap();
        let mut args = HashMap::new();
        args.insert("_".to_string(), json!(["press", "Enter", "#search"]));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["key"], "Enter");
        assert_eq!(params["ref"], "#search");
    }

    #[test]
    fn test_press_params_keep_legacy_ref_first_order() {
        let map = commands_map();
        let cmd = map.get("press").unwrap();
        let mut args = HashMap::new();
        args.insert("_".to_string(), json!(["press", "#search", "Enter"]));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["key"], "Enter");
        assert_eq!(params["ref"], "#search");
    }

    #[test]
    fn test_type_params_use_text_first_order() {
        let map = commands_map();
        let cmd = map.get("type").unwrap();
        let mut args = HashMap::new();
        args.insert("_".to_string(), json!(["type", "hello world", "#search"]));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["text"], "hello world");
        assert_eq!(params["ref"], "#search");
    }

    #[test]
    fn test_type_params_keep_legacy_ref_first_order() {
        let map = commands_map();
        let cmd = map.get("type").unwrap();
        let mut args = HashMap::new();
        args.insert("_".to_string(), json!(["type", "#search", "hello world"]));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["text"], "hello world");
        assert_eq!(params["ref"], "#search");
    }

    #[test]
    fn test_focus_params_and_tool_name() {
        let map = commands_map();
        let cmd = map.get("focus").unwrap();
        let mut args = HashMap::new();
        args.insert("selector".to_string(), json!("#search"));
        assert_eq!((cmd.tool_name_fn)(&args), "browser_focus");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["selector"], "#search");
        assert!(cmd.batch_supported);
    }

    #[test]
    fn test_is_commands_tool_names_and_params() {
        let map = commands_map();
        let mut args = HashMap::new();
        args.insert("selector".to_string(), json!("#submit"));

        let cmd = map.get("is-visible").unwrap();
        assert_eq!((cmd.tool_name_fn)(&args), "browser_is_visible");
        assert_eq!((cmd.tool_params_fn)(&args)["selector"], "#submit");

        let cmd = map.get("is-enabled").unwrap();
        assert_eq!((cmd.tool_name_fn)(&args), "browser_is_enabled");
        assert_eq!((cmd.tool_params_fn)(&args)["selector"], "#submit");

        let cmd = map.get("is-checked").unwrap();
        assert_eq!((cmd.tool_name_fn)(&args), "browser_is_checked");
        assert_eq!((cmd.tool_params_fn)(&args)["selector"], "#submit");
    }

    #[test]
    fn test_errors_aliases_console_error_level() {
        let map = commands_map();
        let cmd = map.get("errors").unwrap();
        let args = HashMap::new();
        assert_eq!((cmd.tool_name_fn)(&args), "browser_console_messages");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["level"], "error");
    }

    #[test]
    fn test_key_keyboard_alias_press() {
        let map = commands_map();
        let mut args = HashMap::new();
        args.insert("_".to_string(), json!(["key", "Enter", "#search"]));

        let cmd = map.get("key").unwrap();
        assert_eq!((cmd.tool_name_fn)(&args), "browser_press_key");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["key"], "Enter");
        assert_eq!(params["ref"], "#search");

        let cmd = map.get("keyboard").unwrap();
        assert_eq!((cmd.tool_name_fn)(&args), "browser_press_key");
        assert_eq!((cmd.tool_params_fn)(&args)["key"], "Enter");
    }

    #[test]
    fn test_scrollintoview_and_highlight_use_evaluate() {
        let map = commands_map();
        let mut args = HashMap::new();
        args.insert("selector".to_string(), json!("#results"));

        let cmd = map.get("scrollintoview").unwrap();
        assert_eq!((cmd.tool_name_fn)(&args), "browser_evaluate");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["ref"], "#results");
        assert!(params["expression"].as_str().unwrap().contains("scrollIntoView"));

        let cmd = map.get("highlight").unwrap();
        assert_eq!((cmd.tool_name_fn)(&args), "browser_evaluate");
        let params = (cmd.tool_params_fn)(&args);
        assert!(params["expression"].as_str().unwrap().contains("outline"));
    }

    #[test]
    fn test_pushstate_params_embed_url() {
        let map = commands_map();
        let cmd = map.get("pushstate").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("/products?page=2"));
        assert_eq!((cmd.tool_name_fn)(&args), "browser_evaluate");
        let params = (cmd.tool_params_fn)(&args);
        let expr = params["expression"].as_str().unwrap();
        assert!(expr.contains("history.pushState"));
        assert!(expr.contains("/products?page=2"));
    }

    #[test]
    fn test_vitals_and_web_vitals_await_promise() {
        let map = commands_map();
        let args = HashMap::new();
        for name in ["vitals", "web-vitals"] {
            let cmd = map.get(name).unwrap();
            assert_eq!((cmd.tool_name_fn)(&args), "browser_evaluate");
            let params = (cmd.tool_params_fn)(&args);
            assert_eq!(params["awaitPromise"], true);
            assert!(params["expression"].as_str().unwrap().contains("web-vitals"));
        }
    }

    #[test]
    fn test_set_geo_params_build_cdp_override() {
        let map = commands_map();
        let cmd = map.get("set").unwrap();
        let mut args = HashMap::new();
        args.insert("mode".to_string(), json!("geo"));
        args.insert("lat".to_string(), json!("39.9042"));
        args.insert("lon".to_string(), json!("116.4074"));
        args.insert("accuracy".to_string(), json!("5"));
        assert_eq!((cmd.tool_name_fn)(&args), "execute_cdp_command");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["method"], "Emulation.setGeolocationOverride");
        assert_eq!(params["params"]["latitude"], 39.9042);
        assert_eq!(params["params"]["longitude"], 116.4074);
        assert_eq!(params["params"]["accuracy"], 5.0);
    }

    #[test]
    fn test_set_offline_params() {
        let map = commands_map();
        let cmd = map.get("set").unwrap();
        let mut args = HashMap::new();
        args.insert("mode".to_string(), json!("offline"));
        args.insert("state".to_string(), json!("off"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["method"], "Network.emulateNetworkConditions");
        assert_eq!(params["params"]["offline"], false);
    }

    #[test]
    fn test_set_headers_params() {
        let map = commands_map();
        let cmd = map.get("set").unwrap();
        let mut args = HashMap::new();
        args.insert("mode".to_string(), json!("headers"));
        args.insert("json".to_string(), json!(r#"{"X-Api-Key": "abc"}"#));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["method"], "Network.setExtraHTTPHeaders");
        assert_eq!(params["params"]["headers"]["X-Api-Key"], "abc");
    }

    #[test]
    fn test_set_media_and_device_params() {
        let map = commands_map();
        let cmd = map.get("set").unwrap();

        let mut media = HashMap::new();
        media.insert("mode".to_string(), json!("media"));
        media.insert("color-scheme".to_string(), json!("dark"));
        let params = (cmd.tool_params_fn)(&media);
        assert_eq!(params["method"], "Emulation.setEmulatedMedia");
        assert_eq!(params["params"]["features"][0]["value"], "dark");

        let mut device = HashMap::new();
        device.insert("mode".to_string(), json!("device"));
        device.insert("width".to_string(), json!("390"));
        device.insert("height".to_string(), json!("844"));
        device.insert("dpr".to_string(), json!("3"));
        device.insert("mobile".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&device);
        assert_eq!(params["method"], "Emulation.setDeviceMetricsOverride");
        assert_eq!(params["params"]["width"], 390);
        assert_eq!(params["params"]["deviceScaleFactor"], 3.0);
        assert_eq!(params["params"]["mobile"], true);
    }

    /// A set-mode error must travel as the CLI sentinel, never as a CDP call:
    /// the sentinel payload carries no `method`, so nothing can be applied
    /// while the dispatch layer turns it into a usage error.
    fn set_error(params: &Value) -> &str {
        assert!(
            params.get("method").is_none(),
            "an invalid `set` invocation must not build a CDP call: {params}"
        );
        params
            .get(CLI_ERROR_SENTINEL)
            .and_then(|v| v.as_str())
            .unwrap_or_else(|| panic!("expected a {CLI_ERROR_SENTINEL} payload, got {params}"))
    }

    #[test]
    fn test_set_unknown_mode_lists_the_valid_modes() {
        let map = commands_map();
        let cmd = map.get("set").unwrap();
        let mut args = HashMap::new();
        args.insert("mode".to_string(), json!("bogus"));
        let params = (cmd.tool_params_fn)(&args);
        let message = set_error(&params);
        assert!(
            message.starts_with("Unknown set mode 'bogus'. Valid modes: geo, offline, headers, media, device."),
            "unexpected message: {message}"
        );
        assert!(message.contains("--help set"), "message needs a help pointer: {message}");
        // The old payload leaked a protocol error ("Message must have string
        // 'method' property") that never named the modes.
        assert!(!message.contains("method"));
    }

    #[test]
    fn test_set_unknown_mode_suggests_the_closest_mode() {
        let map = commands_map();
        let cmd = map.get("set").unwrap();
        let mut args = HashMap::new();
        args.insert("mode".to_string(), json!("geoo"));
        let message = set_error(&(cmd.tool_params_fn)(&args)).to_string();
        assert!(message.contains("Did you mean 'geo'?"), "got: {message}");
    }

    #[test]
    fn test_set_headers_rejects_malformed_json_instead_of_clearing_headers() {
        let map = commands_map();
        let cmd = map.get("set").unwrap();
        let mut args = HashMap::new();
        args.insert("mode".to_string(), json!("headers"));
        args.insert("json".to_string(), json!("not-json-at-all"));
        let params = (cmd.tool_params_fn)(&args);
        let message = set_error(&params);
        assert!(message.contains("not valid JSON"), "got: {message}");
        assert!(message.contains("Nothing was changed"), "got: {message}");
        // The destructive reading was `Network.setExtraHTTPHeaders` with `{}` —
        // a full replacement that wiped every configured header.
        assert!(params.get("params").is_none());
    }

    #[test]
    fn test_set_headers_rejects_a_non_object_payload() {
        let map = commands_map();
        let cmd = map.get("set").unwrap();
        let mut args = HashMap::new();
        args.insert("mode".to_string(), json!("headers"));
        args.insert("json".to_string(), json!("[\"X-Api-Key\"]"));
        let message = set_error(&(cmd.tool_params_fn)(&args)).to_string();
        assert!(message.contains("must be a JSON object"), "got: {message}");
    }

    #[test]
    fn test_set_headers_accepts_an_empty_object_to_clear_headers() {
        // Clearing headers stays possible — it just has to be asked for.
        let map = commands_map();
        let cmd = map.get("set").unwrap();
        let mut args = HashMap::new();
        args.insert("mode".to_string(), json!("headers"));
        args.insert("json".to_string(), json!("{}"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["method"], "Network.setExtraHTTPHeaders");
        assert_eq!(params["params"]["headers"], json!({}));
    }

    #[test]
    fn test_set_geo_requires_both_coordinates() {
        let map = commands_map();
        let cmd = map.get("set").unwrap();

        let mut missing_lat = HashMap::new();
        missing_lat.insert("mode".to_string(), json!("geo"));
        missing_lat.insert("lon".to_string(), json!("2.2945"));
        let message = set_error(&(cmd.tool_params_fn)(&missing_lat)).to_string();
        assert!(message.contains("missing --lat"), "got: {message}");
        assert!(message.contains("--lon"), "the pairing must be spelled out: {message}");

        let mut missing_lon = HashMap::new();
        missing_lon.insert("mode".to_string(), json!("geo"));
        missing_lon.insert("lat".to_string(), json!("48.8584"));
        let message = set_error(&(cmd.tool_params_fn)(&missing_lon)).to_string();
        assert!(message.contains("missing --lon"), "got: {message}");

        let mut nonsense = HashMap::new();
        nonsense.insert("mode".to_string(), json!("geo"));
        nonsense.insert("lat".to_string(), json!("north"));
        nonsense.insert("lon".to_string(), json!("2.2945"));
        let message = set_error(&(cmd.tool_params_fn)(&nonsense)).to_string();
        assert!(message.contains("--lat must be a number"), "got: {message}");
    }

    #[test]
    fn test_set_device_requires_both_dimensions() {
        let map = commands_map();
        let cmd = map.get("set").unwrap();

        let mut missing_width = HashMap::new();
        missing_width.insert("mode".to_string(), json!("device"));
        missing_width.insert("height".to_string(), json!("844"));
        let message = set_error(&(cmd.tool_params_fn)(&missing_width)).to_string();
        assert!(message.contains("missing --width"), "got: {message}");

        let mut missing_height = HashMap::new();
        missing_height.insert("mode".to_string(), json!("device"));
        missing_height.insert("width".to_string(), json!("390"));
        let message = set_error(&(cmd.tool_params_fn)(&missing_height)).to_string();
        assert!(message.contains("missing --height"), "got: {message}");
    }

    #[test]
    fn test_set_rejects_an_option_from_another_mode() {
        let map = commands_map();
        let cmd = map.get("set").unwrap();
        let mut args = HashMap::new();
        args.insert("mode".to_string(), json!("geo"));
        args.insert("lat".to_string(), json!("48.8584"));
        args.insert("lon".to_string(), json!("2.2945"));
        args.insert("dpr".to_string(), json!("2"));
        let message = set_error(&(cmd.tool_params_fn)(&args)).to_string();
        assert!(message.contains("--dpr does not apply to `set geo`"), "got: {message}");
        assert!(message.contains("--lat, --lon, --accuracy"), "got: {message}");
    }

    #[test]
    fn test_set_accepts_the_global_json_output_flag_in_every_mode() {
        let map = commands_map();
        let cmd = map.get("set").unwrap();
        let mut args = HashMap::new();
        args.insert("mode".to_string(), json!("media"));
        args.insert("color-scheme".to_string(), json!("dark"));
        args.insert("json".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["method"], "Emulation.setEmulatedMedia");
    }

    #[test]
    fn test_geolocation_grant_payload_shape() {
        // Chrome gates getCurrentPosition on the geolocation permission, so the
        // override alone is invisible to page script.
        let grant = geolocation_grant_params("http://localhost:18080");
        assert_eq!(grant["method"], "Browser.grantPermissions");
        assert_eq!(grant["params"]["permissions"], json!(["geolocation"]));
        assert_eq!(grant["params"]["origin"], "http://localhost:18080");
    }

    #[test]
    fn test_closest_match_suggests_typo_corrections() {
        let modes = ["geo", "offline", "headers", "media", "device"];
        assert_eq!(closest_match("geoo", &modes), Some("geo"));
        assert_eq!(closest_match("offlin", &modes), Some("offline"));
        assert_eq!(closest_match("medi", &modes), Some("media"));
        assert_eq!(closest_match("completely-different", &modes), None);
        assert_eq!(closest_match("", &modes), None);
    }

    #[test]
    fn test_window_new_mirrors_tab_new() {
        let map = commands_map();
        let cmd = map.get("window-new").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        assert_eq!((cmd.tool_name_fn)(&args), "browser_tabs");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["action"], "new");
        assert_eq!(params["url"], "https://example.com");
    }

    #[test]
    fn test_dialog_status_tool_name() {
        let map = commands_map();
        let cmd = map.get("dialog-status").unwrap();
        let args = HashMap::new();
        assert_eq!((cmd.tool_name_fn)(&args), "browser_dialog_status");
        assert!((cmd.tool_params_fn)(&args).as_object().unwrap().is_empty());
    }

    #[test]
    fn test_download_params_build_browser_set_download_behavior() {
        let map = commands_map();
        let cmd = map.get("download").unwrap();
        let mut args = HashMap::new();
        args.insert("dir".to_string(), json!("C:/tmp/dl"));
        assert_eq!((cmd.tool_name_fn)(&args), "execute_cdp_command");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["method"], "Browser.setDownloadBehavior");
        assert_eq!(params["params"]["behavior"], "allow");
        assert_eq!(params["params"]["downloadPath"], "C:/tmp/dl");
    }

    #[test]
    fn test_absolutize_local_dir_keeps_foreign_absolute_forms() {
        // A Windows path stays untouched even when the CLI itself runs on
        // POSIX: `Path::is_absolute()` is host-relative, so a Linux runner used
        // to prepend its own CWD and hand Chrome `<cwd>/C:/tmp/dl`.  This is
        // the nightly Linux regression.
        for dir in [
            "C:/tmp/dl",
            "C:\\tmp\\dl",
            "c:/tmp/dl",
            "Z:\\",
            "C:tmp",
            "/tmp/dl",
            "/tmp/dl/",
            "\\server\\share\\dl",
            "//server/share/dl",
        ] {
            assert_eq!(
                absolutize_local_dir(dir),
                dir,
                "must be kept verbatim: {dir}"
            );
        }
    }

    #[test]
    fn test_absolutize_local_dir_resolves_relative_forms() {
        // A path with no drive qualifier is still resolved against the CWD.
        for dir in ["downloads", "./downloads", "export/out", "..\\out"] {
            let resolved = absolutize_local_dir(dir);
            assert_ne!(resolved, dir, "must be resolved against the CWD: {dir}");
            assert!(
                std::path::Path::new(&resolved).is_absolute(),
                "expected an absolute path for {dir}, got: {resolved}"
            );
        }
    }

    #[test]
    fn test_has_windows_drive_prefix() {
        assert!(has_windows_drive_prefix("C:/tmp"));
        assert!(has_windows_drive_prefix("C:\\tmp"));
        assert!(has_windows_drive_prefix("c:\\"));
        // Drive-qualified but relative: kept verbatim, never resolved here.
        assert!(has_windows_drive_prefix("C:"));
        assert!(has_windows_drive_prefix("C:tmp"));
        assert!(!has_windows_drive_prefix("/tmp"));
        assert!(!has_windows_drive_prefix("downloads"));
        // Two letters plus a colon is not a drive.
        assert!(!has_windows_drive_prefix("CD:/tmp"));
        assert!(!has_windows_drive_prefix("1:/tmp"));
    }

    #[test]
    fn test_local_only_commands_have_empty_tool_name() {
        let map = commands_map();
        let args = HashMap::new();
        // Commands handled entirely in main.rs must not advertise an MCP tool:
        // a non-empty name makes `--examples` ask the backend for a tool that
        // does not exist, and it misleads any audit that derives "needs a
        // backend" from this field.  Keep this list in sync with the local
        // dispatch arms in main.rs.
        for name in [
            "diff-snapshot",
            "profiles-list",
            "profiler-start",
            "snapshot-list",
            "snapshot-clean",
        ] {
            let cmd = map.get(name).unwrap();
            assert!(
                (cmd.tool_name_fn)(&args).is_empty(),
                "{} should be a local-only command",
                name
            );
        }
    }

    #[test]
    fn test_profiler_stop_params_capture_file() {
        let map = commands_map();
        let cmd = map.get("profiler-stop").unwrap();
        let mut args = HashMap::new();
        args.insert("file".to_string(), json!("out.cpuprofile"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["file"], "out.cpuprofile");
    }

    #[test]
    fn test_network_requests_tool_name_and_params() {
        let map = commands_map();
        let cmd = map.get("network-requests").unwrap();
        let mut args = HashMap::new();
        args.insert("filter".to_string(), json!("api"));
        args.insert("type".to_string(), json!("xhr,fetch"));
        args.insert("method".to_string(), json!("POST"));
        args.insert("status".to_string(), json!("2xx"));
        args.insert("clear".to_string(), json!(true));
        assert_eq!((cmd.tool_name_fn)(&args), "browser_network_requests");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["filter"], "api");
        assert_eq!(params["type"], "xhr,fetch");
        assert_eq!(params["method"], "POST");
        assert_eq!(params["status"], "2xx");
        assert_eq!(params["clear"], true);
    }

    #[test]
    fn test_network_requests_params_empty_by_default() {
        let map = commands_map();
        let cmd = map.get("network-requests").unwrap();
        let args = HashMap::new();
        let params = (cmd.tool_params_fn)(&args);
        assert!(params.as_object().unwrap().is_empty());
    }

    #[test]
    fn test_network_request_tool_name_and_params() {
        let map = commands_map();
        let cmd = map.get("network-request").unwrap();
        let mut args = HashMap::new();
        args.insert("requestId".to_string(), json!("1234.5"));
        assert_eq!((cmd.tool_name_fn)(&args), "browser_network_request");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["requestId"], "1234.5");
    }

    #[test]
    fn test_network_request_numeric_id_stays_string() {
        // CDP request ids that look numeric are stored as JSON numbers by the
        // arg parser; the tool params must still carry them as text.
        let map = commands_map();
        let cmd = map.get("network-request").unwrap();
        let mut args = HashMap::new();
        args.insert("requestId".to_string(), json!(42238));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["requestId"], "42238");
    }

    #[test]
    fn test_har_start_tool_name_and_params() {
        let map = commands_map();
        let cmd = map.get("har-start").unwrap();
        let mut args = HashMap::new();
        args.insert("content".to_string(), json!("all"));
        assert_eq!((cmd.tool_name_fn)(&args), "browser_har_start");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["contentMode"], "all");

        // Default content mode: none
        let empty = HashMap::new();
        let params = (cmd.tool_params_fn)(&empty);
        assert!(params.as_object().unwrap().is_empty());
    }

    #[test]
    fn test_har_stop_tool_name_and_params() {
        let map = commands_map();
        let cmd = map.get("har-stop").unwrap();
        let mut args = HashMap::new();
        args.insert("path".to_string(), json!("capture.har"));
        assert_eq!((cmd.tool_name_fn)(&args), "browser_har_stop");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["path"], "capture.har");

        // The path is also available as an optional positional argument
        // (agent-browser compatible `har stop [path]`), not only via --path.
        assert_eq!(cmd.args.len(), 1);
        assert_eq!(cmd.args[0].name, "path");
        assert!(cmd.args[0].optional);
    }

    #[test]
    fn test_network_route_tool_name_and_params() {
        let map = commands_map();
        let cmd = map.get("network-route").unwrap();
        let mut args = HashMap::new();
        args.insert("urlPattern".to_string(), json!("**/api/users"));
        args.insert("body".to_string(), json!("{\"users\":[]}"));
        args.insert("content-type".to_string(), json!("application/json"));
        args.insert("resource-type".to_string(), json!("xhr,fetch"));
        assert_eq!((cmd.tool_name_fn)(&args), "browser_network_route");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["urlPattern"], "**/api/users");
        assert_eq!(params["body"], "{\"users\":[]}");
        assert_eq!(params["contentType"], "application/json");
        assert_eq!(params["resourceType"], "xhr,fetch");
        assert!(!params.as_object().unwrap().contains_key("abort"));

        // --abort flag and --type alias.
        let mut args = HashMap::new();
        args.insert("urlPattern".to_string(), json!("*"));
        args.insert("abort".to_string(), json!(true));
        args.insert("type".to_string(), json!("script"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["abort"], true);
        assert_eq!(params["resourceType"], "script");
    }

    #[test]
    fn test_network_unroute_tool_name_and_params() {
        let map = commands_map();
        let cmd = map.get("network-unroute").unwrap();
        let mut args = HashMap::new();
        args.insert("urlPattern".to_string(), json!("**/api/users"));
        assert_eq!((cmd.tool_name_fn)(&args), "browser_network_unroute");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["urlPattern"], "**/api/users");

        // Bare `network unroute` removes all routes.
        let empty = HashMap::new();
        let params = (cmd.tool_params_fn)(&empty);
        assert!(params.as_object().unwrap().is_empty());
    }

    #[test]
    fn test_network_commands_are_network_category() {
        let map = commands_map();
        for name in [
            "download",
            "network-requests",
            "network-request",
            "network-route",
            "network-unroute",
            "har-start",
            "har-stop",
        ] {
            let cmd = map.get(name).unwrap();
            assert_eq!(
                cmd.category.as_str(),
                "network",
                "{} should be in the Network category",
                name
            );
        }
    }

    #[test]
    fn test_extract_tool_name_and_params() {
        let map = commands_map();
        let cmd = map.get("extract").unwrap();
        let mut args = HashMap::new();
        args.insert("instruction".to_string(), json!("product name, price"));
        assert_eq!((cmd.tool_name_fn)(&args), "agent_extract");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["instruction"], "product name, price");
    }

    #[test]
    fn test_state_load_tool_name_and_params() {
        let map = commands_map();
        let cmd = map.get("state-load").unwrap();
        let mut args = HashMap::new();
        args.insert("filename".to_string(), json!("auth-state.json"));
        assert_eq!((cmd.tool_name_fn)(&args), "browser_load_storage_state");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["filename"], "auth-state.json");
    }

    #[test]
    fn test_cookie_set_tool_name_and_params() {
        let map = commands_map();
        let cmd = map.get("cookie-set").unwrap();
        let mut args = HashMap::new();
        args.insert("name".to_string(), json!("session"));
        args.insert("value".to_string(), json!("abc123"));
        args.insert("path".to_string(), json!("/"));
        args.insert("httpOnly".to_string(), json!(true));
        args.insert("sameSite".to_string(), json!("Lax"));
        assert_eq!((cmd.tool_name_fn)(&args), "browser_load_storage_state");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["name"], "session");
        assert_eq!(params["value"], "abc123");
        assert_eq!(params["path"], "/");
        assert_eq!(params["httpOnly"], true);
        assert_eq!(params["sameSite"], "Lax");
    }

    #[test]
    fn test_cookie_delete_tool_name_and_params() {
        let map = commands_map();
        let cmd = map.get("cookie-delete").unwrap();
        let mut args = HashMap::new();
        args.insert("name".to_string(), json!("session"));
        args.insert("domain".to_string(), json!("example.com"));
        assert_eq!((cmd.tool_name_fn)(&args), "delete_cookies");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["name"], "session");
        assert_eq!(params["domain"], "example.com");
    }

    #[test]
    fn test_cookie_get_params_carry_domain_and_full() {
        let map = commands_map();
        let cmd = map.get("cookie-get").unwrap();
        let mut args = HashMap::new();
        args.insert("name".to_string(), json!("theme"));
        args.insert("domain".to_string(), json!("localhost"));
        args.insert("full".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["name"], "theme");
        assert_eq!(params["domain"], "localhost");
        assert_eq!(params["full"], true);

        // No options → name only (defaults to the bare-value output).
        let bare_args = HashMap::new();
        assert_eq!(
            (cmd.tool_params_fn)(&bare_args),
            json!({ "name": "" })
        );
    }

    #[test]
    fn test_localstorage_set_params() {
        let map = commands_map();
        let cmd = map.get("localstorage-set").unwrap();
        let mut args = HashMap::new();
        args.insert("key".to_string(), json!("theme"));
        args.insert("value".to_string(), json!("dark"));
        assert_eq!((cmd.tool_name_fn)(&args), "browser_evaluate");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["key"], "theme");
        assert_eq!(params["value"], "dark");
    }

    #[test]
    fn test_sessionstorage_get_params() {
        let map = commands_map();
        let cmd = map.get("sessionstorage-get").unwrap();
        let mut args = HashMap::new();
        args.insert("key".to_string(), json!("step"));
        assert_eq!((cmd.tool_name_fn)(&args), "browser_evaluate");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["key"], "step");
    }

    #[test]
    fn test_sessionstorage_set_preserves_numeric_values_as_strings() {
        let map = commands_map();
        let cmd = map.get("sessionstorage-set").unwrap();
        let mut args = HashMap::new();
        args.insert("key".to_string(), json!("step"));
        args.insert("value".to_string(), json!(3));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["key"], "step");
        assert_eq!(params["value"], "3");
    }

    #[test]
    fn test_extract_with_schema() {
        let map = commands_map();
        let cmd = map.get("extract").unwrap();
        let mut args = HashMap::new();
        args.insert("instruction".to_string(), json!("product info"));
        args.insert("schema".to_string(), json!(r#"{"fields":[]}"#));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["instruction"], "product info");
        assert_eq!(params["schema"], r#"{"fields":[]}"#);
    }

    #[test]
    fn test_extract_with_filename() {
        let map = commands_map();
        let cmd = map.get("extract").unwrap();
        let mut args = HashMap::new();
        args.insert("instruction".to_string(), json!("product name, price"));
        args.insert("filename".to_string(), json!("my-extract.txt"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["filename"], "my-extract.txt");
    }

    #[test]
    fn test_extract_with_raw() {
        let map = commands_map();
        let cmd = map.get("extract").unwrap();
        let mut args = HashMap::new();
        args.insert("instruction".to_string(), json!("product name, price"));
        args.insert("raw".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["raw"], true);
    }

    #[test]
    fn test_extract_with_stdout() {
        let map = commands_map();
        let cmd = map.get("extract").unwrap();
        let mut args = HashMap::new();
        args.insert("instruction".to_string(), json!("product name, price"));
        args.insert("stdout".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["stdout"], true);
    }

    #[test]
    fn test_summarize_tool_name_and_params() {
        let map = commands_map();
        let cmd = map.get("summarize").unwrap();
        let mut args = HashMap::new();
        args.insert("instruction".to_string(), json!("summarize the reviews"));
        assert_eq!((cmd.tool_name_fn)(&args), "agent_summarize");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["instruction"], "summarize the reviews");
    }

    #[test]
    fn test_summarize_with_selector() {
        let map = commands_map();
        let cmd = map.get("summarize").unwrap();
        let mut args = HashMap::new();
        args.insert("selector".to_string(), json!("#content"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["selector"], "#content");
        assert!(params.get("instruction").is_none());
    }

    #[test]
    fn test_summarize_with_filename() {
        let map = commands_map();
        let cmd = map.get("summarize").unwrap();
        let mut args = HashMap::new();
        args.insert("filename".to_string(), json!("my-summary.txt"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["filename"], "my-summary.txt");
    }

    #[test]
    fn test_summarize_with_raw() {
        let map = commands_map();
        let cmd = map.get("summarize").unwrap();
        let mut args = HashMap::new();
        args.insert("raw".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["raw"], true);
    }

    #[test]
    fn test_summarize_with_stdout() {
        let map = commands_map();
        let cmd = map.get("summarize").unwrap();
        let mut args = HashMap::new();
        args.insert("stdout".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["stdout"], true);
    }

    #[test]
    fn test_agent_run_tool_name() {
        let map = commands_map();
        let cmd = map.get("agent-run").unwrap();
        let mut args = HashMap::new();
        args.insert("task".to_string(), json!("go to amazon.com"));
        assert_eq!((cmd.tool_name_fn)(&args), "command_run");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["task"], "go to amazon.com");
        assert!(params.get("waitTimeout").is_none());
    }

    #[test]
    fn test_agent_run_forwards_wait_timeout() {
        let map = commands_map();
        let cmd = map.get("agent-run").unwrap();
        let mut args = HashMap::new();
        args.insert("task".to_string(), json!("go to amazon.com"));
        args.insert("wait".to_string(), json!(true));
        args.insert("wait-timeout".to_string(), json!("90"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["wait"], true);
        assert_eq!(params["waitTimeout"], 90);
    }

    #[test]
    fn test_agent_run_ignores_non_numeric_wait_timeout() {
        let map = commands_map();
        let cmd = map.get("agent-run").unwrap();
        let mut args = HashMap::new();
        args.insert("task".to_string(), json!("go to amazon.com"));
        args.insert("wait-timeout".to_string(), json!("soon"));
        let params = (cmd.tool_params_fn)(&args);
        assert!(params.get("waitTimeout").is_none());
    }

    #[test]
    fn test_agent_run_omits_coding_by_default() {
        // Browser is the default: the payload must not carry the coding key at
        // all when the caller never passed --coding.
        let map = commands_map();
        let cmd = map.get("agent-run").unwrap();
        let mut args = HashMap::new();
        args.insert("task".to_string(), json!("go to amazon.com"));
        let params = (cmd.tool_params_fn)(&args);
        assert!(params.get("coding").is_none());
    }

    #[test]
    fn test_agent_run_forwards_coding_flag() {
        let map = commands_map();
        let cmd = map.get("agent-run").unwrap();
        let mut args = HashMap::new();
        args.insert("task".to_string(), json!("read pom.xml and fix the module build"));
        args.insert("coding".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["coding"], true);
    }

    #[test]
    fn test_agent_run_forwards_continue_only_when_set() {
        // `--continue` is the opt-in for resuming the recorded interactive
        // session: a payload without the key keeps starting a new one.
        let map = commands_map();
        let cmd = map.get("agent-run").unwrap();

        let mut args = HashMap::new();
        args.insert("interactive".to_string(), json!(true));
        args.insert("continue".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["continueSession"], true);
        assert_eq!(params["interactive"], true);

        let mut args = HashMap::new();
        args.insert("interactive".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert!(
            params.get("continueSession").is_none(),
            "a plain -i must not ask to resume"
        );
    }

    #[test]
    fn test_agent_run_forwards_resume_task_id() {
        // `--resume <id>` is a backend-side checkpoint lookup: the id must reach
        // `command.run` as `resumeTaskId`, trimmed, and must stay absent otherwise.
        let map = commands_map();
        let cmd = map.get("agent-run").unwrap();

        let mut args = HashMap::new();
        args.insert("resume".to_string(), json!(" 1d5ec7d3-eaaa "));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["resumeTaskId"], "1d5ec7d3-eaaa");

        let mut blank = HashMap::new();
        blank.insert("resume".to_string(), json!("   "));
        let params = (cmd.tool_params_fn)(&blank);
        assert!(
            params.get("resumeTaskId").is_none(),
            "a blank id must not be forwarded, got {params}"
        );

        let mut plain = HashMap::new();
        plain.insert("task".to_string(), json!("do the thing"));
        let params = (cmd.tool_params_fn)(&plain);
        assert!(params.get("resumeTaskId").is_none(), "got {params}");
    }

    /// `--token-budget` is a per-run override (`tokenBudget`) and a malformed value
    /// is surfaced, not ignored: silently running under the default 5M while the
    /// user believes they raised the cap is the failure this flag prevents.
    #[test]
    fn test_agent_run_forwards_token_budget() {
        let map = commands_map();
        let cmd = map.get("agent-run").unwrap();

        let mut args = HashMap::new();
        args.insert("task".to_string(), json!("collect the top 20"));
        args.insert("token-budget".to_string(), json!("2000000"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["tokenBudget"], 2_000_000);

        let mut unlimited = HashMap::new();
        unlimited.insert("task".to_string(), json!("collect"));
        unlimited.insert("token-budget".to_string(), json!("0"));
        let params = (cmd.tool_params_fn)(&unlimited);
        assert_eq!(params["tokenBudget"], 0, "0 means unlimited, not unset");

        let mut absent = HashMap::new();
        absent.insert("task".to_string(), json!("collect"));
        let params = (cmd.tool_params_fn)(&absent);
        assert!(params.get("tokenBudget").is_none(), "got {params}");

        let mut bad = HashMap::new();
        bad.insert("task".to_string(), json!("collect"));
        bad.insert("token-budget".to_string(), json!("lots"));
        let params = (cmd.tool_params_fn)(&bad);
        assert_eq!(params["tokenBudgetInvalid"], "lots");
        assert!(params.get("tokenBudget").is_none(), "got {params}");

        let mut negative = HashMap::new();
        negative.insert("task".to_string(), json!("collect"));
        negative.insert("token-budget".to_string(), json!("-5"));
        let params = (cmd.tool_params_fn)(&negative);
        assert_eq!(params["tokenBudgetInvalid"], "-5");
    }

    /// `--add-dir` grants extra folders: repeatable, forwarded as one `addDirs`
    /// array in the order given, with every value resolved to an absolute path.
    /// A relative folder must be resolved on the CLI side — the backend runs in the
    /// runtime bundle, so resolving it there would name a different directory.
    #[test]
    fn test_agent_run_forwards_add_dir_repeatedly_as_absolute_paths() {
        let map = commands_map();
        let cmd = map.get("agent-run").unwrap();
        let absolute = if cfg!(windows) { "C:\\corpus\\docs" } else { "/corpus/docs" };

        // Repeated non-boolean options arrive as a JSON array (see insert_arg).
        let mut args = HashMap::new();
        args.insert("task".to_string(), json!("summarize the corpus"));
        args.insert("add-dir".to_string(), json!([absolute, "../shared-libs"]));
        let params = (cmd.tool_params_fn)(&args);
        let dirs = params["addDirs"].as_array().expect("addDirs must be an array");
        assert_eq!(dirs.len(), 2, "got {params}");
        assert_eq!(dirs[0], json!(absolute));
        let relative = dirs[1].as_str().unwrap();
        assert!(
            std::path::Path::new(relative).is_absolute(),
            "a relative folder must be resolved against the shell directory, got {relative}"
        );
        assert!(relative.ends_with("shared-libs"), "got {relative}");
    }

    /// `--workspace <dir>` names the task's directory and is forwarded as one absolute
    /// path: the backend runs in the runtime bundle, so a relative value would name a
    /// different directory there. No flag at all leaves the key out, which keeps the
    /// per-task workspace (an empty string would be a directory nobody named).
    #[test]
    fn test_agent_run_forwards_workspace_as_an_absolute_path() {
        let map = commands_map();
        let cmd = map.get("agent-run").unwrap();
        let absolute = if cfg!(windows) { "C:\\corpus" } else { "/corpus" };

        let mut args = HashMap::new();
        args.insert("task".to_string(), json!("summarize the corpus"));
        args.insert("workspace".to_string(), json!(absolute));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["workspace"], json!(absolute), "got {params}");

        let mut relative = HashMap::new();
        relative.insert("task".to_string(), json!("summarize the corpus"));
        relative.insert("workspace".to_string(), json!("corpus"));
        let params = (cmd.tool_params_fn)(&relative);
        let resolved = params["workspace"].as_str().expect("workspace must be forwarded");
        assert!(
            std::path::Path::new(resolved).is_absolute(),
            "a relative workspace must be resolved against the shell directory, got {resolved}"
        );
        assert!(resolved.ends_with("corpus"), "got {resolved}");

        let mut absent = HashMap::new();
        absent.insert("task".to_string(), json!("summarize the corpus"));
        let params = (cmd.tool_params_fn)(&absent);
        assert!(params.get("workspace").is_none(), "got {params}");

        let mut blank = HashMap::new();
        blank.insert("task".to_string(), json!("summarize the corpus"));
        blank.insert("workspace".to_string(), json!("   "));
        let params = (cmd.tool_params_fn)(&blank);
        assert!(params.get("workspace").is_none(), "a blank directory is not a directory, got {params}");
    }

    /// `--workspace` and the two flags that also name the workspace travel in the
    /// payload untouched: the refusal is reported by `handle_agent_run` (CLI side) and
    /// again by the backend, so a task is never accepted and then silently run
    /// somewhere the caller did not name.
    #[test]
    fn test_agent_run_forwards_workspace_with_the_flags_it_conflicts_with() {
        let map = commands_map();
        let cmd = map.get("agent-run").unwrap();
        let absolute = if cfg!(windows) { "C:\\corpus" } else { "/corpus" };

        let mut args = HashMap::new();
        args.insert("task".to_string(), json!("summarize"));
        args.insert("workspace".to_string(), json!(absolute));
        args.insert("resume".to_string(), json!("task-1"));
        args.insert("shared-workspace".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);

        assert_eq!(params["workspace"], json!(absolute), "got {params}");
        assert_eq!(params["sharedWorkspace"], json!(true), "got {params}");
        assert_eq!(params["resumeTaskId"], json!("task-1"), "got {params}");
    }

    /// `--unrestricted` is a per-task opt-in: forwarded as `true` when given, and
    /// absent (never `false`) when it is not, so an unnamed flag cannot look like a
    /// decision the user made.
    #[test]
    fn test_agent_run_forwards_unrestricted_only_when_set() {
        let map = commands_map();
        let cmd = map.get("agent-run").unwrap();

        let mut set = HashMap::new();
        set.insert("task".to_string(), json!("collect"));
        set.insert("unrestricted".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&set);
        assert_eq!(params["unrestricted"], true, "got {params}");

        let mut absent = HashMap::new();
        absent.insert("task".to_string(), json!("collect"));
        let params = (cmd.tool_params_fn)(&absent);
        assert!(params.get("unrestricted").is_none(), "got {params}");
    }

    /// A single `--add-dir` is still one folder, and no flag at all leaves the key
    /// out so the backend keeps the workspace-only boundary.
    #[test]
    fn test_agent_run_forwards_one_add_dir_and_omits_it_when_unset() {
        let map = commands_map();
        let cmd = map.get("agent-run").unwrap();
        let absolute = if cfg!(windows) { "C:\\corpus\\docs" } else { "/corpus/docs" };

        let mut single = HashMap::new();
        single.insert("task".to_string(), json!("summarize"));
        single.insert("add-dir".to_string(), json!(absolute));
        let params = (cmd.tool_params_fn)(&single);
        assert_eq!(params["addDirs"], json!([absolute]));

        let mut blank = HashMap::new();
        blank.insert("task".to_string(), json!("summarize"));
        blank.insert("add-dir".to_string(), json!("   "));
        let params = (cmd.tool_params_fn)(&blank);
        assert!(params.get("addDirs").is_none(), "a blank folder is not a folder, got {params}");

        let mut absent = HashMap::new();
        absent.insert("task".to_string(), json!("summarize"));
        let params = (cmd.tool_params_fn)(&absent);
        assert!(params.get("addDirs").is_none(), "got {params}");
    }

    /// A quoted `--add-dir "~/corpus"` reaches the CLI unexpanded: the leading `~`
    /// must become the home directory instead of a `<cwd>/~` folder that cannot
    /// exist. `~user` forms and other paths are left alone.
    #[test]
    fn expand_home_dir_expands_only_a_leading_tilde() {
        let Some(home) = dirs::home_dir() else {
            return;
        };
        assert_eq!(expand_home_dir("~"), home.to_string_lossy());
        assert_eq!(
            expand_home_dir("~/corpus"),
            home.join("corpus").to_string_lossy()
        );

        assert_eq!(expand_home_dir("~other/corpus"), "~other/corpus");
        assert_eq!(expand_home_dir("../corpus"), "../corpus");
        assert_eq!(expand_home_dir(" /corpus/x "), "/corpus/x");
    }

    #[test]
    fn test_agent_status_tool_name() {
        let map = commands_map();
        let cmd = map.get("agent-status").unwrap();
        let mut args = HashMap::new();
        args.insert("id".to_string(), json!("abc-123"));
        assert_eq!((cmd.tool_name_fn)(&args), "command_status");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["id"], "abc-123");
    }

    #[test]
    fn test_agent_result_tool_name() {
        let map = commands_map();
        let cmd = map.get("agent-result").unwrap();
        let mut args = HashMap::new();
        args.insert("id".to_string(), json!("abc-123"));
        assert_eq!((cmd.tool_name_fn)(&args), "command_result");
    }

    #[test]
    fn test_swarm_create_tool_name() {
        let map = commands_map();
        let cmd = map.get("swarm-create").unwrap();
        let args = HashMap::new();
        assert_eq!((cmd.tool_name_fn)(&args), "open_session");
    }

    #[test]
    fn test_open_params_with_profile_mode() {
        let map = commands_map();
        let cmd = map.get("open").unwrap();
        let mut args = HashMap::new();
        args.insert("profile-mode".to_string(), json!("TEMPORARY"));

        let params = (cmd.tool_params_fn)(&args);

        assert_eq!(params["profileMode"], "TEMPORARY");
    }

    #[test]
    fn test_open_params_with_display_mode() {
        let map = commands_map();
        let cmd = map.get("open").unwrap();
        let mut args = HashMap::new();
        args.insert("display-mode".to_string(), json!("headless"));

        let params = (cmd.tool_params_fn)(&args);

        // The capability travels in the backend's own upper-case enum spelling.
        assert_eq!(params["displayMode"], "HEADLESS");
        // `headed` stays absent: the reconnect path treats a `headed` key as an
        // explicit --headed/--headless flag, and display-mode is reported
        // separately.
        assert!(params.get("headed").is_none());
    }

    #[test]
    fn test_open_params_with_max_open_tabs() {
        let map = commands_map();
        let cmd = map.get("open").unwrap();
        let mut args = HashMap::new();
        args.insert("max-open-tabs".to_string(), json!(" 4 "));

        let params = (cmd.tool_params_fn)(&args);

        assert_eq!(params["maxOpenTabs"], "4");
    }

    #[test]
    fn test_open_params_omit_new_capabilities_when_not_requested() {
        let map = commands_map();
        let cmd = map.get("open").unwrap();
        let args = HashMap::new();

        let params = (cmd.tool_params_fn)(&args);

        assert!(params.get("displayMode").is_none());
        assert!(params.get("maxOpenTabs").is_none());
        assert!(params.get("channel").is_none());
    }

    #[test]
    fn test_open_params_with_channel() {
        let map = commands_map();
        let cmd = map.get("open").unwrap();
        let mut args = HashMap::new();
        args.insert("channel".to_string(), json!("ego-lite"));

        let params = (cmd.tool_params_fn)(&args);

        assert_eq!(params["channel"], "ego-lite");
    }

    #[test]
    fn test_open_params_channel_is_canonicalized() {
        let map = commands_map();
        let cmd = map.get("open").unwrap();

        for (input, expected) in [
            ("ego", "ego-lite"),
            ("Ego Lite", "ego-lite"),
            ("EGOLITE", "ego-lite"),
            ("Google Chrome", "chrome"),
            ("cloak", "cloakbrowser"),
            ("Cloak Browser", "cloakbrowser"),
            ("CLOAK-BROWSER", "cloakbrowser"),
        ] {
            let mut args = HashMap::new();
            args.insert("channel".to_string(), json!(input));

            let params = (cmd.tool_params_fn)(&args);

            assert_eq!(params["channel"], expected, "input: {input}");
        }
    }

    #[test]
    fn test_click_params_with_count() {
        let map = commands_map();
        let cmd = map.get("click").unwrap();
        let mut args = HashMap::new();
        args.insert("ref".to_string(), json!("#click-count-target"));
        args.insert("count".to_string(), json!("3"));

        let params = (cmd.tool_params_fn)(&args);

        // The backend spec declares `count` as Int ("Click this many times"), and
        // CDP clickCount is the whole point of the option — send a number.
        assert_eq!(params["count"], 3);
        assert_eq!(params["ref"], "#click-count-target");
    }

    #[test]
    fn test_click_params_forwards_unparsable_count_verbatim() {
        let map = commands_map();
        let cmd = map.get("click").unwrap();
        let mut args = HashMap::new();
        args.insert("ref".to_string(), json!("#click-count-target"));
        args.insert("count".to_string(), json!("abc"));

        let params = (cmd.tool_params_fn)(&args);

        // Not silently dropped: the backend rejects it loudly ("Parameter
        // 'count' must be Int"), which keeps a typo from clicking once.
        assert_eq!(params["count"], "abc");
    }

    #[test]
    fn test_click_params_count_with_button() {
        let map = commands_map();
        let cmd = map.get("click").unwrap();
        let mut args = HashMap::new();
        args.insert("ref".to_string(), json!("#click-count-target"));
        args.insert("count".to_string(), json!("2"));
        args.insert("button".to_string(), json!("right"));

        let params = (cmd.tool_params_fn)(&args);

        assert_eq!(params["count"], 2);
        assert_eq!(params["button"], "right");
    }

    #[test]
    fn test_open_params_with_interact_level() {
        let map = commands_map();
        let cmd = map.get("open").unwrap();
        let mut args = HashMap::new();
        args.insert("interact-level".to_string(), json!("FASTEST"));

        let params = (cmd.tool_params_fn)(&args);

        assert_eq!(params["interactLevel"], "FASTEST");
    }

    #[test]
    fn test_open_params_with_headed() {
        let map = commands_map();
        let cmd = map.get("open").unwrap();
        let mut args = HashMap::new();
        args.insert("headed".to_string(), json!(true));

        let params = (cmd.tool_params_fn)(&args);

        assert_eq!(params["headed"], true);
    }

    #[test]
    fn test_open_params_with_headless() {
        let map = commands_map();
        let cmd = map.get("open").unwrap();
        let mut args = HashMap::new();
        args.insert("headless".to_string(), json!(true));

        let params = (cmd.tool_params_fn)(&args);

        assert_eq!(params["headed"], false);
    }

    #[test]
    fn test_open_params_headless_takes_priority_over_headed() {
        let map = commands_map();
        let cmd = map.get("open").unwrap();
        let mut args = HashMap::new();
        args.insert("headed".to_string(), json!(true));
        args.insert("headless".to_string(), json!(true));

        let params = (cmd.tool_params_fn)(&args);

        assert_eq!(params["headed"], false);
    }

    #[test]
    fn test_open_params_defaults_to_headless() {
        let map = commands_map();
        let cmd = map.get("open").unwrap();
        let args = HashMap::new();

        let params = (cmd.tool_params_fn)(&args);

        // No display-mode flag was passed, so `headed` must be absent —
        // its presence signals an explicit flag to the reconnect path.
        // `build_open_session_capabilities` defaults to headless when absent.
        assert!(params.get("headed").is_none());
    }

    #[test]
    fn test_open_params_with_fresh() {
        let map = commands_map();
        let cmd = map.get("open").unwrap();
        let mut args = HashMap::new();
        args.insert("fresh".to_string(), json!(true));

        let params = (cmd.tool_params_fn)(&args);

        assert_eq!(params["fresh"], true);
        assert!(params.get("headed").is_none());
    }

    #[test]
    fn test_swarm_create_params_with_options() {
        let map = commands_map();
        let cmd = map.get("swarm-create").unwrap();
        let mut args = HashMap::new();
        args.insert("profile-mode".to_string(), json!("temporary"));
        args.insert("max-open-tabs".to_string(), json!("8"));
        args.insert("max-browser-contexts".to_string(), json!("2"));
        args.insert("display-mode".to_string(), json!("GUI"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["profileMode"], "TEMPORARY");
        assert_eq!(params["maxOpenTabs"], "8");
        assert_eq!(params["maxBrowserContexts"], "2");
        assert_eq!(params["displayMode"], "GUI");
    }

    #[test]
    fn test_swarm_create_params_default_profile_mode_to_sequential() {
        let map = commands_map();
        let cmd = map.get("swarm-create").unwrap();
        let args = HashMap::new();

        let params = (cmd.tool_params_fn)(&args);

        assert_eq!(params["profileMode"], "SEQUENTIAL");
    }

    #[test]
    fn test_crawl_params_carry_the_fetch_session_and_profile() {
        // Which browser profile a crawl reads the site with decides what the site
        // answers (locale, currency, delivery location, login).  The flag is
        // `--session` because that is what the user names, but the wire field is
        // `fetchSession`: the MCP layer stamps the *calling* session into `sessionId`
        // on every call, so a value in that field could never survive.
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert("session".to_string(), json!("amazon-us"));

        let params = (cmd.tool_params_fn)(&args);

        assert_eq!(params["fetchSession"], "amazon-us");
        assert!(params.get("sessionId").is_none());
        assert!(params.get("profile").is_none());
    }

    #[test]
    fn test_crawl_params_carry_an_explicit_profile_directory() {
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert("profile".to_string(), json!("C:/profiles/us"));

        let params = (cmd.tool_params_fn)(&args);

        assert_eq!(params["profile"], "C:/profiles/us");
        assert!(params.get("fetchSession").is_none());
    }

    #[test]
    fn test_swarm_create_params_carry_the_profile_session_and_path() {
        let map = commands_map();
        let cmd = map.get("swarm-create").unwrap();
        let mut args = HashMap::new();
        args.insert("session".to_string(), json!("amazon-us"));
        args.insert("profile".to_string(), json!("C:/profiles/us"));

        let params = (cmd.tool_params_fn)(&args);

        // The backend translates both into a pinned `contextDir` and one browser
        // context (a user-data directory cannot be shared by two Chrome processes).
        assert_eq!(params["profileSession"], "amazon-us");
        assert_eq!(params["profilePath"], "C:/profiles/us");
    }

    #[test]
    fn test_swarm_submit_tool_name_and_params() {
        let map = commands_map();
        let cmd = map.get("swarm-submit").unwrap();
        let mut args = HashMap::new();
        args.insert(
            "url".to_string(),
            json!("https://www.amazon.com/dp/B08PP5MSVB"),
        );
        args.insert("deadline".to_string(), json!("2026-02-24T23:59:59Z"));
        assert_eq!((cmd.tool_name_fn)(&args), "swarm_submit");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["url"], "https://www.amazon.com/dp/B08PP5MSVB");
        assert_eq!(params["deadline"], "2026-02-24T23:59:59Z");
    }

    #[test]
    fn test_swarm_submit_with_seed_file() {
        let map = commands_map();
        let cmd = map.get("swarm-submit").unwrap();
        let mut args = HashMap::new();
        args.insert("seed-file".to_string(), json!("seeds.txt"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["seedFile"], "seeds.txt");
    }

    #[test]
    fn test_swarm_submit_with_load_options() {
        let map = commands_map();
        let cmd = map.get("swarm-submit").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert("refresh".to_string(), json!(true));
        args.insert("parse".to_string(), json!(true));
        args.insert("expires".to_string(), json!("1d"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["refresh"], true);
        assert_eq!(params["parse"], true);
        assert_eq!(params["expires"], "1d");
    }

    #[test]
    fn test_swarm_submit_passes_free_form_load_options() {
        let map = commands_map();
        let cmd = map.get("swarm-submit").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert(
            "load-options".to_string(),
            json!("-requireNotBlank '#productTitle' -nMaxRetry 3"),
        );
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(
            params["loadOptions"],
            "-requireNotBlank '#productTitle' -nMaxRetry 3"
        );
    }

    #[test]
    fn test_swarm_query_passes_free_form_load_options() {
        let map = commands_map();
        let cmd = map.get("swarm-query").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert("sql".to_string(), json!("select 1"));
        args.insert("load-options".to_string(), json!("-expires 1d"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["loadOptions"], "-expires 1d");
    }

    #[test]
    fn test_swarm_list_status_and_json_filter() {
        let map = commands_map();
        let cmd = map.get("swarm-list").unwrap();
        let mut args = HashMap::new();
        args.insert("status".to_string(), json!("failed"));
        args.insert("json".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["status"], "failed");
        assert_eq!(params["json"], true);
    }

    #[test]
    fn test_swarm_submit_passes_batch_id() {
        let map = commands_map();
        let cmd = map.get("swarm-submit").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert("batch-id".to_string(), json!("amazon0911-run3"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["batchId"], "amazon0911-run3");
    }

    #[test]
    fn test_swarm_query_passes_batch_id() {
        let map = commands_map();
        let cmd = map.get("swarm-query").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert("sql".to_string(), json!("select 1"));
        args.insert("batch-id".to_string(), json!("b-1"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["batchId"], "b-1");
    }

    #[test]
    fn test_swarm_list_batch_filter() {
        let map = commands_map();
        let cmd = map.get("swarm-list").unwrap();
        let mut args = HashMap::new();
        args.insert("batch".to_string(), json!("amazon0911-run3"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["batch"], "amazon0911-run3");
    }

    #[test]
    fn test_swarm_status_tool_name() {
        let map = commands_map();
        let cmd = map.get("swarm-status").unwrap();
        let mut args = HashMap::new();
        args.insert("id".to_string(), json!("abc-123"));
        assert_eq!((cmd.tool_name_fn)(&args), "swarm_status");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["id"], "abc-123");
    }

    #[test]
    fn test_swarm_result_tool_name() {
        let map = commands_map();
        let cmd = map.get("swarm-result").unwrap();
        let mut args = HashMap::new();
        args.insert("id".to_string(), json!("abc-123"));
        assert_eq!((cmd.tool_name_fn)(&args), "swarm_result");
    }

    #[test]
    fn test_swarm_query_tool_name_and_params() {
        let map = commands_map();
        let cmd = map.get("swarm-query").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert("sql".to_string(), json!("SELECT * FROM page"));
        args.insert("deadline".to_string(), json!("2026-02-24T23:59:59Z"));
        args.insert("expires".to_string(), json!("1d"));
        args.insert("refresh".to_string(), json!(true));
        assert_eq!((cmd.tool_name_fn)(&args), "swarm_query");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["url"], "https://example.com");
        assert_eq!(params["sql"], "SELECT * FROM page");
        assert_eq!(params["deadline"], "2026-02-24T23:59:59Z");
        assert_eq!(params["expires"], "1d");
        assert_eq!(params["refresh"], true);
    }

    #[test]
    fn test_swarm_query_with_sql_stdin_and_base64() {
        let map = commands_map();
        let cmd = map.get("swarm-query").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert("sql-stdin".to_string(), json!(true));
        args.insert("sql-base64".to_string(), json!("U0VMRUNUICogRlJPTSBwYWdl"));
        args.insert("seed-file".to_string(), json!("urls.txt"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["url"], "https://example.com");
        assert_eq!(params["sqlStdin"], true);
        assert_eq!(params["sqlBase64"], "U0VMRUNUICogRlJPTSBwYWdl");
        assert_eq!(params["seedFile"], "urls.txt");
    }

    #[test]
    fn test_swarm_query_sql_base64_bool_true() {
        let map = commands_map();
        let cmd = map.get("swarm-query").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert("sql-base64".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["sqlBase64"], true);
    }

    #[test]
    fn test_swarm_query_with_wait_flag() {
        let map = commands_map();
        let cmd = map.get("swarm-query").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert("sql".to_string(), json!("SELECT * FROM page"));
        args.insert("wait".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["wait"], true);
    }

    #[test]
    fn test_swarm_list_tool_name_and_clear_flag() {
        let map = commands_map();
        let cmd = map.get("swarm-list").unwrap();
        let args: HashMap<String, Value> = HashMap::new();
        assert_eq!((cmd.tool_name_fn)(&args), ""); // handled locally, no MCP tool
                                                   // With --clear flag
        let mut args = HashMap::new();
        args.insert("clear".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["clear"], true);
    }

    #[test]
    fn test_swarm_list_params_default_empty() {
        let map = commands_map();
        let cmd = map.get("swarm-list").unwrap();
        let args: HashMap<String, Value> = HashMap::new();
        let params = (cmd.tool_params_fn)(&args);
        assert!(params.as_object().unwrap().is_empty());
    }

    #[test]
    fn test_swarm_list_limit_and_offset_parsed_as_u64() {
        let map = commands_map();
        let cmd = map.get("swarm-list").unwrap();
        let mut args = HashMap::new();
        args.insert("limit".to_string(), json!("20"));
        args.insert("offset".to_string(), json!("40"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["limit"], json!(20));
        assert_eq!(params["offset"], json!(40));
    }

    #[test]
    fn test_swarm_list_limit_and_offset_ignored_when_not_numbers() {
        let map = commands_map();
        let cmd = map.get("swarm-list").unwrap();
        let mut args = HashMap::new();
        args.insert("limit".to_string(), json!("abc"));
        args.insert("offset".to_string(), json!("xyz"));
        let params = (cmd.tool_params_fn)(&args);
        assert!(params.as_object().unwrap().is_empty());
    }

    #[test]
    fn test_swarm_list_clear_with_limit_only_clear_is_set() {
        let map = commands_map();
        let cmd = map.get("swarm-list").unwrap();
        let mut args = HashMap::new();
        args.insert("clear".to_string(), json!(true));
        args.insert("limit".to_string(), json!("10"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["clear"], json!(true));
        assert_eq!(params["limit"], json!(10));
    }

    #[test]
    fn test_swarm_close_tool_name_and_category() {
        let map = commands_map();
        let cmd = map.get("swarm-close").unwrap();
        let args: HashMap<String, Value> = HashMap::new();
        assert_eq!((cmd.tool_name_fn)(&args), ""); // delegates to handle_close
        assert_eq!(cmd.category, Category::Swarm);
        assert!(!cmd.hidden, "swarm-close should not be hidden");
    }

    #[test]
    fn test_swarm_close_params_empty() {
        let map = commands_map();
        let cmd = map.get("swarm-close").unwrap();
        let args: HashMap<String, Value> = HashMap::new();
        let params = (cmd.tool_params_fn)(&args);
        assert!(params.as_object().unwrap().is_empty());
    }

    #[test]
    fn test_resize_params_preserve_integer_numbers() {
        let map = commands_map();
        let cmd = map.get("resize").unwrap();
        let mut args = HashMap::new();
        args.insert("w".to_string(), json!(1280));
        args.insert("h".to_string(), json!(900));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["width"], json!(1280));
        assert_eq!(params["height"], json!(900));
    }

    #[test]
    fn test_eval_params_without_ref() {
        let map = commands_map();
        let cmd = map.get("eval").unwrap();
        let mut args = HashMap::new();
        args.insert("expression".to_string(), json!("document.title"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!((cmd.tool_name_fn)(&args), "browser_evaluate");
        assert_eq!(params["expression"], json!("document.title"));
        assert!(params.get("ref").is_none());
    }

    #[test]
    fn test_eval_params_with_ref() {
        let map = commands_map();
        let cmd = map.get("eval").unwrap();
        let mut args = HashMap::new();
        args.insert(
            "expression".to_string(),
            json!("element => element.textContent"),
        );
        args.insert("ref".to_string(), json!("e5"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(
            params["expression"],
            json!("element => element.textContent")
        );
        assert_eq!(params["ref"], json!("e5"));
    }

    #[test]
    fn test_eval_params_with_css_selector_ref() {
        let map = commands_map();
        let cmd = map.get("eval").unwrap();
        let mut args = HashMap::new();
        args.insert("expression".to_string(), json!("element => element.value"));
        args.insert("ref".to_string(), json!("#my-button"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["expression"], json!("element => element.value"));
        assert_eq!(params["ref"], json!("#my-button"));
    }

    #[test]
    fn test_eval_params_empty_expression() {
        let map = commands_map();
        let cmd = map.get("eval").unwrap();
        let mut args = HashMap::new();
        args.insert("expression".to_string(), json!(""));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["expression"], json!(""));
        assert!(params.get("ref").is_none());
    }

    #[test]
    fn test_eval_params_expression_with_template_literals() {
        let map = commands_map();
        let cmd = map.get("eval").unwrap();
        let mut args = HashMap::new();
        args.insert(
            "expression".to_string(),
            json!("element => `text: ${element.textContent}`"),
        );
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(
            params["expression"],
            json!("element => `text: ${element.textContent}`")
        );
    }

    #[test]
    fn test_eval_not_hidden_and_batch_supported() {
        let map = commands_map();
        let cmd = map.get("eval").unwrap();
        assert!(!cmd.hidden, "eval should not be hidden from help");
        assert!(cmd.batch_supported, "eval should support batch mode");
    }

    #[test]
    fn test_eval_category_core() {
        let map = commands_map();
        let cmd = map.get("eval").unwrap();
        assert_eq!(cmd.category, Category::Core);
    }

    #[test]
    fn test_eval_has_file_option() {
        let map = commands_map();
        let cmd = map.get("eval").unwrap();
        let file_opt = cmd
            .options
            .iter()
            .find(|o| o.name == "file")
            .expect("eval should have a --file option");
        assert!(!file_opt.is_bool, "--file should not be a boolean flag");
        assert!(
            file_opt
                .description
                .contains("Read JavaScript expression from a file"),
            "--file description should mention reading from a file"
        );
    }

    #[test]
    fn test_eval_expression_arg_is_optional() {
        let map = commands_map();
        let cmd = map.get("eval").unwrap();
        let expr_arg = cmd
            .args
            .iter()
            .find(|a| a.name == "expression")
            .expect("eval should have an expression argument");
        assert!(expr_arg.optional, "expression argument should be optional");
    }

    #[test]
    fn test_eval_has_base64_option() {
        let map = commands_map();
        let cmd = map.get("eval").unwrap();
        let base64_opt = cmd
            .options
            .iter()
            .find(|o| o.name == "base64")
            .expect("eval should have a --base64 option");
        assert!(base64_opt.is_bool, "--base64 should be a boolean flag");
        assert!(
            base64_opt.description.contains("base64"),
            "--base64 description should mention base64, got: {}",
            base64_opt.description
        );
    }

    #[test]
    fn test_eval_params_passthrough_base64_flag() {
        let map = commands_map();
        let cmd = map.get("eval").unwrap();
        let mut args = HashMap::new();
        args.insert("expression".to_string(), json!("ZG9jdW1lbnQudGl0bGU="));
        args.insert("base64".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(
            params["base64"],
            json!(true),
            "base64 flag should pass through to dispatch"
        );
        assert_eq!(params["expression"], json!("ZG9jdW1lbnQudGl0bGU="));
    }

    #[test]
    fn test_eval_params_base64_not_set_by_default() {
        let map = commands_map();
        let cmd = map.get("eval").unwrap();
        let mut args = HashMap::new();
        args.insert("expression".to_string(), json!("document.title"));
        let params = (cmd.tool_params_fn)(&args);
        assert!(
            params.get("base64").is_none(),
            "base64 should not be set when flag is absent"
        );
    }

    #[test]
    fn test_mousewheel_params_preserve_decimal_numbers() {
        let map = commands_map();
        let cmd = map.get("mousewheel").unwrap();
        let mut args = HashMap::new();
        args.insert("dx".to_string(), json!(1.5));
        args.insert("dy".to_string(), json!(-2.25));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["deltaX"], json!(1.5));
        assert_eq!(params["deltaY"], json!(-2.25));
    }

    #[test]
    fn test_tab_select_uses_index_parameter() {
        let map = commands_map();
        let cmd = map.get("tab-select").unwrap();
        let mut args = HashMap::new();
        args.insert("index".to_string(), json!(1));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["action"], json!("select"));
        assert_eq!(params["index"], json!(1));
        assert!(params.get("tabId").is_none());
    }

    #[test]
    fn test_tab_close_uses_optional_index_parameter() {
        let map = commands_map();
        let cmd = map.get("tab-close").unwrap();
        let mut args = HashMap::new();
        args.insert("index".to_string(), json!(1));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["action"], json!("close"));
        assert_eq!(params["index"], json!(1));
        assert!(params.get("tabId").is_none());
    }

    #[test]
    fn test_tab_select_guid_maps_to_tab_id() {
        let map = commands_map();
        let cmd = map.get("tab-select").unwrap();
        let mut args = HashMap::new();
        args.insert("guid".to_string(), json!("1B46D74FB…"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["action"], json!("select"));
        assert_eq!(params["tabId"], json!("1B46D74FB…"));
        assert!(params.get("guid").is_none());
    }

    #[test]
    fn test_tab_close_guid_maps_to_tab_id() {
        let map = commands_map();
        let cmd = map.get("tab-close").unwrap();
        let mut args = HashMap::new();
        args.insert("guid".to_string(), json!("1B46D74FB…"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["action"], json!("close"));
        assert_eq!(params["tabId"], json!("1B46D74FB…"));
        assert!(params.get("guid").is_none());
    }

    #[test]
    fn test_frames_lists_frames_with_frame_list_tool() {
        let map = commands_map();
        let cmd = map.get("frames").unwrap();
        let args: HashMap<String, Value> = HashMap::new();
        assert_eq!((cmd.tool_name_fn)(&args), "frame_list");
        assert!((cmd.tool_params_fn)(&args).as_object().unwrap().is_empty());
        assert!(!cmd.hidden, "frames should not be hidden from help");
        assert_eq!(cmd.category, Category::Tabs);
    }

    #[test]
    fn test_frame_switch_uses_frame_switch_tool() {
        let map = commands_map();
        let cmd = map.get("frame").unwrap();
        let mut args = HashMap::new();
        args.insert("target".to_string(), json!("#pay-frame"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!((cmd.tool_name_fn)(&args), "frame_switch");
        assert_eq!(params["frame"], json!("#pay-frame"));
    }

    #[test]
    fn test_frame_main_uses_frame_main_tool() {
        let map = commands_map();
        let cmd = map.get("frame").unwrap();
        let mut args = HashMap::new();
        args.insert("target".to_string(), json!("main"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!((cmd.tool_name_fn)(&args), "frame_main");
        assert!(params.as_object().unwrap().is_empty());
    }

    #[test]
    fn test_frame_switch_supports_name_url_and_id_targets() {
        let map = commands_map();
        let cmd = map.get("frame").unwrap();
        for target in ["payframe", "frame-pay.html", "ABCD1234"] {
            let mut args = HashMap::new();
            args.insert("target".to_string(), json!(target));
            assert_eq!(
                (cmd.tool_name_fn)(&args),
                "frame_switch",
                "'{target}' must map to frame_switch, not frame_main"
            );
            let params = (cmd.tool_params_fn)(&args);
            assert_eq!(params["frame"], json!(target));
        }
    }

    #[test]
    fn test_swarm_commands_in_swarm_category() {
        let cmds = all_commands();
        let swarm_cmds: Vec<&str> = cmds
            .iter()
            .filter(|c| c.category == Category::Swarm)
            .map(|c| c.name)
            .collect();
        assert!(swarm_cmds.contains(&"swarm-create"));
        assert!(swarm_cmds.contains(&"swarm-submit"));
        assert!(swarm_cmds.contains(&"swarm-query"));
        assert!(swarm_cmds.contains(&"swarm-status"));
        assert!(swarm_cmds.contains(&"swarm-result"));
        assert!(swarm_cmds.contains(&"swarm-list"));
        assert!(swarm_cmds.contains(&"swarm-close"));
    }

    #[test]
    fn test_advanced_commands_are_visible_in_global_help() {
        let map = commands_map();
        for name in [
            "console",
            "agent-run",
            "agent-status",
            "agent-result",
            "summarize",
            "pdf",
        ] {
            assert!(
                !map.get(name).unwrap().hidden,
                "{name} should be visible in global help"
            );
        }
    }

    // -----------------------------------------------------------------------
    // Session-lifecycle command definitions
    // -----------------------------------------------------------------------

    #[test]
    fn test_upgrade_params_capture_tag_and_force() {
        let map = commands_map();
        let cmd = map.get("upgrade").expect("upgrade command must exist");
        assert!(!cmd.hidden);
        assert_eq!(cmd.category, Category::Install);

        // With no args → empty params.
        let args: HashMap<String, Value> = HashMap::new();
        let params = (cmd.tool_params_fn)(&args);
        assert!(params.get("tag").is_none());
        assert!(params.get("force").is_none());

        // With tag.
        let mut args = HashMap::new();
        args.insert("tag".to_string(), json!("v4.11.0"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["tag"], "v4.11.0");

        // With --force.
        let mut args = HashMap::new();
        args.insert("force".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["force"], true);

        // With both tag and --force.
        let mut args = HashMap::new();
        args.insert("tag".to_string(), json!("v4.11.0"));
        args.insert("force".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["tag"], "v4.11.0");
        assert_eq!(params["force"], true);

        assert!((cmd.tool_name_fn)(&args).is_empty());
    }

    #[test]
    fn test_stop_command_no_args() {
        let map = commands_map();
        let cmd = map.get("stop").expect("stop command must exist");
        assert!(!cmd.hidden);
        assert_eq!(cmd.args.len(), 0);
        assert_eq!(cmd.options.len(), 0);
        let args: HashMap<String, Value> = HashMap::new();
        assert!((cmd.tool_name_fn)(&args).is_empty());
    }

    #[test]
    fn test_status_command_server_option() {
        let map = commands_map();
        let cmd = map.get("status").expect("status command must exist");
        assert!(!cmd.hidden);
        assert_eq!(cmd.args.len(), 0);
        assert_eq!(cmd.options.len(), 1);
        assert_eq!(cmd.options[0].name, "server");
    }

    #[test]
    fn test_doctor_command_defined() {
        let map = commands_map();
        let cmd = map.get("doctor").expect("doctor command must exist");
        assert!(!cmd.hidden);
        assert_eq!(cmd.category, Category::Browsers);
        assert!(!cmd.batch_supported);
        assert_eq!(cmd.args.len(), 0);
        assert_eq!(cmd.options.len(), 8);
        let option_names: Vec<&str> = cmd.options.iter().map(|o| o.name).collect();
        assert!(option_names.contains(&"fix"));
        assert!(option_names.contains(&"verbose"));
        assert!(option_names.contains(&"server"));
        assert!(option_names.contains(&"file"));
        assert!(option_names.contains(&"lines"));
        assert!(option_names.contains(&"log-filter"));
        assert!(option_names.contains(&"metric-filter"));
        assert!(option_names.contains(&"recursive-sizes"));
        let args: HashMap<String, Value> = HashMap::new();
        assert!((cmd.tool_name_fn)(&args).is_empty());
    }

    #[test]
    fn test_doctor_status_command_defined() {
        let map = commands_map();
        let cmd = map
            .get("doctor-status")
            .expect("doctor-status command must exist");
        assert!(!cmd.hidden);
        assert_eq!(cmd.category, Category::Browsers);
        assert!(!cmd.batch_supported);
        assert_eq!(cmd.args.len(), 0);
        let option_names: Vec<&str> = cmd.options.iter().map(|o| o.name).collect();
        assert!(option_names.contains(&"section"));
        assert!(option_names.contains(&"verbose"));
        assert!(option_names.contains(&"server"));
        let mut args = HashMap::new();
        args.insert("section".to_string(), json!("skills"));
        args.insert("verbose".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["section"], "skills");
        assert_eq!(params["verbose"], true);
        assert!((cmd.tool_name_fn)(&args).is_empty());
    }

    #[test]
    fn test_close_all_no_args() {
        let map = commands_map();
        let cmd = map.get("close-all").expect("close-all command must exist");
        assert!(!cmd.hidden);
        assert_eq!(cmd.args.len(), 0);
        assert_eq!(cmd.options.len(), 0);
    }

    #[test]
    fn test_kill_all_no_args() {
        let map = commands_map();
        let cmd = map.get("kill-all").expect("kill-all command must exist");
        assert!(!cmd.hidden);
        assert_eq!(cmd.args.len(), 0);
        assert_eq!(cmd.options.len(), 0);
    }

    #[test]
    fn test_list_command_all_option() {
        let map = commands_map();
        let cmd = map.get("list").expect("list command must exist");
        assert!(!cmd.hidden);
        assert_eq!(cmd.args.len(), 0);
        assert_eq!(cmd.options.len(), 3);
        assert_eq!(cmd.options[0].name, "all");
        assert!(cmd.options[0].is_bool);
        assert_eq!(cmd.options[1].name, "verbose");
        assert!(cmd.options[1].is_bool);
        assert_eq!(cmd.options[2].name, "browsers");
        assert!(cmd.options[2].is_bool);
    }

    /// `list` is handled CLI-side, and the handler reads both flags from the
    /// tool parameters — so the mapping is what makes `--all` / `--verbose`
    /// anything other than silent no-ops.
    #[test]
    fn test_list_command_forwards_all_and_verbose_flags() {
        let map = commands_map();
        let cmd = map.get("list").expect("list command must exist");

        let params = (cmd.tool_params_fn)(&HashMap::new());
        assert!(params.get("all").is_none(), "an absent flag must stay absent");
        assert!(params.get("verbose").is_none());

        let mut args = HashMap::new();
        args.insert("all".to_string(), json!(true));
        args.insert("verbose".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["all"], json!(true));
        assert_eq!(params["verbose"], json!(true));

        // An explicit false (e.g. --verbose=false) must not enable the flag.
        let mut args = HashMap::new();
        args.insert("all".to_string(), json!(false));
        args.insert("verbose".to_string(), json!(false));
        assert_eq!((cmd.tool_params_fn)(&args), json!({}));
    }

    // -----------------------------------------------------------------------
    // Scroll command tests
    // -----------------------------------------------------------------------

    #[test]
    fn test_scroll_down_uses_scroll_by_tool() {
        let map = commands_map();
        let cmd = map.get("scroll").expect("scroll command must exist");
        let mut args = HashMap::new();
        args.insert("direction".to_string(), json!("down"));
        args.insert("pixels".to_string(), json!(500));
        assert_eq!((cmd.tool_name_fn)(&args), "scroll_by");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["pixels"], json!(500.0));
    }

    #[test]
    fn test_scroll_up_uses_negative_pixels() {
        let map = commands_map();
        let cmd = map.get("scroll").expect("scroll command must exist");
        let mut args = HashMap::new();
        args.insert("direction".to_string(), json!("up"));
        args.insert("pixels".to_string(), json!(300));
        assert_eq!((cmd.tool_name_fn)(&args), "scroll_by");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["pixels"], json!(-300.0));
    }

    #[test]
    fn test_scroll_right_uses_mouse_wheel_tool() {
        let map = commands_map();
        let cmd = map.get("scroll").expect("scroll command must exist");
        let mut args = HashMap::new();
        args.insert("direction".to_string(), json!("right"));
        args.insert("pixels".to_string(), json!(200));
        assert_eq!((cmd.tool_name_fn)(&args), "browser_mouse_wheel");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["deltaX"], json!(200.0));
        assert_eq!(params["deltaY"], json!(0.0));
    }

    #[test]
    fn test_scroll_left_uses_negative_delta_x() {
        let map = commands_map();
        let cmd = map.get("scroll").expect("scroll command must exist");
        let mut args = HashMap::new();
        args.insert("direction".to_string(), json!("left"));
        args.insert("pixels".to_string(), json!(150));
        assert_eq!((cmd.tool_name_fn)(&args), "browser_mouse_wheel");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["deltaX"], json!(-150.0));
        assert_eq!(params["deltaY"], json!(0.0));
    }

    #[test]
    fn test_scroll_defaults_down_for_unknown_direction() {
        let map = commands_map();
        let cmd = map.get("scroll").expect("scroll command must exist");
        let mut args = HashMap::new();
        args.insert("direction".to_string(), json!("diagonal"));
        args.insert("pixels".to_string(), json!(100));
        assert_eq!((cmd.tool_name_fn)(&args), "scroll_by");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["pixels"], json!(100.0));
    }

    #[test]
    fn test_scroll_handles_case_insensitive_direction() {
        let map = commands_map();
        let cmd = map.get("scroll").expect("scroll command must exist");
        let mut args = HashMap::new();
        args.insert("direction".to_string(), json!("DOWN"));
        args.insert("pixels".to_string(), json!(500));
        assert_eq!((cmd.tool_name_fn)(&args), "scroll_by");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["pixels"], json!(500.0));
    }

    // -----------------------------------------------------------------------
    // Wait command tests
    // -----------------------------------------------------------------------

    #[test]
    fn test_wait_selector_uses_wait_for_selector_tool() {
        let map = commands_map();
        let cmd = map.get("wait").expect("wait command must exist");
        let mut args = HashMap::new();
        args.insert("target".to_string(), json!("e1"));
        assert_eq!((cmd.tool_name_fn)(&args), "wait_for_selector");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["selector"], "e1");
    }

    #[test]
    fn test_wait_selector_includes_default_timeout() {
        let map = commands_map();
        let cmd = map.get("wait").expect("wait command must exist");
        let mut args = HashMap::new();
        args.insert("target".to_string(), json!("#output"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["selector"], "#output");
        assert_eq!(params["timeoutMillis"], 30000);
    }

    #[test]
    fn test_wait_selector_respects_custom_timeout() {
        let map = commands_map();
        let cmd = map.get("wait").expect("wait command must exist");
        let mut args = HashMap::new();
        args.insert("target".to_string(), json!("#output"));
        args.insert("timeout".to_string(), json!("5000"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["selector"], "#output");
        assert_eq!(params["timeoutMillis"], 5000);
    }

    #[test]
    fn test_wait_milliseconds_uses_delay_tool() {
        let map = commands_map();
        let cmd = map.get("wait").expect("wait command must exist");
        let mut args = HashMap::new();
        args.insert("target".to_string(), json!(2000));
        assert_eq!((cmd.tool_name_fn)(&args), "delay");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["millis"], json!(2000));
    }

    #[test]
    fn test_wait_text_uses_wait_for_function_tool() {
        let map = commands_map();
        let cmd = map.get("wait").expect("wait command must exist");
        let mut args = HashMap::new();
        args.insert("text".to_string(), json!("Success"));
        assert_eq!((cmd.tool_name_fn)(&args), "wait_for_function");
        let params = (cmd.tool_params_fn)(&args);
        let func = params["pageFunction"].as_str().unwrap();
        assert!(func.contains("Success"));
        assert!(func.contains("document.body.innerText.includes"));
        assert!(!func.starts_with("() =>"));
        assert_eq!(params["timeoutMillis"], json!(30000));
    }

    #[test]
    fn test_wait_text_properly_json_escapes() {
        let map = commands_map();
        let cmd = map.get("wait").expect("wait command must exist");
        let mut args = HashMap::new();
        args.insert("text".to_string(), json!("it's \"done\""));
        assert_eq!((cmd.tool_name_fn)(&args), "wait_for_function");
        let params = (cmd.tool_params_fn)(&args);
        let func = params["pageFunction"].as_str().unwrap();
        // JSON escaping produces double-quoted string literals that are
        // valid JS.  The text should appear inside a JSON double-quoted
        // string inside the JS expression.
        assert!(func.contains(r#""it's \"done\"""#));
        assert!(func.contains("document.body.innerText.includes"));
        assert!(!func.starts_with("() =>"));
    }

    #[test]
    fn test_wait_url_uses_wait_for_page_tool() {
        let map = commands_map();
        let cmd = map.get("wait").expect("wait command must exist");
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("**/dashboard"));
        assert_eq!((cmd.tool_name_fn)(&args), "wait_for_page");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["url"], "**/dashboard");
        assert_eq!(params["timeoutMillis"], json!(30000));
    }

    #[test]
    fn test_wait_load_networkidle_uses_wait_for_function_tool() {
        let map = commands_map();
        let cmd = map.get("wait").expect("wait command must exist");
        let mut args = HashMap::new();
        args.insert("load".to_string(), json!("networkidle"));
        assert_eq!((cmd.tool_name_fn)(&args), "wait_for_function");
        let params = (cmd.tool_params_fn)(&args);
        let func = params["pageFunction"].as_str().unwrap();
        // networkidle now uses a tracking expression, not just readyState
        assert!(func.contains("__b4_ni"));
        assert!(func.contains("readyState"));
        assert_eq!(params["timeoutMillis"], json!(30000));
    }

    #[test]
    fn test_wait_load_domcontentloaded_uses_wait_for_function_tool() {
        let map = commands_map();
        let cmd = map.get("wait").expect("wait command must exist");
        let mut args = HashMap::new();
        args.insert("load".to_string(), json!("domcontentloaded"));
        assert_eq!((cmd.tool_name_fn)(&args), "wait_for_function");
        let params = (cmd.tool_params_fn)(&args);
        let func = params["pageFunction"].as_str().unwrap();
        assert_eq!(func, "document.readyState !== 'loading'");
        assert_eq!(params["timeoutMillis"], json!(30000));
    }

    #[test]
    fn test_wait_fn_uses_wait_for_function_tool() {
        let map = commands_map();
        let cmd = map.get("wait").expect("wait command must exist");
        let mut args = HashMap::new();
        args.insert("fn".to_string(), json!("window.myApp.ready === true"));
        assert_eq!((cmd.tool_name_fn)(&args), "wait_for_function");
        let params = (cmd.tool_params_fn)(&args);
        let func = params["pageFunction"].as_str().unwrap();
        assert_eq!(func, "window.myApp.ready === true");
        assert_eq!(params["timeoutMillis"], json!(30000));
    }

    #[test]
    fn test_wait_command_is_not_hidden() {
        let map = commands_map();
        let cmd = map.get("wait").expect("wait command must exist");
        assert!(!cmd.hidden);
    }

    #[test]
    fn test_wait_command_has_all_options() {
        let map = commands_map();
        let cmd = map.get("wait").expect("wait command must exist");
        let option_names: Vec<&str> = cmd.options.iter().map(|o| o.name).collect();
        assert!(option_names.contains(&"text"));
        assert!(option_names.contains(&"url"));
        assert!(option_names.contains(&"load"));
        assert!(option_names.contains(&"fn"));
    }

    #[test]
    fn test_wait_no_args_uses_wait_for_selector_with_empty_selector() {
        let map = commands_map();
        let cmd = map.get("wait").expect("wait command must exist");
        let args = HashMap::new();
        assert_eq!((cmd.tool_name_fn)(&args), "wait_for_selector");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["selector"], "");
        assert_eq!(params["timeoutMillis"], 30000);
    }

    #[test]
    fn test_wait_batch_supported_is_true() {
        let map = commands_map();
        let cmd = map.get("wait").expect("wait command must exist");
        assert!(cmd.batch_supported);
    }

    #[test]
    fn test_wait_timeout_non_numeric_falls_back_to_default() {
        let map = commands_map();
        let cmd = map.get("wait").expect("wait command must exist");
        let mut args = HashMap::new();
        args.insert("target".to_string(), json!("#el"));
        args.insert("timeout".to_string(), json!("abc"));
        let params = (cmd.tool_params_fn)(&args);
        // Non-numeric timeout should fall back to the default 30000
        assert_eq!(params["timeoutMillis"], 30000);
        assert_eq!(params["selector"], "#el");
    }

    // -----------------------------------------------------------------------
    // Get command tests
    // -----------------------------------------------------------------------

    #[test]
    fn test_get_text_uses_select_first_text_or_null_tool() {
        let map = commands_map();
        let cmd = map.get("get").expect("get command must exist");
        let mut args = HashMap::new();
        args.insert("mode".to_string(), json!("text"));
        args.insert("selector".to_string(), json!("e5"));
        assert_eq!((cmd.tool_name_fn)(&args), "select_first_text_or_null");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["selector"], "e5");
    }

    #[test]
    fn test_get_html_uses_browser_evaluate_tool() {
        let map = commands_map();
        let cmd = map.get("get").expect("get command must exist");
        let mut args = HashMap::new();
        args.insert("mode".to_string(), json!("html"));
        args.insert("selector".to_string(), json!("e3"));
        assert_eq!((cmd.tool_name_fn)(&args), "browser_evaluate");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["expression"], "element => element.innerHTML");
        assert_eq!(params["ref"], "e3");
    }

    #[test]
    fn test_get_box_uses_bounding_box_tool() {
        let map = commands_map();
        let cmd = map.get("get").expect("get command must exist");
        let mut args = HashMap::new();
        args.insert("mode".to_string(), json!("box"));
        args.insert("selector".to_string(), json!("e2"));
        assert_eq!((cmd.tool_name_fn)(&args), "bounding_box");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["selector"], "e2");
    }

    #[test]
    fn test_get_styles_uses_browser_evaluate_tool() {
        let map = commands_map();
        let cmd = map.get("get").expect("get command must exist");
        let mut args = HashMap::new();
        args.insert("mode".to_string(), json!("styles"));
        args.insert("selector".to_string(), json!("e9"));
        assert_eq!((cmd.tool_name_fn)(&args), "browser_evaluate");
        let params = (cmd.tool_params_fn)(&args);
        let expr = params["expression"].as_str().unwrap();
        assert!(expr.contains("getComputedStyle"));
        assert!(expr.contains("getPropertyValue"));
        assert!(!expr.contains("`"));
        assert_eq!(params["ref"], "e9");
    }

    #[test]
    fn test_get_property_uses_select_first_property_value_or_null_tool() {
        let map = commands_map();
        let cmd = map.get("get").expect("get command must exist");
        let mut args = HashMap::new();
        args.insert("mode".to_string(), json!("property"));
        args.insert("selector".to_string(), json!("e10"));
        args.insert("name".to_string(), json!("value"));
        assert_eq!(
            (cmd.tool_name_fn)(&args),
            "select_first_property_value_or_null"
        );
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["selector"], "e10");
        assert_eq!(params["propName"], "value");
    }

    #[test]
    fn test_get_attr_uses_select_first_attribute_or_null_tool() {
        let map = commands_map();
        let cmd = map.get("get").expect("get command must exist");
        let mut args = HashMap::new();
        args.insert("mode".to_string(), json!("attr"));
        args.insert("selector".to_string(), json!("e10"));
        args.insert("name".to_string(), json!("href"));
        assert_eq!((cmd.tool_name_fn)(&args), "select_first_attribute_or_null");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["selector"], "e10");
        assert_eq!(params["attrName"], "href");
    }

    #[test]
    fn test_get_defaults_to_text_for_unknown_mode() {
        let map = commands_map();
        let cmd = map.get("get").expect("get command must exist");
        let mut args = HashMap::new();
        args.insert("mode".to_string(), json!("unknown"));
        args.insert("selector".to_string(), json!("e1"));
        assert_eq!((cmd.tool_name_fn)(&args), "select_first_text_or_null");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["selector"], "e1");
    }

    #[test]
    fn test_get_handles_case_insensitive_mode() {
        let map = commands_map();
        let cmd = map.get("get").expect("get command must exist");
        let mut args = HashMap::new();
        args.insert("mode".to_string(), json!("TEXT"));
        args.insert("selector".to_string(), json!("e5"));
        assert_eq!((cmd.tool_name_fn)(&args), "select_first_text_or_null");
    }

    #[test]
    fn test_get_text_with_css_selector() {
        let map = commands_map();
        let cmd = map.get("get").expect("get command must exist");
        let mut args = HashMap::new();
        args.insert("mode".to_string(), json!("text"));
        args.insert("selector".to_string(), json!(".price"));
        assert_eq!((cmd.tool_name_fn)(&args), "select_first_text_or_null");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["selector"], ".price");
    }

    #[test]
    fn test_get_html_with_id_selector() {
        let map = commands_map();
        let cmd = map.get("get").expect("get command must exist");
        let mut args = HashMap::new();
        args.insert("mode".to_string(), json!("html"));
        args.insert("selector".to_string(), json!("#main"));
        assert_eq!((cmd.tool_name_fn)(&args), "browser_evaluate");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["ref"], "#main");
    }

    #[test]
    fn test_get_command_is_not_hidden() {
        let map = commands_map();
        let cmd = map.get("get").expect("get command must exist");
        assert!(!cmd.hidden);
        assert_eq!(cmd.category, Category::Core);
        assert!(cmd.batch_supported);
    }

    #[test]
    fn test_get_command_has_three_args() {
        let map = commands_map();
        let cmd = map.get("get").expect("get command must exist");
        assert_eq!(cmd.args.len(), 3);
        assert_eq!(cmd.args[0].name, "mode");
        assert!(!cmd.args[0].optional);
        assert_eq!(cmd.args[1].name, "selector");
        assert!(!cmd.args[1].optional);
        assert_eq!(cmd.args[2].name, "name");
        assert!(cmd.args[2].optional);
    }

    #[test]
    fn test_get_command_has_only_text_mode_raw_option() {
        let map = commands_map();
        let cmd = map.get("get").expect("get command must exist");
        assert_eq!(cmd.options.len(), 1);
        assert_eq!(cmd.options[0].name, "raw");
        assert!(cmd.options[0].is_bool);
    }

    #[test]
    fn test_get_styles_expr_does_not_contain_template_literals() {
        let map = commands_map();
        let cmd = map.get("get").expect("get command must exist");
        let mut args = HashMap::new();
        args.insert("mode".to_string(), json!("styles"));
        args.insert("selector".to_string(), json!("e1"));
        let params = (cmd.tool_params_fn)(&args);
        let expr = params["expression"].as_str().unwrap();
        assert!(
            !expr.contains('`'),
            "JS expression must not use template literals"
        );
        assert!(
            !expr.contains("${"),
            "JS expression must not use template interpolation"
        );
    }

    #[test]
    fn test_scroll_command_is_not_hidden() {
        let map = commands_map();
        let cmd = map.get("scroll").expect("scroll command must exist");
        assert!(!cmd.hidden);
        assert_eq!(cmd.category, Category::Mouse);
    }

    // ---- htmlsnapshot tests ----

    #[test]
    fn test_commands_map_contains_html_snapshot_variants() {
        let map = commands_map();
        for expected in &[
            "htmlsnapshot",
            "htmlsnapshot-capture",
            "htmlsnapshot-get",
            "htmlsnapshot-get-all",
            "htmlsnapshot-query",
            "htmlsnapshot-export",
            "htmlsnapshot-summary",
            "htmlsnapshot-algorithms",
            "htmlsnapshot-grep",
            "htmlsnapshot-inspect",
            "htmlsnapshot-readability",
        ] {
            assert!(map.contains_key(*expected), "Missing command: {}", expected);
        }
    }

    #[test]
    fn test_html_snapshot_readability_params() {
        let map = commands_map();
        let cmd = map.get("htmlsnapshot-readability").unwrap();
        let args = HashMap::new();
        assert_eq!((cmd.tool_name_fn)(&args), "html_snapshot_readability");
        let params = (cmd.tool_params_fn)(&args);
        assert!(
            params.as_object().unwrap().is_empty(),
            "readability params should be empty without a url"
        );
    }

    #[test]
    fn test_html_snapshot_summary_algorithm_param() {
        let map = commands_map();
        let cmd = map.get("htmlsnapshot-summary").unwrap();
        let empty = HashMap::new();
        assert_eq!((cmd.tool_name_fn)(&empty), "html_snapshot_summary");

        // No --algorithm: the parameter must be omitted so the server picks its default.
        let params = (cmd.tool_params_fn)(&empty);
        assert!(params.get("algorithm").is_none());

        let mut args = HashMap::new();
        args.insert("algorithm".to_string(), json!("my-algo"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["algorithm"], json!("my-algo"));

        // An empty value is treated the same as "not provided".
        let mut args = HashMap::new();
        args.insert("algorithm".to_string(), json!(""));
        let params = (cmd.tool_params_fn)(&args);
        assert!(params.get("algorithm").is_none());
    }

    #[test]
    fn test_html_snapshot_algorithms_command_mapping() {
        let map = commands_map();
        let cmd = map.get("htmlsnapshot-algorithms").unwrap();
        let args = HashMap::new();
        assert_eq!((cmd.tool_name_fn)(&args), "html_snapshot_algorithms");
        let params = (cmd.tool_params_fn)(&args);
        assert!(
            params.as_object().unwrap().is_empty(),
            "algorithms takes no server parameters"
        );
    }

    #[test]
    fn test_html_snapshot_readability_url_param() {
        let map = commands_map();
        let cmd = map.get("htmlsnapshot-readability").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com/article"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["url"], "https://example.com/article");
    }

    #[test]
    fn test_html_snapshot_capture_params() {
        let map = commands_map();
        let cmd = map.get("htmlsnapshot").unwrap();
        let args = HashMap::new();
        assert_eq!((cmd.tool_name_fn)(&args), "html_snapshot_capture");
        let params = (cmd.tool_params_fn)(&args);
        assert!(
            params.as_object().unwrap().is_empty(),
            "capture params should be empty"
        );
    }

    #[test]
    fn test_html_snapshot_capture_explicit_params() {
        let map = commands_map();
        let cmd = map.get("htmlsnapshot-capture").unwrap();
        let args = HashMap::new();
        assert_eq!((cmd.tool_name_fn)(&args), "html_snapshot_capture");
        let params = (cmd.tool_params_fn)(&args);
        assert!(
            params.as_object().unwrap().is_empty(),
            "capture params should be empty"
        );
    }

    #[test]
    fn test_html_snapshot_capture_empty_params() {
        let map = commands_map();
        let cmd = map.get("htmlsnapshot").unwrap();
        let args = HashMap::new();
        assert_eq!((cmd.tool_name_fn)(&args), "html_snapshot_capture");
    }

    #[test]
    fn test_html_snapshot_get_text_params() {
        let map = commands_map();
        let cmd = map.get("htmlsnapshot-get").unwrap();
        let mut args = HashMap::new();
        args.insert("field".to_string(), json!("text"));
        args.insert("selector".to_string(), json!(".product"));
        assert_eq!((cmd.tool_name_fn)(&args), "html_snapshot_scrape");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["field"], "text");
        assert_eq!(params["selector"], ".product");
    }

    #[test]
    fn test_html_snapshot_get_html_defaults_selector_to_root() {
        let map = commands_map();
        let cmd = map.get("htmlsnapshot-get").unwrap();
        let mut args = HashMap::new();
        args.insert("field".to_string(), json!("html"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["field"], "html");
        assert_eq!(params["selector"], ":root");
    }

    #[test]
    fn test_html_snapshot_get_attr_params() {
        let map = commands_map();
        let cmd = map.get("htmlsnapshot-get").unwrap();
        let mut args = HashMap::new();
        args.insert("field".to_string(), json!("attr"));
        args.insert("selector".to_string(), json!(".product"));
        args.insert("name".to_string(), json!("data-id"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["field"], "attr");
        assert_eq!(params["selector"], ".product");
        assert_eq!(params["attrName"], "data-id");
    }

    #[test]
    fn test_html_snapshot_query_params() {
        let map = commands_map();
        let cmd = map.get("htmlsnapshot-query").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert(
            "sql".to_string(),
            json!("SELECT DOM_BASE_URI(DOM) AS url FROM DOM_LOAD_AND_SELECT('@url', ':root')"),
        );
        assert_eq!((cmd.tool_name_fn)(&args), "html_snapshot_query");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["url"], "https://example.com");
        assert!(params["sql"].as_str().unwrap().contains("@url"));
    }

    #[test]
    fn test_html_snapshot_query_output_file_has_a_short_alias() {
        // `-o` is the spelling the agent-facing `b4.run` workspace guard already
        // treats as a write destination (`B4CliToolExecutor`), and every other
        // command whose job is "put the payload somewhere" spells that alias `-o`
        // (crawl/scrape `--output`, screenshot/pdf `--filename`). The command
        // declares no other `-o`, so there is no ambiguity to resolve.
        let map = commands_map();
        let cmd = map.get("htmlsnapshot-query").unwrap();
        let output_file = cmd
            .options
            .iter()
            .find(|o| o.key() == "output-file")
            .expect("htmlsnapshot query should declare --output-file");

        assert_eq!(output_file.short, Some("o"));
    }

    /// `-o out.csv` must reach `outputFile`, not land in the positional `url`
    /// slot: `b4.run` was answering `unknown option -o for 'htmlsnapshot query'
    /// (the command takes 1 positional argument)` because the short was unknown.
    #[test]
    fn test_html_snapshot_query_binds_o_to_output_file() {
        let map = commands_map();
        let cmd = map.get("htmlsnapshot-query").unwrap();
        let (short_to_long, bool_opts) = crate::args::build_short_option_map(cmd.options);
        assert_eq!(
            short_to_long.get("o").map(String::as_str),
            Some("output-file"),
            "-o must resolve to --output-file on `htmlsnapshot query`"
        );
        let arg_names: Vec<&str> = cmd.args.iter().map(|arg| arg.name).collect();

        for argv in [
            vec![
                "htmlsnapshot-query",
                "--sql",
                "@q.sql",
                "--format",
                "csv",
                "-o",
                "out.csv",
            ],
            vec!["htmlsnapshot-query", "--sql", "@q.sql", "--format", "csv", "-o=out.csv"],
            vec![
                "htmlsnapshot-query",
                "--sql",
                "@q.sql",
                "--format",
                "csv",
                "--output-file",
                "out.csv",
            ],
        ] {
            let raw: Vec<String> = argv.iter().map(|token| token.to_string()).collect();
            let parsed = crate::args::parse_raw_args(&raw, Some(&short_to_long), Some(&bool_opts));
            let args = crate::args::build_command_args(
                &parsed,
                &arg_names,
                crate::args::COMMAND_ARG_ALIASES,
            )
            .unwrap_or_else(|err| panic!("{argv:?} must parse: {err}"));
            let params = (cmd.tool_params_fn)(&args);

            assert_eq!(
                params["outputFile"],
                json!("out.csv"),
                "{argv:?} must bind the output file, with no stray positional"
            );
            assert_eq!(params["format"], json!("csv"), "{argv:?}");
            assert_eq!(params["url"], json!(""), "{argv:?} must not swallow the path");
        }
    }

    #[test]
    fn test_html_snapshot_export_params() {
        let map = commands_map();
        let cmd = map.get("htmlsnapshot-export").unwrap();
        let mut args = HashMap::new();
        args.insert("file".to_string(), json!("snapshot.html"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["file"], "snapshot.html");
        assert!(params.get("clean").is_none());
    }

    #[test]
    fn test_html_snapshot_export_clean_params() {
        let map = commands_map();
        let cmd = map.get("htmlsnapshot-export").unwrap();
        let mut args = HashMap::new();
        args.insert("file".to_string(), json!("snapshot.html"));
        args.insert("clean".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["file"], "snapshot.html");
        assert_eq!(params["clean"], true);
    }

    #[test]
    fn test_is_element_reference_matches_e_notation() {
        assert!(is_element_reference("e5"));
        assert!(is_element_reference("e15"));
        assert!(is_element_reference("backend:15"));
        assert!(is_element_reference("backend:7"));
        assert!(!is_element_reference(".my-class"));
        assert!(!is_element_reference("#my-id"));
        assert!(!is_element_reference("div.content"));
        assert!(!is_element_reference(":root"));
        assert!(!is_element_reference(""));
    }

    #[test]
    fn test_html_snapshot_commands_are_snapshot_category() {
        let map = commands_map();
        for name in &[
            "htmlsnapshot",
            "htmlsnapshot-capture",
            "htmlsnapshot-get",
            "htmlsnapshot-get-all",
            "htmlsnapshot-query",
            "htmlsnapshot-export",
            "htmlsnapshot-summary",
            "htmlsnapshot-algorithms",
            "htmlsnapshot-grep",
            "htmlsnapshot-inspect",
            "htmlsnapshot-readability",
        ] {
            let cmd = map.get(*name).unwrap();
            assert_eq!(cmd.category, Category::Snapshot);
        }
    }

    // -------------------------------------------------------------------
    // htmlsnapshot-get-all tests
    // -------------------------------------------------------------------

    #[test]
    fn test_html_snapshot_get_all_text_params() {
        let map = commands_map();
        let cmd = map.get("htmlsnapshot-get-all").unwrap();
        let mut args = HashMap::new();
        args.insert("field".to_string(), json!("text"));
        args.insert("selector".to_string(), json!(".product"));
        assert_eq!((cmd.tool_name_fn)(&args), "html_snapshot_scrape_all");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["field"], "text");
        assert_eq!(params["selector"], ".product");
    }

    #[test]
    fn test_html_snapshot_get_all_html_defaults_selector_to_root() {
        let map = commands_map();
        let cmd = map.get("htmlsnapshot-get-all").unwrap();
        let mut args = HashMap::new();
        args.insert("field".to_string(), json!("html"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["field"], "html");
        assert_eq!(params["selector"], ":root");
    }

    #[test]
    fn test_html_snapshot_get_all_attr_params() {
        let map = commands_map();
        let cmd = map.get("htmlsnapshot-get-all").unwrap();
        let mut args = HashMap::new();
        args.insert("field".to_string(), json!("attr"));
        args.insert("selector".to_string(), json!(".product"));
        args.insert("name".to_string(), json!("data-id"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["field"], "attr");
        assert_eq!(params["selector"], ".product");
        assert_eq!(params["attrName"], "data-id");
    }

    #[test]
    fn test_html_snapshot_get_all_with_offset_and_limit() {
        let map = commands_map();
        let cmd = map.get("htmlsnapshot-get-all").unwrap();
        let mut args = HashMap::new();
        args.insert("field".to_string(), json!("text"));
        args.insert("selector".to_string(), json!("h2 a"));
        args.insert("offset".to_string(), json!("10"));
        args.insert("limit".to_string(), json!("5"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["field"], "text");
        assert_eq!(params["offset"], 10);
        assert_eq!(params["limit"], 5);
    }

    #[test]
    fn test_html_snapshot_get_all_rejects_invalid_offset() {
        let map = commands_map();
        let cmd = map.get("htmlsnapshot-get-all").unwrap();
        let mut args = HashMap::new();
        args.insert("field".to_string(), json!("text"));
        args.insert("offset".to_string(), json!("abc"));
        let params = (cmd.tool_params_fn)(&args);
        assert!(
            params.get("offset").is_none(),
            "non-numeric offset should be ignored"
        );
    }

    #[test]
    fn test_html_snapshot_get_all_rejects_invalid_limit() {
        let map = commands_map();
        let cmd = map.get("htmlsnapshot-get-all").unwrap();
        let mut args = HashMap::new();
        args.insert("field".to_string(), json!("text"));
        args.insert("limit".to_string(), json!("xyz"));
        let params = (cmd.tool_params_fn)(&args);
        assert!(
            params.get("limit").is_none(),
            "non-numeric limit should be ignored"
        );
    }

    // -------------------------------------------------------------------
    // htmlsnapshot --expires (read the stored snapshot instead of the live page)
    // -------------------------------------------------------------------

    /// Every read of the family exposes `--expires`, by its long name and its `-expires` alias.
    #[test]
    fn test_every_htmlsnapshot_read_command_accepts_expires() {
        let map = commands_map();
        for name in &[
            "htmlsnapshot-get",
            "htmlsnapshot-get-all",
            "htmlsnapshot-query",
            "htmlsnapshot-export",
            "htmlsnapshot-summary",
            "htmlsnapshot-grep",
            "htmlsnapshot-inspect",
            "htmlsnapshot-readability",
        ] {
            let cmd = map.get(*name).unwrap();
            let option = cmd
                .options
                .iter()
                .find(|o| o.key() == "expires")
                .unwrap_or_else(|| panic!("{name} must expose --expires"));
            assert!(!option.is_bool, "{name}: --expires takes a value");
            // `-expires` is the spelling load options use (`goto "url -expires 1d"`), and
            // `build_short_option_map` maps it onto the same key as `--expires`.  Asserted on the
            // field, not through that helper: `commands.rs` is also compiled as part of the library
            // target, which does not declare the `args` module.
            assert_eq!(
                option.short,
                Some("expires"),
                "{name}: `-expires 1d` must resolve to the same option as `--expires 1d`"
            );
        }
    }

    /// The capture command always writes the live document — `--expires` has no meaning there.
    #[test]
    fn test_htmlsnapshot_capture_has_no_expires_option() {
        let map = commands_map();
        for name in &["htmlsnapshot", "htmlsnapshot-capture"] {
            let cmd = map.get(*name).unwrap();
            assert!(
                !cmd.options.iter().any(|o| o.key() == "expires"),
                "{name} captures by definition and must not advertise --expires"
            );
        }
    }

    /// `grep` runs its search through `scrape` / `scrape_all` / `export`, so its option map is a
    /// pass-through and `expires` must survive it.
    #[test]
    fn test_htmlsnapshot_grep_forwards_expires() {
        let map = commands_map();
        let cmd = map.get("htmlsnapshot-grep").unwrap();
        let args = HashMap::from([
            ("pattern".to_string(), json!("price")),
            ("expires".to_string(), json!("1d")),
        ]);
        assert_eq!((cmd.tool_params_fn)(&args)["expires"], json!("1d"));
    }

    /// `--expires` reaches the tool call as the backend's `expires` argument, and stays absent when
    /// the caller did not pass it (the backend's own default is `0s`).
    #[test]
    fn test_htmlsnapshot_read_commands_forward_expires() {
        let map = commands_map();
        let cases: Vec<(&str, HashMap<String, Value>)> = vec![
            (
                "htmlsnapshot-get",
                HashMap::from([
                    ("field".to_string(), json!("text")),
                    ("selector".to_string(), json!("h1")),
                ]),
            ),
            (
                "htmlsnapshot-get-all",
                HashMap::from([
                    ("field".to_string(), json!("text")),
                    ("selector".to_string(), json!("h1")),
                ]),
            ),
            (
                "htmlsnapshot-query",
                HashMap::from([("sql".to_string(), json!("SELECT 1"))]),
            ),
            ("htmlsnapshot-export", HashMap::new()),
            ("htmlsnapshot-summary", HashMap::new()),
            (
                "htmlsnapshot-inspect",
                HashMap::from([("selector".to_string(), json!(".card"))]),
            ),
            ("htmlsnapshot-readability", HashMap::new()),
        ];

        for (name, base_args) in cases {
            let cmd = map.get(name).unwrap();

            let mut without = base_args.clone();
            without.insert("expires".to_string(), json!("1d"));
            assert_eq!(
                (cmd.tool_params_fn)(&without)["expires"],
                json!("1d"),
                "{name} must forward --expires"
            );

            let with_default = (cmd.tool_params_fn)(&base_args);
            assert!(
                with_default.get("expires").is_none(),
                "{name} must not invent an expires value when the caller passed none"
            );
        }
    }

    // -------------------------------------------------------------------
    // snapshot --limit and --no-compact tests
    // -------------------------------------------------------------------

    #[test]
    fn test_snapshot_no_compact_sends_false() {
        let map = commands_map();
        let cmd = map.get("snapshot").unwrap();
        let mut args = HashMap::new();
        args.insert("no-compact".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(
            params["compact"], false,
            "--no-compact should send compact=false"
        );
    }

    #[test]
    fn test_snapshot_no_compact_overrides_compact_flag() {
        let map = commands_map();
        let cmd = map.get("snapshot").unwrap();
        let mut args = HashMap::new();
        args.insert("no-compact".to_string(), json!(true));
        args.insert("compact".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(
            params["compact"], false,
            "--no-compact should take precedence over --compact"
        );
    }

    // -------------------------------------------------------------------
    // generate-locator tests
    // -------------------------------------------------------------------

    #[test]
    fn test_generate_locator_exists_and_not_hidden() {
        let map = commands_map();
        let cmd = map.get("generate-locator").unwrap();
        assert!(
            !cmd.hidden,
            "generate-locator should not be hidden from help"
        );
        assert!(
            !cmd.batch_supported,
            "generate-locator should not support batch mode"
        );
    }

    #[test]
    fn test_generate_locator_category_is_core() {
        let map = commands_map();
        let cmd = map.get("generate-locator").unwrap();
        assert_eq!(cmd.category, Category::Core);
    }

    #[test]
    fn test_generate_locator_args() {
        let map = commands_map();
        let cmd = map.get("generate-locator").unwrap();
        assert_eq!(cmd.args.len(), 1);
        assert_eq!(cmd.args[0].name, "ref");
        assert!(!cmd.args[0].optional, "ref argument should be required");
    }

    #[test]
    fn test_generate_locator_uses_browser_generate_locator_tool() {
        let map = commands_map();
        let cmd = map.get("generate-locator").unwrap();
        assert_eq!(
            (cmd.tool_name_fn)(&HashMap::new()),
            "browser_generate_locator"
        );
    }

    #[test]
    fn test_generate_locator_params_with_e_ref() {
        let map = commands_map();
        let cmd = map.get("generate-locator").unwrap();
        let mut args = HashMap::new();
        args.insert("ref".to_string(), json!("e5"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["ref"], "e5");
        // No embedded JS expression — the backend handles selector generation
        assert!(params.get("expression").is_none());
    }

    #[test]
    fn test_generate_locator_params_with_backend_ref() {
        let map = commands_map();
        let cmd = map.get("generate-locator").unwrap();
        let mut args = HashMap::new();
        args.insert("ref".to_string(), json!("backend:15"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["ref"], "backend:15");
    }

    #[test]
    fn test_generate_locator_params_with_css_selector() {
        let map = commands_map();
        let cmd = map.get("generate-locator").unwrap();
        let mut args = HashMap::new();
        args.insert("ref".to_string(), json!(".product-card"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["ref"], ".product-card");
    }

    // -------------------------------------------------------------------
    // snapshot filter option tests
    // -------------------------------------------------------------------

    #[test]
    fn test_snapshot_interactive_flag() {
        let map = commands_map();
        let cmd = map.get("snapshot").unwrap();
        let mut args = HashMap::new();
        args.insert("interactive".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["interactive"], true);
    }

    #[test]
    fn test_snapshot_urls_flag() {
        let map = commands_map();
        let cmd = map.get("snapshot").unwrap();
        let mut args = HashMap::new();
        args.insert("urls".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["urls"], true);
    }

    #[test]
    fn test_snapshot_compact_flag() {
        let map = commands_map();
        let cmd = map.get("snapshot").unwrap();
        let mut args = HashMap::new();
        args.insert("compact".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["compact"], true);
    }

    #[test]
    fn test_snapshot_depth_param() {
        let map = commands_map();
        let cmd = map.get("snapshot").unwrap();
        let mut args = HashMap::new();
        args.insert("depth".to_string(), json!("3"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["depth"], 3);
    }

    #[test]
    fn test_snapshot_selector_param() {
        let map = commands_map();
        let cmd = map.get("snapshot").unwrap();
        let mut args = HashMap::new();
        args.insert("selector".to_string(), json!("#main"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["selector"], "#main");
    }

    #[test]
    fn test_snapshot_all_flags_compose() {
        let map = commands_map();
        let cmd = map.get("snapshot").unwrap();
        let mut args = HashMap::new();
        args.insert("boxes".to_string(), json!(true));
        args.insert("interactive".to_string(), json!(true));
        args.insert("urls".to_string(), json!(true));
        args.insert("compact".to_string(), json!(true));
        args.insert("depth".to_string(), json!("5"));
        args.insert("selector".to_string(), json!(".content"));
        args.insert("filename".to_string(), json!("out.yml"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["boxes"], true);
        assert_eq!(params["interactive"], true);
        assert_eq!(params["urls"], true);
        assert_eq!(params["compact"], true);
        assert_eq!(params["depth"], 5);
        assert_eq!(params["selector"], ".content");
        assert_eq!(params["filename"], "out.yml");
    }

    #[test]
    fn test_snapshot_depth_not_set_when_non_numeric() {
        let map = commands_map();
        let cmd = map.get("snapshot").unwrap();
        let mut args = HashMap::new();
        args.insert("depth".to_string(), json!("not-a-number"));
        let params = (cmd.tool_params_fn)(&args);
        assert!(params.get("depth").is_none());
    }

    #[test]
    fn test_snapshot_no_flags_backward_compat() {
        let map = commands_map();
        let cmd = map.get("snapshot").unwrap();
        let args: HashMap<String, Value> = HashMap::new();
        let params = (cmd.tool_params_fn)(&args);
        assert!(params.get("interactive").is_none());
        assert!(params.get("urls").is_none());
        assert!(params.get("compact").is_none());
        assert!(params.get("depth").is_none());
        assert!(params.get("selector").is_none());
    }

    #[test]
    fn test_snapshot_viewport_renamed_to_viewports_in_params() {
        let map = commands_map();
        let cmd = map.get("snapshot").unwrap();
        let mut args = HashMap::new();
        args.insert("viewport".to_string(), json!("0,2,4"));
        let params = (cmd.tool_params_fn)(&args);
        // Key should be renamed from "viewport" to "viewports"
        assert_eq!(
            params.get("viewports").and_then(|v| v.as_str()),
            Some("0,2,4"),
            "viewport key should be renamed to viewports"
        );
        assert!(
            params.get("viewport").is_none(),
            "viewport key should not be present"
        );
    }

    #[test]
    fn test_snapshot_viewport_range_in_params() {
        let map = commands_map();
        let cmd = map.get("snapshot").unwrap();
        let mut args = HashMap::new();
        args.insert("viewport".to_string(), json!("1-3"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(
            params.get("viewports").and_then(|v| v.as_str()),
            Some("1-3"),
            "viewport range should be passed through"
        );
    }

    #[test]
    fn test_snapshot_viewport_single_values_passed_through() {
        // Scroll-relative semantics: -v 0 (current screen), -v 1 (one below),
        // -v -1 (one above) — each must pass through to the server unchanged.
        let map = commands_map();
        let cmd = map.get("snapshot").unwrap();
        for viewport in ["0", "1", "-1"] {
            let mut args = HashMap::new();
            args.insert("viewport".to_string(), json!(viewport));
            let params = (cmd.tool_params_fn)(&args);
            assert_eq!(
                params.get("viewports").and_then(|v| v.as_str()),
                Some(viewport),
                "snapshot -v {viewport} should pass viewports through as a string"
            );
        }
    }

    // ---- screenshot viewport tests ----

    #[test]
    fn test_screenshot_viewport_single_value() {
        let map = commands_map();
        let cmd = map.get("screenshot").unwrap();
        let mut args = HashMap::new();
        args.insert("viewport".to_string(), json!("0"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(
            params.get("viewport").and_then(|v| v.as_i64()),
            Some(0),
            "viewport should be passed as integer"
        );
    }

    #[test]
    fn test_screenshot_viewport_range_value() {
        let map = commands_map();
        let cmd = map.get("screenshot").unwrap();
        let mut args = HashMap::new();
        args.insert("viewport".to_string(), json!("2"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(
            params.get("viewport").and_then(|v| v.as_i64()),
            Some(2),
            "viewport index 2 should be passed through"
        );
    }

    #[test]
    fn test_screenshot_viewport_not_set_by_default() {
        let map = commands_map();
        let cmd = map.get("screenshot").unwrap();
        let args = HashMap::new();
        let params = (cmd.tool_params_fn)(&args);
        assert!(
            params.get("viewport").is_none(),
            "viewport should not be set when not provided"
        );
    }

    #[test]
    fn test_screenshot_viewport_non_numeric_ignored() {
        let map = commands_map();
        let cmd = map.get("screenshot").unwrap();
        let mut args = HashMap::new();
        args.insert("viewport".to_string(), json!("abc"));
        let params = (cmd.tool_params_fn)(&args);
        assert!(
            params.get("viewport").is_none(),
            "non-numeric viewport should be ignored"
        );
    }

    #[test]
    fn test_screenshot_viewport_negative_allowed() {
        let map = commands_map();
        let cmd = map.get("screenshot").unwrap();
        let mut args = HashMap::new();
        args.insert("viewport".to_string(), json!("-1"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(
            params.get("viewport").and_then(|v| v.as_i64()),
            Some(-1),
            "negative viewport should be passed through for scroll-relative scrolling"
        );
    }

    #[test]
    fn test_screenshot_viewport_composes_with_ref() {
        let map = commands_map();
        let cmd = map.get("screenshot").unwrap();
        let mut args = HashMap::new();
        args.insert("viewport".to_string(), json!("0"));
        args.insert("ref".to_string(), json!("e5"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params.get("viewport").and_then(|v| v.as_i64()), Some(0));
        assert_eq!(params.get("ref").and_then(|v| v.as_str()), Some("e5"));
    }

    #[test]
    fn test_screenshot_has_viewport_option() {
        let map = commands_map();
        let cmd = map.get("screenshot").unwrap();
        let has_viewport_opt = cmd.options.iter().any(|o| o.name == "viewport");
        assert!(has_viewport_opt, "screenshot should have --viewport option");
        let has_v_short = cmd
            .options
            .iter()
            .any(|o| o.name == "viewport" && o.short == Some("v"));
        assert!(
            has_v_short,
            "screenshot --viewport should have -v short form"
        );
    }

    // ---- crawl command tests ----

    #[test]
    fn test_crawl_depth1_single_link_counts_as_a_new_page() {
        // The portal page is not part of a depth-1 result, so the one collected
        // page IS the discovered page — not a seed row.
        assert!(!crawl_collected_no_new_pages(1, 1, 1, 1));
        // Nothing collected: every link resolved back to a visited URL.
        assert!(crawl_collected_no_new_pages(1, 1, 0, 1));
    }

    #[test]
    fn test_crawl_deeper_round_counts_seed_pages_as_already_visited() {
        // Depth 2+ includes the seed pages, so one page for one seed is no new page.
        assert!(crawl_collected_no_new_pages(2, 1, 1, 1));
        assert!(!crawl_collected_no_new_pages(2, 1, 2, 1));
    }

    #[test]
    fn test_crawl_without_discovered_links_is_never_no_new_pages() {
        // No link was discovered: the empty-discovery path owns that diagnostic.
        assert!(!crawl_collected_no_new_pages(1, 0, 0, 1));
    }

    #[test]
    fn test_crawl_command_exists() {
        let map = commands_map();
        let cmd = map.get("crawl").expect("crawl command should exist");
        assert!(!cmd.hidden);
        assert_eq!(cmd.args.len(), 1);
        assert_eq!(cmd.args[0].name, "url");
        assert!(
            cmd.args[0].optional,
            "url should be optional when --seed-file is used"
        );
        assert_eq!(cmd.category, Category::Swarm);
    }

    #[test]
    fn test_crawl_params_basic() {
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["url"], "https://example.com");
        // Depth travels as the typed string so main.rs can reject a bad value;
        // build_crawl_server_params turns it into the server's Int.
        assert_eq!(params["depth"].as_str().unwrap(), "1");
    }

    #[test]
    fn test_crawl_params_with_depth_and_selector() {
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert("depth".to_string(), json!("3"));
        args.insert("out-link-selector".to_string(), json!("a.product"));
        args.insert("out-link-pattern".to_string(), json!("/product/"));
        args.insert("top-links".to_string(), json!("10"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["url"], "https://example.com");
        assert_eq!(params["depth"].as_str().unwrap(), "3");
        let args_str = params["args"].as_str().unwrap_or("");
        assert!(args_str.contains("-outLink \"a.product\""));
        assert!(args_str.contains("-outLinkPattern \"/product/\""));
        assert!(args_str.contains("-topLinks 10"));
    }

    #[test]
    fn test_crawl_params_rewrites_double_quoted_css_selector_values() {
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert(
            "out-link-selector".to_string(),
            json!("a[href*=\"catalogue\"]"),
        );
        let params = (cmd.tool_params_fn)(&args);
        let args_str = params["args"].as_str().unwrap_or("");
        // Inner double quotes are rewritten to the CSS-equivalent single quotes
        // so the token survives the backend's quote-only, no-unescape tokenizer.
        assert!(
            args_str.contains("-outLink \"a[href*='catalogue']\""),
            "unexpected args: {args_str}"
        );
        assert!(
            !args_str.contains("a[href*=") || args_str.contains("a[href*='catalogue']"),
            "selector must not be truncated at the inner quote: {args_str}"
        );
    }

    #[test]
    fn test_crawl_params_boolean_flags() {
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert("refresh".to_string(), json!(true));
        args.insert("parse".to_string(), json!(true));
        args.insert("ignore-url-query".to_string(), json!(true));
        args.insert("readonly".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        let args_str = params["args"].as_str().unwrap_or("");
        assert!(args_str.contains("-refresh"));
        assert!(args_str.contains("-parse"));
        assert!(args_str.contains("-ignoreUrlQuery"));
        assert!(args_str.contains("-readonly"));
    }

    #[test]
    fn test_crawl_params_args_passthrough() {
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert(
            "args".to_string(),
            json!("-nMaxRetry 5 -lazyFlush -interactLevel FAST"),
        );
        let params = (cmd.tool_params_fn)(&args);
        let args_str = params["args"].as_str().unwrap_or("");
        assert!(args_str.contains("-nMaxRetry 5 -lazyFlush -interactLevel FAST"));
    }

    #[test]
    fn test_crawl_params_args_always_present() {
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        let params = (cmd.tool_params_fn)(&args);
        // args is always present (even when empty) to avoid Kotlin non-null violation
        assert_eq!(params["args"].as_str().unwrap(), "");
    }

    #[test]
    fn test_crawl_tool_name() {
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let args = HashMap::new();
        assert_eq!((cmd.tool_name_fn)(&args), "crawl_submit");
    }

    #[test]
    fn test_crawl_has_parallel_option() {
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let parallel = cmd
            .options
            .iter()
            .find(|o| o.name == "parallel <n>")
            .expect("crawl must expose a --parallel option");
        assert!(!parallel.is_bool, "--parallel takes a tab count, not a flag");
    }

    #[test]
    fn test_crawl_params_parallel_passthrough() {
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert("parallel".to_string(), json!("6"));
        let params = (cmd.tool_params_fn)(&args);
        // Sent as the CLI spelling; main.rs translates it to the server's
        // `parallelTabs` (see build_crawl_server_params).
        assert_eq!(params["parallel"].as_str().unwrap(), "6");
        assert_eq!(params["depth"].as_str().unwrap(), "1");
    }

    #[test]
    fn test_crawl_params_parallel_absent_by_default() {
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        let params = (cmd.tool_params_fn)(&args);
        // Absent means "server default": the backend must not be told to run
        // with a budget the user never asked for.
        assert!(params.get("parallel").is_none());
    }

    /// `--timeout` was declared (and documented) but never copied into the
    /// params map, so `main.rs`'s `validate_crawl_timeout` and
    /// `build_crawl_server_params` both saw an absent value: the flag was
    /// accepted, validated against nothing, and every crawl ran on the
    /// server's 10-minute default.
    ///
    /// The test drives the *real* `tool_params_fn`: the previous coverage built
    /// the params map by hand, which is exactly the mistake that hid the gap.
    #[test]
    fn test_crawl_params_carry_the_declared_timeout_budget() {
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let timeout = cmd
            .options
            .iter()
            .find(|o| o.key() == "timeout")
            .expect("crawl must expose a --timeout option");
        assert!(!timeout.is_bool, "--timeout takes a duration, not a flag");

        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert("timeout".to_string(), json!("30m"));
        let params = (cmd.tool_params_fn)(&args);

        // The raw duration travels to main.rs, which converts it into the
        // backend's `taskTimeoutMillis`.
        assert_eq!(params["timeout"].as_str().unwrap(), "30m");
        assert_eq!(
            crawl_timeout_to_millis(params["timeout"].as_str().unwrap()),
            Some(1_800_000),
            "30m must become a 1 800 000 ms task budget"
        );
    }

    #[test]
    fn test_crawl_params_timeout_absent_by_default() {
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        let params = (cmd.tool_params_fn)(&args);
        // Absent = server default (10m). Sending a budget the user never asked
        // for would silently extend or shorten the crawl.
        assert!(params.get("timeout").is_none());
    }

    #[test]
    fn test_crawl_timeout_duration_readings() {
        // The documented readings: seconds as a bare number, and the
        // ms/s/m/h/d suffixes.
        assert_eq!(crawl_timeout_to_millis("900"), Some(900_000));
        assert_eq!(crawl_timeout_to_millis("30s"), Some(30_000));
        assert_eq!(crawl_timeout_to_millis("10m"), Some(600_000));
        assert_eq!(crawl_timeout_to_millis("1h"), Some(3_600_000));
        assert_eq!(crawl_timeout_to_millis("500ms"), Some(500));
        // Values main.rs must refuse: not a duration at all.
        assert_eq!(crawl_timeout_to_millis("soon"), None);
        assert_eq!(crawl_timeout_to_millis("2h"), Some(7_200_000)); // above the 1h cap — main.rs refuses it
        assert_eq!(crawl_timeout_to_millis(""), None);
    }

    /// `crawl --verbose` is read back out of the params by the completion
    /// report (`handle_crawl_submit`), so the option is dead unless the params
    /// builder carries it — the same defect class as `--timeout`.
    #[test]
    fn test_crawl_params_carry_verbose_for_the_completion_report() {
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert("verbose".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["verbose"], json!(true));

        let mut quiet = HashMap::new();
        quiet.insert("url".to_string(), json!("https://example.com"));
        assert!((cmd.tool_params_fn)(&quiet).get("verbose").is_none());
    }

    /// Every option a crawl/swarm command declares must be read by its
    /// `tool_params_fn`/`tool_name_fn` (or forwarded wholesale by a generic
    /// `for (k, v) in args` passthrough). `--timeout` and `crawl --verbose` were
    /// declared, documented, and silently dropped; this guard catches the next
    /// one at review time instead of at a user's expense.
    #[test]
    fn test_crawl_and_swarm_options_are_all_wired() {
        let source = include_str!("commands.rs");
        let mut checked = 0;
        for block in command_def_blocks(source) {
            let Some(name) = block_name(&block) else { continue };
            if !name.starts_with("crawl") && !name.starts_with("swarm") {
                continue;
            }
            let declared = declared_option_keys(&block);
            if declared.is_empty() {
                continue;
            }
            checked += 1;
            // A generic passthrough forwards every parsed key verbatim.
            if block.contains("for (k, v) in args") {
                continue;
            }
            let body = block
                .find("e2e_coverage")
                .map(|idx| &block[idx..])
                .unwrap_or(&block[..]);
            for key in declared {
                assert!(
                    body.contains(&format!("\"{key}\"")),
                    "'{name}' declares --{key} but its params builder never reads it"
                );
            }
        }
        assert!(
            checked >= 8,
            "the crawl/swarm audit matched only {checked} command definitions — \
             the block parser stopped working"
        );
    }

    /// Split the registry source into `CommandDef { … }` blocks.
    fn command_def_blocks(source: &str) -> Vec<String> {
        let mut blocks = Vec::new();
        for part in source.split("\n        CommandDef {").skip(1) {
            blocks.push(part.to_string());
        }
        blocks
    }

    /// The `name: "…"` of a registry block.
    fn block_name(block: &str) -> Option<&str> {
        let rest = block.split_once("name: \"")?.1;
        rest.split_once('"').map(|(name, _)| name)
    }

    /// The machine keys of every `OptionDef` declared in a registry block.
    fn declared_option_keys(block: &str) -> Vec<String> {
        let mut keys = Vec::new();
        let mut rest = block;
        while let Some((_, after)) = rest.split_once("OptionDef { name: \"") {
            let Some((name, tail)) = after.split_once('"') else { break };
            if let Some(key) = name.split(' ').next() {
                keys.push(key.to_string());
            }
            rest = tail;
        }
        keys
    }

    #[test]
    fn test_crawl_params_expires_and_priority() {
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert("expires".to_string(), json!("1h"));
        args.insert("priority".to_string(), json!("5"));
        args.insert("page-load-timeout".to_string(), json!("30s"));
        let params = (cmd.tool_params_fn)(&args);
        let args_str = params["args"].as_str().unwrap_or("");
        assert!(args_str.contains("-expires 1h"));
        assert!(args_str.contains("-priority 5"));
        assert!(args_str.contains("-pageLoadTimeout 30s"));
    }

    #[test]
    fn test_crawl_params_with_seed_file() {
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let mut args = HashMap::new();
        args.insert("seed-file".to_string(), json!("urls.txt"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["seedFile"].as_str().unwrap(), "urls.txt");
    }

    #[test]
    fn test_crawl_params_with_sql() {
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert(
            "sql".to_string(),
            json!("SELECT DOM_FIRST_TEXT(DOM, 'h1') FROM DOM_LOAD_AND_SELECT(@url, ':root')"),
        );
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(
            params["sql"].as_str().unwrap(),
            "SELECT DOM_FIRST_TEXT(DOM, 'h1') FROM DOM_LOAD_AND_SELECT(@url, ':root')"
        );
    }

    #[test]
    fn test_crawl_params_with_sql_stdin_and_base64() {
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let mut args = HashMap::new();
        args.insert("sql-stdin".to_string(), json!(true));
        args.insert("sql-base64".to_string(), json!("U0VMRUNUIDE="));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["sqlStdin"].as_bool().unwrap(), true);
        assert_eq!(params["sqlBase64"].as_str().unwrap(), "U0VMRUNUIDE=");
    }

    #[test]
    fn test_crawl_params_with_format_and_output() {
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert("format".to_string(), json!("csv"));
        args.insert("output".to_string(), json!("results.csv"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["format"].as_str().unwrap(), "csv");
        assert_eq!(params["output"].as_str().unwrap(), "results.csv");
    }

    #[test]
    fn test_crawl_params_url_optional_with_seed_file() {
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        // No url provided, only seed-file — should still produce valid params
        let mut args = HashMap::new();
        args.insert("seed-file".to_string(), json!("urls.txt"));
        args.insert("depth".to_string(), json!("0"));
        let params = (cmd.tool_params_fn)(&args);
        assert!(params.get("url").is_none()); // url not set
        assert_eq!(params["seedFile"].as_str().unwrap(), "urls.txt");
        assert_eq!(params["depth"].as_str().unwrap(), "0");
    }

    #[test]
    fn test_crawl_params_seed_file_with_load_options() {
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let mut args = HashMap::new();
        args.insert("seed-file".to_string(), json!("urls.txt"));
        args.insert("refresh".to_string(), json!(true));
        args.insert("parse".to_string(), json!(true));
        args.insert("expires".to_string(), json!("2h"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["seedFile"].as_str().unwrap(), "urls.txt");
        let args_str = params["args"].as_str().unwrap_or("");
        assert!(args_str.contains("-refresh"));
        assert!(args_str.contains("-parse"));
        assert!(args_str.contains("-expires 2h"));
    }

    #[test]
    fn test_crawl_params_bare_duration_gets_a_seconds_unit() {
        // The backend reads a bare number as milliseconds, so a bare number has to
        // leave the CLI with the unit attached: `--page-load-timeout 30` is the
        // documented 30 seconds, not 30 milliseconds.
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert("page-load-timeout".to_string(), json!("30"));
        args.insert("expires".to_string(), json!("5"));
        let params = (cmd.tool_params_fn)(&args);
        let args_str = params["args"].as_str().unwrap_or("");
        assert!(args_str.contains("-pageLoadTimeout 30s"), "got: {args_str}");
        assert!(args_str.contains("-expires 5s"), "got: {args_str}");
    }

    #[test]
    fn test_crawl_params_keeps_an_explicit_duration_unit() {
        let map = commands_map();
        let cmd = map.get("crawl").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert("page-load-timeout".to_string(), json!("1500ms"));
        args.insert("expires".to_string(), json!("1h"));
        let params = (cmd.tool_params_fn)(&args);
        let args_str = params["args"].as_str().unwrap_or("");
        assert!(args_str.contains("-pageLoadTimeout 1500ms"), "got: {args_str}");
        assert!(args_str.contains("-expires 1h"), "got: {args_str}");
    }

    // ---- crawl subcommand tests ----

    #[test]
    fn test_crawl_status_command_exists() {
        let map = commands_map();
        let cmd = map
            .get("crawl-status")
            .expect("crawl-status command should exist");
        assert!(!cmd.hidden);
        assert_eq!(cmd.args.len(), 1);
        assert_eq!(cmd.args[0].name, "id");
        assert!(!cmd.args[0].optional);
        assert_eq!(cmd.category, Category::Swarm);
    }

    #[test]
    fn test_crawl_result_command_exists() {
        let map = commands_map();
        let cmd = map
            .get("crawl-result")
            .expect("crawl-result command should exist");
        assert!(!cmd.hidden);
        assert_eq!(cmd.args.len(), 1);
        assert_eq!(cmd.args[0].name, "id");
        assert!(!cmd.args[0].optional);
        assert_eq!(cmd.category, Category::Swarm);
    }

    #[test]
    fn test_crawl_cancel_command_exists() {
        let map = commands_map();
        let cmd = map
            .get("crawl-cancel")
            .expect("crawl-cancel command should exist");
        assert!(!cmd.hidden);
        assert_eq!(cmd.args.len(), 1);
        assert_eq!(cmd.args[0].name, "id");
        assert!(!cmd.args[0].optional);
        assert_eq!(cmd.category, Category::Swarm);
    }

    #[test]
    fn test_crawl_clear_command_exists() {
        let map = commands_map();
        let cmd = map
            .get("crawl-clear")
            .expect("crawl-clear command should exist");
        assert!(!cmd.hidden);
        assert!(cmd.args.is_empty());
        assert_eq!(cmd.options.len(), 1);
        assert_eq!(cmd.options[0].name, "all");
        assert_eq!(cmd.category, Category::Swarm);
    }

    /// `crawl clear --all` is read back out of the params by
    /// `handle_crawl_clear`; an empty builder made the flag a no-op whose
    /// "clear everything" promise silently degraded to "clear terminal tasks".
    #[test]
    fn test_crawl_clear_params_carry_the_all_flag() {
        let map = commands_map();
        let cmd = map.get("crawl-clear").unwrap();
        let mut args = HashMap::new();
        args.insert("all".to_string(), json!(true));
        assert_eq!((cmd.tool_params_fn)(&args)["all"], json!(true));

        let mut plain = HashMap::new();
        plain.insert("all".to_string(), json!(false));
        assert!((cmd.tool_params_fn)(&plain).get("all").is_none());
    }

    #[test]
    fn test_crawl_list_command_exists() {
        let map = commands_map();
        let cmd = map
            .get("crawl-list")
            .expect("crawl-list command should exist");
        assert!(!cmd.hidden);
        assert!(cmd.args.is_empty());
        assert_eq!(cmd.category, Category::Swarm);
    }

    #[test]
    fn test_agent_list_limit_and_offset_parsed() {
        let map = commands_map();
        let cmd = map.get("agent-list").unwrap();
        let mut args = HashMap::new();
        args.insert("limit".to_string(), json!("5"));
        args.insert("offset".to_string(), json!("10"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["limit"], json!(5));
        assert_eq!(params["offset"], json!(10));
    }

    #[test]
    fn test_agent_list_clear_flag() {
        let map = commands_map();
        let cmd = map.get("agent-list").unwrap();
        let mut args = HashMap::new();
        args.insert("clear".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["clear"], json!(true));
    }

    #[test]
    fn test_crawl_list_limit_and_offset_parsed() {
        let map = commands_map();
        let cmd = map.get("crawl-list").unwrap();
        let mut args = HashMap::new();
        args.insert("limit".to_string(), json!("5"));
        args.insert("offset".to_string(), json!("10"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["limit"], json!(5));
        assert_eq!(params["offset"], json!(10));
    }

    #[test]
    fn test_crawl_list_clear_flag() {
        let map = commands_map();
        let cmd = map.get("crawl-list").unwrap();
        let mut args = HashMap::new();
        args.insert("clear".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["clear"], json!(true));
    }

    #[test]
    fn test_crawl_status_params() {
        let map = commands_map();
        let cmd = map.get("crawl-status").unwrap();
        let mut args = HashMap::new();
        args.insert("id".to_string(), json!("task-123"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["id"].as_str().unwrap(), "task-123");
    }

    /// `crawl status` / `crawl result` print a human summary on stderr and the
    /// raw record on stdout; `--json` is the envelope scripts asked for, and it
    /// only exists if the params builder carries the flag.
    #[test]
    fn test_crawl_status_and_result_carry_the_json_envelope_flag() {
        let map = commands_map();
        for name in ["crawl-status", "crawl-result"] {
            let cmd = map.get(name).unwrap();
            assert!(
                cmd.options.iter().any(|option| option.key() == "json"),
                "{name} must declare a --json option"
            );
            let mut args = HashMap::new();
            args.insert("id".to_string(), json!("task-123"));
            args.insert("json".to_string(), json!(true));
            let params = (cmd.tool_params_fn)(&args);
            assert_eq!(params["json"], json!(true), "{name} must carry --json");
            assert_eq!(params["id"], json!("task-123"));

            let mut plain = HashMap::new();
            plain.insert("id".to_string(), json!("task-123"));
            assert!(
                (cmd.tool_params_fn)(&plain).get("json").is_none(),
                "{name} must not request the envelope unless asked"
            );
        }
    }

    #[test]
    fn test_crawl_result_params() {
        let map = commands_map();
        let cmd = map.get("crawl-result").unwrap();
        let mut args = HashMap::new();
        args.insert("id".to_string(), json!("task-456"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["id"].as_str().unwrap(), "task-456");
    }

    #[test]
    fn test_crawl_resume_command_exists() {
        let map = commands_map();
        let cmd = map.get("crawl-resume").expect("crawl-resume command should exist");
        assert!(!cmd.hidden);
        assert_eq!(cmd.category, Category::Swarm);
        assert!(!cmd.batch_supported);
        assert_eq!(cmd.args.len(), 1);
        assert_eq!(cmd.args[0].name, "id");
        assert!(!cmd.args[0].optional);
        assert_eq!(cmd.e2e_coverage, E2eCoverage::Tested);
    }

    #[test]
    fn test_crawl_resume_tool_name_is_empty() {
        // REST-based command: dispatch happens in main.rs, so no MCP tool name
        // may be sent (see the "REST-based commands (swarm, crawl)" note).
        let map = commands_map();
        let cmd = map.get("crawl-resume").unwrap();
        let args = HashMap::new();
        assert_eq!((cmd.tool_name_fn)(&args), "");
    }

    #[test]
    fn test_crawl_resume_has_expected_options() {
        let map = commands_map();
        let cmd = map.get("crawl-resume").unwrap();
        let names: Vec<&str> = cmd.options.iter().map(|o| o.name).collect();
        assert_eq!(names, vec!["force", "retry-failed", "background", "verbose"]);
        let shorts: Vec<Option<&str>> = cmd.options.iter().map(|o| o.short).collect();
        assert_eq!(
            shorts,
            vec![Some("f"), None, Some("bg"), None],
            "--force/-f and --background/-bg are the shortcuts; --retry-failed has no short form"
        );
        assert!(cmd.options.iter().all(|o| o.is_bool));
    }

    /// A short name must identify exactly one option *within a command*: the
    /// short→long map is keyed by the short alone, so a second declaration would
    /// silently resolve `-x` to whichever option the map inserted last.
    ///
    /// Reuse across commands is fine and intentional — shorts are resolved from
    /// the invoked command's own option table: `-o` is `--output` on
    /// crawl/scrape, `--filename` on screenshot/pdf, `--output-file` on
    /// `htmlsnapshot query`, and `--only-matching` on the grep commands.
    #[test]
    fn test_a_short_option_names_one_option_per_command() {
        for cmd in all_commands() {
            let mut seen: HashMap<&str, &str> = HashMap::new();
            for opt in cmd.options {
                let Some(short) = opt.short else { continue };
                if let Some(previous) = seen.insert(short, opt.key()) {
                    panic!(
                        "'{}' uses -{short} for both --{previous} and --{}; \
                         the short form would be ambiguous",
                        cmd.name,
                        opt.key()
                    );
                }
            }
        }
    }

    /// A two-dash spelling of a multi-character short (`--bg` = `--background`;
    /// see `args::parse_raw_args`) resolves to that option's long name, so no
    /// command may declare a long option whose key is also another of its
    /// options' multi-character short name — the two spellings would collide.
    #[test]
    fn test_no_long_option_collides_with_a_multi_character_short() {
        for cmd in all_commands() {
            let long_keys: Vec<&str> = cmd.options.iter().map(|o| o.key()).collect();
            for opt in cmd.options {
                let Some(short) = opt.short else { continue };
                if short.chars().count() < 2 || short == opt.key() {
                    continue;
                }
                assert!(
                    !long_keys.contains(&short),
                    "'{}' declares --{short} and also uses -{short} for --{}; \
                     `--{short}` would be ambiguous",
                    cmd.name,
                    opt.key()
                );
            }
        }
    }

    #[test]
    fn test_crawl_resume_params_id_only() {
        let map = commands_map();
        let cmd = map.get("crawl-resume").unwrap();
        let mut args = HashMap::new();
        args.insert("id".to_string(), json!("task-789"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["id"].as_str().unwrap(), "task-789");
        // Absent flags stay absent so the handler's `unwrap_or(false)` defaults
        // apply (the sibling crawl-* commands never send false booleans).
        assert!(params.get("force").is_none());
        assert!(params.get("retryFailed").is_none());
        assert!(params.get("background").is_none());
        assert!(params.get("verbose").is_none());
    }

    #[test]
    fn test_crawl_resume_params_flags() {
        let map = commands_map();
        let cmd = map.get("crawl-resume").unwrap();
        let mut args = HashMap::new();
        args.insert("id".to_string(), json!("task-789"));
        args.insert("force".to_string(), json!(true));
        args.insert("retry-failed".to_string(), json!(true));
        args.insert("background".to_string(), json!(true));
        args.insert("verbose".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["id"].as_str().unwrap(), "task-789");
        assert_eq!(params["force"], json!(true));
        // The CLI spelling is kebab-case; the handler reads camelCase.
        assert_eq!(params["retryFailed"], json!(true));
        assert_eq!(params["background"], json!(true));
        assert_eq!(params["verbose"], json!(true));
    }

    // -------------------------------------------------------------------
    // load_strategy_js tests
    // -------------------------------------------------------------------

    #[test]
    fn test_load_strategy_domcontentloaded() {
        let expr = load_strategy_js("domcontentloaded").unwrap();
        assert_eq!(expr, "document.readyState !== 'loading'");
    }

    #[test]
    fn test_load_strategy_load() {
        let expr = load_strategy_js("load").unwrap();
        assert_eq!(expr, "document.readyState === 'complete'");
    }

    #[test]
    fn test_load_strategy_networkidle() {
        let expr = load_strategy_js("networkidle").unwrap();
        // Should be a non-empty expression containing the sentinel key
        assert!(!expr.is_empty());
        assert!(expr.contains("__b4_ni"));
        assert!(expr.contains("readyState"));
    }

    #[test]
    fn test_load_strategy_case_insensitive() {
        // All strategies should work regardless of case
        assert!(load_strategy_js("DOMContentLoaded").is_ok());
        assert!(load_strategy_js("Load").is_ok());
        assert!(load_strategy_js("NetworkIdle").is_ok());
    }

    #[test]
    fn test_network_idle_marker_matches_tracking_expression() {
        // main.rs recognises a `wait --load networkidle` by this marker; if the
        // JavaScript sentinel is renamed, the marker must follow.
        let expr = load_strategy_js("networkidle").unwrap();
        assert!(expr.contains(NETWORK_IDLE_MARKER));
        assert_eq!(NETWORK_IDLE_MARKER, "__b4_ni");
    }

    #[test]
    fn test_load_strategy_rejects_invalid() {
        let err = load_strategy_js("unknown").unwrap_err();
        assert!(err.contains("invalid --load value"));
        assert!(err.contains("unknown"));
        assert!(err.contains("networkidle"));
        assert!(err.contains("domcontentloaded"));
        assert!(err.contains("load"));
    }

    #[test]
    fn test_load_strategy_rejects_typo() {
        let err = load_strategy_js("networkidleee").unwrap_err();
        assert!(err.contains("invalid --load value"));
    }

    #[test]
    fn test_load_strategy_rejects_empty() {
        let err = load_strategy_js("").unwrap_err();
        assert!(err.contains("invalid --load value"));
    }

    // -------------------------------------------------------------------
    // wait --load command integration tests
    // -------------------------------------------------------------------

    #[test]
    fn test_wait_load_networkidle_params() {
        let map = commands_map();
        let cmd = map.get("wait").unwrap();
        let mut args = HashMap::new();
        args.insert("load".to_string(), json!("networkidle"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["timeoutMillis"], 30000);
        let expr = params["pageFunction"].as_str().unwrap();
        assert!(expr.contains("__b4_ni"));
    }

    #[test]
    fn test_wait_load_domcontentloaded_params() {
        let map = commands_map();
        let cmd = map.get("wait").unwrap();
        let mut args = HashMap::new();
        args.insert("load".to_string(), json!("domcontentloaded"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["timeoutMillis"], 30000);
        assert_eq!(params["pageFunction"], "document.readyState !== 'loading'");
    }

    #[test]
    fn test_wait_load_with_custom_timeout() {
        let map = commands_map();
        let cmd = map.get("wait").unwrap();
        let mut args = HashMap::new();
        args.insert("load".to_string(), json!("load"));
        args.insert("timeout".to_string(), json!("60000"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["timeoutMillis"], 60000);
        assert_eq!(params["pageFunction"], "document.readyState === 'complete'");
    }

    #[test]
    fn test_wait_load_timeout_defaults_when_not_provided() {
        let map = commands_map();
        let cmd = map.get("wait").unwrap();
        let mut args = HashMap::new();
        args.insert("load".to_string(), json!("domcontentloaded"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["timeoutMillis"], 30000);
    }

    #[test]
    fn test_wait_text_respects_timeout() {
        let map = commands_map();
        let cmd = map.get("wait").unwrap();
        let mut args = HashMap::new();
        args.insert("text".to_string(), json!("Hello"));
        args.insert("timeout".to_string(), json!("10000"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["timeoutMillis"], 10000);
        assert!(params["pageFunction"].as_str().unwrap().contains("Hello"));
    }

    #[test]
    fn test_wait_url_respects_timeout() {
        let map = commands_map();
        let cmd = map.get("wait").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com/*"));
        args.insert("timeout".to_string(), json!("15000"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["timeoutMillis"], 15000);
        assert_eq!(params["url"], "https://example.com/*");
    }

    #[test]
    #[should_panic(expected = "invalid --load value")]
    fn test_wait_load_invalid_value_panics() {
        let map = commands_map();
        let cmd = map.get("wait").unwrap();
        let mut args = HashMap::new();
        args.insert("load".to_string(), json!("invalid_strategy"));

        (cmd.tool_params_fn)(&args);
    }

    #[test]
    fn test_wait_fn_respects_timeout() {
        let map = commands_map();
        let cmd = map.get("wait").unwrap();
        let mut args = HashMap::new();
        args.insert(
            "fn".to_string(),
            json!("document.querySelector('.loaded') !== null"),
        );
        args.insert("timeout".to_string(), json!("20000"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["timeoutMillis"], 20000);
        assert_eq!(
            params["pageFunction"],
            "document.querySelector('.loaded') !== null"
        );
    }

    // =========================================================================
    // attach --extension
    // =========================================================================

    #[test]
    fn test_attach_extension_default() {
        let cmds = commands_map();
        let cmd = cmds.get("attach").unwrap();
        let mut args = HashMap::new();
        args.insert("extension".to_string(), json!("true"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["extension"], json!(true));
        // When "true", no channel key is added
        assert!(params.get("channel").is_none());
    }

    #[test]
    fn test_attach_extension_with_channel() {
        let cmds = commands_map();
        let cmd = cmds.get("attach").unwrap();
        let mut args = HashMap::new();
        args.insert("extension".to_string(), json!("msedge"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["extension"], json!(true));
        assert_eq!(params["channel"], json!("msedge"));
    }

    #[test]
    fn test_attach_extension_combined_with_cdp() {
        // --extension and --cdp can be specified together (the tool_params_fn
        // includes both; handle_attach enforces mutual exclusivity at runtime)
        let cmds = commands_map();
        let cmd = cmds.get("attach").unwrap();
        let mut args = HashMap::new();
        args.insert("extension".to_string(), json!("chrome-canary"));
        args.insert("cdp".to_string(), json!("http://localhost:9222"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["extension"], json!(true));
        assert_eq!(params["channel"], json!("chrome-canary"));
        assert_eq!(params["cdp"], json!("http://localhost:9222"));
    }

    #[test]
    fn test_attach_command_has_extension_option() {
        let cmds = commands_map();
        let cmd = cmds.get("attach").unwrap();
        let has_extension = cmd.options.iter().any(|o| o.name == "extension");
        assert!(
            has_extension,
            "attach command should have --extension option"
        );
    }

    #[test]
    fn test_attach_command_has_create_tab_option() {
        // `--create-tab` authorizes opening the first page tab on a zero-page
        // endpoint. Without a declared boolean option the parser would treat it
        // as a stray flag and the attach would run as if the caller had not
        // asked for the tab at all.
        let cmds = commands_map();
        let cmd = cmds.get("attach").unwrap();
        let option = cmd
            .options
            .iter()
            .find(|o| o.key() == "create-tab")
            .expect("attach should have a --create-tab option");
        assert!(option.is_bool, "--create-tab takes no value");
        assert!(
            option.description.contains("no page target"),
            "the option must explain when it applies: {}",
            option.description
        );
    }

    #[test]
    fn test_attach_command_has_cdp_format_option() {
        // `--cdp-format` overrides the WebSocket classification. Without a
        // declared option the parser would treat `--cdp-format browser` as a
        // stray flag and the opaque provider socket would be probed over HTTP.
        let cmds = commands_map();
        let cmd = cmds.get("attach").unwrap();
        let option = cmd
            .options
            .iter()
            .find(|o| o.key() == "cdp-format")
            .expect("attach should have a --cdp-format option");
        assert!(!option.is_bool, "--cdp-format takes a value");
        assert!(
            option.description.contains("/devtools/browser"),
            "the option must explain when it applies: {}",
            option.description
        );
    }

    #[test]
    fn test_attach_command_has_list_option() {
        // `attach --list` is the discovery half of the command: without a
        // declared boolean option the parser would treat `--list` as a stray
        // flag and the command would attach instead of listing.
        let cmds = commands_map();
        let cmd = cmds.get("attach").unwrap();
        let list = cmd
            .options
            .iter()
            .find(|o| o.key() == "list")
            .expect("attach should have a --list option");
        assert!(list.is_bool, "--list takes no value");
    }

    #[test]
    fn test_open_command_has_expect_url_option() {
        // The option must stay CLI-side: `tool_params_fn` carries it for
        // `handle_open`, but it is not a backend capability.
        let cmds = commands_map();
        let cmd = cmds.get("open").unwrap();
        let expect_url = cmd
            .options
            .iter()
            .find(|o| o.key() == "expect-url")
            .expect("open should have an --expect-url option");
        assert!(!expect_url.is_bool, "--expect-url takes a glob value");

        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert("expect-url".to_string(), json!("https://example.com/*"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["expectUrl"], json!("https://example.com/*"));
        assert_eq!(params["url"], json!("https://example.com"));
    }

    // ---- CDP command tests ----

    #[test]
    fn test_cdp_tool_name_fn() {
        let cmds = commands_map();
        let cmd = cmds.get("cdp").unwrap();
        let args = HashMap::new();
        assert_eq!((cmd.tool_name_fn)(&args), "execute_cdp_command");
    }

    #[test]
    fn test_cdp_tool_params_fn_method_only() {
        let cmds = commands_map();
        let cmd = cmds.get("cdp").unwrap();
        let mut args = HashMap::new();
        args.insert("method".to_string(), json!("Page.captureScreenshot"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["method"], json!("Page.captureScreenshot"));
        assert!(params.get("json").is_none());
        assert!(params.get("file").is_none());
        // stdin not set, so key is absent (not false)
        assert!(params.get("stdin").is_none());
    }

    #[test]
    fn test_cdp_tool_params_fn_with_json() {
        let cmds = commands_map();
        let cmd = cmds.get("cdp").unwrap();
        let mut args = HashMap::new();
        args.insert("method".to_string(), json!("Runtime.evaluate"));
        args.insert("json".to_string(), json!("{\"expression\": \"1+1\"}"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["method"], json!("Runtime.evaluate"));
        assert_eq!(params["json"], json!("{\"expression\": \"1+1\"}"));
        assert!(params.get("file").is_none());
        assert!(params.get("stdin").is_none());
    }

    #[test]
    fn test_cdp_tool_params_fn_with_file() {
        let cmds = commands_map();
        let cmd = cmds.get("cdp").unwrap();
        let mut args = HashMap::new();
        args.insert("method".to_string(), json!("Page.captureScreenshot"));
        args.insert("file".to_string(), json!("params.json"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["method"], json!("Page.captureScreenshot"));
        assert_eq!(params["file"], json!("params.json"));
        assert!(params.get("json").is_none());
        assert!(params.get("stdin").is_none());
    }

    #[test]
    fn test_cdp_tool_params_fn_with_stdin() {
        let cmds = commands_map();
        let cmd = cmds.get("cdp").unwrap();
        let mut args = HashMap::new();
        args.insert("method".to_string(), json!("DOM.getDocument"));
        args.insert("stdin".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["method"], json!("DOM.getDocument"));
        assert_eq!(params["stdin"], json!(true));
        assert!(params.get("json").is_none());
        assert!(params.get("file").is_none());
    }

    #[test]
    fn test_cdp_tool_params_fn_all_options() {
        let cmds = commands_map();
        let cmd = cmds.get("cdp").unwrap();
        let mut args = HashMap::new();
        args.insert("method".to_string(), json!("Page.navigate"));
        args.insert("json".to_string(), json!("{\"url\": \"about:blank\"}"));
        args.insert("file".to_string(), json!("cdp-params.json"));
        args.insert("stdin".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["method"], json!("Page.navigate"));
        assert_eq!(params["json"], json!("{\"url\": \"about:blank\"}"));
        assert_eq!(params["file"], json!("cdp-params.json"));
        assert_eq!(params["stdin"], json!(true));
    }

    #[test]
    fn test_cdp_tool_params_fn_empty_method() {
        let cmds = commands_map();
        let cmd = cmds.get("cdp").unwrap();
        let mut args = HashMap::new();
        args.insert("method".to_string(), json!(""));
        let params = (cmd.tool_params_fn)(&args);
        // Empty method is passed through; validation happens in main.rs
        assert_eq!(params["method"], json!(""));
        assert!(params.get("stdin").is_none());
    }

    // ---- Generic MCP tool passthrough (`tool call`) tests ----

    #[test]
    fn test_tool_call_tool_name_fn_uses_positional_name() {
        let cmds = commands_map();
        let cmd = cmds.get("tool-call").unwrap();
        let mut args = HashMap::new();
        args.insert("name".to_string(), json!("captcha_detect"));
        assert_eq!((cmd.tool_name_fn)(&args), "captcha_detect");
    }

    #[test]
    fn test_tool_call_tool_name_fn_empty_without_name() {
        let cmds = commands_map();
        let cmd = cmds.get("tool-call").unwrap();
        let args = HashMap::new();
        // No name provided → empty tool name; main.rs dispatch rejects with
        // a usage error before any request is sent.
        assert_eq!((cmd.tool_name_fn)(&args), "");
    }

    #[test]
    fn test_tool_call_tool_params_fn_name_only() {
        let cmds = commands_map();
        let cmd = cmds.get("tool-call").unwrap();
        let mut args = HashMap::new();
        args.insert("name".to_string(), json!("captcha_get_balance"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["name"], json!("captcha_get_balance"));
        assert!(params.get("json").is_none());
    }

    #[test]
    fn test_tool_call_tool_params_fn_with_json() {
        let cmds = commands_map();
        let cmd = cmds.get("tool-call").unwrap();
        let mut args = HashMap::new();
        args.insert("name".to_string(), json!("captcha_solve"));
        args.insert(
            "json".to_string(),
            json!("{\"type\": \"RECAPTCHA_V2\", \"siteKey\": \"abc\"}"),
        );
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["name"], json!("captcha_solve"));
        assert_eq!(
            params["json"],
            json!("{\"type\": \"RECAPTCHA_V2\", \"siteKey\": \"abc\"}")
        );
    }

    #[test]
    fn test_tool_call_is_devtools_category_not_batch() {
        let cmds = commands_map();
        let cmd = cmds.get("tool-call").unwrap();
        assert_eq!(cmd.category.as_str(), "devtools");
        assert!(!cmd.batch_supported);
    }

    // ---- Skill management command tests ----

    #[test]
    fn test_skill_list_tool_name_and_params() {
        let cmds = commands_map();
        let cmd = cmds.get("skill-list").unwrap();
        let args = HashMap::new();
        assert_eq!((cmd.tool_name_fn)(&args), "skill_list");
        assert_eq!((cmd.tool_params_fn)(&args), json!({}));
        assert_eq!(cmd.category.as_str(), "skill");
        assert!(!cmd.hidden);
        assert!(!cmd.batch_supported);
    }

    #[test]
    fn test_skill_info_tool_name_and_params() {
        let cmds = commands_map();
        let cmd = cmds.get("skill-info").unwrap();
        let mut args = HashMap::new();
        args.insert("id".to_string(), json!("web-scraping"));
        assert_eq!((cmd.tool_name_fn)(&args), "skill_info");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["id"], "web-scraping");
    }

    #[test]
    fn test_skill_info_requires_id_arg() {
        let cmds = commands_map();
        let cmd = cmds.get("skill-info").unwrap();
        assert_eq!(cmd.args.len(), 1);
        assert_eq!(cmd.args[0].name, "id");
        assert!(!cmd.args[0].optional, "id arg should be required");
    }

    #[test]
    fn test_skill_install_tool_name_and_params() {
        let cmds = commands_map();
        let cmd = cmds.get("skill-install").unwrap();
        let mut args = HashMap::new();
        args.insert("path".to_string(), json!("/path/to/skill"));
        assert_eq!((cmd.tool_name_fn)(&args), "skill_install");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["path"], "/path/to/skill");
        assert!(params.get("overwrite").is_none());
    }

    #[test]
    fn test_skill_install_with_overwrite_option() {
        let cmds = commands_map();
        let cmd = cmds.get("skill-install").unwrap();
        let mut args = HashMap::new();
        args.insert("path".to_string(), json!("/path/to/skill"));
        args.insert("overwrite".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["path"], "/path/to/skill");
        assert_eq!(params["overwrite"], "true");
    }

    #[test]
    fn test_skill_uninstall_tool_name_and_params() {
        let cmds = commands_map();
        let cmd = cmds.get("skill-uninstall").unwrap();
        let mut args = HashMap::new();
        args.insert("id".to_string(), json!("web-scraping"));
        assert_eq!((cmd.tool_name_fn)(&args), "skill_uninstall");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["id"], "web-scraping");
    }

    #[test]
    fn test_skill_reload_tool_name_and_params() {
        let cmds = commands_map();
        let cmd = cmds.get("skill-reload").unwrap();
        let mut args = HashMap::new();
        args.insert("id".to_string(), json!("web-scraping"));
        assert_eq!((cmd.tool_name_fn)(&args), "skill_reload");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["id"], "web-scraping");
    }

    #[test]
    fn test_skill_commands_all_have_skill_category() {
        let cmds = commands_map();
        for name in &[
            "skill-list",
            "skill-info",
            "skill-install",
            "skill-uninstall",
            "skill-reload",
        ] {
            let cmd = cmds.get(*name).unwrap();
            assert_eq!(
                cmd.category.as_str(),
                "skill",
                "Command '{}' should have skill category, got '{}'",
                name,
                cmd.category.as_str()
            );
        }
    }

    #[test]
    fn test_skills_unpack_tool_name_and_params() {
        let cmds = commands_map();
        let cmd = cmds.get("skills-unpack").unwrap();
        let args = HashMap::new();
        assert_eq!((cmd.tool_name_fn)(&args), "");
        assert_eq!((cmd.tool_params_fn)(&args), json!({}));
        assert_eq!(cmd.category.as_str(), "skills");
        assert!(cmd.hidden);
        assert!(!cmd.batch_supported);
    }

    #[test]
    fn test_skills_unpack_with_dest() {
        let cmds = commands_map();
        let cmd = cmds.get("skills-unpack").unwrap();
        let mut args = HashMap::new();
        args.insert("dest".to_string(), json!("/custom/skills"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["dest"], "/custom/skills");
    }

    #[test]
    fn test_all_commands_have_e2e_coverage() {
        // Every command must explicitly declare its e2e status.
        // The compiler enforces this (no Default impl), but this test
        // guards against future refactors that might add a Default or
        // new variants.
        let cmds = all_commands();
        assert!(!cmds.is_empty(), "all_commands() returned no commands");
        let mut tested_count = 0usize;
        let mut excluded_count = 0usize;
        for cmd in &cmds {
            match cmd.e2e_coverage {
                E2eCoverage::Tested => tested_count += 1,
                E2eCoverage::Excluded => excluded_count += 1,
            }
        }
        assert!(tested_count > 0, "Expected some commands to be e2e tested");
        assert!(
            excluded_count > 0,
            "Expected some commands to be e2e excluded"
        );
        assert_eq!(
            tested_count + excluded_count,
            cmds.len(),
            "Every command must have an explicit e2e coverage status"
        );
    }

    // =========================================================================
    // fill command tests
    // =========================================================================

    #[test]
    fn test_fill_params_use_ref_and_text_order() {
        let map = commands_map();
        let cmd = map.get("fill").unwrap();
        let mut args = HashMap::new();
        args.insert("ref".to_string(), json!("#my-input"));
        args.insert("text".to_string(), json!("hello world"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["ref"], "#my-input");
        assert_eq!(params["text"], "hello world");
    }

    #[test]
    fn test_fill_params_stringify_numeric_text() {
        // build_command_args stores numeric-looking positionals as JSON
        // numbers (e.g. `fill "#el" 42`), which get_str would read as an
        // empty default.  The fill text must round-trip as the string "42".
        let map = commands_map();
        let cmd = map.get("fill").unwrap();
        let mut args = HashMap::new();
        args.insert("ref".to_string(), json!("#number-input"));
        args.insert("text".to_string(), json!(42));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["ref"], "#number-input");
        assert_eq!(params["text"], "42");
    }

    #[test]
    fn test_fill_params_stringify_float_numeric_text() {
        let map = commands_map();
        let cmd = map.get("fill").unwrap();
        let mut args = HashMap::new();
        args.insert("ref".to_string(), json!("#number-input"));
        args.insert("text".to_string(), json!(3.14));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["text"], "3.14");
    }

    #[test]
    fn test_fill_tool_name_is_browser_type() {
        let map = commands_map();
        let cmd = map.get("fill").unwrap();
        let tool_name = (cmd.tool_name_fn)(&HashMap::new());
        assert_eq!(tool_name, "browser_type");
    }

    #[test]
    fn test_fill_params_with_submit_option() {
        let map = commands_map();
        let cmd = map.get("fill").unwrap();
        let mut args = HashMap::new();
        args.insert("ref".to_string(), json!("#search"));
        args.insert("text".to_string(), json!("query"));
        args.insert("submit".to_string(), json!(true));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["ref"], "#search");
        assert_eq!(params["text"], "query");
        assert_eq!(params["submit"], json!(true));
    }

    #[test]
    fn test_fill_params_without_submit_omits_flag() {
        let map = commands_map();
        let cmd = map.get("fill").unwrap();
        let mut args = HashMap::new();
        args.insert("ref".to_string(), json!("#search"));
        args.insert("text".to_string(), json!("query"));

        let params = (cmd.tool_params_fn)(&args);
        assert!(params.get("submit").is_none());
    }

    #[test]
    fn test_fill_params_forward_verify_option() {
        // `fill --verify` used to be documented and then dropped: the tool call
        // carried no `verify` argument, so the option exited 0 without checking
        // anything.  The read-back contract only works if the flag reaches the
        // driver.
        let map = commands_map();
        let cmd = map.get("fill").unwrap();
        let mut args = HashMap::new();
        args.insert("ref".to_string(), json!("#editor"));
        args.insert("text".to_string(), json!("post body"));
        args.insert("verify".to_string(), json!(true));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["verify"], json!(true));
    }

    #[test]
    fn test_fill_params_without_verify_omits_flag() {
        // The default (no flag) must stay absent, so the driver's cheap
        // "the write is not empty" check applies without the strict comparison.
        let map = commands_map();
        let cmd = map.get("fill").unwrap();
        let mut args = HashMap::new();
        args.insert("ref".to_string(), json!("#editor"));
        args.insert("text".to_string(), json!("post body"));

        let params = (cmd.tool_params_fn)(&args);
        assert!(params.get("verify").is_none());
    }

    #[test]
    fn test_fill_batch_supported() {
        let map = commands_map();
        let cmd = map.get("fill").unwrap();
        assert!(cmd.batch_supported);
    }

    // =========================================================================
    // mousewheel command tests
    // =========================================================================

    #[test]
    fn test_mousewheel_tool_name_is_browser_mouse_wheel() {
        let map = commands_map();
        let cmd = map.get("mousewheel").unwrap();
        let tool_name = (cmd.tool_name_fn)(&HashMap::new());
        assert_eq!(tool_name, "browser_mouse_wheel");
    }

    #[test]
    fn test_mousewheel_params_produce_delta_x_and_delta_y() {
        let map = commands_map();
        let cmd = map.get("mousewheel").unwrap();
        let mut args = HashMap::new();
        args.insert("dx".to_string(), json!(100));
        args.insert("dy".to_string(), json!(200));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["deltaX"], json!(100));
        assert_eq!(params["deltaY"], json!(200));
    }

    #[test]
    fn test_mousewheel_defaults_missing_deltas_to_zero() {
        let map = commands_map();
        let cmd = map.get("mousewheel").unwrap();
        let params = (cmd.tool_params_fn)(&HashMap::new());
        assert_eq!(params["deltaX"], json!(0));
        assert_eq!(params["deltaY"], json!(0));
    }

    #[test]
    fn test_mousewheel_batch_supported() {
        let map = commands_map();
        let cmd = map.get("mousewheel").unwrap();
        assert!(cmd.batch_supported);
    }

    // =========================================================================
    // mousemove command tests
    // =========================================================================

    #[test]
    fn test_mousemove_keeps_numeric_coordinates() {
        let map = commands_map();
        let cmd = map.get("mousemove").unwrap();
        let mut args = HashMap::new();
        args.insert("x".to_string(), json!(120));
        args.insert("y".to_string(), json!(240.5));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["x"], json!(120));
        assert_eq!(params["y"], json!(240.5));
        assert!(params.get(CLI_ERROR_SENTINEL).is_none());
    }

    #[test]
    fn test_mousemove_accepts_negative_coordinates() {
        let map = commands_map();
        let cmd = map.get("mousemove").unwrap();
        let mut args = HashMap::new();
        args.insert("x".to_string(), json!(-20));
        args.insert("y".to_string(), json!(-30));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["x"], json!(-20));
        assert_eq!(params["y"], json!(-30));
    }

    #[test]
    fn test_mousemove_rejects_non_numeric_x_before_dispatch() {
        // M4: `mousemove abc 200` used to build {"x": 0, "y": 200} and park the
        // pointer in the top-left corner with exit code 0.  The builder must
        // report a CLI error instead, so the dispatch layer never sends the
        // tool call (it turns the sentinel into a usage error).
        let map = commands_map();
        let cmd = map.get("mousemove").unwrap();
        let mut args = HashMap::new();
        args.insert("x".to_string(), json!("abc"));
        args.insert("y".to_string(), json!(200));

        let params = (cmd.tool_params_fn)(&args);
        let message = params
            .get(CLI_ERROR_SENTINEL)
            .and_then(|v| v.as_str())
            .expect("non-numeric x must produce a CLI error payload");
        assert!(
            message.contains("Invalid x for mousemove"),
            "unexpected message: {message}"
        );
        assert!(message.contains("expected a number"), "unexpected message: {message}");
        assert!(params.get("x").is_none());
        assert!(params.get("y").is_none());
    }

    #[test]
    fn test_mousemove_rejects_non_numeric_y_before_dispatch() {
        let map = commands_map();
        let cmd = map.get("mousemove").unwrap();
        let mut args = HashMap::new();
        args.insert("x".to_string(), json!(100));
        args.insert("y".to_string(), json!("nope"));

        let params = (cmd.tool_params_fn)(&args);
        let message = params
            .get(CLI_ERROR_SENTINEL)
            .and_then(|v| v.as_str())
            .expect("non-numeric y must produce a CLI error payload");
        assert!(
            message.contains("Invalid y for mousemove"),
            "unexpected message: {message}"
        );
    }

    #[test]
    fn test_mousemove_declares_no_snapshot_option() {
        let map = commands_map();
        let cmd = map.get("mousemove").unwrap();
        assert!(
            cmd.options.iter().any(|option| option.name == "no-snapshot"),
            "mousemove must accept --no-snapshot like hover does"
        );
    }

    #[test]
    fn test_mousemove_default_keeps_the_plain_viewport_tool() {
        let map = commands_map();
        let cmd = map.get("mousemove").unwrap();
        let mut args = HashMap::new();
        args.insert("x".to_string(), json!(10));
        args.insert("y".to_string(), json!(20));

        assert_eq!((cmd.tool_name_fn)(&args), "browser_mouse_move_xy");
        let params = (cmd.tool_params_fn)(&args);
        assert!(params.get("space").is_none());
    }

    #[test]
    fn test_mousemove_document_space_uses_the_engine_conversion_tool() {
        // The CLI cannot subtract the right scrollY: the page may scroll
        // between the read and the move. The engine conversion tool is the
        // only place the document->viewport translation can be made at
        // dispatch time.
        let map = commands_map();
        let cmd = map.get("mousemove").unwrap();
        let mut args = HashMap::new();
        args.insert("x".to_string(), json!(120));
        args.insert("y".to_string(), json!(2400));
        args.insert("space".to_string(), json!("Document"));

        assert_eq!((cmd.tool_name_fn)(&args), "mouse_move_at");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["x"], json!(120));
        assert_eq!(params["y"], json!(2400));
        assert_eq!(params["space"], json!("document"));
    }

    #[test]
    fn test_mousemove_rejects_unknown_space_before_dispatch() {
        let map = commands_map();
        let cmd = map.get("mousemove").unwrap();
        let mut args = HashMap::new();
        args.insert("x".to_string(), json!(1));
        args.insert("y".to_string(), json!(2));
        args.insert("space".to_string(), json!("screen"));

        let params = (cmd.tool_params_fn)(&args);
        let message = params
            .get(CLI_ERROR_SENTINEL)
            .and_then(|v| v.as_str())
            .expect("an unknown space must produce a CLI error payload");
        assert!(message.contains("Invalid space 'screen'"), "unexpected message: {message}");
        assert!(params.get("x").is_none());
    }

    #[test]
    fn test_mousemove_steps_and_duration_use_the_pacing_tool() {
        // Explicit pacing is an engine-side capability: the CLI can only pass
        // the request through, so the coordinate tool must switch to the
        // pacing-aware one.
        let map = commands_map();
        let cmd = map.get("mousemove").unwrap();
        let mut args = HashMap::new();
        args.insert("x".to_string(), json!(10));
        args.insert("y".to_string(), json!(20));
        args.insert("steps".to_string(), json!("4"));
        args.insert("duration".to_string(), json!("80"));

        assert_eq!((cmd.tool_name_fn)(&args), "mouse_move_at");
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["steps"], json!(4));
        assert_eq!(params["durationMillis"], json!(80));
        assert!(params.get("space").is_none());
    }

    #[test]
    fn test_mousemove_rejects_non_positive_pacing() {
        let map = commands_map();
        let cmd = map.get("mousemove").unwrap();
        let mut args = HashMap::new();
        args.insert("x".to_string(), json!(10));
        args.insert("y".to_string(), json!(20));
        args.insert("steps".to_string(), json!("0"));

        let params = (cmd.tool_params_fn)(&args);
        let message = params
            .get(CLI_ERROR_SENTINEL)
            .and_then(|v| v.as_str())
            .expect("a non-positive step count must produce a CLI error payload");
        assert!(message.contains("Invalid --steps"), "unexpected message: {message}");
    }

    #[test]
    fn test_mousemove_allow_outside_stays_cli_side() {
        // `--allow-outside` only silences the out-of-viewport hint; it must not
        // select another tool nor leak into the backend arguments.
        let map = commands_map();
        let cmd = map.get("mousemove").unwrap();
        let mut args = HashMap::new();
        args.insert("x".to_string(), json!(10));
        args.insert("y".to_string(), json!(2000));
        args.insert("allow-outside".to_string(), json!(true));

        assert_eq!((cmd.tool_name_fn)(&args), "browser_mouse_move_xy");
        let params = (cmd.tool_params_fn)(&args);
        assert!(params.get("allow-outside").is_none());
        assert!(params.get("allow_outside").is_none());
        assert_eq!(params["y"], json!(2000));
    }

    // =========================================================================
    // fill command — batch step building (tool name, args normalisation)
    // =========================================================================

    #[test]
    fn test_fill_tool_params_preserve_ref_and_text_for_batch() {
        // The fill command's tool_params_fn produces a JSON object that the batch
        // step sends as-is.  Verify that the raw output contains "ref" (not
        // "selector") so the step carries the correct argument names through to
        // the backend's DefaultArgumentNormalizer which converts ref → selector.
        let map = commands_map();
        let cmd = map.get("fill").unwrap();
        let mut args = HashMap::new();
        args.insert("ref".to_string(), json!("#my-input"));
        args.insert("text".to_string(), json!("batch fill text"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(
            params["ref"], "#my-input",
            "fill tool_params must keep 'ref' key for batch normalisation"
        );
        assert_eq!(params["text"], "batch fill text");
    }

    // =========================================================================
    // code-grep command — tool name and params
    // =========================================================================

    #[test]
    fn test_code_grep_tool_params_include_limit_and_filters() {
        let map = commands_map();
        let cmd = map.get("code-grep").unwrap();
        assert_eq!((cmd.tool_name_fn)(&HashMap::new()), "coding_grep");

        let mut args = HashMap::new();
        args.insert("pattern".to_string(), json!("TODO"));
        args.insert("path".to_string(), json!("src"));
        args.insert("file-pattern".to_string(), json!("*.kt"));
        args.insert("ignore-case".to_string(), json!(true));
        args.insert("limit".to_string(), json!("25"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["pattern"], "TODO");
        assert_eq!(params["path"], "src");
        assert_eq!(params["filePattern"], "*.kt");
        assert_eq!(params["ignoreCase"], json!(true));
        assert_eq!(params["limit"], json!(25), "limit must reach the tool as a number");
    }

    #[test]
    fn test_code_grep_omits_optional_args_when_absent() {
        let map = commands_map();
        let cmd = map.get("code-grep").unwrap();
        let mut args = HashMap::new();
        args.insert("pattern".to_string(), json!("needle"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["pattern"], "needle");
        assert!(params.get("limit").is_none());
        assert!(params.get("path").is_none());
        assert!(params.get("filePattern").is_none());
        assert!(params.get("ignoreCase").is_none());
    }

    // =========================================================================
    // code-shell command — tool name and params
    // =========================================================================

    #[test]
    fn test_code_shell_command_params() {
        let map = commands_map();
        let cmd = map.get("code-shell").unwrap();
        assert_eq!((cmd.tool_name_fn)(&HashMap::new()), "coding_shell");

        let mut args = HashMap::new();
        args.insert("command".to_string(), json!("echo hi"));
        args.insert("timeout".to_string(), json!("30"));
        args.insert("cwd".to_string(), json!("src"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["command"], "echo hi");
        assert_eq!(params["timeoutSeconds"], json!(30));
        assert_eq!(params["workingDir"], "src");
        assert!(params.get("script").is_none());
    }

    #[test]
    fn test_code_shell_script_params() {
        let map = commands_map();
        let cmd = map.get("code-shell").unwrap();

        let mut args = HashMap::new();
        // The positional is absent; an empty `command` must not reach the backend next to
        // `script`, because the two parameters are mutually exclusive there.
        args.insert("script".to_string(), json!("echo AAA\necho BBB"));
        args.insert("script-path".to_string(), json!(".b4scratch/job.sh"));
        args.insert("interpreter".to_string(), json!("sh"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["script"], "echo AAA\necho BBB");
        assert_eq!(params["scriptPath"], ".b4scratch/job.sh");
        assert_eq!(params["interpreter"], "sh");
        assert!(params.get("command").is_none(), "absent command must stay absent");
        assert!(params.get("scriptFile").is_none());
    }

    #[test]
    fn test_code_shell_script_file_is_cli_only() {
        let map = commands_map();
        let cmd = map.get("code-shell").unwrap();

        let mut args = HashMap::new();
        args.insert("script-file".to_string(), json!("job.py"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["scriptFile"], "job.py");
        assert!(params.get("script").is_none(), "the content is resolved by the CLI");
    }

    #[test]
    fn test_code_shell_background_param() {
        let map = commands_map();
        let cmd = map.get("code-shell").unwrap();

        let mut args = HashMap::new();
        args.insert("command".to_string(), json!("mvn test"));
        args.insert("timeout".to_string(), json!("1800"));
        args.insert("background".to_string(), json!(true));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["command"], "mvn test");
        assert_eq!(params["timeoutSeconds"], json!(1800));
        assert_eq!(params["background"], json!(true));
    }

    #[test]
    fn test_code_shell_without_background_omits_the_flag() {
        let map = commands_map();
        let cmd = map.get("code-shell").unwrap();

        let mut args = HashMap::new();
        args.insert("command".to_string(), json!("echo hi"));

        let params = (cmd.tool_params_fn)(&args);
        assert!(
            params.get("background").is_none(),
            "an absent --background must not send `background: false`"
        );
    }

    #[test]
    fn test_code_shell_output_params() {
        let map = commands_map();
        let cmd = map.get("code-shell-output").unwrap();
        assert_eq!((cmd.tool_name_fn)(&HashMap::new()), "coding_shellOutput");

        let mut args = HashMap::new();
        args.insert("sessionId".to_string(), json!("devshell-1"));
        args.insert("offset".to_string(), json!("100"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["sessionId"], "devshell-1");
        assert_eq!(params["offset"], json!(100));
    }

    #[test]
    fn test_code_shell_output_without_offset_omits_it() {
        let map = commands_map();
        let cmd = map.get("code-shell-output").unwrap();

        let mut args = HashMap::new();
        args.insert("sessionId".to_string(), json!("devshell-1"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["sessionId"], "devshell-1");
        assert!(params.get("offset").is_none(), "the backend default (0) applies");
    }

    #[test]
    fn test_code_shell_status_params() {
        let map = commands_map();
        let cmd = map.get("code-shell-status").unwrap();
        assert_eq!((cmd.tool_name_fn)(&HashMap::new()), "coding_shellStatus");

        let mut args = HashMap::new();
        args.insert("sessionId".to_string(), json!("devshell-2"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["sessionId"], "devshell-2");
    }

    #[test]
    fn test_code_shell_kill_params() {
        let map = commands_map();
        let cmd = map.get("code-shell-kill").unwrap();
        assert_eq!((cmd.tool_name_fn)(&HashMap::new()), "coding_shellKill");

        let mut args = HashMap::new();
        args.insert("sessionId".to_string(), json!("devshell-3"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["sessionId"], "devshell-3");
    }

    #[test]
    fn test_code_shell_wait_params() {
        let map = commands_map();
        let cmd = map.get("code-shell-wait").unwrap();
        assert_eq!((cmd.tool_name_fn)(&HashMap::new()), "coding_shellWait");

        let mut args = HashMap::new();
        args.insert("sessionId".to_string(), json!("devshell-4"));
        args.insert("timeout".to_string(), json!("300"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["sessionId"], "devshell-4");
        assert_eq!(params["timeoutSeconds"], json!(300));

        let mut defaults = HashMap::new();
        defaults.insert("sessionId".to_string(), json!("devshell-4"));
        let params = (cmd.tool_params_fn)(&defaults);
        assert!(
            params.get("timeoutSeconds").is_none(),
            "an absent --timeout must let the backend default apply"
        );
    }

    #[test]
    fn code_shell_session_commands_are_not_batchable() {
        let map = commands_map();
        for name in ["code-shell", "code-shell-output", "code-shell-status", "code-shell-kill", "code-shell-wait"] {
            let cmd = map.get(name).unwrap_or_else(|| panic!("{name} must be registered"));
            assert!(!cmd.batch_supported, "{name} must stay out of batch");
            assert!(cmd.hidden, "{name} must stay hidden");
        }
    }

    // =========================================================================
    // type command — tool name and params
    // =========================================================================

    #[test]
    fn test_type_tool_name_is_browser_press_sequentially() {
        let map = commands_map();
        let cmd = map.get("type").unwrap();
        let tool_name = (cmd.tool_name_fn)(&HashMap::new());
        assert_eq!(tool_name, "browser_press_sequentially");
    }

    #[test]
    fn test_type_focus_option_is_present() {
        let map = commands_map();
        let cmd = map.get("type").unwrap();
        // The --focus option tells the server to click the target element to
        // focus it before typing, ensuring the element is interactive.  It was
        // added alongside the press/fill cursor-positioning fixes.
        assert!(
            cmd.options.iter().any(|opt| opt.name == "focus"),
            "type command should support --focus option"
        );
    }

    // =========================================================================
    // scrape / scrape-formats commands — tool name and params
    // =========================================================================

    #[test]
    fn test_scrape_tool_name_is_page_scrape() {
        let map = commands_map();
        let cmd = map.get("scrape").unwrap();
        assert_eq!((cmd.tool_name_fn)(&HashMap::new()), "page_scrape");
    }

    #[test]
    fn test_scrape_formats_tool_name_is_page_formats() {
        let map = commands_map();
        let cmd = map.get("scrape-formats").unwrap();
        assert_eq!((cmd.tool_name_fn)(&HashMap::new()), "page_formats");
    }

    #[test]
    fn test_scrape_params_forward_formats_verbatim() {
        let map = commands_map();
        let cmd = map.get("scrape").unwrap();
        let mut args = HashMap::new();
        // The value is passed through as text: the backend accepts a list, a
        // comma-separated string and a JSON array, and re-spelling it here would add
        // a second place for those three forms to drift.
        args.insert("formats".to_string(), json!("markdown,links"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["formats"], "markdown,links");
        // `onlyMainContent` is only sent when the caller turns it off: the backend
        // default is true, and sending a value nobody asked for would freeze it.
        assert!(params.get("onlyMainContent").is_none());
    }

    #[test]
    fn test_scrape_sends_no_url_at_all() {
        let map = commands_map();
        let cmd = map.get("scrape").unwrap();

        // `url` is not an argument and not an option: every read in this family
        // targets the session's active page, so a request-level URL used to be
        // forwarded, recorded in metadata.sourceURL and otherwise ignored — a
        // document about the wrong page that still looked successful.
        assert!(cmd.args.is_empty(), "scrape takes no positional argument");
        let keys: Vec<&str> = cmd.options.iter().map(|o| o.key()).collect();
        // `output` is a destination on the *caller's* machine, so it is an option rather
        // than a server argument: the handler strips it before the tool call.
        assert_eq!(keys, vec!["formats", "no-main-content", "output", "strict"]);

        // Even if a URL somehow reached the params map it would not be forwarded.
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://other.example"));
        assert!(
            (cmd.tool_params_fn)(&args).get("url").is_none(),
            "the params builder must not forward a url"
        );
    }

    #[test]
    fn test_scrape_no_main_content_flag_sends_false() {
        let map = commands_map();
        let cmd = map.get("scrape").unwrap();
        let mut args = HashMap::new();
        args.insert("no-main-content".to_string(), json!(true));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["onlyMainContent"], false);
    }

    #[test]
    fn test_scrape_option_shapes() {
        let map = commands_map();
        let cmd = map.get("scrape").unwrap();

        assert!(!cmd.options[0].is_bool, "--formats takes a value");
        assert!(cmd.options[1].is_bool, "--no-main-content is a flag");
        assert!(!cmd.batch_supported);
    }

    #[test]
    fn test_scrape_output_option_is_passed_through_and_absent_by_default() {
        let map = commands_map();
        let cmd = map.get("scrape").unwrap();

        // Forwarded in the params so the handler can see it, even though it is a
        // destination on the caller's machine and never reaches the server: the handler
        // reads it and strips it, and that removal is what the dispatch guard keys on.
        let mut args = HashMap::new();
        args.insert("output".to_string(), json!("out/artifacts"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["output"], "out/artifacts");

        // Not sent when the caller did not ask for a destination: the server has no
        // `output` argument, and inventing one would put an undeclared arg on the call.
        assert!((cmd.tool_params_fn)(&HashMap::new()).get("output").is_none());
    }

    #[test]
    fn test_scrape_strict_is_sent_only_when_asked() {
        let map = commands_map();
        let cmd = map.get("scrape").unwrap();

        // Only when set: the server's default (degrade with a warning) has to stay the
        // server's decision, and a value the caller never asked for would freeze it.
        let mut args = HashMap::new();
        args.insert("strict".to_string(), json!(true));
        assert_eq!((cmd.tool_params_fn)(&args)["strict"], true);
        assert!((cmd.tool_params_fn)(&HashMap::new()).get("strict").is_none());
    }

    #[test]
    fn test_scrape_output_has_a_short_alias() {
        let map = commands_map();
        let cmd = map.get("scrape").unwrap();
        let output = cmd
            .options
            .iter()
            .find(|o| o.key() == "output")
            .expect("scrape should declare --output");

        // A destination is typed on every binary-format request, which is exactly what a
        // short alias is for.
        assert_eq!(output.short, Some("o"));
    }

    // =========================================================================
    // webdb-export command — tool name and params
    // =========================================================================

    #[test]
    fn test_webdb_export_tool_name_is_webdb_export() {
        let map = commands_map();
        let cmd = map.get("webdb-export").unwrap();
        let tool_name = (cmd.tool_name_fn)(&HashMap::new());
        assert_eq!(tool_name, "webdb_export");
    }

    #[test]
    fn test_webdb_export_params_maps_urls_and_output_dir() {
        let map = commands_map();
        let cmd = map.get("webdb-export").unwrap();
        let mut args = HashMap::new();
        args.insert("urls".to_string(), json!("http://a.com,http://b.com"));
        args.insert("output-dir".to_string(), json!("/tmp/export"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["urls"], "http://a.com,http://b.com");
        assert_eq!(params["outputDir"], "/tmp/export");
    }

    #[test]
    fn test_webdb_export_absolutizes_relative_output_dir() {
        let map = commands_map();
        let cmd = map.get("webdb-export").unwrap();
        let mut args = HashMap::new();
        args.insert("urls".to_string(), json!("http://a.com"));
        args.insert("output-dir".to_string(), json!("export/out"));

        let params = (cmd.tool_params_fn)(&args);
        let out = params["outputDir"].as_str().unwrap();
        // Relative paths are resolved against the CLI's CWD so the backend
        // writes them where the caller expects.
        assert!(
            out.ends_with("export/out") || out.ends_with("export\\out"),
            "expected outputDir to be absolutized against CWD, got: {out}"
        );
        assert!(std::path::Path::new(out).is_absolute() || out.starts_with('/') || out.starts_with('\\'));
    }

    #[test]
    fn test_webdb_export_has_two_positional_args() {
        let map = commands_map();
        let cmd = map.get("webdb-export").unwrap();
        assert_eq!(cmd.args.len(), 2);
        assert_eq!(cmd.args[0].name, "urls");
        assert_eq!(cmd.args[1].name, "output-dir");
    }

    // =========================================================================
    // webdb-normalize command — tool name and params
    // =========================================================================

    #[test]
    fn test_webdb_normalize_tool_name_is_webdb_normalize() {
        let map = commands_map();
        let cmd = map.get("webdb-normalize").unwrap();
        let tool_name = (cmd.tool_name_fn)(&HashMap::new());
        assert_eq!(tool_name, "webdb_normalize");
    }

    #[test]
    fn test_webdb_normalize_params_maps_url() {
        let map = commands_map();
        let cmd = map.get("webdb-normalize").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("http://example.com"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["url"], "http://example.com");
    }

    #[test]
    fn test_webdb_normalize_has_one_positional_arg() {
        let map = commands_map();
        let cmd = map.get("webdb-normalize").unwrap();
        assert_eq!(cmd.args.len(), 1);
        assert_eq!(cmd.args[0].name, "url");
    }

    // =========================================================================
    // experience command tests
    // =========================================================================

    #[test]
    fn test_experience_save_tool_name() {
        let map = commands_map();
        let cmd = map.get("experience-save").unwrap();
        assert_eq!((cmd.tool_name_fn)(&HashMap::new()), "experience_save");
    }

    #[test]
    fn test_experience_save_params_with_all_options() {
        let map = commands_map();
        let cmd = map.get("experience-save").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://amazon.com/dp/test"));
        args.insert(
            "trace".to_string(),
            json!(r#"{"steps":[],"outcome":"success"}"#),
        );
        args.insert("outcome".to_string(), json!("failure"));
        args.insert("intent".to_string(), json!("buy product"));
        args.insert("task-type".to_string(), json!("extract_product_detail"));
        args.insert(
            "facts".to_string(),
            json!(r##"{"selectors":{"search_input":{"primary":"#q"}}}"##),
        );

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["url"], "https://amazon.com/dp/test");
        assert_eq!(params["trace"], r#"{"steps":[],"outcome":"success"}"#);
        assert_eq!(params["outcome"], "failure");
        assert_eq!(params["intent"], "buy product");
        assert_eq!(params["task_type"], "extract_product_detail");
        assert_eq!(
            params["facts"],
            r##"{"selectors":{"search_input":{"primary":"#q"}}}"##
        );
    }

    /// `--facts` reaches the MCP arguments verbatim: the `@file` expansion lives
    /// in `main.rs` (which owns filesystem access and can fail loudly), so the
    /// command layer must not trim, re-quote or otherwise rewrite the value.
    #[test]
    fn test_experience_save_facts_option_is_forwarded_verbatim() {
        let map = commands_map();
        let cmd = map.get("experience-save").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com/p/1"));
        args.insert("trace".to_string(), json!("{}"));
        args.insert("facts".to_string(), json!("@lessons.json"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["facts"], "@lessons.json");
    }

    #[test]
    fn test_experience_save_params_minimal() {
        let map = commands_map();
        let cmd = map.get("experience-save").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));
        args.insert("trace".to_string(), json!("{}"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["url"], "https://example.com");
        assert_eq!(params["trace"], "{}");
        assert!(params.get("outcome").is_none());
        assert!(
            params.get("facts").is_none(),
            "an omitted --facts must not send a facts argument: {params}"
        );
    }

    #[test]
    fn test_experience_query_tool_name() {
        let map = commands_map();
        let cmd = map.get("experience-query").unwrap();
        assert_eq!((cmd.tool_name_fn)(&HashMap::new()), "experience_query");
    }

    #[test]
    fn test_experience_query_params_with_intent() {
        let map = commands_map();
        let cmd = map.get("experience-query").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://amazon.com/dp/test"));
        args.insert("intent".to_string(), json!("extract product details"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["url"], "https://amazon.com/dp/test");
        assert_eq!(params["intent"], "extract product details");
    }

    #[test]
    fn test_experience_query_params_without_intent() {
        let map = commands_map();
        let cmd = map.get("experience-query").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://example.com"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["url"], "https://example.com");
        assert!(params.get("intent").is_none());
    }

    #[test]
    fn test_experience_list_tool_name() {
        let map = commands_map();
        let cmd = map.get("experience-list").unwrap();
        assert_eq!((cmd.tool_name_fn)(&HashMap::new()), "experience_list");
    }

    #[test]
    fn test_experience_list_params_empty() {
        let map = commands_map();
        let cmd = map.get("experience-list").unwrap();
        let params = (cmd.tool_params_fn)(&HashMap::new());
        assert_eq!(params, json!({}));
    }

    #[test]
    fn test_experience_list_params_with_filters() {
        let map = commands_map();
        let cmd = map.get("experience-list").unwrap();
        let mut args = HashMap::new();
        args.insert("filter".to_string(), json!("amazon"));
        args.insert("intent-filter".to_string(), json!("buy"));
        args.insert("page".to_string(), json!("3"));
        args.insert("page-size".to_string(), json!("50"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["filter"], "amazon");
        assert_eq!(params["intent_filter"], "buy");
        assert_eq!(params["page"], "3");
        assert_eq!(params["page_size"], "50");
    }

    #[test]
    fn test_experience_deep_learn_tool_name() {
        let map = commands_map();
        let cmd = map.get("experience-deep-learn").unwrap();
        assert_eq!((cmd.tool_name_fn)(&HashMap::new()), "experience_deep_learn");
    }

    #[test]
    fn test_experience_deep_learn_params_required_only() {
        let map = commands_map();
        let cmd = map.get("experience-deep-learn").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://amazon.com/dp/test"));
        args.insert("intent".to_string(), json!("buy product"));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["url"], "https://amazon.com/dp/test");
        assert_eq!(params["intent"], "buy product");
        assert!(params.get("force").is_none());
    }

    #[test]
    fn test_experience_deep_learn_params_with_force() {
        let map = commands_map();
        let cmd = map.get("experience-deep-learn").unwrap();
        let mut args = HashMap::new();
        args.insert("url".to_string(), json!("https://amazon.com"));
        args.insert("intent".to_string(), json!("extract"));
        args.insert("force".to_string(), json!(true));

        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["force"], true);
    }

    #[test]
    fn test_experience_commands_have_correct_category() {
        let map = commands_map();
        for name in &[
            "experience-save",
            "experience-query",
            "experience-list",
            "experience-deep-learn",
        ] {
            let cmd = map.get(*name).unwrap();
            assert_eq!(cmd.category.as_str(), "agent", "{} should be in Agent category", name);
        }
    }

    #[test]
    fn test_experience_commands_have_required_args_defined() {
        let map = commands_map();

        let save = map.get("experience-save").unwrap();
        assert_eq!(save.args.len(), 2);
        assert!(!save.args[0].optional, "url should be required");
        assert_eq!(save.args[0].name, "url");
        assert!(!save.args[1].optional, "trace should be required");
        assert_eq!(save.args[1].name, "trace");

        let query = map.get("experience-query").unwrap();
        assert_eq!(query.args.len(), 1);
        assert!(!query.args[0].optional, "url should be required");

        let list = map.get("experience-list").unwrap();
        assert!(list.args.is_empty());

        let dl = map.get("experience-deep-learn").unwrap();
        assert_eq!(dl.args.len(), 2);
        assert!(!dl.args[0].optional, "url should be required");
        assert!(!dl.args[1].optional, "intent should be required");
    }

    // -----------------------------------------------------------------------
    // webminer command definitions
    // -----------------------------------------------------------------------

    #[test]
    fn test_webminer_commands_registered() {
        let map = commands_map();
        for name in [
            "webminer",
            "webminer-install",
            "webminer-update",
            "webminer-version",
            "webminer-uninstall",
            "webminer-run-example",
            "webminer-all",
            "webminer-views",
        ] {
            assert!(map.contains_key(name), "{name} should be registered");
            let cmd = &map[name];
            // Local tool — no MCP tool name, not batchable.
            assert_eq!((cmd.tool_name_fn)(&HashMap::new()), "");
            assert!(!cmd.batch_supported);
            // A self-contained pipeline tool → its own WebMiner section
            // (not the bundled-skill Skills section).
            assert_eq!(cmd.category.as_str(), "webminer", "{name} should be in WebMiner category");
        }
    }

    #[test]
    fn test_webminer_install_params() {
        let map = commands_map();
        let cmd = map.get("webminer-install").unwrap();

        let mut args = HashMap::new();
        args.insert("version".to_string(), json!("v0.0.7"));
        args.insert("force".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["version"], "v0.0.7");
        assert_eq!(params["force"], true);

        let params = (cmd.tool_params_fn)(&HashMap::new());
        assert_eq!(params, json!({}));
    }

    #[test]
    fn test_webminer_all_params() {
        let map = commands_map();
        let cmd = map.get("webminer-all").unwrap();
        // `dir` is a required positional.
        assert_eq!(cmd.args.len(), 1);
        assert!(!cmd.args[0].optional);
        assert_eq!(cmd.args[0].name, "dir");

        let mut args = HashMap::new();
        args.insert("dir".to_string(), json!("./html-pages"));
        args.insert("max-files".to_string(), json!("50"));
        args.insert("output".to_string(), json!("out"));
        args.insert("resume".to_string(), json!(true));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["dir"], "./html-pages");
        assert_eq!(params["maxFiles"], "50");
        assert_eq!(params["output"], "out");
        assert_eq!(params["resume"], true);
    }

    #[test]
    fn test_webminer_views_requires_result_dir() {
        let map = commands_map();
        let cmd = map.get("webminer-views").unwrap();
        assert_eq!(cmd.args.len(), 1);
        assert!(!cmd.args[0].optional);
        assert_eq!(cmd.args[0].name, "result-dir");

        let mut args = HashMap::new();
        args.insert("result-dir".to_string(), json!("out/kmeans-result/p1"));
        let params = (cmd.tool_params_fn)(&args);
        assert_eq!(params["resultDir"], "out/kmeans-result/p1");
    }

    #[test]
    fn test_webminer_group_command_visible_in_help() {
        let map = commands_map();
        let cmd = map.get("webminer").unwrap();
        assert!(!cmd.hidden, "bare webminer should be visible in help");
        // Describes the subcommand surface so `help webminer` is useful.
        let description = cmd.description.to_lowercase();
        for sub in ["install", "update", "version", "uninstall", "run example", "all", "views"] {
            assert!(
                description.contains(sub),
                "webminer description should mention '{sub}'"
            );
        }
    }
}
