//! Submodules page.
use crate::app::App;
use crate::git::{Submodule, SubmoduleState};
use crate::launcher::Tool;
use crate::theme::Palette;
use crate::ui::dialogs::Dialog;
use crate::ui::fonts::semibold;
use crate::ui::jobs::{Op, short};
use crate::ui::nav::slot_content;
use crate::ui::widgets::{self, Icon};
use egui::{FontId, RichText, pos2};
use std::path::PathBuf;

const ROW: f32 = 54.0;

enum Action {
    OpenHere(PathBuf),
    Tool(Tool, PathBuf),
    Update { path: String, remote: bool },
    Init(String),
    Sync(String),
    Deinit { path: String, dirty: bool },
    Remove(String),
}

fn state_badge(state: SubmoduleState, p: &Palette) -> (&'static str, egui::Color32) {
    match state {
        SubmoduleState::Clean => ("clean", p.added),
        SubmoduleState::Uninitialized => ("uninitialized", p.text_dim),
        SubmoduleState::Modified => ("modified", p.modified),
        SubmoduleState::MergeConflict => ("conflict", p.conflict),
    }
}

fn menu(ui: &mut egui::Ui, s: &Submodule, abs: &PathBuf, out: &mut Option<Action>) {
    ui.set_min_width(210.0);
    let mut item = |ui: &mut egui::Ui, label: &str, enabled: bool, action: Action| {
        if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
            *out = Some(action);
            ui.close();
        }
    };
    let initialized = s.state != SubmoduleState::Uninitialized && abs.is_dir();
    item(ui, "Open in RustGit", initialized, Action::OpenHere(abs.clone()));
    ui.separator();
    if !initialized {
        item(ui, "Init", true, Action::Init(s.path.clone()));
    }
    item(
        ui,
        "Update (init + recursive)",
        true,
        Action::Update { path: s.path.clone(), remote: false },
    );
    item(
        ui,
        "Update to remote",
        true,
        Action::Update { path: s.path.clone(), remote: true },
    );
    item(ui, "Sync URL", true, Action::Sync(s.path.clone()));
    ui.separator();
    item(
        ui,
        "Deinit…",
        initialized,
        Action::Deinit { path: s.path.clone(), dirty: s.dirty.unwrap_or(0) > 0 },
    );
    item(ui, "Remove…", true, Action::Remove(s.path.clone()));
    ui.separator();
    if ui.button("Copy path").clicked() {
        ui.ctx().copy_text(abs.display().to_string());
        ui.close();
    }
    if !s.url.is_empty() && ui.button("Copy URL").clicked() {
        ui.ctx().copy_text(s.url.clone());
        ui.close();
    }
}

impl App {
    pub(crate) fn submodules_ui(&mut self, ui: &mut egui::Ui) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let Some(state) = self.repos.get(&repo) else {
            return;
        };
        let p = Palette::of(ui);
        let idle = state.allows(&Op::SubmoduleSync { path: None, recursive: true });
        let idle_net = state.allows(&Op::SubmoduleUpdate {
            path: None,
            init: true,
            recursive: true,
            remote: false,
        });

        let mut global_op: Option<Op> = None;
        let mut add = false;
        let mut reload = false;
        ui.horizontal(|ui| {
            if widgets::primary_button(ui, "Add submodule…", 136.0).clicked() {
                add = true;
            }
            if ui
                .add_enabled(idle_net, egui::Button::new("Update all"))
                .on_hover_text("git submodule update --init --recursive")
                .clicked()
            {
                global_op = Some(Op::SubmoduleUpdate {
                    path: None,
                    init: true,
                    recursive: true,
                    remote: false,
                });
            }
            if ui
                .add_enabled(idle_net, egui::Button::new("Update remote"))
                .on_hover_text("git submodule update --init --recursive --remote")
                .clicked()
            {
                global_op = Some(Op::SubmoduleUpdate {
                    path: None,
                    init: true,
                    recursive: true,
                    remote: true,
                });
            }
            if ui
                .add_enabled(idle, egui::Button::new("Sync all"))
                .on_hover_text("git submodule sync --recursive")
                .clicked()
            {
                global_op = Some(Op::SubmoduleSync { path: None, recursive: true });
            }
            if widgets::icon_button(ui, Icon::Refresh, "Reload").clicked() {
                reload = true;
            }
            if self.view.submodule_list.loading {
                ui.add(egui::Spinner::new().size(14.0));
            }
        });
        ui.add_space(8.0);

        if add {
            self.dialog = Some(Dialog::SubmoduleAdd {
                repo: repo.clone(),
                url: String::new(),
                path: String::new(),
                path_edited: false,
                branch: String::new(),
            });
        }
        if let Some(op) = global_op {
            self.run_op(repo.clone(), op);
        }
        if reload {
            self.load_submodules();
        }

        let Some(list) = slot_content(ui, &self.view.submodule_list) else {
            return;
        };
        if list.is_empty() {
            widgets::empty_state(
                ui,
                "No submodules",
                "Add a submodule to track another git repository inside this project.",
            );
            return;
        }
        let list = list.clone();
        let tools = self.tools.clone();
        let mut action: Option<Action> = None;

        egui::ScrollArea::vertical()
            .id_salt("submodules")
            .auto_shrink(false)
            .show(ui, |ui| {
                for s in &list {
                    let abs = repo.join(&s.path);
                    let initialized = s.state != SubmoduleState::Uninitialized && abs.is_dir();
                    let (rect, resp) =
                        ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), egui::Sense::click());
                    let bg = if resp.hovered() { p.hover } else { p.bg };
                    ui.painter().rect_filled(rect, 6.0, bg);
                    ui.painter().hline(
                        rect.x_range(),
                        rect.bottom(),
                        egui::Stroke::new(1.0, p.border),
                    );

                    // Action buttons on the right.
                    let mut right = rect.right() - 8.0;
                    let btn_y = rect.center().y;
                    let mut btn = |label: &str, tip: &str, enabled: bool| -> bool {
                        let w = label.len() as f32 * 6.8 + 16.0;
                        let r = egui::Rect::from_center_size(
                            pos2(right - w / 2.0, btn_y),
                            egui::vec2(w, 24.0),
                        );
                        right = r.left() - 6.0;
                        ui.put(
                            r,
                            egui::Button::new(RichText::new(label).small()),
                        )
                        .on_hover_text(tip)
                        .clicked()
                            && enabled
                    };

                    if btn("Update", "Update submodule (--init --recursive)", idle_net) {
                        action = Some(Action::Update { path: s.path.clone(), remote: false });
                    }
                    if initialized && btn("Open", "Open submodule as repository in RustGit", true) {
                        action = Some(Action::OpenHere(abs.clone()));
                    }
                    if let Some(&tool) = tools.first()
                        && initialized
                        && btn(tool.label(), &format!("Open in {}", tool.label()), true)
                    {
                        action = Some(Action::Tool(tool, abs.clone()));
                    }

                    // Left text lines: path + state badge + branch/commit, and URL below.
                    let top = rect.top() + 17.0;
                    let bottom = rect.top() + 37.0;
                    let left = rect.left() + 10.0;
                    let avail = (right - left - 8.0).max(40.0);

                    let (st_label, st_color) = state_badge(s.state, &p);
                    let commit_info = match (&s.current_branch, &s.describe) {
                        (Some(b), _) => format!("  {b} ({})", short(&s.head)),
                        (None, Some(d)) => format!("  {} ({d})", short(&s.head)),
                        (None, None) if !s.head.is_empty() => format!("  {}", short(&s.head)),
                        _ => String::new(),
                    };
                    let dirty_str = match s.dirty {
                        Some(n) if n > 0 => format!("  ·  {n} dirty"),
                        _ => String::new(),
                    };

                    widgets::text_line(
                        ui.painter(),
                        pos2(left, top),
                        avail,
                        &[
                            (&s.path, semibold(13.5), p.text),
                            ("   ", FontId::proportional(11.5), p.text_dim),
                            (st_label, semibold(11.5), st_color),
                            (&commit_info, FontId::proportional(11.5), p.text_dim),
                            (&dirty_str, semibold(11.5), p.modified),
                        ],
                    );

                    let url_line = if s.url.is_empty() {
                        "(no URL configured)"
                    } else {
                        s.url.as_str()
                    };
                    let track_line = s
                        .branch
                        .as_deref()
                        .map(|b| format!("   tracking: {b}"))
                        .unwrap_or_default();
                    widgets::text_line(
                        ui.painter(),
                        pos2(left, bottom),
                        avail,
                        &[
                            (url_line, FontId::proportional(11.5), p.text_dim),
                            (&track_line, FontId::proportional(11.5), p.accent),
                        ],
                    );

                    resp.clone().context_menu(|ui| menu(ui, s, &abs, &mut action));
                    if resp.double_clicked() && initialized {
                        action = Some(Action::OpenHere(abs));
                    }
                }
            });

        match action {
            Some(Action::OpenHere(path)) => self.open_path(path),
            Some(Action::Tool(tool, path)) => self.jobs.open_tool(tool, path),
            Some(Action::Init(path)) => self.run_op(repo, Op::SubmoduleInit(Some(path))),
            Some(Action::Update { path, remote }) => self.run_op(
                repo,
                Op::SubmoduleUpdate { path: Some(path), init: true, recursive: true, remote },
            ),
            Some(Action::Sync(path)) => {
                self.run_op(repo, Op::SubmoduleSync { path: Some(path), recursive: true })
            }
            Some(Action::Deinit { path, dirty }) => {
                self.dialog = Some(Dialog::confirm(
                    repo,
                    Op::SubmoduleDeinit { path, force: dirty },
                ));
            }
            Some(Action::Remove(path)) => {
                self.dialog = Some(Dialog::confirm(repo, Op::SubmoduleRemove(path)));
            }
            None => {}
        }
    }
}
