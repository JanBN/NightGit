//! SQLite-backed user settings (%APPDATA%\NightGit\settings.db):
//! theme mode (system/dark/light), diff layout (side-by-side/inline), and custom keyboard shortcuts.
use crate::app::path_key;
pub use crate::config::config_dir;
use egui::{Key, Modifiers, ThemePreference};
use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const DB_FILE: &str = "settings.db";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CommitButtonMode {
    #[default]
    Fast,
    Advanced,
}

impl CommitButtonMode {
    pub const ALL: [CommitButtonMode; 2] = [CommitButtonMode::Fast, CommitButtonMode::Advanced];

    pub fn as_str(self) -> &'static str {
        match self {
            CommitButtonMode::Fast => "fast",
            CommitButtonMode::Advanced => "advanced",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "fast" => Some(CommitButtonMode::Fast),
            "advanced" => Some(CommitButtonMode::Advanced),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            CommitButtonMode::Fast => "Fast (Normal)",
            CommitButtonMode::Advanced => "Advanced",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Density {
    #[default]
    Comfort,
    Compact,
    CompactCompact,
}

impl Density {
    pub const ALL: [Density; 3] = [
        Density::Comfort,
        Density::Compact,
        Density::CompactCompact,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Density::Comfort => "comfort",
            Density::Compact => "compact",
            Density::CompactCompact => "compact_compact",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "comfort" | "comfortable" | "0" | "false" => Some(Density::Comfort),
            "compact" | "1" | "true" => Some(Density::Compact),
            "compact_compact" | "compact-compact" | "ultra_compact" => Some(Density::CompactCompact),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Density::Comfort => "Comfort",
            Density::Compact => "Compact",
            Density::CompactCompact => "2xCompact",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Density::Comfort => Density::Compact,
            Density::Compact => Density::CompactCompact,
            Density::CompactCompact => Density::Comfort,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeMode {
    #[default]
    System,
    Dark,
    Light,
}

impl ThemeMode {
    pub const ALL: [ThemeMode; 3] = [ThemeMode::System, ThemeMode::Dark, ThemeMode::Light];

    pub fn as_str(self) -> &'static str {
        match self {
            ThemeMode::System => "system",
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "system" => Some(ThemeMode::System),
            "dark" => Some(ThemeMode::Dark),
            "light" => Some(ThemeMode::Light),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ThemeMode::System => "System (Auto)",
            ThemeMode::Dark => "Dark",
            ThemeMode::Light => "Light",
        }
    }

    pub fn to_preference(self) -> ThemePreference {
        match self {
            ThemeMode::System => ThemePreference::System,
            ThemeMode::Dark => ThemePreference::Dark,
            ThemeMode::Light => ThemePreference::Light,
        }
    }

    pub fn next(self) -> Self {
        match self {
            ThemeMode::System => ThemeMode::Dark,
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::System,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyBinding {
    pub modifiers: Modifiers,
    pub key: Key,
}

impl KeyBinding {
    pub const fn new(modifiers: Modifiers, key: Key) -> Self {
        Self { modifiers, key }
    }

    pub fn format(self) -> String {
        let mut parts = Vec::new();
        if self.modifiers.command || self.modifiers.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.modifiers.alt {
            parts.push("Alt".to_string());
        }
        if self.modifiers.shift {
            parts.push("Shift".to_string());
        }
        parts.push(key_name(self.key).to_string());
        parts.join("+")
    }

    pub fn parse(s: &str) -> Option<Self> {
        let mut modifiers = Modifiers::NONE;
        let mut key = None;
        for part in s.split('+').map(str::trim).filter(|p| !p.is_empty()) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "cmd" | "command" => modifiers |= Modifiers::COMMAND,
                "alt" | "opt" | "option" => modifiers |= Modifiers::ALT,
                "shift" => modifiers |= Modifiers::SHIFT,
                other => {
                    if key.is_some() {
                        return None;
                    }
                    key = parse_key(other);
                }
            }
        }
        Some(Self { modifiers, key: key? })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShortcutAction {
    CommandPalette,
    QuickOpenFile,
    OpenSettings,
    QuickSwitchRepo,
    ToggleRepos,
    ToggleScm,
    CycleSidebars,
    SwitchBranch,
    SearchInFiles,
    Refresh,
    Fetch,
    Pull,
    Push,
    StashChanges,
    TabHistory,
    TabBranches,
    TabCompare,
    TabStashes,
    TabRemotes,
    DiffPrevFile,
    DiffNextFile,
    ToggleConsole,
}

impl ShortcutAction {
    pub const ALL: [ShortcutAction; 22] = [
        ShortcutAction::CommandPalette,
        ShortcutAction::QuickOpenFile,
        ShortcutAction::OpenSettings,
        ShortcutAction::QuickSwitchRepo,
        ShortcutAction::ToggleRepos,
        ShortcutAction::ToggleScm,
        ShortcutAction::CycleSidebars,
        ShortcutAction::SwitchBranch,
        ShortcutAction::SearchInFiles,
        ShortcutAction::Refresh,
        ShortcutAction::Fetch,
        ShortcutAction::Pull,
        ShortcutAction::Push,
        ShortcutAction::StashChanges,
        ShortcutAction::TabHistory,
        ShortcutAction::TabBranches,
        ShortcutAction::TabCompare,
        ShortcutAction::TabStashes,
        ShortcutAction::TabRemotes,
        ShortcutAction::DiffPrevFile,
        ShortcutAction::DiffNextFile,
        ShortcutAction::ToggleConsole,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::CommandPalette => "command_palette",
            Self::QuickOpenFile => "quick_open_file",
            Self::OpenSettings => "open_settings",
            Self::QuickSwitchRepo => "quick_switch_repo",
            Self::ToggleRepos => "toggle_repos",
            Self::ToggleScm => "toggle_scm",
            Self::CycleSidebars => "cycle_sidebars",
            Self::SwitchBranch => "switch_branch",
            Self::SearchInFiles => "search_in_files",
            Self::Refresh => "refresh",
            Self::Fetch => "fetch",
            Self::Pull => "pull",
            Self::Push => "push",
            Self::StashChanges => "stash_changes",
            Self::TabHistory => "tab_history",
            Self::TabBranches => "tab_branches",
            Self::TabCompare => "tab_compare",
            Self::TabStashes => "tab_stashes",
            Self::TabRemotes => "tab_remotes",
            Self::DiffPrevFile => "diff_prev_file",
            Self::DiffNextFile => "diff_next_file",
            Self::ToggleConsole => "toggle_console",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == s)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::CommandPalette => "Command Palette",
            Self::QuickOpenFile => "Quick Open File",
            Self::OpenSettings => "Open Settings",
            Self::QuickSwitchRepo => "Switch Repository",
            Self::ToggleRepos => "Toggle Repositories Sidebar",
            Self::ToggleScm => "Toggle Source Control Sidebar",
            Self::CycleSidebars => "Toggle Sidebars",
            Self::SwitchBranch => "Switch Branch",
            Self::SearchInFiles => "Search in Files",
            Self::Refresh => "Refresh Repository",
            Self::Fetch => "Fetch from Remote",
            Self::Pull => "Pull",
            Self::Push => "Push",
            Self::StashChanges => "Stash Changes…",
            Self::TabHistory => "Go to History",
            Self::TabBranches => "Go to Branches",
            Self::TabCompare => "Go to Compare",
            Self::TabStashes => "Go to Stashes",
            Self::TabRemotes => "Go to Remotes",
            Self::DiffPrevFile => "Previous File in Diff",
            Self::DiffNextFile => "Next File in Diff",
            Self::ToggleConsole => "Toggle Git Activity Console",
        }
    }

    pub fn default_binding(self) -> KeyBinding {
        const CMD: Modifiers = Modifiers::COMMAND;
        const CMD_SHIFT: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);
        const ALT: Modifiers = Modifiers::ALT;
        match self {
            Self::CommandPalette => KeyBinding::new(CMD, Key::K),
            Self::QuickOpenFile => KeyBinding::new(CMD, Key::P),
            Self::OpenSettings => KeyBinding::new(CMD, Key::Comma),
            Self::QuickSwitchRepo => KeyBinding::new(CMD_SHIFT, Key::O),
            Self::ToggleRepos => KeyBinding::new(CMD, Key::Num1),
            Self::ToggleScm => KeyBinding::new(CMD, Key::Num2),
            Self::CycleSidebars => KeyBinding::new(CMD, Key::B),
            Self::SwitchBranch => KeyBinding::new(CMD_SHIFT, Key::B),
            Self::SearchInFiles => KeyBinding::new(CMD, Key::F),
            Self::Refresh => KeyBinding::new(Modifiers::NONE, Key::F5),
            Self::Fetch => KeyBinding::new(CMD_SHIFT, Key::F),
            Self::Pull => KeyBinding::new(CMD_SHIFT, Key::L),
            Self::Push => KeyBinding::new(CMD_SHIFT, Key::P),
            Self::StashChanges => KeyBinding::new(CMD_SHIFT, Key::S),
            Self::TabHistory => KeyBinding::new(ALT, Key::Num1),
            Self::TabBranches => KeyBinding::new(ALT, Key::Num2),
            Self::TabCompare => KeyBinding::new(ALT, Key::Num3),
            Self::TabStashes => KeyBinding::new(ALT, Key::Num4),
            Self::TabRemotes => KeyBinding::new(ALT, Key::Num5),
            Self::DiffPrevFile => KeyBinding::new(ALT, Key::ArrowUp),
            Self::DiffNextFile => KeyBinding::new(ALT, Key::ArrowDown),
            Self::ToggleConsole => KeyBinding::new(CMD, Key::J),
        }
    }
}

pub struct SettingsDb {
    path: Option<PathBuf>,
    pub theme_mode: ThemeMode,
    pub dark_theme_id: String,
    pub light_theme_id: String,
    pub diff_side_by_side: bool,
    /// Open clicked diff files in a permanent new tab instead of a preview tab.
    pub open_diffs_in_new_tab: bool,
    pub ui_scale: f32,
    pub density: Density,
    /// Commit details panel shows changed files as a collapsible folder tree instead of flat.
    pub details_tree: bool,
    /// Custom width of the left (files) pane in the commit details panel; `None` uses the default.
    pub details_split_width: Option<f32>,
    /// What clicking the main Commit button does: fast immediate commit or advanced options dialog.
    pub commit_button_mode: CommitButtonMode,
    /// History graph filter: show only commits on the current branch (HEAD).
    pub history_current_branch: bool,
    /// Only shortcuts that differ from their default are stored here and in SQLite.
    pub custom_shortcuts: HashMap<ShortcutAction, KeyBinding>,
    /// Favorite branches per repository (keyed by normalized `path_key`).
    pub favorite_branches: HashMap<String, HashSet<String>>,
    /// Custom on-prem Azure DevOps Server hostnames (e.g. "devops.company.local").
    pub azure_custom_hosts: Vec<String>,
    /// Custom GitHub Enterprise Server hostnames (e.g. "github.company.local").
    pub github_custom_hosts: Vec<String>,
}

impl Default for SettingsDb {
    fn default() -> Self {
        Self {
            path: None,
            theme_mode: ThemeMode::System,
            dark_theme_id: "builtin:dark".to_string(),
            light_theme_id: "builtin:light".to_string(),
            diff_side_by_side: false,
            open_diffs_in_new_tab: false,
            ui_scale: 1.0,
            density: Density::Comfort,
            details_tree: false,
            details_split_width: None,
            commit_button_mode: CommitButtonMode::Fast,
            history_current_branch: false,
            custom_shortcuts: HashMap::new(),
            favorite_branches: HashMap::new(),
            azure_custom_hosts: Vec::new(),
            github_custom_hosts: Vec::new(),
        }
    }
}

impl SettingsDb {
    pub fn load() -> Self {
        let Some(dir) = config_dir() else {
            return Self::default();
        };
        Self::load_from(&dir)
    }

    pub fn load_from(dir: &Path) -> Self {
        let path = dir.join(DB_FILE);
        let mut store = Self { path: Some(path.clone()), ..Default::default() };
        let Some(db) = SqliteDb::open(&path) else {
            return store;
        };
        let mut has_density_pref = false;
        for (k, v) in db.query_pairs("SELECT key, value FROM preferences") {
            match k.as_str() {
                "theme_mode" => {
                    if let Some(m) = ThemeMode::parse(&v) {
                        store.theme_mode = m;
                    }
                }
                "dark_theme_id" => {
                    if !v.trim().is_empty() {
                        store.dark_theme_id = v;
                    }
                }
                "light_theme_id" => {
                    if !v.trim().is_empty() {
                        store.light_theme_id = v;
                    }
                }
                "diff_side_by_side" => {
                    store.diff_side_by_side = v == "1" || v == "true";
                }
                "open_diffs_in_new_tab" => {
                    store.open_diffs_in_new_tab = v == "1" || v == "true";
                }
                "ui_scale" => {
                    if let Ok(s) = v.parse::<f32>()
                        && s.is_finite()
                    {
                        store.ui_scale = s.clamp(0.80, 1.50);
                    }
                }
                "density" => {
                    if let Some(d) = Density::parse(&v) {
                        store.density = d;
                        has_density_pref = true;
                    }
                }
                "compact_mode" => {
                    if !has_density_pref && (v == "1" || v == "true") {
                        store.density = Density::Compact;
                    }
                }
                "details_tree" => {
                    store.details_tree = v == "1" || v == "true";
                }
                "details_split_width" => {
                    if let Ok(w) = v.parse::<f32>()
                        && w.is_finite()
                        && w >= 120.0
                    {
                        store.details_split_width = Some(w);
                    }
                }
                "commit_button_mode" => {
                    if let Some(m) = CommitButtonMode::parse(&v) {
                        store.commit_button_mode = m;
                    }
                }
                "history_current_branch" => {
                    store.history_current_branch = v == "1" || v == "true";
                }
                "azure_custom_hosts" => {
                    store.azure_custom_hosts = v
                        .split([',', '\n', ';'])
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                }
                "github_custom_hosts" => {
                    store.github_custom_hosts = v
                        .split([',', '\n', ';'])
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                }
                _ => {}
            }
        }
        for (a, b) in db.query_pairs("SELECT action, binding FROM shortcuts") {
            if let (Some(action), Some(binding)) =
                (ShortcutAction::from_id(&a), KeyBinding::parse(&b))
                && binding != action.default_binding()
            {
                store.custom_shortcuts.insert(action, binding);
            }
        }
        for (repo, branch) in db.query_pairs("SELECT repo, branch FROM favorite_branches") {
            store.favorite_branches.entry(repo).or_default().insert(branch);
        }
        store
    }

    pub fn binding(&self, action: ShortcutAction) -> KeyBinding {
        self.custom_shortcuts.get(&action).copied().unwrap_or_else(|| action.default_binding())
    }

    pub fn is_customized(&self, action: ShortcutAction) -> bool {
        self.custom_shortcuts.contains_key(&action)
    }

    pub fn set_theme_mode(&mut self, mode: ThemeMode) {
        self.theme_mode = mode;
        self.save_pref("theme_mode", mode.as_str());
    }

    pub fn set_dark_theme_id(&mut self, id: String) {
        self.save_pref("dark_theme_id", &id);
        self.dark_theme_id = id;
    }

    pub fn set_light_theme_id(&mut self, id: String) {
        self.save_pref("light_theme_id", &id);
        self.light_theme_id = id;
    }

    pub fn set_diff_side_by_side(&mut self, split: bool) {
        self.diff_side_by_side = split;
        self.save_pref("diff_side_by_side", if split { "1" } else { "0" });
    }

    pub fn set_open_diffs_in_new_tab(&mut self, new_tab: bool) {
        self.open_diffs_in_new_tab = new_tab;
        self.save_pref("open_diffs_in_new_tab", if new_tab { "1" } else { "0" });
    }

    pub fn set_ui_scale(&mut self, scale: f32) {
        let clamped = (scale.clamp(0.80, 1.50) * 200.0).round() / 200.0;
        self.ui_scale = clamped;
        self.save_pref("ui_scale", &format!("{clamped:.3}"));
    }

    pub fn set_density(&mut self, density: Density) {
        self.density = density;
        self.save_pref("density", density.as_str());
    }

    pub fn set_details_tree(&mut self, tree: bool) {
        self.details_tree = tree;
        self.save_pref("details_tree", if tree { "1" } else { "0" });
    }

    pub fn set_details_split_width(&mut self, width: Option<f32>) {
        let width = width.filter(|w| w.is_finite() && *w >= 120.0);
        self.details_split_width = width;
        match width {
            Some(w) => self.save_pref("details_split_width", &format!("{w:.1}")),
            None => self.delete_pref("details_split_width"),
        }
    }

    pub fn set_commit_button_mode(&mut self, mode: CommitButtonMode) {
        self.commit_button_mode = mode;
        self.save_pref("commit_button_mode", mode.as_str());
    }

    pub fn set_history_current_branch(&mut self, current_branch: bool) {
        self.history_current_branch = current_branch;
        self.save_pref("history_current_branch", if current_branch { "1" } else { "0" });
    }

    pub fn set_azure_custom_hosts(&mut self, hosts: Vec<String>) {
        self.azure_custom_hosts = hosts
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        self.save_pref("azure_custom_hosts", &self.azure_custom_hosts.join(","));
    }

    pub fn set_github_custom_hosts(&mut self, hosts: Vec<String>) {
        self.github_custom_hosts = hosts
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        self.save_pref("github_custom_hosts", &self.github_custom_hosts.join(","));
    }

    pub fn set_shortcut(&mut self, action: ShortcutAction, binding: KeyBinding) {
        if binding == action.default_binding() {
            self.reset_shortcut(action);
            return;
        }
        self.custom_shortcuts.insert(action, binding);
        if let Some(path) = &self.path
            && let Some(db) = SqliteDb::open(path)
        {
            db.exec_params(
                "INSERT OR REPLACE INTO shortcuts (action, binding) VALUES (?1, ?2)",
                &[action.id(), &binding.format()],
            );
        }
    }

    pub fn reset_shortcut(&mut self, action: ShortcutAction) {
        self.custom_shortcuts.remove(&action);
        if let Some(path) = &self.path
            && let Some(db) = SqliteDb::open(path)
        {
            db.exec_params("DELETE FROM shortcuts WHERE action = ?1", &[action.id()]);
        }
    }

    pub fn reset_all_shortcuts(&mut self) {
        self.custom_shortcuts.clear();
        if let Some(path) = &self.path
            && let Some(db) = SqliteDb::open(path)
        {
            db.exec_params("DELETE FROM shortcuts", &[]);
        }
    }

    pub fn is_favorite_branch(&self, repo: &Path, branch: &str) -> bool {
        let key = path_key(repo);
        self.favorite_branches.get(&key).is_some_and(|set| set.contains(branch))
    }

    pub fn toggle_favorite_branch(&mut self, repo: &Path, branch: &str) -> bool {
        let key = path_key(repo);
        let set = self.favorite_branches.entry(key.clone()).or_default();
        let added = if set.remove(branch) {
            if set.is_empty() {
                self.favorite_branches.remove(&key);
            }
            false
        } else {
            set.insert(branch.to_owned());
            true
        };
        if let Some(path) = &self.path
            && let Some(db) = SqliteDb::open(path)
        {
            if added {
                db.exec_params(
                    "INSERT OR IGNORE INTO favorite_branches (repo, branch) VALUES (?1, ?2)",
                    &[&key, branch],
                );
            } else {
                db.exec_params(
                    "DELETE FROM favorite_branches WHERE repo = ?1 AND branch = ?2",
                    &[&key, branch],
                );
            }
        }
        added
    }

    fn save_pref(&self, key: &str, value: &str) {
        if let Some(path) = &self.path
            && let Some(db) = SqliteDb::open(path)
        {
            db.exec_params(
                "INSERT OR REPLACE INTO preferences (key, value) VALUES (?1, ?2)",
                &[key, value],
            );
        }
    }

    fn delete_pref(&self, key: &str) {
        if let Some(path) = &self.path
            && let Some(db) = SqliteDb::open(path)
        {
            db.exec_params("DELETE FROM preferences WHERE key = ?1", &[key]);
        }
    }
}

/// Minimal dynamic loader for Windows' built-in `winsqlite3.dll` (no C compiler required).
struct SqliteApi {
    open: unsafe extern "C" fn(*const c_char, *mut *mut c_void) -> c_int,
    close: unsafe extern "C" fn(*mut c_void) -> c_int,
    exec: unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_void, *mut c_void, *mut *mut c_char) -> c_int,
    prepare_v2: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut *mut c_void, *mut *const c_char) -> c_int,
    bind_text: unsafe extern "C" fn(*mut c_void, c_int, *const c_char, c_int, *const c_void) -> c_int,
    step: unsafe extern "C" fn(*mut c_void) -> c_int,
    column_text: unsafe extern "C" fn(*mut c_void, c_int) -> *const c_char,
    finalize: unsafe extern "C" fn(*mut c_void) -> c_int,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryA(name: *const c_char) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
}

fn sqlite_api() -> Option<&'static SqliteApi> {
    static API: OnceLock<Option<SqliteApi>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let lib = LoadLibraryA(c"winsqlite3.dll".as_ptr());
        if lib.is_null() {
            return None;
        }
        macro_rules! sym {
            ($name:literal) => {{
                let ptr = GetProcAddress(lib, $name.as_ptr());
                if ptr.is_null() {
                    return None;
                }
                std::mem::transmute(ptr)
            }};
        }
        Some(SqliteApi {
            open: sym!(c"sqlite3_open"),
            close: sym!(c"sqlite3_close"),
            exec: sym!(c"sqlite3_exec"),
            prepare_v2: sym!(c"sqlite3_prepare_v2"),
            bind_text: sym!(c"sqlite3_bind_text"),
            step: sym!(c"sqlite3_step"),
            column_text: sym!(c"sqlite3_column_text"),
            finalize: sym!(c"sqlite3_finalize"),
        })
    })
    .as_ref()
}

struct SqliteDb {
    api: &'static SqliteApi,
    handle: *mut c_void,
}

impl Drop for SqliteDb {
    fn drop(&mut self) {
        unsafe {
            (self.api.close)(self.handle);
        }
    }
}

impl SqliteDb {
    fn open(path: &Path) -> Option<Self> {
        let api = sqlite_api()?;
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let c_path = CString::new(path.to_str()?).ok()?;
        let mut handle = std::ptr::null_mut();
        let rc = unsafe { (api.open)(c_path.as_ptr(), &mut handle) };
        if rc != 0 || handle.is_null() {
            if !handle.is_null() {
                unsafe { (api.close)(handle) };
            }
            return None;
        }
        let db = Self { api, handle };
        let schema = c"CREATE TABLE IF NOT EXISTS preferences (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS shortcuts (
                action TEXT PRIMARY KEY,
                binding TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS favorite_branches (
                repo TEXT NOT NULL,
                branch TEXT NOT NULL,
                PRIMARY KEY (repo, branch)
            );";
        unsafe {
            (api.exec)(db.handle, schema.as_ptr(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
        }
        Some(db)
    }

    fn exec_params(&self, sql: &str, params: &[&str]) {
        let Ok(c_sql) = CString::new(sql) else { return };
        let mut stmt = std::ptr::null_mut();
        unsafe {
            if (self.api.prepare_v2)(self.handle, c_sql.as_ptr(), -1, &mut stmt, std::ptr::null_mut()) != 0
                || stmt.is_null()
            {
                return;
            }
            let transient = -1isize as *const c_void;
            for (i, p) in params.iter().enumerate() {
                (self.api.bind_text)(stmt, (i + 1) as c_int, p.as_ptr().cast(), p.len() as c_int, transient);
            }
            (self.api.step)(stmt);
            (self.api.finalize)(stmt);
        }
    }

    fn query_pairs(&self, sql: &str) -> Vec<(String, String)> {
        let Ok(c_sql) = CString::new(sql) else { return Vec::new() };
        let mut stmt = std::ptr::null_mut();
        let mut out = Vec::new();
        unsafe {
            if (self.api.prepare_v2)(self.handle, c_sql.as_ptr(), -1, &mut stmt, std::ptr::null_mut()) != 0
                || stmt.is_null()
            {
                return out;
            }
            const SQLITE_ROW: c_int = 100;
            while (self.api.step)(stmt) == SQLITE_ROW {
                let p0 = (self.api.column_text)(stmt, 0);
                let p1 = (self.api.column_text)(stmt, 1);
                if !p0.is_null() && !p1.is_null() {
                    let s0 = CStr::from_ptr(p0).to_string_lossy().into_owned();
                    let s1 = CStr::from_ptr(p1).to_string_lossy().into_owned();
                    out.push((s0, s1));
                }
            }
            (self.api.finalize)(stmt);
        }
        out
    }
}

fn key_name(key: Key) -> &'static str {
    match key {
        Key::A => "A",
        Key::B => "B",
        Key::C => "C",
        Key::D => "D",
        Key::E => "E",
        Key::F => "F",
        Key::G => "G",
        Key::H => "H",
        Key::I => "I",
        Key::J => "J",
        Key::K => "K",
        Key::L => "L",
        Key::M => "M",
        Key::N => "N",
        Key::O => "O",
        Key::P => "P",
        Key::Q => "Q",
        Key::R => "R",
        Key::S => "S",
        Key::T => "T",
        Key::U => "U",
        Key::V => "V",
        Key::W => "W",
        Key::X => "X",
        Key::Y => "Y",
        Key::Z => "Z",
        Key::Num0 => "0",
        Key::Num1 => "1",
        Key::Num2 => "2",
        Key::Num3 => "3",
        Key::Num4 => "4",
        Key::Num5 => "5",
        Key::Num6 => "6",
        Key::Num7 => "7",
        Key::Num8 => "8",
        Key::Num9 => "9",
        Key::F1 => "F1",
        Key::F2 => "F2",
        Key::F3 => "F3",
        Key::F4 => "F4",
        Key::F5 => "F5",
        Key::F6 => "F6",
        Key::F7 => "F7",
        Key::F8 => "F8",
        Key::F9 => "F9",
        Key::F10 => "F10",
        Key::F11 => "F11",
        Key::F12 => "F12",
        Key::Comma => ",",
        Key::Period => ".",
        Key::Slash => "/",
        Key::Backslash => "\\",
        Key::Semicolon => ";",
        Key::Minus => "-",
        Key::Equals => "=",
        Key::Space => "Space",
        Key::Tab => "Tab",
        Key::Enter => "Enter",
        Key::ArrowUp => "Up",
        Key::ArrowDown => "Down",
        Key::ArrowLeft => "Left",
        Key::ArrowRight => "Right",
        Key::Home => "Home",
        Key::End => "End",
        Key::PageUp => "PageUp",
        Key::PageDown => "PageDown",
        _ => "Key",
    }
}

fn parse_key(s: &str) -> Option<Key> {
    Some(match s {
        "a" => Key::A,
        "b" => Key::B,
        "c" => Key::C,
        "d" => Key::D,
        "e" => Key::E,
        "f" => Key::F,
        "g" => Key::G,
        "h" => Key::H,
        "i" => Key::I,
        "j" => Key::J,
        "k" => Key::K,
        "l" => Key::L,
        "m" => Key::M,
        "n" => Key::N,
        "o" => Key::O,
        "p" => Key::P,
        "q" => Key::Q,
        "r" => Key::R,
        "s" => Key::S,
        "t" => Key::T,
        "u" => Key::U,
        "v" => Key::V,
        "w" => Key::W,
        "x" => Key::X,
        "y" => Key::Y,
        "z" => Key::Z,
        "0" => Key::Num0,
        "1" => Key::Num1,
        "2" => Key::Num2,
        "3" => Key::Num3,
        "4" => Key::Num4,
        "5" => Key::Num5,
        "6" => Key::Num6,
        "7" => Key::Num7,
        "8" => Key::Num8,
        "9" => Key::Num9,
        "f1" => Key::F1,
        "f2" => Key::F2,
        "f3" => Key::F3,
        "f4" => Key::F4,
        "f5" => Key::F5,
        "f6" => Key::F6,
        "f7" => Key::F7,
        "f8" => Key::F8,
        "f9" => Key::F9,
        "f10" => Key::F10,
        "f11" => Key::F11,
        "f12" => Key::F12,
        "," | "comma" => Key::Comma,
        "." | "period" => Key::Period,
        "/" | "slash" => Key::Slash,
        "\\" | "backslash" => Key::Backslash,
        ";" | "semicolon" => Key::Semicolon,
        "-" | "minus" => Key::Minus,
        "=" | "equals" => Key::Equals,
        "space" => Key::Space,
        "tab" => Key::Tab,
        "enter" => Key::Enter,
        "up" | "arrowup" => Key::ArrowUp,
        "down" | "arrowdown" => Key::ArrowDown,
        "left" | "arrowleft" => Key::ArrowLeft,
        "right" | "arrowright" => Key::ArrowRight,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        _ => return None,
    })
}

/// Captures a single non-modifier key press from egui input when recording a shortcut.
pub fn capture_key_press(ctx: &egui::Context) -> Option<KeyBinding> {
    const RECORDABLE: &[Key] = &[
        Key::A, Key::B, Key::C, Key::D, Key::E, Key::F, Key::G, Key::H, Key::I, Key::J, Key::K,
        Key::L, Key::M, Key::N, Key::O, Key::P, Key::Q, Key::R, Key::S, Key::T, Key::U, Key::V,
        Key::W, Key::X, Key::Y, Key::Z, Key::Num0, Key::Num1, Key::Num2, Key::Num3, Key::Num4,
        Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9, Key::F1, Key::F2, Key::F3, Key::F4,
        Key::F5, Key::F6, Key::F7, Key::F8, Key::F9, Key::F10, Key::F11, Key::F12, Key::Comma,
        Key::Period, Key::Slash, Key::Backslash, Key::Semicolon, Key::Minus, Key::Equals,
        Key::Space, Key::Tab, Key::Enter, Key::ArrowUp, Key::ArrowDown, Key::ArrowLeft,
        Key::ArrowRight, Key::Home, Key::End, Key::PageUp, Key::PageDown,
    ];
    ctx.input(|i| {
        let mut mods = Modifiers::NONE;
        if i.modifiers.command || i.modifiers.ctrl {
            mods |= Modifiers::COMMAND;
        }
        if i.modifiers.alt {
            mods |= Modifiers::ALT;
        }
        if i.modifiers.shift {
            mods |= Modifiers::SHIFT;
        }
        for &key in RECORDABLE {
            if i.key_pressed(key) {
                return Some(KeyBinding::new(mods, key));
            }
        }
        None
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_round_trip_and_changed_only_shortcuts() {
        let base = std::env::var_os("NIGHTGIT_TEST_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!("rg-settings-db-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let mut db = SettingsDb::load_from(&dir);
        assert_eq!(db.theme_mode, ThemeMode::System);
        assert!(!db.diff_side_by_side);
        assert!(!db.history_current_branch);
        assert!(db.custom_shortcuts.is_empty());

        db.set_theme_mode(ThemeMode::Dark);
        db.set_diff_side_by_side(true);
        db.set_history_current_branch(true);
        db.set_ui_scale(1.005);
        let custom = KeyBinding::new(Modifiers::COMMAND | Modifiers::ALT, Key::R);
        db.set_shortcut(ShortcutAction::Refresh, custom);
        // Setting back to default should remove it from SQLite.
        db.set_shortcut(ShortcutAction::Fetch, ShortcutAction::Fetch.default_binding());

        let reloaded = SettingsDb::load_from(&dir);
        assert_eq!(reloaded.theme_mode, ThemeMode::Dark);
        assert!(reloaded.diff_side_by_side);
        assert!(reloaded.history_current_branch);
        assert!((reloaded.ui_scale - 1.005).abs() < 0.0001);
        assert_eq!(reloaded.custom_shortcuts.len(), 1);
        assert_eq!(reloaded.binding(ShortcutAction::Refresh), custom);
        assert_eq!(
            reloaded.binding(ShortcutAction::Fetch),
            ShortcutAction::Fetch.default_binding()
        );

        let repo = PathBuf::from(r"C:\Temp\Repo");
        assert!(!db.is_favorite_branch(&repo, "main"));
        assert!(db.toggle_favorite_branch(&repo, "main"));
        assert!(db.toggle_favorite_branch(&repo, "develop"));
        let reloaded = SettingsDb::load_from(&dir);
        assert!(reloaded.is_favorite_branch(&repo, "main"));
        assert!(reloaded.is_favorite_branch(&repo, "develop"));
        assert!(!db.toggle_favorite_branch(&repo, "main"));
        let reloaded = SettingsDb::load_from(&dir);
        assert!(!reloaded.is_favorite_branch(&repo, "main"));
        assert!(reloaded.is_favorite_branch(&repo, "develop"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn theme_ids_persist_and_reload() {
        let base = std::env::var_os("NIGHTGIT_TEST_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!("rg-settings-themes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let mut db = SettingsDb::load_from(&dir);
        assert_eq!(db.dark_theme_id, "builtin:dark");
        assert_eq!(db.light_theme_id, "builtin:light");

        db.set_dark_theme_id("custom:nord".to_string());
        db.set_light_theme_id("custom:solarized-light".to_string());

        let reloaded = SettingsDb::load_from(&dir);
        assert_eq!(reloaded.dark_theme_id, "custom:nord");
        assert_eq!(reloaded.light_theme_id, "custom:solarized-light");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
