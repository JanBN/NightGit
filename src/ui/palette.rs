//! Command Palette (Ctrl+K): quick keyboard access to navigation, git ops, and settings.
use crate::ui::widgets::Pointer as _;
use crate::theme::{Radius, Space, TextSize};
use crate::app::App;
use crate::settings_db::ShortcutAction;
use crate::ui::fonts::semibold;
use crate::ui::jobs::Op;
use crate::ui::nav::Page;
use egui::{Align2, Color32, FontId, Id, Key, Sense, vec2};

#[derive(Default)]
pub struct CommandPalette {
    pub query: String,
    pub cursor: usize,
    pub focus: bool,
    pub themes: Vec<(String, String, crate::vscode_theme::ThemeKind)>,
}

#[derive(Clone)]
enum CmdKind {
    Go(Page),
    Reflog,
    Op(Op),
    StashDialog,
    SwitchBranch,
    CreateBranch,
    RenameCurrentBranch,
    MergeBranch,
    AbortMerge,
    SearchInFiles,
    WorkOverview,
    SwitchRepo,
    QuickOpenFile,
    ToggleRepos,
    ToggleScm,
    ToggleConsole,
    CycleTheme,
    OpenThemes,
    ApplyTheme {
        id: String,
        kind: crate::vscode_theme::ThemeKind,
    },
    ToggleDiffSplit,
    OpenSettings,
    Refresh,
    OpenTool(crate::launcher::Tool),
    OpenAzureUrl(String),
    AzureCreatePr,
    OpenGitHubUrl(String),
    GitHubCreatePr,
    PinCurrentTab,
    CloseCurrentTab,
    CloseOtherTabs,
    CloseTabsLeft,
    CloseTabsRight,
    CloseUnpinnedTabs,
    ReopenClosedTab,
    JumpToHead,
    NavBack,
    NavForward,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ToggleCompact,
}

struct CmdItem {
    label: String,
    shortcut: Option<ShortcutAction>,
    kind: CmdKind,
}

impl App {
    pub(crate) fn open_command_palette(&mut self) {
        let mut themes = vec![
            (
                "builtin:dark".to_string(),
                "NightGit Dark".to_string(),
                crate::vscode_theme::ThemeKind::Dark,
            ),
            (
                "builtin:light".to_string(),
                "NightGit Light".to_string(),
                crate::vscode_theme::ThemeKind::Light,
            ),
        ];
        if let Some(dir) = crate::vscode_theme::themes_dir() {
            for entry in crate::vscode_theme::list_installed_themes(&dir) {
                themes.push((entry.id, entry.name, entry.kind));
            }
        }
        self.command_palette = Some(CommandPalette {
            query: String::new(),
            cursor: 0,
            focus: true,
            themes,
        });
    }

    pub(crate) fn command_palette_ui(&mut self, ctx: &egui::Context) {
        let Some(mut palette) = self.command_palette.take() else {
            return;
        };
        let p = crate::theme::Palette::for_ctx(ctx);
        let mut close = false;
        let mut run: Option<CmdKind> = None;

        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
            close = true;
        }

        let mut items = vec![
            CmdItem { label: "Go to History".into(), shortcut: Some(ShortcutAction::TabHistory), kind: CmdKind::Go(Page::Graph) },
            CmdItem { label: "Go to Commits".into(), shortcut: None, kind: CmdKind::Go(Page::Commits) },
            CmdItem { label: "Go to Branches".into(), shortcut: Some(ShortcutAction::TabBranches), kind: CmdKind::Go(Page::Branches) },
            CmdItem { label: "Go to Compare".into(), shortcut: Some(ShortcutAction::TabCompare), kind: CmdKind::Go(Page::Compare) },
            CmdItem { label: "Go to Stashes".into(), shortcut: Some(ShortcutAction::TabStashes), kind: CmdKind::Go(Page::Stashes) },
            CmdItem { label: "Go to Worktrees".into(), shortcut: None, kind: CmdKind::Go(Page::Worktrees) },
            CmdItem { label: "Go to Remotes".into(), shortcut: Some(ShortcutAction::TabRemotes), kind: CmdKind::Go(Page::Remotes) },
            CmdItem { label: "Go to Files".into(), shortcut: None, kind: CmdKind::Go(Page::Files) },
            CmdItem { label: "Quick Open File…".into(), shortcut: Some(ShortcutAction::QuickOpenFile), kind: CmdKind::QuickOpenFile },
            CmdItem { label: "Open Reflog".into(), shortcut: None, kind: CmdKind::Reflog },
            CmdItem { label: "Fetch from Remote".into(), shortcut: Some(ShortcutAction::Fetch), kind: CmdKind::Op(Op::Fetch) },
            CmdItem { label: "Pull".into(), shortcut: Some(ShortcutAction::Pull), kind: CmdKind::Op(Op::Pull) },
            CmdItem { label: "Push".into(), shortcut: Some(ShortcutAction::Push), kind: CmdKind::Op(Op::Push) },
            CmdItem { label: "Stash Changes…".into(), shortcut: Some(ShortcutAction::StashChanges), kind: CmdKind::StashDialog },
            CmdItem { label: "Pop Latest Stash".into(), shortcut: None, kind: CmdKind::Op(Op::StashPop) },
            CmdItem { label: "Work in Progress (all repositories)".into(), shortcut: None, kind: CmdKind::WorkOverview },
            CmdItem { label: "Search in Files…".into(), shortcut: Some(ShortcutAction::SearchInFiles), kind: CmdKind::SearchInFiles },
            CmdItem { label: "Switch Branch…".into(), shortcut: Some(ShortcutAction::SwitchBranch), kind: CmdKind::SwitchBranch },
            CmdItem { label: "Git: Merge Branch into Current…".into(), shortcut: None, kind: CmdKind::MergeBranch },
            CmdItem { label: "Switch Repository…".into(), shortcut: Some(ShortcutAction::QuickSwitchRepo), kind: CmdKind::SwitchRepo },
            CmdItem { label: "Refresh Repository".into(), shortcut: Some(ShortcutAction::Refresh), kind: CmdKind::Refresh },
            CmdItem { label: "Toggle Repositories Sidebar".into(), shortcut: Some(ShortcutAction::ToggleRepos), kind: CmdKind::ToggleRepos },
            CmdItem { label: "Toggle Source Control Sidebar".into(), shortcut: Some(ShortcutAction::ToggleScm), kind: CmdKind::ToggleScm },
            CmdItem { label: "Toggle Git Activity Console".into(), shortcut: Some(ShortcutAction::ToggleConsole), kind: CmdKind::ToggleConsole },
            CmdItem { label: "Cycle Theme (Auto / Dark / Light)".into(), shortcut: None, kind: CmdKind::CycleTheme },
            CmdItem { label: "Themes: Browse & Install Themes".into(), shortcut: None, kind: CmdKind::OpenThemes },
            CmdItem { label: "Themes: Switch Theme".into(), shortcut: None, kind: CmdKind::OpenThemes },
            CmdItem { label: "Toggle Diff Side-by-Side".into(), shortcut: None, kind: CmdKind::ToggleDiffSplit },
            CmdItem { label: "Jump to HEAD Commit".into(), shortcut: None, kind: CmdKind::JumpToHead },
            CmdItem { label: "Navigation: Back".into(), shortcut: None, kind: CmdKind::NavBack },
            CmdItem { label: "Navigation: Forward".into(), shortcut: None, kind: CmdKind::NavForward },
            CmdItem { label: "UI: Zoom In".into(), shortcut: None, kind: CmdKind::ZoomIn },
            CmdItem { label: "UI: Zoom Out".into(), shortcut: None, kind: CmdKind::ZoomOut },
            CmdItem { label: "UI: Reset Zoom".into(), shortcut: None, kind: CmdKind::ZoomReset },
            CmdItem { label: "UI: Cycle Density (Comfort / Compact / 2xCompact)".into(), shortcut: None, kind: CmdKind::ToggleCompact },
            CmdItem { label: "Open Settings…".into(), shortcut: Some(ShortcutAction::OpenSettings), kind: CmdKind::OpenSettings },
        ];
        if let Some(sel) = self.selected() {
            items.push(CmdItem {
                label: "Create New Branch…".into(),
                shortcut: None,
                kind: CmdKind::CreateBranch,
            });
            if self
                .selected_status()
                .is_some_and(|s| !s.detached && !s.branch.is_empty())
            {
                items.push(CmdItem {
                    label: "Rename Current Branch…".into(),
                    shortcut: None,
                    kind: CmdKind::RenameCurrentBranch,
                });
            }
            let pin_label = if self.is_tab_pinned(sel) {
                "Tab: Unpin Current Tab"
            } else {
                "Tab: Pin Current Tab"
            };
            items.push(CmdItem { label: pin_label.into(), shortcut: None, kind: CmdKind::PinCurrentTab });
            if self
                .repos
                .get(sel)
                .is_some_and(|s| s.operation == Some("merge"))
            {
                items.push(CmdItem {
                    label: "Abort Merge…".into(),
                    shortcut: None,
                    kind: CmdKind::AbortMerge,
                });
            }
            if !self.is_tab_pinned(sel) && self.open_tabs.len() > 1 {
                items.push(CmdItem { label: "Tab: Close Current Tab".into(), shortcut: None, kind: CmdKind::CloseCurrentTab });
            }
            if self.open_tabs.len() > 1 {
                items.push(CmdItem { label: "Tab: Close Other Tabs".into(), shortcut: None, kind: CmdKind::CloseOtherTabs });
                items.push(CmdItem { label: "Tab: Close Tabs to the Left".into(), shortcut: None, kind: CmdKind::CloseTabsLeft });
                items.push(CmdItem { label: "Tab: Close Tabs to the Right".into(), shortcut: None, kind: CmdKind::CloseTabsRight });
                items.push(CmdItem { label: "Tab: Close All Unpinned Tabs".into(), shortcut: None, kind: CmdKind::CloseUnpinnedTabs });
            }
        }
        if !self.closed_tabs.is_empty() {
            items.push(CmdItem { label: "Tab: Reopen Closed Tab".into(), shortcut: None, kind: CmdKind::ReopenClosedTab });
        }
        for &tool in &self.tools {
            items.push(CmdItem {
                label: format!("Open in {}", tool.label()),
                shortcut: None,
                kind: CmdKind::OpenTool(tool),
            });
        }
        if let Some((_, az)) = &self.view.azure_repo {
            items.push(CmdItem {
                label: "Go to Azure DevOps".into(),
                shortcut: None,
                kind: CmdKind::Go(Page::Azure),
            });
            items.push(CmdItem {
                label: "Azure DevOps: Open Repository".into(),
                shortcut: None,
                kind: CmdKind::OpenAzureUrl(az.repo_url()),
            });
            items.push(CmdItem {
                label: "Azure DevOps: Open Pull Requests".into(),
                shortcut: None,
                kind: CmdKind::OpenAzureUrl(az.pull_requests_url()),
            });
            items.push(CmdItem {
                label: "Azure DevOps: Create Pull Request…".into(),
                shortcut: None,
                kind: CmdKind::AzureCreatePr,
            });
            items.push(CmdItem {
                label: "Azure DevOps: Open Pipelines".into(),
                shortcut: None,
                kind: CmdKind::OpenAzureUrl(az.pipelines_url()),
            });
            items.push(CmdItem {
                label: "Azure DevOps: Open Boards".into(),
                shortcut: None,
                kind: CmdKind::OpenAzureUrl(az.boards_url()),
            });
        }
        if let Some((_, gh)) = &self.view.github_repo {
            items.push(CmdItem {
                label: "Go to GitHub".into(),
                shortcut: None,
                kind: CmdKind::Go(Page::GitHub),
            });
            items.push(CmdItem {
                label: "GitHub: Open Repository".into(),
                shortcut: None,
                kind: CmdKind::OpenGitHubUrl(gh.repo_url()),
            });
            items.push(CmdItem {
                label: "GitHub: Open Pull Requests".into(),
                shortcut: None,
                kind: CmdKind::OpenGitHubUrl(gh.pull_requests_url()),
            });
            items.push(CmdItem {
                label: "GitHub: Create Pull Request…".into(),
                shortcut: None,
                kind: CmdKind::GitHubCreatePr,
            });
            items.push(CmdItem {
                label: "GitHub: Open Actions".into(),
                shortcut: None,
                kind: CmdKind::OpenGitHubUrl(gh.actions_url()),
            });
            items.push(CmdItem {
                label: "GitHub: Open Issues".into(),
                shortcut: None,
                kind: CmdKind::OpenGitHubUrl(gh.issues_url()),
            });
            items.push(CmdItem {
                label: "GitHub: Open Releases".into(),
                shortcut: None,
                kind: CmdKind::OpenGitHubUrl(gh.releases_url()),
            });
        }

        for (id, name, kind) in &palette.themes {
            let kind_str = match kind {
                crate::vscode_theme::ThemeKind::Dark => "Dark",
                crate::vscode_theme::ThemeKind::Light => "Light",
            };
            items.push(CmdItem {
                label: format!("Theme: {name} ({kind_str})"),
                shortcut: None,
                kind: CmdKind::ApplyTheme {
                    id: id.clone(),
                    kind: *kind,
                },
            });
        }

        let needle = palette.query.trim().to_lowercase();
        let filtered: Vec<&CmdItem> = items
            .iter()
            .filter(|item| needle.is_empty() || item.label.to_lowercase().contains(&needle))
            .collect();

        if !filtered.is_empty() {
            if palette.cursor >= filtered.len() {
                palette.cursor = 0;
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowDown)) {
                palette.cursor = (palette.cursor + 1) % filtered.len();
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowUp)) {
                palette.cursor = (palette.cursor + filtered.len() - 1) % filtered.len();
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter)) {
                run = Some(filtered[palette.cursor].kind.clone());
                close = true;
            }
        }

        let rect = ctx.content_rect();
        egui::Area::new(Id::unique("palette-backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(rect.min)
            .show(ctx, |ui| {
                let r = ui.allocate_response(rect.size(), Sense::click());
                ui.painter().rect_filled(rect, 0.0, Color32::from_black_alpha(100));
                if r.clicked() {
                    close = true;
                }
            });

        egui::Window::new("Command Palette")
            .id(Id::unique("command-palette-window"))
            .order(egui::Order::Foreground)
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 64.0))
            .fixed_size(vec2(520.0, 360.0))
            .show(ctx, |ui| {
                let input = ui.add(
                    egui::TextEdit::singleline(&mut palette.query)
                        .hint_text("Type a command… (Up/Down, Enter)")
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::symmetric(10, 8)),
                );
                if palette.focus {
                    input.request_focus();
                    palette.focus = false;
                }
                if input.changed() {
                    palette.cursor = 0;
                }
                ui.add_space(Space::XS);
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("command-palette-list")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (i, item) in filtered.iter().enumerate() {
                            let (row_rect, resp) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 28.0),
                                Sense::click(),
                            );
                            let resp = resp.pointer();
                            if i == palette.cursor {
                                ui.painter().rect_filled(row_rect, Radius::MD, p.selected);
                            } else if resp.hovered() {
                                ui.painter().rect_filled(row_rect, Radius::MD, p.hover);
                            }
                            let y = row_rect.center().y;
                            ui.painter().text(
                                egui::pos2(row_rect.left() + 10.0, y),
                                Align2::LEFT_CENTER,
                                &item.label,
                                semibold(TextSize::SM),
                                p.text,
                            );
                            if let Some(sc) = item.shortcut {
                                let text = self.settings.binding(sc).format();
                                ui.painter().text(
                                    egui::pos2(row_rect.right() - 10.0, y),
                                    Align2::RIGHT_CENTER,
                                    &text,
                                    FontId::monospace(TextSize::XS),
                                    p.text_dim,
                                );
                            }
                            if resp.clicked() {
                                run = Some(item.kind.clone());
                                close = true;
                            }
                        }
                        if filtered.is_empty() {
                            ui.add_space(Space::LG);
                            ui.vertical_centered(|ui| {
                                ui.colored_label(p.text_dim, "No matching commands");
                            });
                        }
                    });
            });

        if !close {
            self.command_palette = Some(palette);
        }

        if let Some(cmd) = run {
            match cmd {
                CmdKind::Go(page) => self.go(page),
                CmdKind::Reflog => self.open_reflog(),
                CmdKind::Op(op) => {
                    if let Some(repo) = self.selected().cloned() {
                        self.run_op(repo, op);
                    }
                }
                CmdKind::StashDialog => self.new_stash(),
                CmdKind::SwitchBranch => self.open_switcher(),
                CmdKind::CreateBranch => {
                    if let Some(repo) = self.selected().cloned() {
                        self.dialog = Some(crate::ui::dialogs::Dialog::NewBranch {
                            repo,
                            start: "HEAD".into(),
                            name: String::new(),
                            switch: true,
                        });
                    }
                }
                CmdKind::RenameCurrentBranch => {
                    if let Some(repo) = self.selected().cloned() {
                        if let Some(old) = self
                            .selected_status()
                            .filter(|s| !s.detached && !s.branch.is_empty())
                            .map(|s| s.branch.clone())
                        {
                            self.dialog = Some(crate::ui::dialogs::Dialog::RenameBranch {
                                repo,
                                name: old.clone(),
                                old,
                            });
                        }
                    }
                }
                CmdKind::MergeBranch => self.open_merge_switcher(),
                CmdKind::AbortMerge => {
                    if let Some(repo) = self.selected().cloned() {
                        if self
                            .repos
                            .get(&repo)
                            .is_some_and(|s| s.operation == Some("merge") && s.allows(&Op::Abort))
                        {
                            self.dialog = Some(crate::ui::dialogs::Dialog::confirm(repo, Op::Abort));
                        }
                    }
                }
                CmdKind::SearchInFiles => self.open_search(),
                CmdKind::WorkOverview => self.open_work(),
                CmdKind::SwitchRepo => {
                    if !self.config.show_repos {
                        self.config.show_repos = true;
                        self.save_config();
                    }
                    self.focus_filter = true;
                }
                CmdKind::QuickOpenFile => self.open_file_palette(),
                CmdKind::ToggleRepos => self.toggle_repos_sidebar(),
                CmdKind::ToggleScm => self.toggle_scm_sidebar(),
                CmdKind::ToggleConsole => self.console.open = !self.console.open,
                CmdKind::CycleTheme => {
                    let next = self.settings.theme_mode.next();
                    self.settings.set_theme_mode(next);
                    self.apply_theme(ctx);
                }
                CmdKind::OpenThemes => {
                    self.theme_browser.open = true;
                }
                CmdKind::ApplyTheme { id, kind } => {
                    self.apply_theme_now(ctx, id, kind);
                }
                CmdKind::ToggleDiffSplit => {
                    let next = !self.settings.diff_side_by_side;
                    self.settings.set_diff_side_by_side(next);
                    ctx.data_mut(|d| d.insert_temp(Id::unique("diff-split"), next));
                }
                CmdKind::OpenSettings => self.open_settings(),
                CmdKind::Refresh => {
                    self.refresh_all();
                    self.reload_all();
                }
                CmdKind::OpenTool(tool) => {
                    if let Some(repo) = self.selected().cloned() {
                        self.jobs.open_tool(tool, repo);
                    }
                }
                CmdKind::OpenAzureUrl(url) => self.open_azure_url(&url),
                CmdKind::AzureCreatePr => {
                    if let (Some(repo), Some((_, az))) =
                        (self.selected().cloned(), self.view.azure_repo.clone())
                    {
                        self.open_create_pr_dialog(&repo, &az);
                    }
                }
                CmdKind::OpenGitHubUrl(url) => self.open_github_url(&url),
                CmdKind::GitHubCreatePr => {
                    if let (Some(repo), Some((_, gh))) =
                        (self.selected().cloned(), self.view.github_repo.clone())
                    {
                        self.open_create_github_pr_dialog(&repo, &gh);
                    }
                }
                CmdKind::PinCurrentTab => {
                    if let Some(repo) = self.selected().cloned() {
                        self.toggle_pin_tab(&repo);
                    }
                }
                CmdKind::CloseCurrentTab => {
                    if let Some(repo) = self.selected().cloned() {
                        if !self.is_tab_pinned(&repo) {
                            self.close_tab(ctx, &repo);
                        }
                    }
                }
                CmdKind::CloseOtherTabs => {
                    if let Some(repo) = self.selected().cloned() {
                        self.close_other_tabs(ctx, &repo);
                    }
                }
                CmdKind::CloseTabsLeft => {
                    if let Some(repo) = self.selected().cloned() {
                        self.close_tabs_to_left(ctx, &repo);
                    }
                }
                CmdKind::CloseTabsRight => {
                    if let Some(repo) = self.selected().cloned() {
                        self.close_tabs_to_right(ctx, &repo);
                    }
                }
                CmdKind::CloseUnpinnedTabs => self.close_unpinned_tabs(ctx),
                CmdKind::ReopenClosedTab => self.reopen_closed_tab(ctx),
                CmdKind::JumpToHead => {
                    if let Some(hash) = self.view.graph.jump_to_head() {
                        self.graph_action(ctx, crate::graph::GraphAction::SelectCommit(hash));
                    }
                }
                CmdKind::NavBack => self.nav_back(),
                CmdKind::NavForward => self.nav_forward(),
                CmdKind::ZoomIn => {
                    let next = (self.settings.ui_scale + 0.05).min(1.50);
                    self.settings.set_ui_scale(next);
                    self.apply_theme(ctx);
                }
                CmdKind::ZoomOut => {
                    let next = (self.settings.ui_scale - 0.05).max(0.80);
                    self.settings.set_ui_scale(next);
                    self.apply_theme(ctx);
                }
                CmdKind::ZoomReset => {
                    self.settings.set_ui_scale(1.0);
                    self.apply_theme(ctx);
                }
                CmdKind::ToggleCompact => {
                    let next = self.settings.density.next();
                    self.settings.set_density(next);
                    self.apply_theme(ctx);
                }
            }
        }
    }
}
