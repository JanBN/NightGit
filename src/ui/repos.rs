//! Left sidebar: all repositories with groups, sorting, favorites, and drag-and-drop.
use crate::app::{App, RepoState, path_key, repo_name};
use crate::config::{RepoEntry, RepoGroup, RepoSort};
use crate::git::BulkOp;
use crate::launcher::Tool;
use crate::theme::Palette;
use crate::ui::dialogs::Dialog;
use crate::ui::fonts::semibold;
use crate::ui::toasts::ToastKind;
use crate::ui::widgets::{self, Icon};
use egui::{FontId, Key, Modifiers, Order, Rect, RichText, Sense, Stroke, StrokeKind, pos2, vec2};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

const ROW: f32 = 46.0;
const GROUP_ROW: f32 = 28.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RepoDragItem {
    Repo(PathBuf),
    Group(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum DropTarget {
    Favorites,
    IntoGroup(Option<String>),
    BeforeRepo { path: PathBuf, in_favorites: bool },
    AfterRepo { path: PathBuf, in_favorites: bool },
    BeforeGroup(String),
    AfterGroup(String),
}

enum ListRow {
    FavoritesHeader {
        count: usize,
        collapsed: bool,
    },
    Group {
        id: String,
        name: String,
        depth: usize,
        collapsed: bool,
        repo_count: usize,
        work_count: usize,
    },
    Repo {
        path: PathBuf,
        name: String,
        favorite: bool,
        depth: usize,
        child: bool,
        in_favorites: bool,
        worktree_count: usize,
        worktrees_collapsed: bool,
    },
}

enum SidebarAction {
    Select(PathBuf),
    Open(PathBuf, Tool),
    ToggleFavorite(PathBuf),
    MoveRepoToGroup(PathBuf, Option<String>),
    NewGroupForRepo(PathBuf),
    NudgeRepo(PathBuf, isize),
    CopyPath(PathBuf),
    RemoveRepo(PathBuf),
    PinWorktree(PathBuf),
    ToggleWorktreesCollapse(PathBuf),
    SetAllWorktreesCollapsed(bool),
    NewWorktree(PathBuf),
    RemoveWorktree(PathBuf),
    ToggleFavoritesCollapse,
    ToggleGroupCollapse(String),
    NewGroup(Option<String>),
    RenameGroup(String, String),
    MoveGroupToParent(String, Option<String>),
    NudgeGroup(String, isize),
    DeleteGroup(String),
    SetAllGroupsCollapsed(bool),
}

fn has_work(state: &RepoState) -> bool {
    state.operation.is_some()
        || state
            .status
            .as_ref()
            .is_some_and(|s| s.change_count() > 0 || s.ahead > 0)
}

fn compare_entries(
    a: &RepoEntry,
    b: &RepoEntry,
    sort: RepoSort,
    repos: &HashMap<PathBuf, RepoState>,
) -> Ordering {
    let name_a = repo_name(&a.path).to_lowercase();
    let name_b = repo_name(&b.path).to_lowercase();
    match sort {
        RepoSort::NameAsc => name_a.cmp(&name_b),
        RepoSort::NameDesc => name_b.cmp(&name_a),
        RepoSort::PendingWork => {
            let busy_a = repos.get(&a.path).is_some_and(has_work);
            let busy_b = repos.get(&b.path).is_some_and(has_work);
            busy_b.cmp(&busy_a).then_with(|| name_a.cmp(&name_b))
        }
        RepoSort::Branch => {
            let branch = |p: &PathBuf| {
                repos
                    .get(p)
                    .and_then(|s| s.status.as_ref())
                    .map(|s| s.branch.to_lowercase())
                    .unwrap_or_default()
            };
            branch(&a.path).cmp(&branch(&b.path)).then_with(|| name_a.cmp(&name_b))
        }
        RepoSort::Manual => a.order.cmp(&b.order).then_with(|| name_a.cmp(&name_b)),
    }
}

fn compare_groups(
    a: &RepoGroup,
    b: &RepoGroup,
    sort: RepoSort,
    work_counts: &HashMap<String, usize>,
) -> Ordering {
    let name_a = a.name.to_lowercase();
    let name_b = b.name.to_lowercase();
    match sort {
        RepoSort::Manual => a.order.cmp(&b.order).then_with(|| name_a.cmp(&name_b)),
        RepoSort::NameDesc => name_b.cmp(&name_a),
        RepoSort::PendingWork => {
            let busy_a = work_counts.get(&a.id).copied().unwrap_or(0) > 0;
            let busy_b = work_counts.get(&b.id).copied().unwrap_or(0) > 0;
            busy_b.cmp(&busy_a).then_with(|| name_a.cmp(&name_b))
        }
        RepoSort::NameAsc | RepoSort::Branch => name_a.cmp(&name_b),
    }
}

impl App {
    fn group_stats(&self) -> (HashMap<String, usize>, HashMap<String, usize>) {
        let mut direct_repos: HashMap<String, usize> = HashMap::new();
        let mut direct_work: HashMap<String, usize> = HashMap::new();
        for entry in &self.config.repos {
            if entry.favorite {
                continue;
            }
            if let Some(gid) = &entry.group_id {
                *direct_repos.entry(gid.clone()).or_default() += 1;
                if self.repos.get(&entry.path).is_some_and(has_work) {
                    *direct_work.entry(gid.clone()).or_default() += 1;
                }
            }
        }
        let mut children_map: HashMap<Option<String>, Vec<String>> = HashMap::new();
        for g in &self.config.repo_groups {
            children_map.entry(g.parent_id.clone()).or_default().push(g.id.clone());
        }
        let mut total_repos = HashMap::new();
        let mut total_work = HashMap::new();
        fn walk(
            id: &str,
            children_map: &HashMap<Option<String>, Vec<String>>,
            direct_repos: &HashMap<String, usize>,
            direct_work: &HashMap<String, usize>,
            total_repos: &mut HashMap<String, usize>,
            total_work: &mut HashMap<String, usize>,
            visited: &mut HashSet<String>,
        ) -> (usize, usize) {
            if !visited.insert(id.to_owned()) {
                return (0, 0);
            }
            let mut rc = direct_repos.get(id).copied().unwrap_or(0);
            let mut wc = direct_work.get(id).copied().unwrap_or(0);
            if let Some(kids) = children_map.get(&Some(id.to_owned())) {
                for kid in kids {
                    let (kr, kw) = walk(
                        kid,
                        children_map,
                        direct_repos,
                        direct_work,
                        total_repos,
                        total_work,
                        visited,
                    );
                    rc += kr;
                    wc += kw;
                }
            }
            total_repos.insert(id.to_owned(), rc);
            total_work.insert(id.to_owned(), wc);
            (rc, wc)
        }
        let mut visited = HashSet::new();
        for g in &self.config.repo_groups {
            if g.parent_id.is_none() {
                walk(
                    &g.id,
                    &children_map,
                    &direct_repos,
                    &direct_work,
                    &mut total_repos,
                    &mut total_work,
                    &mut visited,
                );
            }
        }
        (total_repos, total_work)
    }

    fn visible_rows(&self) -> Vec<ListRow> {
        let needle = self.filter.trim().to_lowercase();
        let filtering = !needle.is_empty() || self.only_changes;
        let matches = |path: &PathBuf| {
            needle.is_empty() || path.to_string_lossy().to_lowercase().contains(&needle)
        };
        let busy = |path: &PathBuf| !self.only_changes || self.repos.get(path).is_some_and(has_work);
        let listed: HashSet<String> =
            self.config.repos.iter().map(|r| path_key(&r.path)).collect();
        let valid_groups: HashSet<&str> =
            self.config.repo_groups.iter().map(|g| g.id.as_str()).collect();

        let visible_children = |entry: &RepoEntry| -> Vec<PathBuf> {
            let parent_hit = matches(&entry.path);
            self.repos
                .get(&entry.path)
                .map(|s| s.linked.as_slice())
                .unwrap_or_default()
                .iter()
                .filter(|p| !listed.contains(&path_key(p)))
                .filter(|p| (parent_hit || matches(p)) && busy(p))
                .cloned()
                .collect()
        };

        let is_entry_visible = |entry: &RepoEntry, children: &[PathBuf]| -> bool {
            !children.is_empty() || (matches(&entry.path) && busy(&entry.path))
        };

        let mut rows = Vec::new();

        // 1. Favorites section — always at the top when any favorite repo is visible.
        let mut favs: Vec<(&RepoEntry, Vec<PathBuf>)> = self
            .config
            .repos
            .iter()
            .filter(|r| r.favorite)
            .filter_map(|r| {
                let kids = visible_children(r);
                is_entry_visible(r, &kids).then_some((r, kids))
            })
            .collect();
        favs.sort_by(|(a, _), (b, _)| {
            compare_entries(a, b, self.config.repo_sort, &self.repos)
        });

        if !favs.is_empty() {
            let collapsed = self.config.favorites_collapsed && needle.is_empty();
            rows.push(ListRow::FavoritesHeader { count: favs.len(), collapsed });
            if !collapsed {
                for (entry, children) in favs {
                    let wt_collapsed = entry.worktrees_collapsed && needle.is_empty();
                    rows.push(ListRow::Repo {
                        path: entry.path.clone(),
                        name: repo_name(&entry.path),
                        favorite: true,
                        depth: 0,
                        child: false,
                        in_favorites: true,
                        worktree_count: children.len(),
                        worktrees_collapsed: wt_collapsed,
                    });
                    if !wt_collapsed {
                        for child_path in children {
                            rows.push(ListRow::Repo {
                                path: child_path.clone(),
                                name: repo_name(&child_path),
                                favorite: false,
                                depth: 0,
                                child: true,
                                in_favorites: true,
                                worktree_count: 0,
                                worktrees_collapsed: false,
                            });
                        }
                    }
                }
            }
        }

        // 2. Grouped & ungrouped non-favorite repositories.
        let (total_repos, total_work) = self.group_stats();
        let mut groups_by_parent: HashMap<Option<String>, Vec<&RepoGroup>> = HashMap::new();
        for g in &self.config.repo_groups {
            let parent = g
                .parent_id
                .as_ref()
                .filter(|pid| valid_groups.contains(pid.as_str()))
                .cloned();
            groups_by_parent.entry(parent).or_default().push(g);
        }
        for list in groups_by_parent.values_mut() {
            list.sort_by(|a, b| compare_groups(a, b, self.config.repo_sort, &total_work));
        }

        let mut repos_by_group: HashMap<Option<String>, Vec<(&RepoEntry, Vec<PathBuf>)>> =
            HashMap::new();
        for entry in &self.config.repos {
            if entry.favorite {
                continue;
            }
            let kids = visible_children(entry);
            if !is_entry_visible(entry, &kids) {
                continue;
            }
            let gid = entry
                .group_id
                .as_ref()
                .filter(|id| valid_groups.contains(id.as_str()))
                .cloned();
            repos_by_group.entry(gid).or_default().push((entry, kids));
        }
        for list in repos_by_group.values_mut() {
            list.sort_by(|(a, _), (b, _)| {
                compare_entries(a, b, self.config.repo_sort, &self.repos)
            });
        }

        #[allow(clippy::too_many_arguments)]
        fn group_has_visible_content(
            id: &str,
            needle: &str,
            groups_by_parent: &HashMap<Option<String>, Vec<&RepoGroup>>,
            repos_by_group: &HashMap<Option<String>, Vec<(&RepoEntry, Vec<PathBuf>)>>,
            group_name: &str,
            visited: &mut HashSet<String>,
        ) -> bool {
            if !visited.insert(id.to_owned()) {
                return false;
            }
            if !needle.is_empty() && group_name.to_lowercase().contains(needle) {
                return true;
            }
            if repos_by_group.get(&Some(id.to_owned())).is_some_and(|v| !v.is_empty()) {
                return true;
            }
            if let Some(subgroups) = groups_by_parent.get(&Some(id.to_owned())) {
                for sub in subgroups {
                    if group_has_visible_content(
                        &sub.id,
                        needle,
                        groups_by_parent,
                        repos_by_group,
                        &sub.name,
                        visited,
                    ) {
                        return true;
                    }
                }
            }
            false
        }

        #[allow(clippy::too_many_arguments)]
        fn emit_level(
            parent_id: Option<&str>,
            depth: usize,
            filtering: bool,
            needle: &str,
            groups_by_parent: &HashMap<Option<String>, Vec<&RepoGroup>>,
            repos_by_group: &HashMap<Option<String>, Vec<(&RepoEntry, Vec<PathBuf>)>>,
            total_repos: &HashMap<String, usize>,
            total_work: &HashMap<String, usize>,
            rows: &mut Vec<ListRow>,
            visited: &mut HashSet<String>,
        ) {
            let key = parent_id.map(str::to_owned);
            if let Some(groups) = groups_by_parent.get(&key) {
                for g in groups {
                    if !visited.insert(g.id.clone()) {
                        continue;
                    }
                    if filtering {
                        let mut check_vis = HashSet::new();
                        if !group_has_visible_content(
                            &g.id,
                            needle,
                            groups_by_parent,
                            repos_by_group,
                            &g.name,
                            &mut check_vis,
                        ) {
                            continue;
                        }
                    }
                    let collapsed = g.collapsed && needle.is_empty();
                    rows.push(ListRow::Group {
                        id: g.id.clone(),
                        name: g.name.clone(),
                        depth,
                        collapsed,
                        repo_count: total_repos.get(&g.id).copied().unwrap_or(0),
                        work_count: total_work.get(&g.id).copied().unwrap_or(0),
                    });
                    if !collapsed {
                        emit_level(
                            Some(&g.id),
                            depth + 1,
                            filtering,
                            needle,
                            groups_by_parent,
                            repos_by_group,
                            total_repos,
                            total_work,
                            rows,
                            visited,
                        );
                    }
                }
            }
            if let Some(entries) = repos_by_group.get(&key) {
                for (entry, children) in entries {
                    let wt_collapsed = entry.worktrees_collapsed && needle.is_empty();
                    rows.push(ListRow::Repo {
                        path: entry.path.clone(),
                        name: repo_name(&entry.path),
                        favorite: false,
                        depth,
                        child: false,
                        in_favorites: false,
                        worktree_count: children.len(),
                        worktrees_collapsed: wt_collapsed,
                    });
                    if !wt_collapsed {
                        for child_path in children {
                            rows.push(ListRow::Repo {
                                path: child_path.clone(),
                                name: repo_name(child_path),
                                favorite: false,
                                depth,
                                child: true,
                                in_favorites: false,
                                worktree_count: 0,
                                worktrees_collapsed: false,
                            });
                        }
                    }
                }
            }
        }

        let mut visited = HashSet::new();
        emit_level(
            None,
            0,
            filtering,
            &needle,
            &groups_by_parent,
            &repos_by_group,
            &total_repos,
            &total_work,
            &mut rows,
            &mut visited,
        );

        rows
    }

    /// Flat list of groups in hierarchical display order for "Move to group" menus.
    fn hierarchical_groups(&self) -> Vec<(String, String, usize)> {
        let valid: HashSet<&str> = self.config.repo_groups.iter().map(|g| g.id.as_str()).collect();
        let mut by_parent: HashMap<Option<String>, Vec<&RepoGroup>> = HashMap::new();
        for g in &self.config.repo_groups {
            let p = g.parent_id.as_ref().filter(|id| valid.contains(id.as_str())).cloned();
            by_parent.entry(p).or_default().push(g);
        }
        let (_, total_work) = self.group_stats();
        for list in by_parent.values_mut() {
            list.sort_by(|a, b| compare_groups(a, b, self.config.repo_sort, &total_work));
        }
        let mut out = Vec::new();
        fn walk(
            parent: Option<&str>,
            depth: usize,
            by_parent: &HashMap<Option<String>, Vec<&RepoGroup>>,
            out: &mut Vec<(String, String, usize)>,
            visited: &mut HashSet<String>,
        ) {
            if let Some(groups) = by_parent.get(&parent.map(str::to_owned)) {
                for g in groups {
                    if !visited.insert(g.id.clone()) {
                        continue;
                    }
                    out.push((g.id.clone(), g.name.clone(), depth));
                    walk(Some(&g.id), depth + 1, by_parent, out, visited);
                }
            }
        }
        let mut visited = HashSet::new();
        walk(None, 0, &by_parent, &mut out, &mut visited);
        out
    }

    fn switch_to_manual_sort(&mut self) {
        if self.config.repo_sort == RepoSort::Manual {
            return;
        }
        // Snapshot the current visual order into `order` fields so nothing jumps unexpectedly.
        let sort = self.config.repo_sort;
        let (_, total_work) = self.group_stats();

        let mut group_buckets: HashMap<Option<String>, Vec<usize>> = HashMap::new();
        for (i, g) in self.config.repo_groups.iter().enumerate() {
            group_buckets.entry(g.parent_id.clone()).or_default().push(i);
        }
        for indices in group_buckets.values_mut() {
            indices.sort_by(|&a, &b| {
                compare_groups(
                    &self.config.repo_groups[a],
                    &self.config.repo_groups[b],
                    sort,
                    &total_work,
                )
            });
            for (pos, &idx) in indices.iter().enumerate() {
                self.config.repo_groups[idx].order = pos as i64;
            }
        }

        let mut repo_buckets: HashMap<(bool, Option<String>), Vec<usize>> = HashMap::new();
        for (i, r) in self.config.repos.iter().enumerate() {
            let key = if r.favorite { (true, None) } else { (false, r.group_id.clone()) };
            repo_buckets.entry(key).or_default().push(i);
        }
        for indices in repo_buckets.values_mut() {
            indices.sort_by(|&a, &b| {
                compare_entries(&self.config.repos[a], &self.config.repos[b], sort, &self.repos)
            });
            for (pos, &idx) in indices.iter().enumerate() {
                self.config.repos[idx].order = pos as i64;
            }
        }

        self.config.repo_sort = RepoSort::Manual;
        self.toasts.push(ToastKind::Info, "Switched sort to Manual order", "");
    }

    fn move_repo_relative(
        &mut self,
        path: &Path,
        target_path: &Path,
        after: bool,
        to_favorites: bool,
    ) {
        if path == target_path {
            return;
        }
        self.switch_to_manual_sort();
        let target_group = self
            .config
            .repos
            .iter()
            .find(|r| r.path == target_path)
            .and_then(|r| r.group_id.clone());

        if let Some(entry) = self.config.repos.iter_mut().find(|r| r.path == path) {
            entry.favorite = to_favorites;
            if !to_favorites {
                entry.group_id = target_group.clone();
            }
        }

        let mut siblings: Vec<usize> = self
            .config
            .repos
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                if to_favorites {
                    r.favorite
                } else {
                    !r.favorite && r.group_id == target_group
                }
            })
            .map(|(i, _)| i)
            .collect();
        siblings.sort_by(|&a, &b| {
            compare_entries(
                &self.config.repos[a],
                &self.config.repos[b],
                RepoSort::Manual,
                &self.repos,
            )
        });

        let Some(src_pos) = siblings.iter().position(|&i| self.config.repos[i].path == path) else {
            return;
        };
        let src_idx = siblings.remove(src_pos);
        let Some(tgt_pos) = siblings.iter().position(|&i| self.config.repos[i].path == target_path)
        else {
            siblings.push(src_idx);
            return;
        };
        let insert_at = if after { tgt_pos + 1 } else { tgt_pos };
        siblings.insert(insert_at, src_idx);
        for (pos, &idx) in siblings.iter().enumerate() {
            self.config.repos[idx].order = pos as i64;
        }
        self.save_config();
    }

    fn nudge_repo(&mut self, path: &Path, delta: isize) {
        self.switch_to_manual_sort();
        let Some((fav, gid)) = self
            .config
            .repos
            .iter()
            .find(|r| r.path == path)
            .map(|r| (r.favorite, r.group_id.clone()))
        else {
            return;
        };
        let mut siblings: Vec<usize> = self
            .config
            .repos
            .iter()
            .enumerate()
            .filter(|(_, r)| if fav { r.favorite } else { !r.favorite && r.group_id == gid })
            .map(|(i, _)| i)
            .collect();
        siblings.sort_by(|&a, &b| {
            compare_entries(
                &self.config.repos[a],
                &self.config.repos[b],
                RepoSort::Manual,
                &self.repos,
            )
        });
        let Some(pos) = siblings.iter().position(|&i| self.config.repos[i].path == path) else {
            return;
        };
        let new_pos = (pos as isize + delta).clamp(0, siblings.len().saturating_sub(1) as isize)
            as usize;
        if new_pos != pos {
            siblings.swap(pos, new_pos);
            for (idx_pos, &idx) in siblings.iter().enumerate() {
                self.config.repos[idx].order = idx_pos as i64;
            }
            self.save_config();
        }
    }

    fn move_group_relative(&mut self, id: &str, target_id: &str, after: bool) {
        if id == target_id {
            return;
        }
        let Some(target_parent) = self
            .config
            .repo_groups
            .iter()
            .find(|g| g.id == target_id)
            .map(|g| g.parent_id.clone())
        else {
            return;
        };
        if let Some(ref p) = target_parent
            && self.config.is_group_descendant(p, id)
        {
            return;
        }
        self.switch_to_manual_sort();
        if let Some(g) = self.config.repo_groups.iter_mut().find(|g| g.id == id) {
            g.parent_id = target_parent.clone();
        }
        let (_, total_work) = self.group_stats();
        let mut siblings: Vec<usize> = self
            .config
            .repo_groups
            .iter()
            .enumerate()
            .filter(|(_, g)| g.parent_id == target_parent)
            .map(|(i, _)| i)
            .collect();
        siblings.sort_by(|&a, &b| {
            compare_groups(
                &self.config.repo_groups[a],
                &self.config.repo_groups[b],
                RepoSort::Manual,
                &total_work,
            )
        });
        let Some(src_pos) = siblings.iter().position(|&i| self.config.repo_groups[i].id == id)
        else {
            return;
        };
        let src_idx = siblings.remove(src_pos);
        let Some(tgt_pos) =
            siblings.iter().position(|&i| self.config.repo_groups[i].id == target_id)
        else {
            return;
        };
        let insert_at = if after { tgt_pos + 1 } else { tgt_pos };
        siblings.insert(insert_at, src_idx);
        for (pos, &idx) in siblings.iter().enumerate() {
            self.config.repo_groups[idx].order = pos as i64;
        }
        self.save_config();
    }

    fn nudge_group(&mut self, id: &str, delta: isize) {
        self.switch_to_manual_sort();
        let Some(parent_id) = self
            .config
            .repo_groups
            .iter()
            .find(|g| g.id == id)
            .map(|g| g.parent_id.clone())
        else {
            return;
        };
        let (_, total_work) = self.group_stats();
        let mut siblings: Vec<usize> = self
            .config
            .repo_groups
            .iter()
            .enumerate()
            .filter(|(_, g)| g.parent_id == parent_id)
            .map(|(i, _)| i)
            .collect();
        siblings.sort_by(|&a, &b| {
            compare_groups(
                &self.config.repo_groups[a],
                &self.config.repo_groups[b],
                RepoSort::Manual,
                &total_work,
            )
        });
        let Some(pos) = siblings.iter().position(|&i| self.config.repo_groups[i].id == id) else {
            return;
        };
        let new_pos = (pos as isize + delta).clamp(0, siblings.len().saturating_sub(1) as isize)
            as usize;
        if new_pos != pos {
            siblings.swap(pos, new_pos);
            for (idx_pos, &idx) in siblings.iter().enumerate() {
                self.config.repo_groups[idx].order = idx_pos as i64;
            }
            self.save_config();
        }
    }

    fn apply_drop(&mut self, item: RepoDragItem, target: DropTarget) {
        match (item, target) {
            (RepoDragItem::Repo(path), DropTarget::Favorites) => {
                if let Some(entry) = self.config.repos.iter_mut().find(|r| r.path == path) {
                    entry.favorite = true;
                    self.save_config();
                }
            }
            (RepoDragItem::Repo(path), DropTarget::IntoGroup(gid)) => {
                let next_order = self
                    .config
                    .repos
                    .iter()
                    .filter(|r| !r.favorite && r.group_id == gid && r.path != path)
                    .map(|r| r.order)
                    .max()
                    .unwrap_or(-1)
                    + 1;
                if let Some(entry) = self.config.repos.iter_mut().find(|r| r.path == path) {
                    entry.favorite = false;
                    entry.group_id = gid.clone();
                    entry.order = next_order;
                }
                if let Some(ref id) = gid
                    && let Some(g) = self.config.repo_groups.iter_mut().find(|g| g.id == *id)
                {
                    g.collapsed = false;
                }
                self.save_config();
            }
            (RepoDragItem::Repo(path), DropTarget::BeforeRepo { path: tgt, in_favorites }) => {
                self.move_repo_relative(&path, &tgt, false, in_favorites);
            }
            (RepoDragItem::Repo(path), DropTarget::AfterRepo { path: tgt, in_favorites }) => {
                self.move_repo_relative(&path, &tgt, true, in_favorites);
            }
            (RepoDragItem::Group(id), DropTarget::IntoGroup(parent)) => {
                if self.config.move_group(&id, parent.clone()) {
                    if let Some(ref pid) = parent
                        && let Some(p) = self.config.repo_groups.iter_mut().find(|g| g.id == *pid)
                    {
                        p.collapsed = false;
                    }
                    self.save_config();
                }
            }
            (RepoDragItem::Group(id), DropTarget::BeforeGroup(tgt)) => {
                self.move_group_relative(&id, &tgt, false);
            }
            (RepoDragItem::Group(id), DropTarget::AfterGroup(tgt)) => {
                self.move_group_relative(&id, &tgt, true);
            }
            _ => {}
        }
    }

    pub(crate) fn repos_ui(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("REPOSITORIES")
                    .font(semibold(11.5))
                    .color(p.text_dim),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::icon_button(ui, Icon::Close, "Hide Repositories sidebar (Ctrl+1)")
                    .clicked()
                {
                    self.toggle_repos_sidebar();
                }
                if widgets::icon_button(ui, Icon::Folder, "Scan a folder for repositories")
                    .clicked()
                {
                    self.pick = Some(true);
                }
                let sort_btn = widgets::icon_button(
                    ui,
                    Icon::Sort,
                    &format!("Sort & groups ({})", self.config.repo_sort.label()),
                );
                egui::Popup::menu(&sort_btn).show(|ui| {
                    ui.set_min_width(195.0);
                    ui.label(RichText::new("Sort repositories by").small().color(p.text_dim));
                    ui.add_space(2.0);
                    for mode in RepoSort::ALL {
                        if ui
                            .selectable_label(self.config.repo_sort == mode, mode.label())
                            .clicked()
                        {
                            self.config.repo_sort = mode;
                            self.save_config();
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui.button("New group…").clicked() {
                        self.dialog = Some(Dialog::NewRepoGroup {
                            parent_id: None,
                            name: String::new(),
                            repo_to_assign: None,
                        });
                        ui.close();
                    }
                    if !self.config.repo_groups.is_empty() {
                        if ui.button("Expand all groups").clicked() {
                            for g in &mut self.config.repo_groups {
                                g.collapsed = false;
                            }
                            self.save_config();
                            ui.close();
                        }
                        if ui.button("Collapse all groups").clicked() {
                            for g in &mut self.config.repo_groups {
                                g.collapsed = true;
                            }
                            self.save_config();
                            ui.close();
                        }
                    }
                    if self.repos.values().any(|s| !s.linked.is_empty()) {
                        ui.separator();
                        if ui.button("Expand all worktrees").clicked() {
                            for entry in &mut self.config.repos {
                                entry.worktrees_collapsed = false;
                            }
                            self.save_config();
                            ui.close();
                        }
                        if ui.button("Collapse all worktrees").clicked() {
                            for entry in &mut self.config.repos {
                                entry.worktrees_collapsed = true;
                            }
                            self.save_config();
                            ui.close();
                        }
                    }
                });
                let add = widgets::icon_button(ui, Icon::Plus, "Add, clone or create");
                egui::Popup::menu(&add).show(|ui| {
                    ui.set_min_width(190.0);
                    if ui.button("Add existing repository…").clicked() {
                        self.pick = Some(false);
                        ui.close();
                    }
                    if ui.button("Clone repository…").clicked() {
                        self.new_clone();
                        ui.close();
                    }
                    if ui.button("New repository…").clicked() {
                        self.dialog = Some(Dialog::Init { path: String::new() });
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("New group…").clicked() {
                        self.dialog = Some(Dialog::NewRepoGroup {
                            parent_id: None,
                            name: String::new(),
                            repo_to_assign: None,
                        });
                        ui.close();
                    }
                });
                if self.cloning > 0 {
                    ui.add(egui::Spinner::new().size(14.0))
                        .on_hover_text("Cloning…");
                }
                if self.scanning > 0 {
                    ui.add(egui::Spinner::new().size(14.0))
                        .on_hover_text("Scanning…");
                }
            });
        });

        // Arrow keys and Enter drive the list while the search box has focus.
        let search_id = egui::Id::unique("repo-search");
        let focused = ui.memory(|m| m.has_focus(search_id));
        let (mut up, mut down) = (false, false);
        if focused {
            ui.input_mut(|i| {
                up = i.consume_key(Modifiers::NONE, Key::ArrowUp);
                down = i.consume_key(Modifiers::NONE, Key::ArrowDown);
            });
        }
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.filter)
                .id(search_id)
                .hint_text("Search  (Ctrl+P)")
                .desired_width(f32::INFINITY)
                .margin(egui::Margin::symmetric(8, 5)),
        );
        if std::mem::take(&mut self.focus_filter) {
            search.request_focus();
        }
        if search.changed() {
            self.cursor = 0;
        }

        let with_work = self.repos.values().filter(|s| has_work(s)).count();
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.only_changes, "Only with changes")
                .on_hover_text("Uncommitted or unpushed work");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("{with_work} / {}", self.repos.len()))
                        .small()
                        .color(p.text_dim),
                )
                .on_hover_text("Repositories with pending work / all");
            });
        });
        let running = self.bulk.as_ref().is_some_and(|b| b.running());
        ui.horizontal(|ui| {
            let width = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
            for (op, label, tip) in [
                (BulkOp::Fetch, "Fetch all", "Fetch every repository and worktree"),
                (BulkOp::PullFfOnly, "Pull all", "Fast-forward every branch that can be"),
            ] {
                let button = egui::Button::new(label).min_size(vec2(width, 26.0));
                if ui
                    .add_enabled(!self.repos.is_empty(), button)
                    .on_hover_text(tip)
                    .clicked()
                {
                    self.start_bulk(op);
                }
            }
        });
        if running && self.bulk.as_ref().is_some_and(|b| !b.open) {
            ui.label(RichText::new("Still running…").small().color(p.text_dim));
        }
        ui.add_space(2.0);

        let rows = self.visible_rows();
        let repo_indices: Vec<usize> = rows
            .iter()
            .enumerate()
            .filter_map(|(i, r)| matches!(r, ListRow::Repo { .. }).then_some(i))
            .collect();
        self.cursor = self.cursor.min(repo_indices.len().saturating_sub(1));
        if up {
            self.cursor = self.cursor.saturating_sub(1);
        }
        if down && self.cursor + 1 < repo_indices.len() {
            self.cursor += 1;
        }
        let active_row_index = repo_indices.get(self.cursor).copied();

        let keyboard = focused || search.lost_focus();
        let mut action: Option<SidebarAction> = None;
        if search.lost_focus()
            && ui.input(|i| i.key_pressed(Key::Enter))
            && let Some(idx) = active_row_index
            && let Some(ListRow::Repo { path, .. }) = rows.get(idx)
        {
            action = Some(SidebarAction::Select(path.clone()));
            self.filter.clear();
        }

        if rows.is_empty() {
            let text = if self.repos.is_empty() && self.config.repo_groups.is_empty() {
                "No repositories yet."
            } else if self.only_changes && self.filter.is_empty() {
                "Everything is committed and pushed."
            } else {
                "No matching repository."
            };
            ui.add_space(12.0);
            ui.vertical_centered(|ui| ui.colored_label(p.text_dim, text));
        }

        let groups_menu = self.hierarchical_groups();
        let pointer_pos = ui.input(|i| i.pointer.interact_pos());
        let mut drop_target: Option<(DropTarget, Rect)> = None;

        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical()
            .id_salt("repo-list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (index, row) in rows.iter().enumerate() {
                    match row {
                        ListRow::FavoritesHeader { count, collapsed } => {
                            let (rect, response) = ui.allocate_exact_size(
                                vec2(ui.available_width(), GROUP_ROW),
                                Sense::click(),
                            );
                            paint_favorites_header(ui, rect, *count, *collapsed, response.hovered());
                            if response.clicked() {
                                action = Some(SidebarAction::ToggleFavoritesCollapse);
                            }
                            if let (Some(drag), Some(pos)) = (&self.repo_drag, pointer_pos)
                                && matches!(drag, RepoDragItem::Repo(_))
                                && rect.contains(pos)
                            {
                                drop_target = Some((DropTarget::Favorites, rect));
                            }
                        }
                        ListRow::Group {
                            id,
                            name,
                            depth,
                            collapsed,
                            repo_count,
                            work_count,
                        } => {
                            let (rect, response) = ui.allocate_exact_size(
                                vec2(ui.available_width(), GROUP_ROW),
                                Sense::click_and_drag(),
                            );
                            paint_group_row(
                                ui,
                                rect,
                                name,
                                *depth,
                                *collapsed,
                                *repo_count,
                                *work_count,
                                response.hovered(),
                            );
                            if response.drag_started() {
                                self.repo_drag = Some(RepoDragItem::Group(id.clone()));
                            }
                            if response.clicked() {
                                action = Some(SidebarAction::ToggleGroupCollapse(id.clone()));
                            }
                            if let (Some(drag), Some(pos)) = (&self.repo_drag, pointer_pos)
                                && rect.contains(pos)
                            {
                                let rel_y = (pos.y - rect.top()) / rect.height();
                                match drag {
                                    RepoDragItem::Repo(_) => {
                                        drop_target = Some((DropTarget::IntoGroup(Some(id.clone())), rect));
                                    }
                                    RepoDragItem::Group(drag_id) if drag_id != id => {
                                        if rel_y < 0.25 {
                                            drop_target =
                                                Some((DropTarget::BeforeGroup(id.clone()), rect));
                                        } else if rel_y > 0.75 {
                                            drop_target =
                                                Some((DropTarget::AfterGroup(id.clone()), rect));
                                        } else if !self.config.is_group_descendant(id, drag_id) {
                                            drop_target = Some((
                                                DropTarget::IntoGroup(Some(id.clone())),
                                                rect,
                                            ));
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            response.context_menu(|ui| {
                                ui.set_min_width(195.0);
                                if ui.button("New subgroup…").clicked() {
                                    action = Some(SidebarAction::NewGroup(Some(id.clone())));
                                    ui.close();
                                }
                                if ui.button("Rename group…").clicked() {
                                    action =
                                        Some(SidebarAction::RenameGroup(id.clone(), name.clone()));
                                    ui.close();
                                }
                                ui.menu_button("Move to group", |ui| {
                                    ui.set_min_width(170.0);
                                    let current_parent = self
                                        .config
                                        .repo_groups
                                        .iter()
                                        .find(|g| g.id == *id)
                                        .and_then(|g| g.parent_id.as_deref());
                                    if ui
                                        .selectable_label(current_parent.is_none(), "(Top level)")
                                        .clicked()
                                    {
                                        action =
                                            Some(SidebarAction::MoveGroupToParent(id.clone(), None));
                                        ui.close();
                                    }
                                    for (gid, gname, gdepth) in &groups_menu {
                                        if self.config.is_group_descendant(gid, id) {
                                            continue;
                                        }
                                        let label =
                                            format!("{}{gname}", "  ".repeat(*gdepth));
                                        if ui
                                            .selectable_label(
                                                current_parent == Some(gid.as_str()),
                                                label,
                                            )
                                            .clicked()
                                        {
                                            action = Some(SidebarAction::MoveGroupToParent(
                                                id.clone(),
                                                Some(gid.clone()),
                                            ));
                                            ui.close();
                                        }
                                    }
                                });
                                if ui.button("Move up").clicked() {
                                    action = Some(SidebarAction::NudgeGroup(id.clone(), -1));
                                    ui.close();
                                }
                                if ui.button("Move down").clicked() {
                                    action = Some(SidebarAction::NudgeGroup(id.clone(), 1));
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button("Expand all groups").clicked() {
                                    action = Some(SidebarAction::SetAllGroupsCollapsed(false));
                                    ui.close();
                                }
                                if ui.button("Collapse all groups").clicked() {
                                    action = Some(SidebarAction::SetAllGroupsCollapsed(true));
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button("Delete group").clicked() {
                                    action = Some(SidebarAction::DeleteGroup(id.clone()));
                                    ui.close();
                                }
                            });
                        }
                        ListRow::Repo {
                            path,
                            name,
                            favorite,
                            depth,
                            child,
                            in_favorites,
                            worktree_count,
                            worktrees_collapsed,
                        } => {
                            let sense = if *child { Sense::click() } else { Sense::click_and_drag() };
                            let (rect, response) = ui.allocate_exact_size(
                                vec2(ui.available_width(), ROW),
                                sense,
                            );
                            let selected = self.config.selected.as_ref() == Some(path);
                            let highlighted = keyboard
                                && !self.filter.is_empty()
                                && active_row_index == Some(index);
                            if (up || down) && active_row_index == Some(index) {
                                ui.scroll_to_rect(rect, None);
                            }
                            let wt_pill_rect = self.paint_repo_row(
                                ui,
                                rect,
                                path,
                                name,
                                *favorite,
                                *depth,
                                *child,
                                *worktree_count,
                                *worktrees_collapsed,
                                selected,
                                response.hovered() || highlighted,
                            );

                            if !*child && response.drag_started() {
                                self.repo_drag = Some(RepoDragItem::Repo(path.clone()));
                            }
                            let mut wt_clicked = false;
                            if let Some(wt_rect) = wt_pill_rect {
                                let wt_resp = ui
                                    .interact(
                                        wt_rect,
                                        ui.scope_id().with(("wt-toggle", path)),
                                        Sense::click(),
                                    )
                                    .on_hover_text(if *worktrees_collapsed {
                                        format!("Show {worktree_count} worktree(s)")
                                    } else {
                                        format!("Hide {worktree_count} worktree(s)")
                                    });
                                if wt_resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if wt_resp.clicked() {
                                    wt_clicked = true;
                                    action =
                                        Some(SidebarAction::ToggleWorktreesCollapse(path.clone()));
                                }
                            }
                            if !wt_clicked && response.clicked() {
                                action = Some(SidebarAction::Select(path.clone()));
                            }
                            if !*child
                                && let (Some(RepoDragItem::Repo(drag_path)), Some(pos)) =
                                    (&self.repo_drag, pointer_pos)
                                && drag_path != path
                                && rect.contains(pos)
                            {
                                let after = pos.y > rect.center().y;
                                let target = if after {
                                    DropTarget::AfterRepo {
                                        path: path.clone(),
                                        in_favorites: *in_favorites,
                                    }
                                } else {
                                    DropTarget::BeforeRepo {
                                        path: path.clone(),
                                        in_favorites: *in_favorites,
                                    }
                                };
                                drop_target = Some((target, rect));
                            }
                            response.context_menu(|ui| {
                                ui.set_min_width(195.0);
                                for &tool in &self.tools {
                                    if ui.button(format!("Open in {}", tool.label())).clicked() {
                                        action = Some(SidebarAction::Open(path.clone(), tool));
                                        ui.close();
                                    }
                                }
                                ui.separator();
                                if *child {
                                    if ui.button("New worktree…").clicked() {
                                        action = Some(SidebarAction::NewWorktree(path.clone()));
                                        ui.close();
                                    }
                                    if ui.button("Remove worktree…").clicked() {
                                        action = Some(SidebarAction::RemoveWorktree(path.clone()));
                                        ui.close();
                                    }
                                    ui.separator();
                                    if ui.button("Add to sidebar").clicked() {
                                        action = Some(SidebarAction::PinWorktree(path.clone()));
                                        ui.close();
                                    }
                                    if ui.button("Copy path").clicked() {
                                        action = Some(SidebarAction::CopyPath(path.clone()));
                                        ui.close();
                                    }
                                    return;
                                }
                                if ui.button("New worktree…").clicked() {
                                    action = Some(SidebarAction::NewWorktree(path.clone()));
                                    ui.close();
                                }
                                if *worktree_count > 0 {
                                    let wt_label = if *worktrees_collapsed {
                                        format!("Expand worktrees ({worktree_count})")
                                    } else {
                                        format!("Collapse worktrees ({worktree_count})")
                                    };
                                    if ui.button(wt_label).clicked() {
                                        action = Some(SidebarAction::ToggleWorktreesCollapse(
                                            path.clone(),
                                        ));
                                        ui.close();
                                    }
                                }
                                ui.separator();
                                let fav_label = if *favorite {
                                    "Remove from favorites"
                                } else {
                                    "Add to favorites"
                                };
                                if ui.button(fav_label).clicked() {
                                    action = Some(SidebarAction::ToggleFavorite(path.clone()));
                                    ui.close();
                                }
                                ui.menu_button("Move to group", |ui| {
                                    ui.set_min_width(175.0);
                                    let current_gid = self
                                        .config
                                        .repos
                                        .iter()
                                        .find(|r| r.path == *path)
                                        .and_then(|r| r.group_id.as_deref());
                                    if ui
                                        .selectable_label(current_gid.is_none(), "(No group)")
                                        .clicked()
                                    {
                                        action = Some(SidebarAction::MoveRepoToGroup(
                                            path.clone(),
                                            None,
                                        ));
                                        ui.close();
                                    }
                                    for (gid, gname, gdepth) in &groups_menu {
                                        let label =
                                            format!("{}{gname}", "  ".repeat(*gdepth));
                                        if ui
                                            .selectable_label(
                                                current_gid == Some(gid.as_str()),
                                                label,
                                            )
                                            .clicked()
                                        {
                                            action = Some(SidebarAction::MoveRepoToGroup(
                                                path.clone(),
                                                Some(gid.clone()),
                                            ));
                                            ui.close();
                                        }
                                    }
                                    ui.separator();
                                    if ui.button("+ New group…").clicked() {
                                        action =
                                            Some(SidebarAction::NewGroupForRepo(path.clone()));
                                        ui.close();
                                    }
                                });
                                if ui.button("Move up").clicked() {
                                    action = Some(SidebarAction::NudgeRepo(path.clone(), -1));
                                    ui.close();
                                }
                                if ui.button("Move down").clicked() {
                                    action = Some(SidebarAction::NudgeRepo(path.clone(), 1));
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button("Copy path").clicked() {
                                    action = Some(SidebarAction::CopyPath(path.clone()));
                                    ui.close();
                                }
                                if ui.button("Remove from list").clicked() {
                                    action = Some(SidebarAction::RemoveRepo(path.clone()));
                                    ui.close();
                                }
                            });
                            response.on_hover_text(path.display().to_string());
                        }
                    }
                }

                // Empty space below the list acts as a drop zone to ungroup / move to root.
                let rest_h = ui.available_height().max(32.0);
                let (rest_rect, rest_resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), rest_h), Sense::click());
                if let (Some(_), Some(pos)) = (&self.repo_drag, pointer_pos)
                    && drop_target.is_none()
                    && rest_rect.contains(pos)
                {
                    drop_target = Some((DropTarget::IntoGroup(None), rest_rect));
                }
                rest_resp.context_menu(|ui| {
                    ui.set_min_width(180.0);
                    if ui.button("New group…").clicked() {
                        action = Some(SidebarAction::NewGroup(None));
                        ui.close();
                    }
                    if !self.config.repo_groups.is_empty() {
                        if ui.button("Expand all groups").clicked() {
                            action = Some(SidebarAction::SetAllGroupsCollapsed(false));
                            ui.close();
                        }
                        if ui.button("Collapse all groups").clicked() {
                            action = Some(SidebarAction::SetAllGroupsCollapsed(true));
                            ui.close();
                        }
                    }
                    if self.repos.values().any(|s| !s.linked.is_empty()) {
                        ui.separator();
                        if ui.button("Expand all worktrees").clicked() {
                            action = Some(SidebarAction::SetAllWorktreesCollapsed(false));
                            ui.close();
                        }
                        if ui.button("Collapse all worktrees").clicked() {
                            action = Some(SidebarAction::SetAllWorktreesCollapsed(true));
                            ui.close();
                        }
                    }
                });
            });

        // Paint drop indicator & floating drag pill while dragging.
        if let Some(drag) = self.repo_drag.clone() {
            if let Some((ref target, rect)) = drop_target {
                let painter = ui.painter();
                match target {
                    DropTarget::Favorites | DropTarget::IntoGroup(Some(_)) => {
                        painter.rect_stroke(
                            rect.shrink(1.0),
                            6.0,
                            Stroke::new(1.5, p.accent),
                            StrokeKind::Inside,
                        );
                    }
                    DropTarget::IntoGroup(None) => {
                        let y = rect.top() + 2.0;
                        painter.line_segment(
                            [pos2(rect.left() + 8.0, y), pos2(rect.right() - 8.0, y)],
                            Stroke::new(2.0, p.accent),
                        );
                    }
                    DropTarget::BeforeRepo { .. } | DropTarget::BeforeGroup(_) => {
                        let y = rect.top();
                        painter.line_segment(
                            [pos2(rect.left() + 8.0, y), pos2(rect.right() - 8.0, y)],
                            Stroke::new(2.0, p.accent),
                        );
                    }
                    DropTarget::AfterRepo { .. } | DropTarget::AfterGroup(_) => {
                        let y = rect.bottom();
                        painter.line_segment(
                            [pos2(rect.left() + 8.0, y), pos2(rect.right() - 8.0, y)],
                            Stroke::new(2.0, p.accent),
                        );
                    }
                }
            }

            if let Some(pos) = pointer_pos {
                let label = match &drag {
                    RepoDragItem::Repo(path) => repo_name(path),
                    RepoDragItem::Group(id) => self
                        .config
                        .repo_groups
                        .iter()
                        .find(|g| g.id == *id)
                        .map(|g| g.name.clone())
                        .unwrap_or_default(),
                };
                egui::Area::new(egui::Id::unique("repo-drag-ghost"))
                    .order(Order::Tooltip)
                    .fixed_pos(pos + vec2(12.0, 12.0))
                    .interactable(false)
                    .show(ui.ctx(), |ui| {
                        egui::Frame::popup(ui.style())
                            .fill(p.panel_bg)
                            .stroke(Stroke::new(1.0, p.accent))
                            .show(ui, |ui| {
                                ui.label(RichText::new(label).font(semibold(12.5)).color(p.text));
                            });
                    });
            }

            if ui.input(|i| i.pointer.any_released()) {
                if let Some((target, _)) = drop_target {
                    self.apply_drop(drag, target);
                }
                self.repo_drag = None;
            }
        }

        if let Some(act) = action {
            match act {
                SidebarAction::Select(path) => {
                    if self.config.selected.as_ref() != Some(&path) {
                        let ctx = ui.ctx().clone();
                        self.select(&ctx, path);
                    }
                }
                SidebarAction::Open(path, tool) => self.jobs.open_tool(tool, path),
                SidebarAction::ToggleFavorite(path) => {
                    if let Some(entry) = self.config.repos.iter_mut().find(|r| r.path == path) {
                        entry.favorite = !entry.favorite;
                        self.save_config();
                    }
                }
                SidebarAction::MoveRepoToGroup(path, gid) => {
                    let next_order = self
                        .config
                        .repos
                        .iter()
                        .filter(|r| !r.favorite && r.group_id == gid && r.path != path)
                        .map(|r| r.order)
                        .max()
                        .unwrap_or(-1)
                        + 1;
                    if let Some(entry) = self.config.repos.iter_mut().find(|r| r.path == path) {
                        entry.favorite = false;
                        entry.group_id = gid;
                        entry.order = next_order;
                        self.save_config();
                    }
                }
                SidebarAction::NewGroupForRepo(path) => {
                    self.dialog = Some(Dialog::NewRepoGroup {
                        parent_id: None,
                        name: String::new(),
                        repo_to_assign: Some(path),
                    });
                }
                SidebarAction::NudgeRepo(path, delta) => self.nudge_repo(&path, delta),
                SidebarAction::CopyPath(path) => ui.ctx().copy_text(path.display().to_string()),
                SidebarAction::PinWorktree(path) => self.jobs.add_repo(path, false),
                SidebarAction::ToggleWorktreesCollapse(path) => {
                    if let Some(entry) = self.config.repos.iter_mut().find(|r| r.path == path) {
                        entry.worktrees_collapsed = !entry.worktrees_collapsed;
                        self.save_config();
                    }
                }
                SidebarAction::SetAllWorktreesCollapsed(collapsed) => {
                    for entry in &mut self.config.repos {
                        entry.worktrees_collapsed = collapsed;
                    }
                    self.save_config();
                }
                SidebarAction::NewWorktree(path) => {
                    let main = self.main_tree_of(&path);
                    self.new_worktree_for(main, None);
                }
                SidebarAction::RemoveWorktree(path) => {
                    let main = self.main_tree_of(&path);
                    let dirty = self
                        .repos
                        .get(&path)
                        .and_then(|s| s.status.as_ref())
                        .map_or(0, |st| st.change_count());
                    let locked = self
                        .view
                        .worktree_list
                        .items()
                        .is_some_and(|list| list.iter().any(|w| w.path == path && w.locked.is_some()));
                    self.dialog = Some(Dialog::WorktreeRemove {
                        repo: main,
                        path,
                        dirty,
                        locked,
                        force: false,
                    });
                }
                SidebarAction::RemoveRepo(path) => {
                    let ctx = ui.ctx().clone();
                    self.remove_repo(&ctx, &path);
                }
                SidebarAction::ToggleFavoritesCollapse => {
                    self.config.favorites_collapsed = !self.config.favorites_collapsed;
                    self.save_config();
                }
                SidebarAction::ToggleGroupCollapse(id) => {
                    if let Some(g) = self.config.repo_groups.iter_mut().find(|g| g.id == id) {
                        g.collapsed = !g.collapsed;
                        self.save_config();
                    }
                }
                SidebarAction::NewGroup(parent_id) => {
                    self.dialog = Some(Dialog::NewRepoGroup {
                        parent_id,
                        name: String::new(),
                        repo_to_assign: None,
                    });
                }
                SidebarAction::RenameGroup(id, old_name) => {
                    self.dialog = Some(Dialog::RenameRepoGroup {
                        id,
                        old_name: old_name.clone(),
                        name: old_name,
                    });
                }
                SidebarAction::MoveGroupToParent(id, parent_id) => {
                    if self.config.move_group(&id, parent_id) {
                        self.save_config();
                    }
                }
                SidebarAction::NudgeGroup(id, delta) => self.nudge_group(&id, delta),
                SidebarAction::DeleteGroup(id) => {
                    self.config.delete_group(&id);
                    self.save_config();
                }
                SidebarAction::SetAllGroupsCollapsed(collapsed) => {
                    for g in &mut self.config.repo_groups {
                        g.collapsed = collapsed;
                    }
                    self.save_config();
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_repo_row(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        path: &Path,
        name: &str,
        favorite: bool,
        depth: usize,
        child: bool,
        worktree_count: usize,
        worktrees_collapsed: bool,
        selected: bool,
        hover: bool,
    ) -> Option<Rect> {
        let p = Palette::of(ui);
        let painter = ui.painter();
        let mut rect = rect;
        let indent = depth as f32 * 14.0;
        if indent > 0.0 {
            rect.min.x += indent;
        }
        if child {
            // Tree connector to the repository above.
            let line = Stroke::new(1.0, p.text_dim.gamma_multiply(0.45));
            let x = rect.left() + 8.0;
            painter.line_segment([pos2(x, rect.top()), pos2(x, rect.center().y)], line);
            painter.line_segment([pos2(x, rect.center().y), pos2(x + 7.0, rect.center().y)], line);
            rect.min.x += 17.0;
        }
        let card = rect.shrink2(vec2(0.0, 1.0));
        if selected {
            painter.rect_filled(card, 7.0, p.selected);
            let bar = Rect::from_min_size(card.min + vec2(0.0, 9.0), vec2(3.0, card.height() - 18.0));
            painter.rect_filled(bar, 2.0, p.accent);
        } else if hover {
            painter.rect_filled(card, 7.0, p.hover);
        }
        let Some(state) = self.repos.get(path) else {
            return None;
        };

        let top = rect.top() + 15.0;
        let bottom = rect.bottom() - 14.0;
        let mut right = rect.right() - 8.0;
        let mut right_bottom = right;

        if let Some(status) = &state.status {
            let count = status.change_count();
            if count > 0 {
                right -= widgets::badge(
                    painter,
                    right,
                    top,
                    &count.to_string(),
                    p.modified.gamma_multiply(0.18),
                    p.modified,
                ) + 6.0;
            }
            let mut sync = String::new();
            if status.ahead > 0 {
                sync.push_str(&format!("↑{}", status.ahead));
            }
            if status.behind > 0 {
                sync.push_str(&format!(" ↓{}", status.behind));
            }
            if !sync.is_empty() {
                let drawn = painter.text(
                    pos2(right_bottom, bottom),
                    egui::Align2::RIGHT_CENTER,
                    sync.trim(),
                    semibold(11.5),
                    p.accent,
                );
                right_bottom = drawn.left() - 6.0;
            }
        }
        if state.busy() {
            let spot = Rect::from_center_size(pos2(right - 7.0, top), vec2(12.0, 12.0));
            egui::Spinner::new().paint_at(ui, spot);
            right -= 20.0;
        }
        let mut wt_pill_rect = None;
        if !child && worktree_count > 0 {
            let text = worktree_count.to_string();
            let galley = painter.layout_no_wrap(text, semibold(11.0), p.accent);
            let pill_w = 14.0 + galley.size().x + 10.0;
            let pill_h = 18.0;
            let pill_rect = Rect::from_min_size(
                pos2(right - pill_w, top - pill_h / 2.0),
                vec2(pill_w, pill_h),
            );
            painter.rect_filled(pill_rect, 9.0, p.accent.gamma_multiply(0.14));
            let chevron = if worktrees_collapsed {
                Icon::ChevronRight
            } else {
                Icon::ChevronDown
            };
            let icon_rect = Rect::from_center_size(
                pos2(pill_rect.left() + 9.0, pill_rect.center().y),
                vec2(10.0, 10.0),
            );
            widgets::paint_icon(painter, icon_rect, chevron, p.accent);
            painter.galley(
                pos2(pill_rect.left() + 16.0, pill_rect.center().y - galley.size().y / 2.0),
                galley,
                p.accent,
            );
            right -= pill_w + 6.0;
            wt_pill_rect = Some(pill_rect);
        }

        let mut left = rect.left() + 11.0;
        if favorite {
            widgets::paint_star(painter, pos2(left + 5.0, top), 6.0, p.modified, true);
            left += 15.0;
        }
        widgets::text_line(
            painter,
            pos2(left, top),
            right - left,
            &[(name, semibold(13.5), p.text)],
        );

        let (line, color) = if let Some(operation) = state.operation {
            (format!("{operation} in progress"), p.conflict)
        } else if state.error.is_some() {
            ("unavailable".to_owned(), p.deleted)
        } else if let Some(status) = &state.status {
            let detached = if status.detached { "detached at " } else { "" };
            (format!("{detached}{}", status.branch), p.text_dim)
        } else {
            ("…".to_owned(), p.text_dim)
        };
        let left = rect.left() + 11.0;
        widgets::text_line(
            painter,
            pos2(left, bottom),
            right_bottom - left,
            &[(&line, FontId::proportional(11.5), color)],
        );
        wt_pill_rect
    }

    /// Clone dialog, defaulting to the folder the current repository lives in.
    pub(crate) fn new_clone(&mut self) {
        let parent = self
            .selected()
            .and_then(|p| p.parent())
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        self.dialog = Some(Dialog::Clone {
            url: String::new(),
            parent,
            name: String::new(),
            name_edited: false,
            recurse_submodules: true,
            azure_org: String::new(),
            azure_filter: String::new(),
            azure_loading: false,
            azure_repos: None,
        });
    }
}

fn paint_favorites_header(ui: &egui::Ui, rect: Rect, count: usize, collapsed: bool, hover: bool) {
    let p = Palette::of(ui);
    let painter = ui.painter();
    let card = rect.shrink2(vec2(0.0, 1.0));
    if hover {
        painter.rect_filled(card, 6.0, p.hover);
    }
    let y = rect.center().y;
    let chevron = if collapsed { Icon::ChevronRight } else { Icon::ChevronDown };
    widgets::paint_icon(
        painter,
        Rect::from_center_size(pos2(rect.left() + 12.0, y), vec2(12.0, 12.0)),
        chevron,
        p.text_dim,
    );
    widgets::paint_star(painter, pos2(rect.left() + 26.0, y), 5.0, p.modified, true);
    let right = rect.right() - 10.0;
    let count_rect = painter.text(
        pos2(right, y),
        egui::Align2::RIGHT_CENTER,
        count.to_string(),
        FontId::proportional(11.0),
        p.text_dim,
    );
    widgets::text_line(
        painter,
        pos2(rect.left() + 36.0, y),
        count_rect.left() - (rect.left() + 42.0),
        &[("FAVORITES", semibold(11.0), p.text_dim)],
    );
}

#[allow(clippy::too_many_arguments)]
fn paint_group_row(
    ui: &egui::Ui,
    rect: Rect,
    name: &str,
    depth: usize,
    collapsed: bool,
    repo_count: usize,
    work_count: usize,
    hover: bool,
) {
    let p = Palette::of(ui);
    let painter = ui.painter();
    let mut rect = rect;
    rect.min.x += depth as f32 * 14.0;
    let card = rect.shrink2(vec2(0.0, 1.0));
    if hover {
        painter.rect_filled(card, 6.0, p.hover);
    }
    let y = rect.center().y;
    let chevron = if collapsed { Icon::ChevronRight } else { Icon::ChevronDown };
    widgets::paint_icon(
        painter,
        Rect::from_center_size(pos2(rect.left() + 12.0, y), vec2(12.0, 12.0)),
        chevron,
        p.text_dim,
    );
    widgets::paint_icon(
        painter,
        Rect::from_center_size(pos2(rect.left() + 27.0, y), vec2(13.0, 13.0)),
        Icon::Folder,
        p.accent.gamma_multiply(0.85),
    );
    let mut right = rect.right() - 10.0;
    if work_count > 0 {
        let drawn = painter.text(
            pos2(right, y),
            egui::Align2::RIGHT_CENTER,
            format!("{work_count} / {repo_count}"),
            FontId::proportional(11.0),
            p.modified,
        );
        right = drawn.left() - 6.0;
    } else if repo_count > 0 {
        let drawn = painter.text(
            pos2(right, y),
            egui::Align2::RIGHT_CENTER,
            repo_count.to_string(),
            FontId::proportional(11.0),
            p.text_dim,
        );
        right = drawn.left() - 6.0;
    }
    widgets::text_line(
        painter,
        pos2(rect.left() + 39.0, y),
        right - (rect.left() + 39.0),
        &[(name, semibold(12.5), p.text)],
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RepoStatus;

    fn entry(path: &str, favorite: bool, group_id: Option<&str>, order: i64) -> RepoEntry {
        RepoEntry {
            path: PathBuf::from(path),
            favorite,
            group_id: group_id.map(str::to_owned),
            order,
            worktrees_collapsed: false,
        }
    }

    fn state_with_branch(branch: &str, ahead: u32) -> RepoState {
        let mut s = RepoState::default();
        s.status = Some(RepoStatus {
            branch: branch.to_owned(),
            ahead,
            ..Default::default()
        });
        s
    }

    #[test]
    fn sorting_modes_order_repos_as_expected() {
        let mut repos = HashMap::new();
        repos.insert(PathBuf::from(r"C:\r\beta"), state_with_branch("main", 0));
        repos.insert(PathBuf::from(r"C:\r\alpha"), state_with_branch("zeta", 2));
        repos.insert(PathBuf::from(r"C:\r\gamma"), state_with_branch("alpha", 0));

        let mut list = vec![
            entry(r"C:\r\beta", false, None, 2),
            entry(r"C:\r\alpha", false, None, 0),
            entry(r"C:\r\gamma", false, None, 1),
        ];

        list.sort_by(|a, b| compare_entries(a, b, RepoSort::NameAsc, &repos));
        assert_eq!(repo_name(&list[0].path), "alpha");
        assert_eq!(repo_name(&list[2].path), "gamma");

        list.sort_by(|a, b| compare_entries(a, b, RepoSort::NameDesc, &repos));
        assert_eq!(repo_name(&list[0].path), "gamma");
        assert_eq!(repo_name(&list[2].path), "alpha");

        list.sort_by(|a, b| compare_entries(a, b, RepoSort::PendingWork, &repos));
        assert_eq!(repo_name(&list[0].path), "alpha");

        list.sort_by(|a, b| compare_entries(a, b, RepoSort::Branch, &repos));
        assert_eq!(repo_name(&list[0].path), "gamma");
        assert_eq!(repo_name(&list[1].path), "beta");
        assert_eq!(repo_name(&list[2].path), "alpha");

        list.sort_by(|a, b| compare_entries(a, b, RepoSort::Manual, &repos));
        assert_eq!(repo_name(&list[0].path), "alpha");
        assert_eq!(repo_name(&list[1].path), "gamma");
        assert_eq!(repo_name(&list[2].path), "beta");
    }
}
