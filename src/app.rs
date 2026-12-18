//! Application state, background event handling and the top level layout.
use crate::theme::{Radius, Space, TextSize};
use crate::azure::{
    self, AzureRepo,
    api::{PrThread, PullRequest, RepoOverview, WorkItem},
};
use crate::github::{
    self, GitHubRepo,
    api::{
        GhIssue, GhMergeMethod, GhPrComment, GhPullRequest, GhRepoOverview, GhWorkflowRun,
    },
};
use crate::config::{Config, RepoEntry};
use crate::settings_db::{SettingsDb, ShortcutAction};
use crate::ui::files::{FilePalette, FilesState};
use crate::ui::palette::CommandPalette;
use crate::ui::settings::SettingsModal;
use crate::graph::{GraphAction, GraphView};
use crate::launcher::Tool;
use crate::git::{BranchInfo, Remote, Stash, Submodule, Worktree};
use crate::model::*;
use crate::theme::{self, Palette};
use crate::ui::azure_page::{AzureSection, PrStatusFilter};
use crate::ui::github_page::{GhIssueFilter, GhPrFilter, GitHubSection};
use crate::ui::branches::{Scope, StatusFilter, Switcher};
use crate::ui::bulk::Bulk;
use crate::ui::changes::Changes;
use crate::ui::compare::CompareState;
use crate::ui::details::Details;
use crate::ui::dialogs::Dialog;
use crate::ui::jobs::{Done, Jobs, Msg, Op, Then};
use crate::ui::nav::{DiffTab, Overlay, OverlayFileList, OverlayKind, Page, Slot};
use crate::ui::toasts::{ToastKind, Toasts};
use crate::ui::watch::RepoWatch;
use crate::ui::{fonts, widgets::{self, Icon}};
use egui::{Frame, Key, Margin, Modifiers, Panel};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

const REFRESH_FOCUSED: Duration = Duration::from_secs(30);
const REFRESH_BACKGROUND: Duration = Duration::from_secs(60);
const WATCH_DEBOUNCE: Duration = Duration::from_millis(300);
const WATCH_MIN_INTERVAL: Duration = Duration::from_secs(1);
const LOG_PAGE: usize = 500;

/// Runtime state kept for every listed repository.
#[derive(Default)]
pub(crate) struct RepoState {
    pub status: Option<RepoStatus>,
    pub error: Option<String>,
    /// Merge, rebase, ... in progress.
    pub operation: Option<&'static str>,
    /// Linked worktrees (of a main working tree).
    pub linked: Vec<PathBuf>,
    /// Bumped whenever the change lists differ.
    pub revision: u64,
    /// Last message git prepared for a merge / squash commit.
    pending: Option<String>,
    in_flight: bool,
    /// Something changed while a status was running: run it once more.
    again: bool,
    /// Running operation that touches the index or working tree.
    pub task: Option<Op>,
    /// Running remote-only operation.
    pub net: Option<Op>,
    /// Queued index operations.
    pub queued: usize,
    /// Commit message draft.
    pub draft: String,
    pub amend: bool,
    /// Staged changes relative to `HEAD`'s first parent when `amend` is active.
    pub amend_staged: Option<Vec<FileChange>>,
    /// Pending request to pre-fill `draft` with HEAD's commit message.
    pub recall_head: bool,
}

impl RepoState {
    pub fn busy(&self) -> bool {
        self.task.is_some() || self.net.is_some()
    }

    /// Whether `op` may start now without racing a running one.
    pub fn allows(&self, op: &Op) -> bool {
        self.task.is_none() && (!op.needs_idle_network() || self.net.is_none())
    }

    /// Staged changes to show and count: `HEAD~1..index` while amending, otherwise `HEAD..index`.
    pub fn effective_staged<'a>(&'a self, status: &'a RepoStatus) -> &'a [FileChange] {
        if self.amend {
            self.amend_staged.as_deref().unwrap_or(&status.staged)
        } else {
            &status.staged
        }
    }
}

/// Everything that belongs to the currently selected repository.
#[derive(Default)]
pub(crate) struct View {
    pub commits: Vec<Commit>,
    pub graph: GraphView,
    /// HEAD and change count last handed to the graph.
    graph_key: (String, usize),
    pub branches: Vec<Branch>,
    pub authors: BTreeSet<String>,
    pub log_options: LogOptions,
    pub search: String,
    log_generation: u64,
    pub log_loading: bool,
    pub log_loading_since: Option<Instant>,
    log_again: bool,
    pub log_loaded: bool,
    pub log_error: Option<String>,
    pub details: Option<Details>,
    pub commits_diff: Option<crate::ui::commits::CommitsDiff>,
    pub commits_scroll_to: bool,
    pub commits_offset: f32,
    pub changes: Changes,
    /// Feature view covering the current page.
    pub overlay: Option<Overlay>,
    pub overlay_files: Option<OverlayFileList>,
    /// Open diff tabs for this repository.
    pub diff_tabs: Vec<DiffTab>,
    pub active_diff_tab: Option<usize>,
    pub scroll_to_active_diff_tab: bool,
    pub branch_list: Slot<(Vec<BranchInfo>, Vec<Remote>)>,
    pub compare: CompareState,
    pub stash_list: Slot<Vec<Stash>>,
    pub stash_selected: Option<String>,
    pub stash_files: Slot<Vec<FileChange>>,
    pub search_results: Slot<crate::git::SearchResults>,
    pub stashes_collapsed: bool,
    pub worktree_list: Slot<Vec<Worktree>>,
    pub remote_list: Slot<Vec<Remote>>,
    pub submodule_list: Slot<Vec<Submodule>>,
    pub submodule_filter: String,
    pub repo_files: Slot<Vec<String>>,
    pub files: FilesState,
    pub signatures: HashMap<String, CommitSignature>,
    pub signing_config: Option<SigningConfig>,
    pub commit_template: Option<Option<String>>,
    pub recent_messages: Option<Vec<String>>,
    pub azure_repo: Option<(String, AzureRepo)>,
    pub azure_overview: Slot<RepoOverview>,
    pub azure_pr_list: Slot<Vec<PullRequest>>,
    pub azure_pr_threads: Slot<Vec<PrThread>>,
    pub azure_work_items: Slot<Vec<WorkItem>>,
    pub azure_section: AzureSection,
    pub azure_pr_filter: PrStatusFilter,
    pub azure_pr_search: String,
    pub azure_pr_selected: Option<u64>,
    pub azure_pr_split_ratio: Option<f32>,
    pub azure_pr_comment_counts: HashMap<u64, usize>,
    pub azure_pr_comment_counts_pending: HashSet<u64>,
    /// When loading a count last failed, so it is retried later and not every frame.
    pub azure_pr_comment_counts_failed: HashMap<u64, std::time::Instant>,
    pub azure_pr_comment_counts_min_gen: u64,
    pub azure_work_item_cache: HashMap<u64, WorkItem>,
    pub github_repo: Option<(String, GitHubRepo)>,
    pub github_overview: Slot<GhRepoOverview>,
    pub github_pr_list: Slot<Vec<GhPullRequest>>,
    pub github_pr_comments: Slot<Vec<GhPrComment>>,
    pub github_workflow_runs: Slot<Vec<GhWorkflowRun>>,
    pub github_issues: Slot<Vec<GhIssue>>,
    pub github_section: GitHubSection,
    pub github_pr_filter: GhPrFilter,
    pub github_pr_selected: Option<u64>,
    pub github_issue_filter: GhIssueFilter,
    pub github_issue_assigned_only: bool,
    pub github_comment_draft: String,
    pub github_merge_method: GhMergeMethod,
    pub github_issue_cache: HashMap<u64, GhIssue>,
    pub details_filter: String,
    pub details_folded: HashSet<String>,
    pub nav_back: Vec<Page>,
    pub nav_forward: Vec<Page>,
}

pub struct App {
    pub(crate) config: Config,
    pub(crate) settings: SettingsDb,
    pub(crate) settings_modal: Option<SettingsModal>,
    pub(crate) theme_browser: crate::ui::theme_store::ThemeBrowserState,
    pub(crate) command_palette: Option<CommandPalette>,
    pub(crate) file_palette: Option<FilePalette>,
    pub(crate) jobs: Jobs,
    rx: Receiver<Msg>,
    pub(crate) repos: HashMap<PathBuf, RepoState>,
    pub(crate) view: View,
    pub(crate) tools: Vec<Tool>,
    pub(crate) dialog: Option<Dialog>,
    pub(crate) toasts: Toasts,
    pub(crate) console: crate::ui::console::ConsoleState,
    pub(crate) avatars: crate::ui::avatars::AvatarCache,
    pub(crate) open_tabs: Vec<crate::config::TabEntry>,
    pub(crate) closed_tabs: Vec<PathBuf>,
    pub(crate) tab_drag: Option<PathBuf>,
    pub(crate) scroll_to_active_tab: bool,
    watch: Option<RepoWatch>,
    watch_since: Option<Instant>,
    watch_last: Instant,
    last_refresh: Instant,
    was_focused: bool,
    next_id: u64,
    /// Repository search box and list state.
    pub(crate) filter: String,
    pub(crate) only_changes: bool,
    pub(crate) cursor: usize,
    pub(crate) focus_filter: bool,
    pub(crate) repo_selected: HashSet<PathBuf>,
    pub(crate) repo_anchor: Option<PathBuf>,
    /// The last click landed in the repository sidebar, so Del applies to it.
    pub(crate) repo_list_active: bool,
    pub(crate) repo_drag: Option<crate::ui::repos::RepoDragItem>,
    pub(crate) scanning: usize,
    /// Folder dialog requested by a button: `Some(true)` = scan.
    pub(crate) pick: Option<bool>,
    /// Folder dialog requested by a field of the open dialog.
    pub(crate) browse: bool,
    pub(crate) ctx: egui::Context,
    pub(crate) page: Page,
    pub(crate) stash_split_width: Option<f32>,
    pub(crate) search: crate::ui::search::SearchPanel,
    pub(crate) switcher: Option<Switcher>,
    pub(crate) branch_filter: String,
    pub(crate) branch_scope: Scope,
    pub(crate) branch_status: StatusFilter,
    pub(crate) branch_selected: HashSet<(String, bool)>,
    pub(crate) worktree_selected: HashSet<PathBuf>,
    pub(crate) bulk: Option<Bulk>,
    pub(crate) work: Option<crate::ui::work::Work>,
    /// Running clones.
    pub(crate) cloning: usize,
    /// A text field had the focus at the end of the last frame.
    pub(crate) typing: bool,
    app_icon: Option<egui::TextureHandle>,
}

/// Comparison key for paths on a case-insensitive file system.
pub(crate) fn path_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

pub(crate) fn repo_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn load_welcome_icon(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let bytes = include_bytes!("../assets/icon.png");
    let img = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    let color_img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &img);
    Some(ctx.load_texture("nightgit-app-icon", color_img, egui::TextureOptions::LINEAR))
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        fonts::install(&cc.egui_ctx);
        theme::setup(&cc.egui_ctx);

        let config = Config::load();
        let settings = SettingsDb::load();
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        cc.egui_ctx.set_zoom_factor(settings.ui_scale);
        theme::apply_density(&cc.egui_ctx, settings.density);
        cc.egui_ctx.data_mut(|d| {
            d.insert_temp(egui::Id::unique("diff-split"), settings.diff_side_by_side);
        });
        let (jobs, rx) = Jobs::new(cc.egui_ctx.clone());
        // The last selection may be a worktree that is not listed itself.
        let repos: HashMap<PathBuf, RepoState> = config
            .repos
            .iter()
            .map(|r| &r.path)
            .chain(config.selected.iter())
            .chain(config.open_tabs.iter().map(|t| &t.path))
            .map(|p| (p.clone(), RepoState::default()))
            .collect();

        let mut open_tabs: Vec<crate::config::TabEntry> = Vec::new();
        for t in &config.open_tabs {
            if repos.contains_key(&t.path) && !open_tabs.iter().any(|e| e.path == t.path) {
                open_tabs.push(t.clone());
            }
        }
        // Keep pinned tabs grouped at the left.
        open_tabs.sort_by_key(|t| !t.pinned);
        if let Some(sel) = &config.selected {
            if repos.contains_key(sel) && !open_tabs.iter().any(|e| &e.path == sel) {
                open_tabs.push(crate::config::TabEntry {
                    path: sel.clone(),
                    pinned: false,
                    color: crate::config::TabColor::None,
                });
            }
        }
        let mut app = App {
            config,
            settings,
            settings_modal: None,
            theme_browser: crate::ui::theme_store::ThemeBrowserState::new(),
            command_palette: None,
            file_palette: None,
            jobs,
            rx,
            repos,
            view: View::default(),
            tools: Vec::new(),
            dialog: None,
            toasts: Toasts::default(),
            console: crate::ui::console::ConsoleState::default(),
            avatars: crate::ui::avatars::AvatarCache::default(),
            open_tabs,
            closed_tabs: Vec::new(),
            tab_drag: None,
            scroll_to_active_tab: false,
            watch: None,
            watch_since: None,
            watch_last: Instant::now(),
            last_refresh: Instant::now(),
            was_focused: true,
            next_id: 0,
            filter: String::new(),
            only_changes: false,
            cursor: 0,
            focus_filter: false,
            repo_selected: HashSet::new(),
            repo_anchor: None,
            repo_list_active: false,
            repo_drag: None,
            scanning: 0,
            pick: None,
            browse: false,
            ctx: cc.egui_ctx.clone(),
            page: Page::Graph,
            stash_split_width: None,
            search: Default::default(),
            switcher: None,
            branch_filter: String::new(),
            branch_scope: Scope::default(),
            branch_status: StatusFilter::default(),
            branch_selected: HashSet::new(),
            worktree_selected: HashSet::new(),
            bulk: None,
            work: None,
            cloning: 0,
            typing: false,
            app_icon: load_welcome_icon(&cc.egui_ctx),
        };
        app.view.log_options.current_branch = app.settings.history_current_branch;
        app.apply_theme(&cc.egui_ctx);
        app.jobs.tools();

        let selected = app
            .config
            .selected
            .clone()
            .filter(|p| app.repos.contains_key(p))
            .or_else(|| app.config.repos.first().map(|r| r.path.clone()));
        if let Some(path) = selected {
            app.select(&cc.egui_ctx, path);
        }
        app.refresh_all();
        if !app.repos.is_empty() {
            app.start_bulk_background(crate::git::BulkOp::Fetch);
        }
        if let Some(arg) = std::env::args_os().nth(1) {
            app.jobs.add_repo(PathBuf::from(arg), true);
        }
        app
    }

    pub(crate) fn open_theme_store(&mut self, ctx: &egui::Context) {
        if self.theme_browser.open {
            self.close_themes_browser(ctx);
        } else {
            self.theme_browser.open = true;
        }
    }

    pub(crate) fn close_themes_browser(&mut self, ctx: &egui::Context) {
        self.theme_browser.open = false;
        if self.theme_browser.live_preview && self.theme_browser.live_preview_dirty {
            self.theme_browser.live_preview_dirty = false;
            self.apply_theme(ctx);
        }
    }

    pub(crate) fn apply_theme(&self, ctx: &egui::Context) {
        let dir = crate::vscode_theme::themes_dir().unwrap_or_default();
        let light = crate::vscode_theme::load_theme_by_id(&dir, &self.settings.light_theme_id)
            .or_else(|| crate::vscode_theme::load_theme_by_id(&dir, "builtin:light"))
            .expect("builtin:light theme must load");
        let dark = crate::vscode_theme::load_theme_by_id(&dir, &self.settings.dark_theme_id)
            .or_else(|| crate::vscode_theme::load_theme_by_id(&dir, "builtin:dark"))
            .expect("builtin:dark theme must load");
        theme::apply_palettes(ctx, light.palette, dark.palette);
        crate::ui::features::highlight::set_themes(
            Some(light.syntect_theme),
            Some(dark.syntect_theme),
        );
        ctx.set_theme(self.settings.theme_mode.to_preference());
        ctx.set_zoom_factor(self.settings.ui_scale);
        theme::apply_density(ctx, self.settings.density);
    }

    pub(crate) fn save_config(&mut self) {
        if let Err(e) = self.config.save() {
            self.toasts
                .push(ToastKind::Error, "Could not save settings", e);
        }
    }

    pub(crate) fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub(crate) fn selected(&self) -> Option<&PathBuf> {
        self.config
            .selected
            .as_ref()
            .filter(|p| self.repos.contains_key(*p))
    }

    pub(crate) fn selected_status(&self) -> Option<&RepoStatus> {
        self.repos.get(self.selected()?)?.status.as_ref()
    }

    pub(crate) fn select(&mut self, ctx: &egui::Context, path: PathBuf) {
        // Selecting the repository on screen again changes nothing.
        let shown = self.watch.is_some() && self.config.selected.as_ref() == Some(&path);
        if shown || !self.repos.contains_key(&path) {
            return;
        }
        if self.has_unsaved_work_in_repo() {
            let ctx = ctx.clone();
            self.leaving_repo(move |app| app.select(&ctx, path));
            return;
        }
        self.ensure_tab(&path);
        self.scroll_to_active_tab = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
            "{} — NightGit",
            repo_name(&path)
        )));
        if self.config.selected.as_ref() != Some(&path) {
            self.config.selected = Some(path.clone());
            self.save_config();
        }
        self.view = View::default();
        self.view.azure_pr_search = self.config.azure_pr_search.clone();
        self.view.azure_pr_comment_counts_min_gen = self.next_id;
        self.view.log_options.max_count = LOG_PAGE;
        self.view.log_options.current_branch = self.settings.history_current_branch;
        self.switcher = None;
        self.branch_selected.clear();
        self.worktree_selected.clear();
        self.repo_selected.clear();
        if self.config.repos.iter().any(|r| r.path == path) {
            self.repo_selected.insert(path.clone());
            self.repo_anchor = Some(path.clone());
        } else {
            self.repo_anchor = None;
        }
        self.watch = Some(RepoWatch::new(&path, ctx.clone()));
        self.watch_since = None;
        self.request_status(&path);
        self.request_log();
        self.jobs.branches(path.clone());
        ctx.data_mut(|d| {
            d.insert_temp(
                egui::Id::unique("azure-custom-hosts"),
                self.settings.azure_custom_hosts.clone(),
            );
            d.insert_temp(
                egui::Id::unique("github-custom-hosts"),
                self.settings.github_custom_hosts.clone(),
            );
        });
        self.jobs
            .detect_azure_repo(path.clone(), self.settings.azure_custom_hosts.clone());
        self.jobs
            .detect_github_repo(path.clone(), self.settings.github_custom_hosts.clone());
        // The page stays the same, which makes comparing repositories easy.
        if self.page != Page::Stashes {
            self.load_stashes();
        }
        self.reload_page();
        self.auto_fetch(&path);
    }

    fn auto_fetch(&mut self, repo: &Path) {
        let Some(state) = self.repos.get_mut(repo) else {
            return;
        };
        if state.error.is_some() || !state.allows(&Op::AutoFetch) {
            return;
        }
        state.net = Some(Op::AutoFetch);
        self.jobs.op(repo.to_path_buf(), Op::AutoFetch);
    }

    /// The listed or known repository at this path.
    pub(crate) fn known_repo(&self, path: &Path) -> Option<PathBuf> {
        let key = path_key(path);
        self.repos.keys().find(|p| path_key(p) == key).cloned()
    }

    /// The repository a worktree belongs to, as far as the sidebar knows.
    pub(crate) fn main_tree_of(&self, repo: &Path) -> PathBuf {
        let key = path_key(repo);
        self.repos
            .iter()
            .find(|(_, s)| s.linked.iter().any(|p| path_key(p) == key))
            .map_or_else(|| repo.to_path_buf(), |(p, _)| p.clone())
    }

    /// Drop state of worktrees that are gone from the sidebar.
    fn prune_states(&mut self) {
        let mut wanted: HashSet<PathBuf> = self.config.selected.iter().cloned().collect();
        for entry in &self.config.repos {
            wanted.insert(entry.path.clone());
            if let Some(state) = self.repos.get(&entry.path) {
                wanted.extend(state.linked.iter().cloned());
            }
        }
        self.repos.retain(|path, _| wanted.contains(path));
    }

    pub(crate) fn finish_removed_repos(&mut self, ctx: &egui::Context, removed: &[PathBuf]) {
        let mut deselected = false;
        for path in removed {
            if self.config.selected.as_deref() == Some(path.as_path()) {
                deselected = true;
            }
            if self.repo_anchor.as_ref() == Some(path) {
                self.repo_anchor = None;
            }
            self.repo_selected.remove(path);
            self.repos.remove(path);
        }
        self.prune_states();
        if deselected {
            self.config.selected = None;
            self.view = View::default();
            self.watch = None;
            if let Some(next) = self.config.repos.first().map(|r| r.path.clone()) {
                self.select(ctx, next);
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Title("NightGit".into()));
            }
        }
    }

    pub(crate) fn remove_repo(&mut self, ctx: &egui::Context, path: &Path) {
        self.remove_repos(ctx, &[path.to_path_buf()]);
    }

    pub(crate) fn remove_repos(&mut self, ctx: &egui::Context, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        let removing_selected = self
            .config
            .selected
            .as_ref()
            .is_some_and(|sel| paths.contains(sel));
        if removing_selected && self.has_unsaved_work_in_repo() {
            let (ctx, paths) = (ctx.clone(), paths.to_vec());
            self.leaving_repo(move |app| app.remove_repos(&ctx, &paths));
            return;
        }
        let removed_set: HashSet<&PathBuf> = paths.iter().collect();
        let before = self.config.repos.len();
        self.config.repos.retain(|r| !removed_set.contains(&r.path));
        let count = before - self.config.repos.len();
        self.finish_removed_repos(ctx, paths);
        self.save_config();
        if count == 1 && paths.len() == 1 {
            self.toasts.push(
                ToastKind::Info,
                format!("Removed {} from the list", repo_name(&paths[0])),
                "No files were deleted.",
            );
        } else if count > 0 {
            self.toasts.push(
                ToastKind::Info,
                format!("Removed {count} repositories from the list"),
                "No files were deleted.",
            );
        }
    }

    /// Ask for a fresh status; if one is already running it is repeated afterwards.
    pub(crate) fn request_status(&mut self, path: &Path) {
        let urgent = self.config.selected.as_deref() == Some(path);
        if let Some(state) = self.repos.get_mut(path) {
            if state.in_flight {
                state.again = true;
            } else {
                state.in_flight = true;
                self.jobs.status(path.to_path_buf(), urgent, state.amend);
            }
        }
    }

    /// Refresh every repository, skipping those still being read.
    pub(crate) fn refresh_all(&mut self) {
        self.refresh_repos(true);
    }

    fn refresh_repos(&mut self, include_selected: bool) {
        self.last_refresh = Instant::now();
        let selected = self.config.selected.as_ref();
        for (path, state) in &mut self.repos {
            if !include_selected && selected == Some(path) {
                continue;
            }
            if !state.in_flight {
                state.in_flight = true;
                let urgent = selected == Some(path);
                self.jobs.status(path.clone(), urgent, state.amend);
            }
        }
    }

    /// Reload history now, discarding any request still running.
    pub(crate) fn request_log(&mut self) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let generation = self.id();
        self.view.log_generation = generation;
        self.view.log_loading = true;
        self.view.log_loading_since.get_or_insert_with(Instant::now);
        self.view.log_again = false;
        self.jobs
            .log(repo, self.view.log_options.clone(), generation);
    }

    /// Reload history and branches after something changed on disk.
    pub(crate) fn reload_history(&mut self) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        if self.view.log_loading {
            self.view.log_again = true;
        } else {
            self.request_log();
        }
        self.jobs.branches(repo);
        // Only for the counter on the tab; the page itself reloads on its own.
        if self.page != Page::Stashes {
            self.load_stashes();
        }
        if self.page != Page::Submodules {
            self.load_submodules();
        }
    }

    /// Everything on screen may be outdated.
    pub(crate) fn reload_all(&mut self) {
        self.reload_history();
        self.reload_page();
        self.refresh_overlay();
    }

    pub(crate) fn close_details(&mut self) {
        self.view.details = None;
        if matches!(self.view.overlay.as_ref().map(|o| &o.kind), Some(OverlayKind::CommitFile { .. }))
        {
            self.view.overlay = None;
        }
        self.view.graph.clear_selection();
    }

    pub(crate) fn run_op(&mut self, repo: PathBuf, op: Op) {
        let Some(state) = self.repos.get_mut(&repo) else {
            return;
        };
        if !state.allows(&op) {
            self.toasts.push(
                ToastKind::Info,
                "Please wait",
                "Another git operation is still running in this repository.",
            );
            return;
        }
        if op.is_remote_only() {
            state.net = Some(op.clone());
        } else if op.is_long() {
            state.task = Some(op.clone());
        } else {
            state.queued += 1;
        }
        self.jobs.op(repo, op);
    }

    /// Commit button / Ctrl+Enter, with VS Code style "smart commit".
    pub(crate) fn request_commit(&mut self, then: Then) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let Some(state) = self.repos.get(&repo) else {
            return;
        };
        let Some(status) = &state.status else { return };
        let conflicts = status
            .unstaged
            .iter()
            .any(|c| c.kind == ChangeKind::Conflicted);
        if state.draft.trim().is_empty() {
            self.toasts
                .push(ToastKind::Info, "Enter a commit message", "");
        } else if conflicts {
            self.toasts.push(
                ToastKind::Error,
                "Unresolved conflicts",
                "Resolve the conflicted files and stage them before committing.",
            );
        } else if !state.effective_staged(status).is_empty()
            || state.amend
            || state.operation == Some("merge")
        {
            self.commit(repo, false, then);
        } else if status.unstaged.is_empty() {
            self.toasts.push(ToastKind::Info, "Nothing to commit", "");
        } else {
            self.commit(repo, true, then);
        }
    }

    pub(crate) fn commit(&mut self, repo: PathBuf, stage_all: bool, then: Then) {
        let Some(state) = self.repos.get(&repo) else {
            return;
        };
        let op = Op::Commit {
            message: state.draft.trim().to_owned(),
            amend: state.amend,
            stage_all,
            then,
            options: None,
        };
        self.run_op(repo, op);
    }

    pub(crate) fn open_advanced_commit(&mut self, then: Then) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let Some(state) = self.repos.get(&repo) else {
            return;
        };
        let status = state.status.as_ref();
        let staged_count = status.map_or(0, |s| state.effective_staged(s).len());
        let unstaged_count = status.map_or(0, |s| s.unstaged.len());
        let can_push = state.net.is_none() && status.is_some_and(|s| !s.detached);
        let stage_all = staged_count == 0
            && unstaged_count > 0
            && !state.amend
            && state.operation != Some("merge");
        let mut message = state.draft.clone();
        if state.amend
            && message.trim().is_empty()
            && status.is_some_and(|s| !s.head.is_empty())
            && let Ok(head_msg) = crate::git::commit_message(&repo, "HEAD")
        {
            message = head_msg.trim_end().to_owned();
        }
        let (author_name, author_email) = crate::git::commit_identity(&repo);
        let signing = self
            .view
            .signing_config
            .clone()
            .unwrap_or_else(|| crate::git::commit_signing_info(&repo));
        let now = crate::git::current_local_datetime_iso();
        self.dialog = Some(Dialog::AdvancedCommit {
            repo,
            message,
            author_name: author_name.clone(),
            author_email: author_email.clone(),
            author_date: now.clone(),
            committer_same_as_author: true,
            committer_name: author_name,
            committer_email: author_email,
            committer_date: now,
            amend: state.amend,
            stage_all,
            staged_count,
            unstaged_count,
            signoff: false,
            allow_empty: false,
            no_verify: false,
            gpg_sign: signing.gpgsign,
            signing_configured: signing.gpgsign,
            can_push,
            then,
        });
    }

    /// Pre-fill an empty commit message box with the current HEAD commit message.
    pub(crate) fn fill_head_message(&mut self, repo: &Path) {
        let Some(state) = self.repos.get_mut(repo) else {
            return;
        };
        if state.draft.trim().is_empty()
            && let Some(status) = &state.status
            && !status.head.is_empty()
        {
            state.recall_head = true;
            self.jobs
                .head_message(repo.to_path_buf(), status.head.clone());
        }
    }

    /// Toggle amend; an empty message box is pre-filled with the last commit message
    /// and the last commit's files are loaded into Staged Changes.
    pub(crate) fn set_amend(&mut self, repo: &Path, amend: bool) {
        let Some(state) = self.repos.get_mut(repo) else {
            return;
        };
        state.amend = amend;
        state.revision += 1;
        if amend {
            self.fill_head_message(repo);
            self.request_status(repo);
        } else {
            state.recall_head = false;
            state.amend_staged = None;
        }
    }

    pub(crate) fn graph_action(&mut self, ctx: &egui::Context, action: GraphAction) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let confirm = |op: Op| Some(Dialog::confirm(repo.clone(), op));
        let dialog = match action {
            GraphAction::SelectCommit(hash) => {
                self.view.overlay = None;
                self.view.details_folded.clear();
                let cached_sig = self.view.signatures.get(&hash).cloned();
                self.view.details = Some(Details {
                    hash: hash.clone(),
                    files: None,
                    message: None,
                    signature: cached_sig,
                });
                self.jobs.commit_info(repo, hash);
                return;
            }
            GraphAction::SelectUncommitted => {
                self.view.details = None;
                self.view.overlay = None;
                return;
            }
            GraphAction::LoadMore => {
                // Only when the last page came back full and nothing is in flight.
                if !self.view.log_loading
                    && self.view.commits.len() >= self.view.log_options.max_count
                {
                    self.view.log_options.max_count += LOG_PAGE;
                    self.request_log();
                }
                return;
            }
            GraphAction::Stash => {
                self.run_op(repo, Op::StashPush);
                return;
            }
            GraphAction::Checkout(target) => return self.request_checkout(target),
            GraphAction::Merge(rev) => return self.request_merge(rev),
            GraphAction::InteractiveRebase(base) => return self.open_rebase(base),
            GraphAction::Compare(hash) => return self.compare_with_current(hash),
            GraphAction::OpenCommitOnAzure(hash) => {
                if let Some((_, az)) = &self.view.azure_repo {
                    let url = az.commit_url(&hash);
                    self.open_azure_url(&url);
                }
                return;
            }
            GraphAction::CopyAzureCommitLink(hash) => {
                if let Some((_, az)) = &self.view.azure_repo {
                    let url = az.commit_url(&hash);
                    ctx.copy_text(url);
                    self.toasts.push(ToastKind::Info, "Copied Azure DevOps commit link", "");
                }
                return;
            }
            GraphAction::OpenCommitOnGitHub(hash) => {
                if let Some((_, gh)) = &self.view.github_repo {
                    let url = gh.commit_url(&hash);
                    self.open_github_url(&url);
                }
                return;
            }
            GraphAction::CopyGitHubCommitLink(hash) => {
                if let Some((_, gh)) = &self.view.github_repo {
                    let url = gh.commit_url(&hash);
                    ctx.copy_text(url);
                    self.toasts.push(ToastKind::Info, "Copied GitHub commit link", "");
                }
                return;
            }
            GraphAction::Rebase(rev) => confirm(Op::Rebase(rev)),
            GraphAction::CherryPick(hash) => confirm(Op::CherryPick(hash)),
            GraphAction::Revert(hash) => confirm(Op::Revert(hash)),
            GraphAction::Reset(hash, mode) => confirm(Op::Reset(hash, mode)),
            GraphAction::DeleteRemoteBranch(name) => confirm(Op::DeleteRemoteBranch(name)),
            GraphAction::DeleteTag(name) => confirm(Op::DeleteTag(name)),
            GraphAction::DeleteBranch(name) => Some(Dialog::DeleteBranch {
                repo,
                name,
                force: false,
            }),
            GraphAction::CreateBranchAt(start) => Some(Dialog::NewBranch {
                repo,
                start,
                name: String::new(),
                switch: true,
            }),
            GraphAction::RenameBranch(old) => Some(Dialog::RenameBranch {
                repo,
                name: old.clone(),
                old,
            }),
            GraphAction::CreateTag(hash) => Some(Dialog::NewTag {
                repo,
                hash,
                name: String::new(),
                message: String::new(),
            }),
        };
        self.dialog = dialog;
    }

    /// Hand the current commits to the graph.
    fn push_graph(&mut self) {
        let (head, changes) = self
            .selected_status()
            .map(|s| (s.head.clone(), s.change_count()))
            .unwrap_or_default();
        self.view
            .graph
            .set_data(self.view.commits.clone(), &head, changes);
        self.view.graph_key = (head, changes);
    }

    fn on_status(
        &mut self,
        repo: PathBuf,
        result: Result<RepoStatus, String>,
        operation: Option<&'static str>,
        linked: Vec<PathBuf>,
        pending: Option<String>,
        amend_staged: Option<Vec<FileChange>>,
    ) {
        let Some(state) = self.repos.get_mut(&repo) else {
            return;
        };
        state.in_flight = false;
        let again = std::mem::take(&mut state.again);
        let operation_changed = state.operation != operation;
        state.operation = operation;

        // Offer git's prepared merge message; take it back if the merge went away.
        if state.pending != pending {
            match &pending {
                Some(message) if state.draft.trim().is_empty() => state.draft = message.clone(),
                None if state.pending.as_deref() == Some(state.draft.as_str()) => {
                    state.draft.clear()
                }
                _ => {}
            }
            state.pending = pending;
        }

        let mut history_changed = false;
        let mut files_changed = false;
        let new_amend_staged = if state.amend { amend_staged } else { None };
        let amend_changed = state.amend_staged != new_amend_staged;
        match result {
            Ok(new) => {
                if let Some(old) = &state.status {
                    history_changed = (&old.head, &old.branch, &old.upstream, old.ahead, old.behind)
                        != (&new.head, &new.branch, &new.upstream, new.ahead, new.behind);
                    files_changed = old.staged != new.staged
                        || old.unstaged != new.unstaged
                        || amend_changed;
                }
                if files_changed || state.status.is_none() {
                    state.revision += 1;
                }
                state.status = Some(new);
                state.amend_staged = new_amend_staged;
                state.error = None;
            }
            Err(e) => {
                state.status = None;
                state.amend_staged = None;
                state.error = Some(e);
            }
        }
        if state.linked != linked {
            state.linked = linked.clone();
            for path in linked {
                if self.known_repo(&path).is_none() {
                    self.repos.insert(path.clone(), RepoState::default());
                    self.request_status(&path);
                }
            }
            self.prune_states();
        }
        if again {
            self.request_status(&repo);
        }
        if self.selected() != Some(&repo) {
            return;
        }
        if history_changed {
            self.reload_history();
            self.reload_page();
        }
        if files_changed {
            self.follow_open_file();
        }
        if history_changed || files_changed || operation_changed {
            self.refresh_overlay();
        }
        let key = self
            .selected_status()
            .map(|s| (s.head.clone(), s.change_count()))
            .unwrap_or_default();
        if self.view.log_loaded && key != self.view.graph_key {
            self.push_graph();
        }
    }

    /// After the change lists moved, keep open working diff tabs on the same file.
    fn follow_open_file(&mut self) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let Some(state) = self.repos.get(&repo) else {
            return;
        };
        let Some(status) = state.status.as_ref() else {
            return;
        };
        let amend = state.amend;
        let staged_list = state.effective_staged(status).to_vec();
        let unstaged_list = status.unstaged.clone();
        let find = |list: &[FileChange], path: &str| list.iter().find(|c| c.path == path).cloned();

        let mut idx = 0;
        while idx < self.view.diff_tabs.len() {
            let OverlayKind::Working { path, staged, change } = self.view.diff_tabs[idx].kind.clone()
            else {
                idx += 1;
                continue;
            };
            let (same, other) = if staged {
                (&staged_list, &unstaged_list)
            } else {
                (&unstaged_list, &staged_list)
            };
            let target = find(same, &path)
                .map(|c| (c, staged))
                .or_else(|| find(other, &path).map(|c| (c, !staged)));
            match target {
                Some((new, side)) if side != staged || new.kind != change => {
                    let kind = OverlayKind::Working {
                        path: new.path.clone(),
                        staged: side,
                        change: new.kind,
                    };
                    let view = Box::new(crate::ui::features::DiffTool::working_amend(
                        repo.clone(),
                        new,
                        side,
                        amend,
                        &self.ctx,
                    ));
                    self.view.diff_tabs[idx].kind = kind;
                    self.view.diff_tabs[idx].view = view;
                    idx += 1;
                }
                Some(_) => {
                    idx += 1;
                }
                None => {
                    self.view.diff_tabs.remove(idx);
                    self.view.active_diff_tab = match self.view.active_diff_tab {
                        Some(active) if active == idx => {
                            if self.view.diff_tabs.is_empty() {
                                None
                            } else {
                                Some(idx.min(self.view.diff_tabs.len() - 1))
                            }
                        }
                        Some(active) if active > idx => Some(active - 1),
                        other => other,
                    };
                }
            }
        }
    }

    fn handle(&mut self, ctx: &egui::Context, msg: Msg) {
        match msg {
            Msg::Status {
                repo,
                result,
                operation,
                linked,
                pending,
                amend_staged,
            } => self.on_status(repo, result, operation, linked, pending, amend_staged),
            Msg::Log { generation, result } => {
                if generation != self.view.log_generation {
                    return;
                }
                self.view.log_loading = false;
                self.view.log_loading_since = None;
                self.view.log_loaded = true;
                match result {
                    Ok(commits) => {
                        if self.view.log_options.author.is_none() {
                            self.view
                                .authors
                                .extend(commits.iter().map(|c| c.author.clone()));
                        }
                        self.view.commits = commits;
                        self.view.log_error = None;
                    }
                    Err(e) => {
                        self.view.commits.clear();
                        self.view.log_error = Some(e);
                    }
                }
                self.push_graph();
                if self.view.log_again {
                    self.request_log();
                }
            }
            Msg::Branches { repo, result } => {
                if self.selected() != Some(&repo) {
                    return;
                }
                if let Ok(branches) = result {
                    self.view.branches = branches;
                    // A filtered branch may have been deleted or renamed.
                    if let Some(filter) = &self.view.log_options.branch
                        && !self.view.branches.iter().any(|b| &b.name == filter)
                    {
                        self.view.log_options.branch = None;
                        self.request_log();
                    }
                }
            }
            Msg::Loaded { generation, data } => self.on_loaded(generation, data),
            Msg::Bulk { run, result } => self.on_bulk(run, result),
            Msg::Created { dest, clone, result } => {
                if clone {
                    self.cloning = self.cloning.saturating_sub(1);
                }
                let name = repo_name(&dest);
                match result {
                    Ok(_) => {
                        let what = if clone { "Cloned" } else { "Initialized" };
                        self.toasts.push(ToastKind::Success, format!("{what} {name}"), "");
                        self.jobs.add_repo(dest, false);
                    }
                    Err(e) => {
                        let what = if clone { "Clone" } else { "Init" };
                        self.toasts.push(ToastKind::Error, format!("{what} failed · {name}"), e);
                    }
                }
            }
            Msg::Browsed(path) => {
                if let Some(dialog) = &mut self.dialog {
                    dialog.set_folder(&path);
                }
            }
            Msg::CommitInfo {
                repo,
                hash,
                files,
                message,
                signature,
            } => {
                if let Some(sig) = &signature {
                    self.view.signatures.insert(hash.clone(), sig.clone());
                }
                if self.selected() == Some(&repo)
                    && let Some(details) = &mut self.view.details
                    && details.hash == hash
                {
                    details.files = Some(files);
                    details.message = message.ok();
                    if signature.is_some() {
                        details.signature = signature;
                    }
                    if let (Some((_, az)), Some(msg)) = (&self.view.azure_repo, &details.message) {
                        let missing: Vec<u64> = azure::extract_work_item_ids(msg)
                            .into_iter()
                            .filter(|id| !self.view.azure_work_item_cache.contains_key(id))
                            .collect();
                        if !missing.is_empty() {
                            self.jobs.lookup_azure_work_items(az.clone(), missing);
                        }
                    }
                    if let (Some((_, gh)), Some(msg)) = (&self.view.github_repo, &details.message) {
                        let missing: Vec<u64> = github::extract_issue_ids(msg)
                            .into_iter()
                            .filter(|id| !self.view.github_issue_cache.contains_key(id))
                            .collect();
                        if !missing.is_empty() {
                            self.jobs.lookup_github_issues(gh.clone(), missing);
                        }
                    }
                }
            }
            Msg::HeadMessage { repo, result } => {
                if let Some(state) = self.repos.get_mut(&repo) {
                    let recall = std::mem::take(&mut state.recall_head);
                    if (state.amend || recall)
                        && state.draft.trim().is_empty()
                        && let Ok(message) = result
                    {
                        state.draft = message.trim_end().to_owned();
                    }
                }
            }
            Msg::OpDone { repo, op, result } => self.on_op_done(repo, op, result),
            Msg::Picked { scan, path } => {
                if scan {
                    self.scanning += 1;
                    self.jobs.scan(path);
                } else {
                    self.jobs.add_repo(path, false);
                }
            }
            Msg::Found {
                repos,
                select,
                scanned,
                error,
            } => self.on_found(ctx, repos, select, scanned, error),
            Msg::Tools(tools) => self.tools = tools,
            Msg::FileFailed(e) => self.toasts.push(ToastKind::Error, "Could not open the file", e),
            Msg::ToolOpened(tool, result) => {
                if let Err(e) = result {
                    self.toasts.push(
                        ToastKind::Error,
                        format!("Could not open {}", tool.label()),
                        e,
                    );
                }
            }
            Msg::AzureRepoDetected { repo, azure } => {
                if self.selected() == Some(&repo) {
                    self.view.azure_repo = azure;
                    self.view.graph.has_azure = self.view.azure_repo.is_some();
                    if self.view.azure_repo.is_some() {
                        self.refresh_azure();
                    } else if self.page == Page::Azure {
                        self.page = Page::Graph;
                    }
                }
            }
            Msg::AzurePrCreated(result) => match result {
                Ok(pr) => {
                    self.toasts.push(
                        ToastKind::Success,
                        format!("Created PR #{}", pr.id),
                        pr.title.clone(),
                    );
                    self.refresh_azure();
                    self.open_azure_url(&pr.url);
                }
                Err(e) => {
                    self.toasts.push(ToastKind::Error, "Could not create Pull Request", e);
                }
            },
            Msg::AzureOrgRepos(result) => {
                if let Some(Dialog::Clone { azure_repos, .. }) = &mut self.dialog {
                    *azure_repos = Some(result);
                }
            }
            Msg::AzureWorkItemLookup(result) => {
                if let Ok(items) = result {
                    for wi in items {
                        self.view.azure_work_item_cache.insert(wi.id, wi);
                    }
                }
            }
            Msg::GitHubRepoDetected { repo, github } => {
                if self.selected() == Some(&repo) {
                    self.view.github_repo = github;
                    self.view.graph.has_github = self.view.github_repo.is_some();
                    if self.view.github_repo.is_some() {
                        self.refresh_github();
                    } else if self.page == Page::GitHub {
                        self.page = Page::Graph;
                    }
                }
            }
            Msg::GitHubPrCreated(result) => match result {
                Ok(pr) => {
                    self.toasts.push(
                        ToastKind::Success,
                        format!("Created GitHub PR #{}", pr.number),
                        pr.title.clone(),
                    );
                    self.refresh_github();
                    self.open_github_url(&pr.html_url);
                }
                Err(e) => {
                    self.toasts.push(ToastKind::Error, "Could not create GitHub Pull Request", e);
                }
            },
            Msg::GitHubPrMerged { pr_number, result } => match result {
                Ok(msg) => {
                    self.toasts.push(
                        ToastKind::Success,
                        format!("Merged PR #{pr_number}"),
                        msg,
                    );
                    self.refresh_github();
                    if let Some((_, gh)) = self.view.github_repo.clone()
                        && self.view.github_pr_filter != GhPrFilter::Open
                    {
                        self.load_github_prs(&gh, self.view.github_pr_filter);
                    }
                }
                Err(e) => {
                    self.toasts.push(ToastKind::Error, format!("Could not merge PR #{pr_number}"), e);
                }
            },
            Msg::GitHubPrCommentPosted { pr_number, result } => match result {
                Ok(()) => {
                    self.toasts.push(ToastKind::Success, format!("Comment posted on PR #{pr_number}"), "");
                    if let Some((_, gh)) = self.view.github_repo.clone() {
                        self.load_github_pr_comments(&gh, pr_number);
                    }
                }
                Err(e) => {
                    self.toasts.push(ToastKind::Error, "Could not post comment", e);
                }
            },
            Msg::GitHubCloneRepos(result) => {
                if let Some(Dialog::Clone { github_repos, .. }) = &mut self.dialog {
                    *github_repos = Some(result);
                }
            }
            Msg::GitHubIssueLookup(result) => {
                if let Ok(items) = result {
                    for issue in items {
                        self.view.github_issue_cache.insert(issue.number, issue);
                    }
                }
            }
        }
    }

    fn on_op_done(&mut self, repo: PathBuf, op: Op, result: Result<Done, String>) {
        if matches!(op, Op::PurgeAndIgnore { .. })
            && matches!(self.dialog, Some(Dialog::PurgeProgress { .. }))
        {
            self.dialog = None;
        }
        let Some(state) = self.repos.get_mut(&repo) else {
            return;
        };
        if op.is_remote_only() {
            state.net = None;
        } else if op.is_long() {
            state.task = None;
        } else {
            state.queued = state.queued.saturating_sub(1);
        }
        let name = repo_name(&repo);
        let mut conflicts = false;
        let follow_up = match (&op, &result) {
            (Op::Commit { then: Then::Push, .. }, Ok(_)) => Some(Op::Push),
            (Op::Commit { then: Then::Sync, .. }, Ok(_)) => Some(Op::Sync),
            _ => None,
        };
        match result {
            Ok(done) => {
                if let Op::Commit { message, options, .. } = &op
                    && (state.draft.trim() == message || options.is_some())
                {
                    state.draft.clear();
                    state.amend = false;
                    state.amend_staged = None;
                }
                if let Some(draft) = done.draft {
                    state.draft = draft.trim_end().to_owned();
                }
                conflicts = done.conflicts;
                if conflicts {
                    let title = format!("{} stopped on conflicts · {name}", op.label());
                    self.toasts.push_with_action(
                        ToastKind::Info,
                        title,
                        done.text,
                        Some(("Resolve Conflicts".into(), crate::ui::toasts::ToastAction::OpenConflicts)),
                    );
                } else if let Some(title) = op.success() {
                    let action = if matches!(op, Op::Push | Op::ForcePush)
                        && self.selected() == Some(&repo)
                        && (self.view.azure_repo.is_some() || self.view.github_repo.is_some())
                    {
                        Some(("Create PR".into(), crate::ui::toasts::ToastAction::CreatePr))
                    } else {
                        None
                    };
                    self.toasts
                        .push_with_action(ToastKind::Success, format!("{title} · {name}"), done.text, action);
                }
            }
            Err(e) => {
                if matches!(op, Op::Push)
                    && e == crate::git::NO_REMOTE_TO_PUSH_ERR
                    && self.selected() == Some(&repo)
                    && self.dialog.is_none()
                {
                    self.dialog = Some(Dialog::Remote {
                        repo: repo.clone(),
                        existing: None,
                        name: "origin".to_owned(),
                        url: String::new(),
                    });
                } else if !matches!(op, Op::AutoFetch) {
                    self.toasts.push(
                        ToastKind::Error,
                        format!("{} failed · {name}", op.label()),
                        e,
                    );
                }
            }
        }
        if let Some(next) = follow_up {
            self.run_op(repo.clone(), next);
        }
        self.request_status(&repo);
        if self.selected() == Some(&repo) {
            if op.is_long() {
                self.reload_history();
                self.reload_page();
            }
            if matches!(
                op,
                Op::RemoteAdd { .. } | Op::RemoteRemove(_) | Op::RemoteEdit { .. }
            ) {
                self.jobs
                    .detect_azure_repo(repo.clone(), self.settings.azure_custom_hosts.clone());
                self.jobs
                    .detect_github_repo(repo.clone(), self.settings.github_custom_hosts.clone());
            } else if matches!(
                op,
                Op::Fetch | Op::AutoFetch | Op::Push | Op::ForcePush | Op::Publish { .. }
            ) {
                if self.view.azure_repo.is_some() {
                    self.refresh_azure();
                }
                if self.view.github_repo.is_some() {
                    self.refresh_github();
                }
            }
            self.refresh_overlay();
            // Take the user straight to the resolution.
            if conflicts && self.dialog.is_none() && !self.has_unsaved_work() {
                self.open_conflicts(None);
            }
        }
    }

    fn on_found(
        &mut self,
        ctx: &egui::Context,
        found: Vec<PathBuf>,
        select: bool,
        scanned: bool,
        error: Option<String>,
    ) {
        if scanned {
            self.scanning = self.scanning.saturating_sub(1);
        }
        if let Some(e) = error {
            self.toasts
                .push(ToastKind::Error, "Could not add repository", e);
        }
        let mut known: HashMap<String, PathBuf> = self
            .config
            .repos
            .iter()
            .map(|r| (path_key(&r.path), r.path.clone()))
            .collect();
        let mut first = None;
        let mut added = Vec::new();
        for path in found {
            let existing = known.get(&path_key(&path)).cloned();
            let path = existing.clone().unwrap_or(path);
            first.get_or_insert_with(|| path.clone());
            if existing.is_none() {
                known.insert(path_key(&path), path.clone());
                self.repos.entry(path.clone()).or_default();
                let next_order = self.config.next_level_order(&None);
                self.config.repos.push(RepoEntry {
                    path: path.clone(),
                    favorite: false,
                    group_id: None,
                    order: next_order,
                    worktrees_collapsed: false,
                });
                added.push(path);
            }
        }
        if scanned {
            let text = match added.len() {
                0 => "No new repositories found".to_owned(),
                1 => "Added 1 repository".to_owned(),
                n => format!("Added {n} repositories"),
            };
            self.toasts.push(ToastKind::Success, text, "");
        }
        if !added.is_empty() {
            self.save_config();
        }
        for path in &added {
            self.request_status(path);
        }
        if let Some(path) = first
            && (select || self.selected().is_none())
        {
            self.filter.clear();
            self.select(ctx, path);
        }
    }

    /// Process watcher events and the periodic refresh; schedules the next wake-up.
    fn tick(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let focused = ctx.input(|i| i.focused);
        if focused && !self.was_focused && now - self.last_refresh > Duration::from_secs(1) {
            self.refresh_all();
        }
        self.was_focused = focused;

        let interval = if focused {
            REFRESH_FOCUSED
        } else {
            REFRESH_BACKGROUND
        };
        if now.saturating_duration_since(self.last_refresh) >= interval {
            self.refresh_repos(self.watch.is_none());
        }
        let mut wake = interval.saturating_sub(now.saturating_duration_since(self.last_refresh));

        if self.watch.as_ref().is_some_and(|w| w.is_dirty()) {
            let since = *self.watch_since.get_or_insert(now);
            let due = (since + WATCH_DEBOUNCE).max(self.watch_last + WATCH_MIN_INTERVAL);
            if now >= due {
                let refs = self.watch.as_ref().is_some_and(|w| w.take());
                self.watch_since = None;
                self.watch_last = now;
                if let Some(repo) = self.selected().cloned() {
                    self.request_status(&repo);
                }
                if refs {
                    self.reload_history();
                    self.reload_page();
                }
                self.refresh_overlay();
            } else {
                wake = wake.min(due - now);
            }
        }
        ctx.request_repaint_after(wake);
    }

    pub(crate) fn toggle_repos_sidebar(&mut self) {
        self.config.show_repos = !self.config.show_repos;
        self.save_config();
    }

    pub(crate) fn toggle_scm_sidebar(&mut self) {
        self.config.show_scm = !self.config.show_scm;
        self.save_config();
    }

    pub(crate) fn cycle_sidebars(&mut self) {
        if self.selected().is_none() {
            self.config.show_repos = !self.config.show_repos;
        } else {
            match (self.config.show_repos, self.config.show_scm) {
                (true, true) => self.config.show_repos = false,
                (false, true) => self.config.show_scm = false,
                (true, false) => self.config.show_repos = false,
                (false, false) => {
                    self.config.show_repos = true;
                    self.config.show_scm = true;
                }
            }
        }
        self.save_config();
    }

    fn activity_bar_ui(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let changes = self
            .selected_status()
            .map_or(0, |s| s.change_count());
        let has_repo = self.selected().is_some();

        let m = theme::metrics(ui);
        let item_sz = m.activity_item_size;
        ui.vertical_centered(|ui| {
            ui.add_space(Space::XS);
            let item = |ui: &mut egui::Ui, icon: Icon, active: bool, badge: usize, tip: &str| {
                let size = egui::vec2(item_sz, item_sz);
                let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
                if resp.hovered() {
                    ui.painter().rect_filled(rect, Radius::MD, p.hover);
                } else if active {
                    ui.painter().rect_filled(rect, Radius::MD, p.selected);
                }
                if active {
                    let bar = egui::Rect::from_min_size(
                        egui::pos2(rect.left() - 3.0, rect.top() + 6.0),
                        egui::vec2(2.5, rect.height() - 12.0),
                    );
                    ui.painter().rect_filled(bar, 1.5, p.accent);
                }
                let color = if active || resp.hovered() { p.text } else { p.text_dim };
                widgets::paint_icon(ui.painter(), rect, icon, color);
                if badge > 0 {
                    let text = if badge > 99 { "99+".to_owned() } else { badge.to_string() };
                    let galley = ui.painter().layout_no_wrap(
                        text,
                        egui::FontId::proportional(TextSize::XS),
                        p.accent_text,
                    );
                    let bw = (galley.size().x + 6.0).max(14.0);
                    let brect = egui::Rect::from_min_size(
                        egui::pos2(rect.right() - bw + 2.0, rect.bottom() - 13.0),
                        egui::vec2(bw, 13.0),
                    );
                    ui.painter().rect_filled(brect, 6.5, p.accent_fill);
                    ui.painter().galley(
                        brect.center() - galley.size() / 2.0,
                        galley,
                        p.accent_text,
                    );
                }
                resp.on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(tip)
            };

            if item(
                ui,
                Icon::Folder,
                self.config.show_repos && !self.theme_browser.open,
                0,
                "Repositories (Ctrl+1)",
            )
            .clicked()
            {
                if self.theme_browser.open {
                    let ctx = ui.ctx().clone();
                    self.close_themes_browser(&ctx);
                    self.config.show_repos = true;
                    self.save_config();
                } else {
                    self.toggle_repos_sidebar();
                }
            }

            if has_repo {
                ui.add_space(Space::XS);
                if item(
                    ui,
                    Icon::Tree,
                    self.config.show_scm && !self.theme_browser.open,
                    changes,
                    "Source Control (Ctrl+2)",
                )
                .clicked()
                {
                    if self.theme_browser.open {
                        let ctx = ui.ctx().clone();
                        self.close_themes_browser(&ctx);
                        self.config.show_scm = true;
                        self.save_config();
                    } else {
                        self.toggle_scm_sidebar();
                    }
                }
            }

            ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                ui.add_space(Space::XS);
                let settings_tip = format!(
                    "Settings ({})",
                    self.settings.binding(ShortcutAction::OpenSettings).format()
                );
                if item(
                    ui,
                    Icon::Settings,
                    self.settings_modal.is_some(),
                    0,
                    &settings_tip,
                )
                .clicked()
                {
                    self.open_settings();
                }

                ui.add_space(Space::XS);
                let theme_active = self.theme_browser.open;
                if item(
                    ui,
                    Icon::Theme,
                    theme_active,
                    0,
                    "Themes & Open VSX Store",
                )
                .clicked()
                {
                    let ctx = ui.ctx().clone();
                    self.open_theme_store(&ctx);
                }

                if !self.config.show_repos || (has_repo && !self.config.show_scm) {
                    ui.add_space(Space::XS);
                    if widgets::icon_button(ui, Icon::ChevronRight, "Show all sidebars (Ctrl+B)")
                        .clicked()
                    {
                        self.config.show_repos = true;
                        self.config.show_scm = true;
                        self.save_config();
                    }
                }
            });
        });
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        if self
            .settings_modal
            .as_ref()
            .is_some_and(|m| m.keybindings.as_ref().is_some_and(|k| k.recording.is_some()))
        {
            return;
        }
        self.handle_tab_shortcuts(ctx);
        let hit = |settings: &SettingsDb, action: ShortcutAction| {
            let b = settings.binding(action);
            ctx.input_mut(|i| i.consume_key(b.modifiers, b.key))
        };
        if hit(&self.settings, ShortcutAction::CommandPalette)
            || ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F1))
        {
            self.open_command_palette();
        }
        if hit(&self.settings, ShortcutAction::QuickOpenFile) {
            self.open_file_palette();
        }
        if hit(&self.settings, ShortcutAction::OpenSettings) {
            self.open_settings();
        }
        if hit(&self.settings, ShortcutAction::QuickSwitchRepo) {
            if !self.config.show_repos {
                self.config.show_repos = true;
                self.save_config();
            }
            self.focus_filter = true;
        }
        if hit(&self.settings, ShortcutAction::ToggleRepos) {
            self.toggle_repos_sidebar();
        }
        if hit(&self.settings, ShortcutAction::ToggleScm) {
            self.toggle_scm_sidebar();
        }
        if hit(&self.settings, ShortcutAction::SearchInFiles) {
            self.open_search();
        }
        if hit(&self.settings, ShortcutAction::SwitchBranch) {
            self.open_switcher();
        }
        if hit(&self.settings, ShortcutAction::CycleSidebars) {
            self.cycle_sidebars();
        }
        if hit(&self.settings, ShortcutAction::Refresh) {
            self.refresh_all();
            self.reload_all();
        }
        if hit(&self.settings, ShortcutAction::Fetch)
            && let Some(repo) = self.selected().cloned()
        {
            self.run_op(repo, Op::Fetch);
        }
        if hit(&self.settings, ShortcutAction::Pull)
            && let Some(repo) = self.selected().cloned()
        {
            self.run_op(repo, Op::Pull);
        }
        if hit(&self.settings, ShortcutAction::Push)
            && let Some(repo) = self.selected().cloned()
        {
            self.run_op(repo, Op::Push);
        }
        if hit(&self.settings, ShortcutAction::StashChanges) {
            self.new_stash();
        }
        if hit(&self.settings, ShortcutAction::TabHistory) {
            self.go(Page::Graph);
        }
        if hit(&self.settings, ShortcutAction::TabBranches) {
            self.go(Page::Branches);
        }
        if hit(&self.settings, ShortcutAction::TabCompare) {
            self.go(Page::Compare);
        }
        if hit(&self.settings, ShortcutAction::TabStashes) {
            self.go(Page::Stashes);
        }
        if hit(&self.settings, ShortcutAction::TabRemotes) {
            self.go(Page::Remotes);
        }
        if hit(&self.settings, ShortcutAction::ToggleConsole) {
            self.console.open = !self.console.open;
        }
        // UI Zoom shortcuts (Ctrl+= / Ctrl+- / Ctrl+0).
        if ctx.input_mut(|i| {
            i.consume_key(Modifiers::COMMAND, Key::Plus)
                || i.consume_key(Modifiers::COMMAND, Key::Equals)
        }) {
            let next = (self.settings.ui_scale + 0.05).min(1.50);
            self.settings.set_ui_scale(next);
            self.apply_theme(ctx);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Minus)) {
            let next = (self.settings.ui_scale - 0.05).max(0.80);
            self.settings.set_ui_scale(next);
            self.apply_theme(ctx);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Num0)) {
            self.settings.set_ui_scale(1.0);
            self.apply_theme(ctx);
        }
        // UI Zoom with Ctrl + MouseWheel (0.5% per step).
        let wheel_steps: f32 = ctx.input_mut(|i| {
            let mut steps = 0.0f32;
            i.events.retain(|ev| {
                if let egui::Event::MouseWheel { delta, modifiers, .. } = ev
                    && modifiers.command
                    && delta.y != 0.0
                {
                    steps += delta.y.signum();
                    return false;
                }
                true
            });
            if steps != 0.0 {
                i.smooth_scroll_delta = egui::Vec2::ZERO;
            }
            steps
        });
        if wheel_steps != 0.0 {
            let next = (self.settings.ui_scale + wheel_steps * 0.005).clamp(0.80, 1.50);
            self.settings.set_ui_scale(next);
            self.apply_theme(ctx);
        }
        // Navigation Back / Forward (Alt+Left / Alt+Right or mouse Extra1 / Extra2).
        let back = ctx.input_mut(|i| {
            i.consume_key(Modifiers::ALT, Key::ArrowLeft)
                || i.pointer.button_pressed(egui::PointerButton::Extra1)
        });
        let forward = ctx.input_mut(|i| {
            i.consume_key(Modifiers::ALT, Key::ArrowRight)
                || i.pointer.button_pressed(egui::PointerButton::Extra2)
        });
        if back {
            self.nav_back();
        } else if forward {
            self.nav_forward();
        }
    }

    /// Escape goes back: feature view, then page, then commit details. Runs after the
    /// panels so that a view can use the key itself.
    fn escape(&mut self, ctx: &egui::Context) {
        let free = self.dialog.is_none()
            && self.switcher.is_none()
            && self.settings_modal.is_none()
            && self.command_palette.is_none()
            && self.file_palette.is_none()
            && !self.typing
            && !egui::Popup::is_any_open(ctx)
            && ctx.memory(|m| m.top_modal_layer().is_none());
        let somewhere = self.has_active_view()
            || self.page != Page::Graph
            || self.view.details.is_some();
        if free && somewhere && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            if self.view.overlay.is_some() {
                self.close_overlay();
            } else if let Some(idx) = self.view.active_diff_tab {
                self.close_diff_tab(idx);
            } else if self.page != Page::Graph {
                self.go(Page::Graph);
            } else {
                self.close_details();
            }
        } else if free
            && !self.filter.is_empty()
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            self.filter.clear();
            self.cursor = 0;
        }
    }

    /// Start filtering repositories when the user types while no text field or modal is active.
    fn type_to_filter_repos(&mut self, ctx: &egui::Context) {
        let free = self.dialog.is_none()
            && self.switcher.is_none()
            && self.settings_modal.is_none()
            && self.command_palette.is_none()
            && self.file_palette.is_none()
            && !self.repos.is_empty()
            && !ctx.text_edit_focused()
            && !ctx.egui_wants_keyboard_input()
            && !egui::Popup::is_any_open(ctx)
            && ctx.memory(|m| m.top_modal_layer().is_none());
        if !free {
            return;
        }
        let typed: String = ctx.input(|i| {
            if i.modifiers.ctrl || i.modifiers.alt || i.modifiers.mac_cmd || i.modifiers.command {
                return String::new();
            }
            let has_key = i
                .events
                .iter()
                .any(|e| matches!(e, egui::Event::Key { pressed: true, .. }));
            if !has_key {
                return String::new();
            }
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Text(t)
                        if !t.is_empty()
                            && !t.chars().all(char::is_whitespace)
                            && !t.chars().any(char::is_control) =>
                    {
                        Some(t.as_str())
                    }
                    _ => None,
                })
                .collect()
        });
        if typed.is_empty() {
            return;
        }
        if !self.config.show_repos {
            self.config.show_repos = true;
            self.save_config();
        }
        self.filter.push_str(&typed);
        self.cursor = 0;
        self.focus_filter = true;
        ctx.request_repaint();
    }

    fn main_ui(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        if self.theme_browser.open && self.theme_browser.selected.is_some() {
            ui.painter().rect_filled(ui.max_rect(), 0.0, p.bg);
            self.theme_detail_ui(ui);
            return;
        }
        if self.selected().is_none() {
            ui.painter().rect_filled(ui.max_rect(), 0.0, p.bg);
            self.welcome_ui(ui);
            return;
        }
        let m = theme::metrics(ui);
        Panel::top("toolbar")
            .frame(
                Frame::new()
                    .fill(p.panel_bg)
                    .inner_margin(m.toolbar_margin),
            )
            .show(ui, |ui| self.toolbar_ui(ui));
        self.banner_ui(ui);
        let commit_file = |k: &OverlayKind| matches!(k, OverlayKind::CommitFile { .. });
        if self.page == Page::Graph
            && self.view.details.is_some()
            && self.active_overlay_kind().is_none_or(commit_file)
        {
            Panel::bottom("details")
                .resizable(true)
                .default_size(240.0)
                .size_range(130.0..=560.0)
                .frame(
                    Frame::new()
                        .fill(p.panel_bg)
                        .inner_margin(m.toolbar_margin),
                )
                .show(ui, |ui| self.details_ui(ui));
        }
        let page = !self.has_active_view()
            && self.page != Page::Graph
            && self.page != Page::Commits
            && self.page != Page::Files;
        let margin = if page { Margin::symmetric(14, 10) } else { Margin::ZERO };
        egui::CentralPanel::default_margins()
            .frame(Frame::new().fill(p.bg).inner_margin(margin))
            .show(ui, |ui| {
                if self.view.overlay.is_some() {
                    self.overlay_ui(ui);
                    return;
                }
                if self.view.active_diff_tab.is_some() {
                    self.diff_tab_ui(ui);
                    return;
                }
                match self.page {
                    Page::Commits => self.commits_ui(ui),
                    Page::Branches => self.branches_ui(ui),
                    Page::Compare => self.compare_ui(ui),
                    Page::Stashes => self.stashes_ui(ui),
                    Page::Worktrees => self.worktrees_ui(ui),
                    Page::Remotes => self.remotes_ui(ui),
                    Page::Submodules => self.submodules_ui(ui),
                    Page::Files => self.files_ui(ui),
                    Page::Azure => self.azure_ui(ui),
                    Page::GitHub => self.github_ui(ui),
                    Page::Graph => {
                        if let Some(error) = &self.view.log_error {
                            widgets::empty_state(ui, "Could not read the history", error);
                        } else if !self.view.log_loaded {
                            ui.centered_and_justified(|ui| ui.spinner());
                        } else if let Some(action) =
                            self.view.graph.show(ui, &mut self.avatars, &self.view.signatures)
                        {
                            self.graph_action(ui.ctx(), action);
                        }
                    }
                }
            });
    }

    fn handle_drop(&mut self, ctx: &egui::Context) {
        let (hovering, dropped) = ctx.input(|i| {
            (!i.raw.hovered_files.is_empty(), i.raw.dropped_files.clone())
        });
        if hovering {
            let p = theme::Palette::for_ctx(ctx);
            let rect = ctx.content_rect();
            egui::Area::new(egui::Id::unique("drop_overlay"))
                .order(egui::Order::Foreground)
                .fixed_pos(rect.min)
                .show(ctx, |ui| {
                    ui.allocate_rect(rect, egui::Sense::hover());
                    ui.painter().rect_filled(
                        rect,
                        0.0,
                        p.bg.gamma_multiply(0.75),
                    );
                    let card = egui::Rect::from_center_size(rect.center(), egui::vec2(340.0, 96.0));
                    ui.painter().rect_filled(card, Radius::LG, p.panel_bg);
                    ui.painter().rect_stroke(
                        card,
                        Radius::LG,
                        egui::Stroke::new(2.0, p.accent),
                        egui::StrokeKind::Inside,
                    );
                    ui.painter().text(
                        card.center(),
                        egui::Align2::CENTER_CENTER,
                        "Drop folder(s) to add repositories",
                        fonts::semibold(TextSize::LG),
                        p.text,
                    );
                });
        }
        for file in dropped {
            self.jobs.add_or_scan(file.path().to_path_buf());
        }
    }

    fn welcome_ui(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.25);
            if let Some(tex) = &self.app_icon {
                ui.add(egui::Image::new(tex).fit_to_exact_size(egui::vec2(72.0, 72.0)));
                ui.add_space(Space::MD);
            }
            ui.label(egui::RichText::new("Welcome to NightGit").font(fonts::semibold(TextSize::XL)));
            ui.add_space(Space::XS);
            ui.label(
                egui::RichText::new("See uncommitted and unpushed work across all repositories.")
                    .color(p.text_dim),
            );
            ui.add_space(Space::LG);
            if widgets::primary_button(ui, "Add repository", 220.0).clicked() {
                self.pick = Some(false);
            }
            ui.add_space(Space::XS);
            if ui
                .add(egui::Button::new("Scan folder").min_size(egui::vec2(220.0, 30.0)))
                .clicked()
            {
                self.pick = Some(true);
            }
            ui.add_space(Space::XS);
            if ui
                .add(egui::Button::new("Clone repository").min_size(egui::vec2(220.0, 30.0)))
                .clicked()
            {
                self.new_clone();
            }
            if self.scanning > 0 {
                ui.add_space(Space::SM);
                ui.spinner();
            }
            ui.add_space(Space::XL);
            let cmd_sc = self.settings.binding(ShortcutAction::CommandPalette).format();
            let switch_sc = self.settings.binding(ShortcutAction::QuickSwitchRepo).format();
            let repos_sc = self.settings.binding(ShortcutAction::ToggleRepos).format();
            let settings_sc = self.settings.binding(ShortcutAction::OpenSettings).format();
            Frame::new()
                .fill(p.panel_bg)
                .stroke(egui::Stroke::new(1.0, p.border))
                .corner_radius(Radius::LG)
                .inner_margin(Margin::symmetric(18, 12))
                .show(ui, |ui| {
                    ui.set_width(320.0);
                    ui.label(
                        egui::RichText::new("QUICK SHORTCUTS")
                            .font(fonts::semibold(TextSize::XS))
                            .color(p.text_dim),
                    );
                    ui.add_space(Space::SM);
                    for (label, sc) in [
                        ("Command Palette", cmd_sc.as_str()),
                        ("Quick Switch Repository", switch_sc.as_str()),
                        ("Toggle Repositories Sidebar", repos_sc.as_str()),
                        ("Settings", settings_sc.as_str()),
                        ("UI Zoom", "Ctrl + / - / 0"),
                        ("Drag & Drop", "Drop any repo folder here"),
                    ] {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(label).size(TextSize::SM).color(p.text));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(
                                    egui::RichText::new(sc)
                                        .monospace()
                                        .size(TextSize::SM)
                                        .color(p.text_dim),
                                );
                            });
                        });
                    }
                });
        });
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(msg) = self.rx.try_recv() {
            self.handle(ctx, msg);
        }
        self.tick(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let p = Palette::of(ui);
        self.shortcuts(&ctx);
        // Closing the window would also lose the editor's work.
        if ctx.input(|i| i.viewport().close_requested()) && self.has_unsaved_work_in_repo() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.leaving_repo(|app| app.ctx.send_viewport_cmd(egui::ViewportCommand::Close));
        }

        let m = theme::metrics(ui);
        let sidebar = Frame::new()
            .fill(p.panel_bg)
            .inner_margin(m.panel_margin);
        Panel::bottom("status_bar")
            .frame(
                Frame::new()
                    .fill(p.statusbar_bg)
                    .inner_margin(m.statusbar_margin),
            )
            .show(ui, |ui| self.status_bar_ui(ui));
        if self.console.open {
            Panel::bottom("git_console")
                .resizable(true)
                .default_size(210.0)
                .size_range(120.0..=500.0)
                .frame(
                    Frame::new()
                        .fill(p.panel_bg)
                        .inner_margin(m.toolbar_margin),
                )
                .show(ui, |ui| self.console_ui(ui));
        }
        Panel::left("activity_bar")
            .resizable(false)
            .exact_size(m.activity_bar_w)
            .frame(
                Frame::new()
                    .fill(p.panel_bg)
                    .inner_margin(Margin::symmetric(4, 6)),
            )
            .show(ui, |ui| self.activity_bar_ui(ui));
        if self.theme_browser.open {
            Panel::left("themes")
                .resizable(true)
                .default_size(280.0)
                .size_range(220.0..=440.0)
                .frame(sidebar)
                .show(ui, |ui| self.themes_sidebar_ui(ui));
        } else if self.config.show_repos {
            Panel::left("repositories")
                .resizable(true)
                .default_size(250.0)
                .size_range(190.0..=440.0)
                .frame(sidebar)
                .show(ui, |ui| self.repos_ui(ui));
        }
        if self.selected().is_some() && !self.open_tabs.is_empty() {
            Panel::top("repo_tabs")
                .show_separator_line(true)
                .frame(
                    Frame::new()
                        .fill(p.bg)
                        .inner_margin(Margin::symmetric(m.panel_margin.left, (m.panel_margin.top / 2).max(2))),
                )
                .show(ui, |ui| self.repo_tabs_ui(ui));
        }
        if self.selected().is_some() && self.config.show_scm && !self.theme_browser.open {
            Panel::left("source-control")
                .resizable(true)
                .default_size(320.0)
                .size_range(260.0..=560.0)
                .frame(sidebar.fill(p.panel_bg))
                .show(ui, |ui| self.scm_ui(ui));
        }
        egui::CentralPanel::no_frame().show(ui, |ui| self.main_ui(ui));

        self.escape(&ctx);
        self.command_palette_ui(&ctx);
        self.file_palette_ui(&ctx);
        self.settings_ui(&ctx);
        self.switcher_ui(&ctx);
        self.bulk_ui(&ctx);
        self.work_ui(&ctx);
        self.dialog_ui(&ctx);
        if let Some(toast_act) = self.toasts.show(&ctx) {
            match toast_act {
                crate::ui::toasts::ToastAction::OpenConflicts => {
                    if let Some(repo) = self.selected().cloned() {
                        let first = self
                            .repos
                            .get(&repo)
                            .and_then(|s| s.status.as_ref())
                            .and_then(|st| {
                                st.unstaged
                                    .iter()
                                    .find(|c| c.kind == ChangeKind::Conflicted)
                                    .map(|c| c.path.clone())
                            });
                        self.open_conflicts(first);
                    }
                }
                crate::ui::toasts::ToastAction::CreatePr => {
                    if let Some(repo) = self.selected().cloned() {
                        if let Some((_, az)) = self.view.azure_repo.clone() {
                            self.open_create_pr_dialog(&repo, &az);
                        } else if let Some((_, gh)) = self.view.github_repo.clone() {
                            self.open_create_github_pr_dialog(&repo, &gh);
                        }
                    }
                }
                crate::ui::toasts::ToastAction::CopyText { text, .. } => {
                    ctx.copy_text(text);
                }
            }
        }
        self.handle_drop(&ctx);
        self.type_to_filter_repos(&ctx);
        self.typing = ctx.text_edit_focused();

        if std::mem::take(&mut self.browse) {
            let dialog = rfd::FileDialog::new().set_title("Choose a folder").set_parent(frame);
            self.jobs.browse(dialog);
        }

        if let Some(scan) = self.pick.take() {
            let title = if scan {
                "Scan folder for repositories"
            } else {
                "Add repository"
            };
            let dialog = rfd::FileDialog::new().set_title(title).set_parent(frame);
            self.jobs.pick_folder(dialog, scan);
        }
    }
}
