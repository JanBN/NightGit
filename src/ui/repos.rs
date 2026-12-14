//! Left sidebar: all repositories with groups, sorting, favorites, and drag-and-drop.
use crate::ui::widgets::Pointer as _;
use crate::theme::{Radius, Space, TextSize};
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RepoDragItem {
    Repo(PathBuf),
    Repos(Vec<PathBuf>),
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
        dirty_count: usize,
        ahead_commits: usize,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MoveStep {
    Up,
    Down,
    Top,
    Bottom,
}

impl MoveStep {
    fn target_pos(self, pos: usize, len: usize) -> usize {
        if len == 0 {
            return 0;
        }
        match self {
            MoveStep::Up => pos.saturating_sub(1),
            MoveStep::Down => (pos + 1).min(len - 1),
            MoveStep::Top => 0,
            MoveStep::Bottom => len - 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LevelItem {
    Group(usize),
    Repo(usize),
}

#[derive(Clone, Copy)]
enum LevelItemKey<'a> {
    Group(&'a str),
    Repo(&'a Path),
}

fn reorder_selected<T>(
    items: &mut Vec<T>,
    step: MoveStep,
    is_selected: impl Fn(&T) -> bool,
) -> bool {
    let mut changed = false;
    match step {
        MoveStep::Up => {
            for i in 1..items.len() {
                if is_selected(&items[i]) && !is_selected(&items[i - 1]) {
                    items.swap(i, i - 1);
                    changed = true;
                }
            }
        }
        MoveStep::Down => {
            for i in (0..items.len().saturating_sub(1)).rev() {
                if is_selected(&items[i]) && !is_selected(&items[i + 1]) {
                    items.swap(i, i + 1);
                    changed = true;
                }
            }
        }
        MoveStep::Top => {
            let mut top = Vec::with_capacity(items.len());
            let mut rest = Vec::with_capacity(items.len());
            for item in items.drain(..) {
                if is_selected(&item) {
                    top.push(item);
                } else {
                    rest.push(item);
                }
            }
            changed = !top.is_empty() && !rest.is_empty();
            items.extend(top);
            items.extend(rest);
        }
        MoveStep::Bottom => {
            let mut rest = Vec::with_capacity(items.len());
            let mut bottom = Vec::with_capacity(items.len());
            for item in items.drain(..) {
                if is_selected(&item) {
                    bottom.push(item);
                } else {
                    rest.push(item);
                }
            }
            changed = !bottom.is_empty() && !rest.is_empty();
            items.extend(rest);
            items.extend(bottom);
        }
    }
    changed
}

enum SidebarAction {
    Select(PathBuf),
    OpenInBackgroundTab(PathBuf),
    SwitchBranch(PathBuf),
    Open(PathBuf, Tool),
    ToggleFavorite(PathBuf),
    MoveRepoToGroup(PathBuf, Option<String>),
    MoveReposToGroup(Vec<PathBuf>, Option<String>),
    NewGroupForRepo(PathBuf),
    NewGroupForRepos(Vec<PathBuf>),
    MoveRepo(PathBuf, MoveStep),
    MoveRepos(Vec<PathBuf>, MoveStep),
    SetReposFavorite(Vec<PathBuf>, bool),
    ClearRepoSelection,
    CopyPath(PathBuf),
    Reveal(PathBuf),
    RemoveRepo(PathBuf),
    RemoveRepos(Vec<PathBuf>),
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
    MoveGroup(String, MoveStep),
    DeleteGroup(String),
    SetAllGroupsCollapsed(bool),
}

fn has_dirty(state: &RepoState) -> bool {
    state.operation.is_some() || state.status.as_ref().is_some_and(|s| s.change_count() > 0)
}

fn ahead_commits(state: &RepoState) -> usize {
    state.status.as_ref().map_or(0, |s| s.ahead as usize)
}

fn behind_commits(state: &RepoState) -> usize {
    state.status.as_ref().map_or(0, |s| s.behind as usize)
}

fn has_work(state: &RepoState) -> bool {
    has_dirty(state) || ahead_commits(state) > 0 || behind_commits(state) > 0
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
    stats: &HashMap<String, GroupStats>,
) -> Ordering {
    let name_a = a.name.to_lowercase();
    let name_b = b.name.to_lowercase();
    match sort {
        RepoSort::Manual => a.order.cmp(&b.order).then_with(|| name_a.cmp(&name_b)),
        RepoSort::NameDesc => name_b.cmp(&name_a),
        RepoSort::PendingWork => {
            let busy_a = stats.get(&a.id).is_some_and(|s| s.work > 0);
            let busy_b = stats.get(&b.id).is_some_and(|s| s.work > 0);
            busy_b.cmp(&busy_a).then_with(|| name_a.cmp(&name_b))
        }
        RepoSort::NameAsc | RepoSort::Branch => name_a.cmp(&name_b),
    }
}

#[derive(Clone, Copy, Default)]
struct GroupStats {
    repos: usize,
    work: usize,
    dirty: usize,
    ahead_commits: usize,
}

fn group_stats_in(
    config: &crate::config::Config,
    repos: &HashMap<PathBuf, RepoState>,
) -> HashMap<String, GroupStats> {
    let mut direct: HashMap<String, GroupStats> = HashMap::new();
    for entry in &config.repos {
        if entry.favorite {
            continue;
        }
        if let Some(gid) = &entry.group_id {
            let s = direct.entry(gid.clone()).or_default();
            s.repos += 1;
            if let Some(state) = repos.get(&entry.path) {
                let dirty = has_dirty(state);
                let ahead = ahead_commits(state);
                if dirty {
                    s.dirty += 1;
                }
                s.ahead_commits += ahead;
                if has_work(state) {
                    s.work += 1;
                }
            }
        }
    }
    let mut children_map: HashMap<Option<String>, Vec<String>> = HashMap::new();
    for g in &config.repo_groups {
        children_map.entry(g.parent_id.clone()).or_default().push(g.id.clone());
    }
    let mut totals = HashMap::new();
    fn walk(
        id: &str,
        children_map: &HashMap<Option<String>, Vec<String>>,
        direct: &HashMap<String, GroupStats>,
        totals: &mut HashMap<String, GroupStats>,
        visited: &mut HashSet<String>,
    ) -> GroupStats {
        if !visited.insert(id.to_owned()) {
            return GroupStats::default();
        }
        let mut acc = direct.get(id).copied().unwrap_or_default();
        if let Some(kids) = children_map.get(&Some(id.to_owned())) {
            for kid in kids {
                let k = walk(kid, children_map, direct, totals, visited);
                acc.repos += k.repos;
                acc.work += k.work;
                acc.dirty += k.dirty;
                acc.ahead_commits += k.ahead_commits;
            }
        }
        totals.insert(id.to_owned(), acc);
        acc
    }
    let mut visited = HashSet::new();
    for g in &config.repo_groups {
        if g.parent_id.is_none() {
            walk(&g.id, &children_map, &direct, &mut totals, &mut visited);
        }
    }
    totals
}

fn build_rows(
    config: &crate::config::Config,
    repos: &HashMap<PathBuf, RepoState>,
    filter: &str,
    only_changes: bool,
) -> Vec<ListRow> {
    let needle = filter.trim().to_lowercase();
    let filtering = !needle.is_empty() || only_changes;
    let matches = |path: &PathBuf| {
        needle.is_empty() || path.to_string_lossy().to_lowercase().contains(&needle)
    };
    let busy = |path: &PathBuf| !only_changes || repos.get(path).is_some_and(has_work);
    let listed: HashSet<String> = config.repos.iter().map(|r| path_key(&r.path)).collect();
    let valid_groups: HashSet<&str> = config.repo_groups.iter().map(|g| g.id.as_str()).collect();

    let visible_children = |entry: &RepoEntry| -> Vec<PathBuf> {
        let parent_hit = matches(&entry.path);
        repos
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
    let mut favs: Vec<(&RepoEntry, Vec<PathBuf>)> = config
        .repos
        .iter()
        .filter(|r| r.favorite)
        .filter_map(|r| {
            let kids = visible_children(r);
            is_entry_visible(r, &kids).then_some((r, kids))
        })
        .collect();
    favs.sort_by(|(a, _), (b, _)| compare_entries(a, b, config.repo_sort, repos));

    if !favs.is_empty() {
        let collapsed = config.favorites_collapsed && needle.is_empty();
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
    let group_stats = group_stats_in(config, repos);
    let mut groups_by_parent: HashMap<Option<String>, Vec<&RepoGroup>> = HashMap::new();
    for g in &config.repo_groups {
        let parent = g
            .parent_id
            .as_ref()
            .filter(|pid| valid_groups.contains(pid.as_str()))
            .cloned();
        groups_by_parent.entry(parent).or_default().push(g);
    }
    for list in groups_by_parent.values_mut() {
        list.sort_by(|a, b| compare_groups(a, b, config.repo_sort, &group_stats));
    }

    let mut repos_by_group: HashMap<Option<String>, Vec<(&RepoEntry, Vec<PathBuf>)>> =
        HashMap::new();
    for entry in &config.repos {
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
        list.sort_by(|(a, _), (b, _)| compare_entries(a, b, config.repo_sort, repos));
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
    fn emit_group(
        g: &RepoGroup,
        depth: usize,
        filtering: bool,
        needle: &str,
        manual_sort: bool,
        groups_by_parent: &HashMap<Option<String>, Vec<&RepoGroup>>,
        repos_by_group: &HashMap<Option<String>, Vec<(&RepoEntry, Vec<PathBuf>)>>,
        group_stats: &HashMap<String, GroupStats>,
        rows: &mut Vec<ListRow>,
        visited: &mut HashSet<String>,
    ) {
        if !visited.insert(g.id.clone()) {
            return;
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
                return;
            }
        }
        let collapsed = g.collapsed && needle.is_empty();
        let stats = group_stats.get(&g.id).copied().unwrap_or_default();
        rows.push(ListRow::Group {
            id: g.id.clone(),
            name: g.name.clone(),
            depth,
            collapsed,
            repo_count: stats.repos,
            dirty_count: stats.dirty,
            ahead_commits: stats.ahead_commits,
        });
        if !collapsed {
            emit_level(
                Some(&g.id),
                depth + 1,
                filtering,
                needle,
                manual_sort,
                groups_by_parent,
                repos_by_group,
                group_stats,
                rows,
                visited,
            );
        }
    }

    fn emit_repo(
        entry: &RepoEntry,
        children: &[PathBuf],
        depth: usize,
        needle: &str,
        rows: &mut Vec<ListRow>,
    ) {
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

    #[allow(clippy::too_many_arguments)]
    fn emit_level(
        parent_id: Option<&str>,
        depth: usize,
        filtering: bool,
        needle: &str,
        manual_sort: bool,
        groups_by_parent: &HashMap<Option<String>, Vec<&RepoGroup>>,
        repos_by_group: &HashMap<Option<String>, Vec<(&RepoEntry, Vec<PathBuf>)>>,
        group_stats: &HashMap<String, GroupStats>,
        rows: &mut Vec<ListRow>,
        visited: &mut HashSet<String>,
    ) {
        let key = parent_id.map(str::to_owned);
        if manual_sort {
            enum LevelEntry<'a> {
                Group(&'a RepoGroup),
                Repo(&'a RepoEntry, &'a [PathBuf]),
            }
            let mut items = Vec::new();
            if let Some(groups) = groups_by_parent.get(&key) {
                items.extend(groups.iter().map(|g| LevelEntry::Group(g)));
            }
            if let Some(entries) = repos_by_group.get(&key) {
                items.extend(entries.iter().map(|(e, kids)| LevelEntry::Repo(e, kids.as_slice())));
            }
            items.sort_by_key(|item| match item {
                LevelEntry::Group(g) => (g.order, 0u8, g.name.to_lowercase()),
                LevelEntry::Repo(e, _) => (e.order, 1u8, repo_name(&e.path).to_lowercase()),
            });
            for item in items {
                match item {
                    LevelEntry::Group(g) => emit_group(
                        g,
                        depth,
                        filtering,
                        needle,
                        manual_sort,
                        groups_by_parent,
                        repos_by_group,
                        group_stats,
                        rows,
                        visited,
                    ),
                    LevelEntry::Repo(e, kids) => emit_repo(e, kids, depth, needle, rows),
                }
            }
            return;
        }

        if let Some(groups) = groups_by_parent.get(&key) {
            for g in groups {
                emit_group(
                    g,
                    depth,
                    filtering,
                    needle,
                    manual_sort,
                    groups_by_parent,
                    repos_by_group,
                    group_stats,
                    rows,
                    visited,
                );
            }
        }
        if let Some(entries) = repos_by_group.get(&key) {
            for (entry, children) in entries {
                emit_repo(entry, children, depth, needle, rows);
            }
        }
    }

    let mut visited = HashSet::new();
    emit_level(
        None,
        0,
        filtering,
        &needle,
        config.repo_sort == RepoSort::Manual,
        &groups_by_parent,
        &repos_by_group,
        &group_stats,
        &mut rows,
        &mut visited,
    );

    rows
}

fn ordered_level_items_in(
    config: &crate::config::Config,
    parent_id: &Option<String>,
) -> Vec<LevelItem> {
    let mut items: Vec<LevelItem> = config
        .repo_groups
        .iter()
        .enumerate()
        .filter(|(_, g)| &g.parent_id == parent_id)
        .map(|(i, _)| LevelItem::Group(i))
        .chain(
            config
                .repos
                .iter()
                .enumerate()
                .filter(|(_, r)| !r.favorite && &r.group_id == parent_id)
                .map(|(i, _)| LevelItem::Repo(i)),
        )
        .collect();
    items.sort_by_key(|item| match *item {
        LevelItem::Group(i) => {
            let g = &config.repo_groups[i];
            (g.order, 0u8, g.name.to_lowercase())
        }
        LevelItem::Repo(i) => {
            let r = &config.repos[i];
            (r.order, 1u8, repo_name(&r.path).to_lowercase())
        }
    });
    items
}

fn apply_level_order_in(config: &mut crate::config::Config, items: &[LevelItem]) {
    for (pos, &item) in items.iter().enumerate() {
        match item {
            LevelItem::Group(idx) => config.repo_groups[idx].order = pos as i64,
            LevelItem::Repo(idx) => config.repos[idx].order = pos as i64,
        }
    }
}

fn matches_level_item_in(
    config: &crate::config::Config,
    item: LevelItem,
    key: &LevelItemKey<'_>,
) -> bool {
    match (item, key) {
        (LevelItem::Group(i), LevelItemKey::Group(id)) => config.repo_groups[i].id == *id,
        (LevelItem::Repo(i), LevelItemKey::Repo(path)) => config.repos[i].path == *path,
        _ => false,
    }
}

fn move_level_item_relative_in(
    config: &mut crate::config::Config,
    src: LevelItemKey<'_>,
    tgt: LevelItemKey<'_>,
    after: bool,
) -> bool {
    match (&src, &tgt) {
        (LevelItemKey::Group(a), LevelItemKey::Group(b)) if a == b => return false,
        (LevelItemKey::Repo(a), LevelItemKey::Repo(b)) if a == b => return false,
        _ => {}
    }
    let target_parent = match &tgt {
        LevelItemKey::Group(id) => {
            let Some(g) = config.repo_groups.iter().find(|g| g.id == *id) else {
                return false;
            };
            g.parent_id.clone()
        }
        LevelItemKey::Repo(path) => {
            let Some(r) = config.repos.iter().find(|r| r.path == *path) else {
                return false;
            };
            r.group_id.clone()
        }
    };

    if let LevelItemKey::Group(id) = src
        && let Some(ref p) = target_parent
        && config.is_group_descendant(p, id)
    {
        return false;
    }

    match src {
        LevelItemKey::Group(id) => {
            if let Some(g) = config.repo_groups.iter_mut().find(|g| g.id == id) {
                g.parent_id = target_parent.clone();
            }
        }
        LevelItemKey::Repo(path) => {
            if let Some(r) = config.repos.iter_mut().find(|r| r.path == path) {
                r.favorite = false;
                r.group_id = target_parent.clone();
            }
        }
    }

    let mut items = ordered_level_items_in(config, &target_parent);
    let Some(src_pos) = items.iter().position(|&item| matches_level_item_in(config, item, &src))
    else {
        return false;
    };
    let src_item = items.remove(src_pos);
    let Some(tgt_pos) = items.iter().position(|&item| matches_level_item_in(config, item, &tgt))
    else {
        return false;
    };
    let insert_at = if after { tgt_pos + 1 } else { tgt_pos };
    items.insert(insert_at, src_item);
    apply_level_order_in(config, &items);
    true
}

fn move_level_item_in(
    config: &mut crate::config::Config,
    repos: &HashMap<PathBuf, RepoState>,
    key: LevelItemKey<'_>,
    step: MoveStep,
) -> bool {
    if let LevelItemKey::Repo(path) = key
        && config.repos.iter().any(|r| r.path == path && r.favorite)
    {
        let mut siblings: Vec<usize> = config
            .repos
            .iter()
            .enumerate()
            .filter(|(_, r)| r.favorite)
            .map(|(i, _)| i)
            .collect();
        siblings.sort_by(|&a, &b| {
            compare_entries(&config.repos[a], &config.repos[b], RepoSort::Manual, repos)
        });
        let Some(pos) = siblings.iter().position(|&i| config.repos[i].path == path) else {
            return false;
        };
        let new_pos = step.target_pos(pos, siblings.len());
        if new_pos != pos {
            let idx = siblings.remove(pos);
            siblings.insert(new_pos, idx);
            for (i, &r_idx) in siblings.iter().enumerate() {
                config.repos[r_idx].order = i as i64;
            }
            return true;
        }
        return false;
    }

    let parent_id = match key {
        LevelItemKey::Group(id) => {
            let Some(g) = config.repo_groups.iter().find(|g| g.id == id) else {
                return false;
            };
            g.parent_id.clone()
        }
        LevelItemKey::Repo(path) => {
            let Some(r) = config.repos.iter().find(|r| r.path == path) else {
                return false;
            };
            r.group_id.clone()
        }
    };

    let mut items = ordered_level_items_in(config, &parent_id);
    let Some(pos) = items.iter().position(|&item| matches_level_item_in(config, item, &key))
    else {
        return false;
    };
    let new_pos = step.target_pos(pos, items.len());
    if new_pos != pos {
        let item = items.remove(pos);
        items.insert(new_pos, item);
        apply_level_order_in(config, &items);
        return true;
    }
    false
}

impl App {
    fn group_stats(&self) -> HashMap<String, GroupStats> {
        group_stats_in(&self.config, &self.repos)
    }

    fn visible_rows(&self) -> Vec<ListRow> {
        build_rows(&self.config, &self.repos, &self.filter, self.only_changes)
    }

    /// Flat list of groups in hierarchical display order for "Move to group" menus.
    pub(crate) fn hierarchical_groups(&self) -> Vec<(String, String, usize)> {
        let valid: HashSet<&str> = self.config.repo_groups.iter().map(|g| g.id.as_str()).collect();
        let mut by_parent: HashMap<Option<String>, Vec<&RepoGroup>> = HashMap::new();
        for g in &self.config.repo_groups {
            let p = g.parent_id.as_ref().filter(|id| valid.contains(id.as_str())).cloned();
            by_parent.entry(p).or_default().push(g);
        }
        let group_stats = self.group_stats();
        for list in by_parent.values_mut() {
            list.sort_by(|a, b| compare_groups(a, b, self.config.repo_sort, &group_stats));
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
        let group_stats = self.group_stats();

        let mut favs: Vec<usize> = self
            .config
            .repos
            .iter()
            .enumerate()
            .filter(|(_, r)| r.favorite)
            .map(|(i, _)| i)
            .collect();
        favs.sort_by(|&a, &b| {
            compare_entries(&self.config.repos[a], &self.config.repos[b], sort, &self.repos)
        });
        for (pos, &idx) in favs.iter().enumerate() {
            self.config.repos[idx].order = pos as i64;
        }

        let mut group_buckets: HashMap<Option<String>, Vec<usize>> = HashMap::new();
        for (i, g) in self.config.repo_groups.iter().enumerate() {
            group_buckets.entry(g.parent_id.clone()).or_default().push(i);
        }
        let mut repo_buckets: HashMap<Option<String>, Vec<usize>> = HashMap::new();
        for (i, r) in self.config.repos.iter().enumerate() {
            if !r.favorite {
                repo_buckets.entry(r.group_id.clone()).or_default().push(i);
            }
        }
        let mut parent_keys: HashSet<Option<String>> =
            group_buckets.keys().cloned().collect();
        parent_keys.extend(repo_buckets.keys().cloned());

        for key in parent_keys {
            let mut order = 0i64;
            if let Some(mut indices) = group_buckets.remove(&key) {
                indices.sort_by(|&a, &b| {
                    compare_groups(
                        &self.config.repo_groups[a],
                        &self.config.repo_groups[b],
                        sort,
                        &group_stats,
                    )
                });
                for idx in indices {
                    self.config.repo_groups[idx].order = order;
                    order += 1;
                }
            }
            if let Some(mut indices) = repo_buckets.remove(&key) {
                indices.sort_by(|&a, &b| {
                    compare_entries(&self.config.repos[a], &self.config.repos[b], sort, &self.repos)
                });
                for idx in indices {
                    self.config.repos[idx].order = order;
                    order += 1;
                }
            }
        }

        self.config.repo_sort = RepoSort::Manual;
        self.toasts.push(ToastKind::Info, "Switched sort to Manual order", "");
    }

    fn move_favorite_relative(&mut self, path: &Path, target_path: &Path, after: bool) {
        if path == target_path {
            return;
        }
        self.switch_to_manual_sort();
        if let Some(entry) = self.config.repos.iter_mut().find(|r| r.path == path) {
            entry.favorite = true;
        }
        let mut siblings: Vec<usize> = self
            .config
            .repos
            .iter()
            .enumerate()
            .filter(|(_, r)| r.favorite)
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
            return;
        };
        let insert_at = if after { tgt_pos + 1 } else { tgt_pos };
        siblings.insert(insert_at, src_idx);
        for (pos, &idx) in siblings.iter().enumerate() {
            self.config.repos[idx].order = pos as i64;
        }
        self.save_config();
    }

    fn move_level_item_relative(
        &mut self,
        src: LevelItemKey<'_>,
        tgt: LevelItemKey<'_>,
        after: bool,
    ) {
        if let LevelItemKey::Repo(path) = tgt
            && let Some(r) = self.config.repos.iter().find(|r| r.path == path)
            && r.favorite
        {
            if let LevelItemKey::Repo(src_path) = src {
                self.move_favorite_relative(src_path, path, after);
            }
            return;
        }
        self.switch_to_manual_sort();
        if move_level_item_relative_in(&mut self.config, src, tgt, after) {
            self.save_config();
        }
    }

    fn move_level_item(&mut self, key: LevelItemKey<'_>, step: MoveStep) {
        self.switch_to_manual_sort();
        if move_level_item_in(&mut self.config, &self.repos, key, step) {
            self.save_config();
        }
    }

    fn selected_repos_in_order(&self, rows: &[ListRow]) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for row in rows {
            if let ListRow::Repo { path, child: false, .. } = row
                && self.repo_selected.contains(path)
                && seen.insert(path.clone())
            {
                out.push(path.clone());
            }
        }
        for path in &self.repo_selected {
            if seen.insert(path.clone()) {
                out.push(path.clone());
            }
        }
        out
    }

    fn move_repos_to_group(&mut self, paths: &[PathBuf], gid: Option<String>) {
        let mut next_order = self.config.next_level_order(&gid);
        let mut changed = false;
        for path in paths {
            if let Some(entry) = self.config.repos.iter_mut().find(|r| r.path == *path) {
                entry.favorite = false;
                entry.group_id = gid.clone();
                entry.order = next_order;
                next_order += 1;
                changed = true;
            }
        }
        if let Some(ref id) = gid
            && let Some(g) = self.config.repo_groups.iter_mut().find(|g| g.id == *id)
        {
            g.collapsed = false;
        }
        if changed {
            self.save_config();
        }
    }

    fn move_repos_step(&mut self, paths: &[PathBuf], step: MoveStep) {
        if paths.is_empty() {
            return;
        }
        self.switch_to_manual_sort();
        let selected: HashSet<&PathBuf> = paths.iter().collect();
        let mut changed = false;

        // 1. Reorder any selected favorites together.
        let mut fav_indices: Vec<usize> = self
            .config
            .repos
            .iter()
            .enumerate()
            .filter(|(_, r)| r.favorite)
            .map(|(i, _)| i)
            .collect();
        if fav_indices.iter().any(|&i| selected.contains(&self.config.repos[i].path)) {
            fav_indices.sort_by(|&a, &b| {
                compare_entries(&self.config.repos[a], &self.config.repos[b], RepoSort::Manual, &self.repos)
            });
            if reorder_selected(&mut fav_indices, step, |&i| {
                selected.contains(&self.config.repos[i].path)
            }) {
                for (pos, &idx) in fav_indices.iter().enumerate() {
                    self.config.repos[idx].order = pos as i64;
                }
                changed = true;
            }
        }

        // 2. Reorder selected non-favorites within each parent group level.
        let mut parent_ids: Vec<Option<String>> = Vec::new();
        for r in &self.config.repos {
            if !r.favorite && selected.contains(&r.path) && !parent_ids.contains(&r.group_id) {
                parent_ids.push(r.group_id.clone());
            }
        }
        for parent_id in parent_ids {
            let mut items = ordered_level_items_in(&self.config, &parent_id);
            if reorder_selected(&mut items, step, |item| match item {
                LevelItem::Repo(idx) => selected.contains(&self.config.repos[*idx].path),
                LevelItem::Group(_) => false,
            }) {
                apply_level_order_in(&mut self.config, &items);
                changed = true;
            }
        }

        if changed {
            self.save_config();
        }
    }

    fn move_repos_relative(&mut self, paths: &[PathBuf], tgt: LevelItemKey<'_>, after: bool) {
        let iter: Box<dyn Iterator<Item = &PathBuf>> = if after {
            Box::new(paths.iter().rev())
        } else {
            Box::new(paths.iter())
        };
        for path in iter {
            self.move_level_item_relative(LevelItemKey::Repo(path), tgt, after);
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
            (RepoDragItem::Repos(paths), DropTarget::Favorites) => {
                let mut changed = false;
                for path in paths {
                    if let Some(entry) = self.config.repos.iter_mut().find(|r| r.path == path) {
                        entry.favorite = true;
                        changed = true;
                    }
                }
                if changed {
                    self.save_config();
                }
            }
            (RepoDragItem::Repo(path), DropTarget::IntoGroup(gid)) => {
                self.move_repos_to_group(&[path], gid);
            }
            (RepoDragItem::Repos(paths), DropTarget::IntoGroup(gid)) => {
                self.move_repos_to_group(&paths, gid);
            }
            (RepoDragItem::Repo(path), DropTarget::BeforeRepo { path: tgt, in_favorites }) => {
                if in_favorites {
                    self.move_favorite_relative(&path, &tgt, false);
                } else {
                    self.move_level_item_relative(
                        LevelItemKey::Repo(&path),
                        LevelItemKey::Repo(&tgt),
                        false,
                    );
                }
            }
            (RepoDragItem::Repos(paths), DropTarget::BeforeRepo { path: tgt, in_favorites }) => {
                if in_favorites {
                    for path in &paths {
                        self.move_favorite_relative(path, &tgt, false);
                    }
                } else {
                    self.move_repos_relative(&paths, LevelItemKey::Repo(&tgt), false);
                }
            }
            (RepoDragItem::Repo(path), DropTarget::AfterRepo { path: tgt, in_favorites }) => {
                if in_favorites {
                    self.move_favorite_relative(&path, &tgt, true);
                } else {
                    self.move_level_item_relative(
                        LevelItemKey::Repo(&path),
                        LevelItemKey::Repo(&tgt),
                        true,
                    );
                }
            }
            (RepoDragItem::Repos(paths), DropTarget::AfterRepo { path: tgt, in_favorites }) => {
                if in_favorites {
                    for path in paths.iter().rev() {
                        self.move_favorite_relative(path, &tgt, true);
                    }
                } else {
                    self.move_repos_relative(&paths, LevelItemKey::Repo(&tgt), true);
                }
            }
            (RepoDragItem::Repo(path), DropTarget::BeforeGroup(tgt)) => {
                self.move_level_item_relative(
                    LevelItemKey::Repo(&path),
                    LevelItemKey::Group(&tgt),
                    false,
                );
            }
            (RepoDragItem::Repos(paths), DropTarget::BeforeGroup(tgt)) => {
                self.move_repos_relative(&paths, LevelItemKey::Group(&tgt), false);
            }
            (RepoDragItem::Repo(path), DropTarget::AfterGroup(tgt)) => {
                self.move_level_item_relative(
                    LevelItemKey::Repo(&path),
                    LevelItemKey::Group(&tgt),
                    true,
                );
            }
            (RepoDragItem::Repos(paths), DropTarget::AfterGroup(tgt)) => {
                self.move_repos_relative(&paths, LevelItemKey::Group(&tgt), true);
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
                self.move_level_item_relative(
                    LevelItemKey::Group(&id),
                    LevelItemKey::Group(&tgt),
                    false,
                );
            }
            (RepoDragItem::Group(id), DropTarget::AfterGroup(tgt)) => {
                self.move_level_item_relative(
                    LevelItemKey::Group(&id),
                    LevelItemKey::Group(&tgt),
                    true,
                );
            }
            (
                RepoDragItem::Group(id),
                DropTarget::BeforeRepo { path: tgt, in_favorites: false },
            ) => {
                self.move_level_item_relative(
                    LevelItemKey::Group(&id),
                    LevelItemKey::Repo(&tgt),
                    false,
                );
            }
            (
                RepoDragItem::Group(id),
                DropTarget::AfterRepo { path: tgt, in_favorites: false },
            ) => {
                self.move_level_item_relative(
                    LevelItemKey::Group(&id),
                    LevelItemKey::Repo(&tgt),
                    true,
                );
            }
            _ => {}
        }
    }

    pub(crate) fn repos_ui(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("REPOSITORIES")
                    .font(semibold(TextSize::SM))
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
                            repos_to_assign: Vec::new(),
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
                            repos_to_assign: Vec::new(),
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
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.filter.clear();
                self.cursor = 0;
                ui.memory_mut(|m| m.surrender_focus(search_id));
            } else {
                ui.input_mut(|i| {
                    up = i.consume_key(Modifiers::NONE, Key::ArrowUp);
                    down = i.consume_key(Modifiers::NONE, Key::ArrowDown);
                });
            }
        }
        let refocus = std::mem::take(&mut self.focus_filter);
        let mut had_state = false;
        if refocus {
            ui.memory_mut(|m| m.request_focus(search_id));
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), search_id) {
                let end = egui::text::CCursor::new(self.filter.chars().count());
                state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                state.store(ui.ctx(), search_id);
                had_state = true;
            }
        }
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.filter)
                .id(search_id)
                .hint_text("Search  (Ctrl+Shift+O)")
                .desired_width(f32::INFINITY)
                .margin(egui::Margin::symmetric(8, 5)),
        );
        widgets::active_filter_border(ui, &search, !self.filter.trim().is_empty());
        if refocus
            && !had_state
            && let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), search_id)
        {
            let end = egui::text::CCursor::new(self.filter.chars().count());
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
            state.store(ui.ctx(), search_id);
        }
        if search.changed() {
            self.cursor = 0;
        }

        let with_work = self.repos.values().filter(|s| has_work(s)).count();
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.only_changes, "Only with changes").pointer()
                .on_hover_text("Uncommitted, unpushed, or unpulled work");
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
            let width = (ui.available_width() - 2.0 * ui.spacing().item_spacing.x) / 3.0;
            for (op, label, tip) in [
                (BulkOp::Fetch, "Fetch all", "Fetch every repository and worktree"),
                (BulkOp::PullFfOnly, "Pull all", "Fast-forward every branch that can be"),
            ] {
                let button = egui::Button::new(RichText::new(label).size(TextSize::SM))
                    .fill(p.control.gamma_multiply(0.55))
                    .stroke(Stroke::new(1.0, p.border.gamma_multiply(0.5)))
                    .corner_radius(Radius::SM)
                    .min_size(vec2(width, 24.0));
                if ui
                    .add_enabled(!self.repos.is_empty(), button)
                    .on_hover_text(tip)
                    .clicked()
                {
                    self.start_bulk(op);
                }
            }
            let button = egui::Button::new(RichText::new("Work").size(TextSize::SM))
                .fill(p.control.gamma_multiply(0.55))
                .stroke(Stroke::new(1.0, p.border.gamma_multiply(0.5)))
                .corner_radius(Radius::SM)
                .min_size(vec2(width, 24.0));
            if ui
                .add_enabled(!self.repos.is_empty(), button)
                .on_hover_text("Unfinished work in all repositories: uncommitted, unpushed, stashes")
                .clicked()
            {
                self.open_work();
            }
        });
        if running && self.bulk.as_ref().is_some_and(|b| !b.open) {
            ui.label(RichText::new("Still running…").small().color(p.text_dim));
        }
        ui.add_space(4.0);
        let (sep_rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().hline(
            sep_rect.x_range(),
            sep_rect.center().y,
            Stroke::new(1.0, p.border.gamma_multiply(0.7)),
        );
        ui.add_space(3.0);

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
        let m = crate::theme::metrics(ui);
        let group_row_h = m.repo_group_h;
        let repo_row_h = m.repo_row_h;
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
                "Everything is clean and up to date."
            } else {
                "No matching repository."
            };
            ui.add_space(Space::MD);
            ui.vertical_centered(|ui| ui.colored_label(p.text_dim, text));
        }

        if self.repo_list_active
            && !self.typing
            && self.dialog.is_none()
            && !egui::Popup::is_any_open(ui.ctx())
            && ui.ctx().memory(|m| m.top_modal_layer().is_none())
            && !self.filter.is_empty()
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            self.filter.clear();
            self.cursor = 0;
        }
        if !self.typing
            && self.dialog.is_none()
            && !self.repo_selected.is_empty()
            && ui.input(|i| i.key_pressed(Key::Escape))
        {
            self.repo_selected.clear();
            self.repo_anchor = None;
        }

        if ui.input(|i| i.pointer.any_pressed()) {
            self.repo_list_active = ui.rect_contains_pointer(ui.max_rect());
        }
        if self.repo_list_active
            && !self.typing
            && self.dialog.is_none()
            && !egui::Popup::is_any_open(ui.ctx())
            && !self.repo_selected.is_empty()
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Delete))
        {
            action = Some(SidebarAction::RemoveRepos(
                self.selected_repos_in_order(&rows),
            ));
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
                    let _ = match row {
                        ListRow::FavoritesHeader { count, collapsed } => {
                            let (rect, response) = ui.allocate_exact_size(
                                vec2(ui.available_width(), group_row_h),
                                Sense::click(),
                            );
                            let response = response.pointer();
                            paint_favorites_header(ui, rect, *count, *collapsed, response.hovered());
                            if response.clicked() {
                                action = Some(SidebarAction::ToggleFavoritesCollapse);
                            }
                            if let (Some(drag), Some(pos)) = (&self.repo_drag, pointer_pos)
                                && matches!(drag, RepoDragItem::Repo(_) | RepoDragItem::Repos(_))
                                && rect.contains(pos)
                            {
                                drop_target = Some((DropTarget::Favorites, rect));
                            }
                            rect
                        }
                        ListRow::Group {
                            id,
                            name,
                            depth,
                            collapsed,
                            repo_count,
                            dirty_count,
                            ahead_commits,
                        } => {
                            let (rect, response) = ui.allocate_exact_size(
                                vec2(ui.available_width(), group_row_h),
                                Sense::click_and_drag(),
                            );
                            let response = response.pointer();
                            if *depth == 0 && index > 0 {
                                ui.painter().hline(
                                    rect.left() + 6.0..=rect.right() - 6.0,
                                    rect.top() + 0.5,
                                    Stroke::new(1.0, p.border.gamma_multiply(0.55)),
                                );
                            }
                            paint_group_row(
                                ui,
                                rect,
                                name,
                                *depth,
                                *collapsed,
                                *repo_count,
                                *dirty_count,
                                *ahead_commits,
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
                                    RepoDragItem::Repo(_) | RepoDragItem::Repos(_) => {
                                        if rel_y < 0.25 {
                                            drop_target =
                                                Some((DropTarget::BeforeGroup(id.clone()), rect));
                                        } else if rel_y > 0.75 {
                                            drop_target =
                                                Some((DropTarget::AfterGroup(id.clone()), rect));
                                        } else {
                                            drop_target = Some((
                                                DropTarget::IntoGroup(Some(id.clone())),
                                                rect,
                                            ));
                                        }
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
                                    action = Some(SidebarAction::MoveGroup(id.clone(), MoveStep::Up));
                                    ui.close();
                                }
                                if ui.button("Move down").clicked() {
                                    action = Some(SidebarAction::MoveGroup(id.clone(), MoveStep::Down));
                                    ui.close();
                                }
                                if ui.button("Move to top").clicked() {
                                    action = Some(SidebarAction::MoveGroup(id.clone(), MoveStep::Top));
                                    ui.close();
                                }
                                if ui.button("Move to bottom").clicked() {
                                    action = Some(SidebarAction::MoveGroup(id.clone(), MoveStep::Bottom));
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
                            rect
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
                                vec2(ui.available_width(), repo_row_h),
                                sense,
                            );
                            let response = response.pointer();
                            let has_next_child = *child
                                && matches!(
                                    rows.get(index + 1),
                                    Some(ListRow::Repo { child: true, .. })
                                );
                            let selected = self.config.selected.as_ref() == Some(path);
                            let multi_selected = !*child
                                && self.repo_selected.contains(path)
                                && (self.repo_selected.len() > 1 || !selected);
                            let highlighted = keyboard
                                && !self.filter.is_empty()
                                && active_row_index == Some(index);
                            if (up || down) && active_row_index == Some(index) {
                                ui.scroll_to_rect(rect, None);
                            }
                            let (wt_pill_rect, branch_rect) = self.paint_repo_row(
                                ui,
                                rect,
                                path,
                                name,
                                *favorite,
                                *depth,
                                *child,
                                has_next_child,
                                *worktree_count,
                                *worktrees_collapsed,
                                selected,
                                multi_selected,
                                response.hovered() || highlighted,
                            );

                            if !*child && response.drag_started() {
                                if self.repo_selected.len() > 1 && self.repo_selected.contains(path) {
                                    let dragged = self.selected_repos_in_order(&rows);
                                    self.repo_drag = Some(RepoDragItem::Repos(dragged));
                                } else {
                                    self.repo_drag = Some(RepoDragItem::Repo(path.clone()));
                                }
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
                            let mut branch_clicked = false;
                            if let Some(branch_rect) = branch_rect {
                                let branch_resp = ui
                                    .interact(
                                        branch_rect,
                                        ui.scope_id().with(("branch-switch", path)),
                                        Sense::click(),
                                    )
                                    .on_hover_text("Switch branch");
                                if branch_resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    ui.painter().hline(
                                        branch_rect.x_range().shrink(3.0),
                                        branch_rect.bottom() - 2.0,
                                        Stroke::new(1.0, Palette::of(ui).text_dim),
                                    );
                                }
                                if branch_resp.clicked() {
                                    branch_clicked = true;
                                    action = Some(SidebarAction::SwitchBranch(path.clone()));
                                }
                            }
                            let wt_clicked = wt_clicked || branch_clicked;
                            if !wt_clicked && response.middle_clicked() {
                                action = Some(SidebarAction::OpenInBackgroundTab(path.clone()));
                            } else if !wt_clicked && response.clicked() {
                                if *child {
                                    self.repo_selected.clear();
                                    self.repo_anchor = None;
                                    action = Some(SidebarAction::Select(path.clone()));
                                } else {
                                    let modifiers = ui.input(|i| i.modifiers);
                                    let ctrl = modifiers.command || modifiers.ctrl;
                                    if modifiers.shift {
                                        let anchor_path = self
                                            .repo_anchor
                                            .as_ref()
                                            .or(self.config.selected.as_ref());
                                        let from = anchor_path
                                            .and_then(|a| {
                                                rows.iter().position(|r| {
                                                    matches!(
                                                        r,
                                                        ListRow::Repo { path: p, child: false, .. }
                                                            if p == a
                                                    )
                                                })
                                            })
                                            .unwrap_or(index);
                                        if !ctrl {
                                            self.repo_selected.clear();
                                        }
                                        let range = from.min(index)..=from.max(index);
                                        for r in &rows[range] {
                                            if let ListRow::Repo { path: p, child: false, .. } = r {
                                                self.repo_selected.insert(p.clone());
                                            }
                                        }
                                        if self.repo_anchor.is_none() {
                                            self.repo_anchor =
                                                anchor_path.cloned().or_else(|| Some(path.clone()));
                                        }
                                    } else if ctrl {
                                        if !self.repo_selected.remove(path) {
                                            self.repo_selected.insert(path.clone());
                                        }
                                        self.repo_anchor = Some(path.clone());
                                    } else {
                                        self.repo_selected.clear();
                                        self.repo_selected.insert(path.clone());
                                        self.repo_anchor = Some(path.clone());
                                        action = Some(SidebarAction::Select(path.clone()));
                                    }
                                }
                            }
                            if response.secondary_clicked() {
                                if *child {
                                    self.repo_selected.clear();
                                    self.repo_anchor = None;
                                } else if !self.repo_selected.contains(path) {
                                    self.repo_selected.clear();
                                    self.repo_selected.insert(path.clone());
                                    self.repo_anchor = Some(path.clone());
                                }
                            }
                            if !*child
                                && let (Some(drag), Some(pos)) = (&self.repo_drag, pointer_pos)
                                && rect.contains(pos)
                            {
                                let can_drop = match drag {
                                    RepoDragItem::Repo(drag_path) => drag_path != path,
                                    RepoDragItem::Repos(drag_paths) => !drag_paths.contains(path),
                                    RepoDragItem::Group(_) => !*in_favorites,
                                };
                                if can_drop {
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
                            }
                            let already_open = self.open_tabs.iter().any(|t| &t.path == path);
                            let is_active_tab = self.config.selected.as_ref() == Some(path);
                            response.context_menu(|ui| {
                                ui.set_min_width(195.0);
                                if !*child
                                    && self.repo_selected.len() > 1
                                    && self.repo_selected.contains(path)
                                {
                                    let selected_paths = self.selected_repos_in_order(&rows);
                                    ui.label(
                                        RichText::new(format!(
                                            "{} repositories selected",
                                            selected_paths.len()
                                        ))
                                        .font(semibold(TextSize::SM))
                                        .color(p.text_dim),
                                    );
                                    ui.separator();
                                    ui.menu_button("Move to group", |ui| {
                                        ui.set_min_width(175.0);
                                        if ui.button("(No group)").clicked() {
                                            action = Some(SidebarAction::MoveReposToGroup(
                                                selected_paths.clone(),
                                                None,
                                            ));
                                            ui.close();
                                        }
                                        for (gid, gname, gdepth) in &groups_menu {
                                            let label =
                                                format!("{}{gname}", "  ".repeat(*gdepth));
                                            if ui.button(label).clicked() {
                                                action = Some(SidebarAction::MoveReposToGroup(
                                                    selected_paths.clone(),
                                                    Some(gid.clone()),
                                                ));
                                                ui.close();
                                            }
                                        }
                                        ui.separator();
                                        if ui.button("+ New group…").clicked() {
                                            action = Some(SidebarAction::NewGroupForRepos(
                                                selected_paths.clone(),
                                            ));
                                            ui.close();
                                        }
                                    });
                                    if ui.button("Move up").clicked() {
                                        action = Some(SidebarAction::MoveRepos(
                                            selected_paths.clone(),
                                            MoveStep::Up,
                                        ));
                                        ui.close();
                                    }
                                    if ui.button("Move down").clicked() {
                                        action = Some(SidebarAction::MoveRepos(
                                            selected_paths.clone(),
                                            MoveStep::Down,
                                        ));
                                        ui.close();
                                    }
                                    if ui.button("Move to top").clicked() {
                                        action = Some(SidebarAction::MoveRepos(
                                            selected_paths.clone(),
                                            MoveStep::Top,
                                        ));
                                        ui.close();
                                    }
                                    if ui.button("Move to bottom").clicked() {
                                        action = Some(SidebarAction::MoveRepos(
                                            selected_paths.clone(),
                                            MoveStep::Bottom,
                                        ));
                                        ui.close();
                                    }
                                    ui.separator();
                                    let any_non_fav = selected_paths.iter().any(|sp| {
                                        self.config
                                            .repos
                                            .iter()
                                            .any(|r| &r.path == sp && !r.favorite)
                                    });
                                    let any_fav = selected_paths.iter().any(|sp| {
                                        self.config
                                            .repos
                                            .iter()
                                            .any(|r| &r.path == sp && r.favorite)
                                    });
                                    if any_non_fav && ui.button("Add to favorites").clicked() {
                                        action = Some(SidebarAction::SetReposFavorite(
                                            selected_paths.clone(),
                                            true,
                                        ));
                                        ui.close();
                                    }
                                    if any_fav && ui.button("Remove from favorites").clicked() {
                                        action = Some(SidebarAction::SetReposFavorite(
                                            selected_paths.clone(),
                                            false,
                                        ));
                                        ui.close();
                                    }
                                    ui.separator();
                                    if ui.button("Clear selection").clicked() {
                                        action = Some(SidebarAction::ClearRepoSelection);
                                        ui.close();
                                    }
                                    ui.separator();
                                    if ui.button("Remove from list").clicked() {
                                        action = Some(SidebarAction::RemoveRepos(
                                            selected_paths.clone(),
                                        ));
                                        ui.close();
                                    }
                                    return;
                                }
                                let tab_label = if already_open {
                                    "Switch to Tab"
                                } else {
                                    "Open in New Tab"
                                };
                                if ui
                                    .add_enabled(!is_active_tab, egui::Button::new(tab_label))
                                    .clicked()
                                {
                                    action = Some(SidebarAction::Select(path.clone()));
                                    ui.close();
                                }
                                if !already_open
                                    && ui.button("Open in Background Tab").clicked()
                                {
                                    action = Some(SidebarAction::OpenInBackgroundTab(path.clone()));
                                    ui.close();
                                }
                                ui.separator();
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
                                    if ui.button("Reveal in File Explorer").clicked() {
                                        action = Some(SidebarAction::Reveal(path.clone()));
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
                                    action = Some(SidebarAction::MoveRepo(path.clone(), MoveStep::Up));
                                    ui.close();
                                }
                                if ui.button("Move down").clicked() {
                                    action = Some(SidebarAction::MoveRepo(path.clone(), MoveStep::Down));
                                    ui.close();
                                }
                                if ui.button("Move to top").clicked() {
                                    action = Some(SidebarAction::MoveRepo(path.clone(), MoveStep::Top));
                                    ui.close();
                                }
                                if ui.button("Move to bottom").clicked() {
                                    action = Some(SidebarAction::MoveRepo(path.clone(), MoveStep::Bottom));
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button("Copy path").clicked() {
                                    action = Some(SidebarAction::CopyPath(path.clone()));
                                    ui.close();
                                }
                                if ui.button("Reveal in File Explorer").clicked() {
                                    action = Some(SidebarAction::Reveal(path.clone()));
                                    ui.close();
                                }
                                if ui.button("Remove from list").clicked() {
                                    action = Some(SidebarAction::RemoveRepo(path.clone()));
                                    ui.close();
                                }
                            });
                            response.on_hover_text(path.display().to_string());
                            rect
                        }
                    };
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
                            Radius::MD,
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
                    RepoDragItem::Repos(paths) => format!("{} repositories", paths.len()),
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
                                ui.label(RichText::new(label).font(semibold(TextSize::SM)).color(p.text));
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
                SidebarAction::OpenInBackgroundTab(path) => {
                    self.open_in_background_tab(path);
                }
                SidebarAction::SwitchBranch(path) => {
                    if self.config.selected.as_ref() != Some(&path) {
                        let ctx = ui.ctx().clone();
                        self.select(&ctx, path.clone());
                    }
                    if self.config.selected.as_ref() == Some(&path) {
                        self.open_switcher();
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
                    self.move_repos_to_group(&[path], gid);
                }
                SidebarAction::MoveReposToGroup(paths, gid) => {
                    self.move_repos_to_group(&paths, gid);
                }
                SidebarAction::NewGroupForRepo(path) => {
                    self.dialog = Some(Dialog::NewRepoGroup {
                        parent_id: None,
                        name: String::new(),
                        repos_to_assign: vec![path],
                    });
                }
                SidebarAction::NewGroupForRepos(paths) => {
                    self.dialog = Some(Dialog::NewRepoGroup {
                        parent_id: None,
                        name: String::new(),
                        repos_to_assign: paths,
                    });
                }
                SidebarAction::MoveRepo(path, step) => {
                    self.move_level_item(LevelItemKey::Repo(&path), step);
                }
                SidebarAction::MoveRepos(paths, step) => {
                    self.move_repos_step(&paths, step);
                }
                SidebarAction::SetReposFavorite(paths, favorite) => {
                    let mut changed = false;
                    for path in paths {
                        if let Some(entry) = self.config.repos.iter_mut().find(|r| r.path == path)
                            && entry.favorite != favorite
                        {
                            entry.favorite = favorite;
                            changed = true;
                        }
                    }
                    if changed {
                        self.save_config();
                    }
                }
                SidebarAction::ClearRepoSelection => {
                    self.repo_selected.clear();
                    self.repo_anchor = None;
                }
                SidebarAction::CopyPath(path) => ui.ctx().copy_text(path.display().to_string()),
                SidebarAction::Reveal(path) => self.jobs.reveal_in_explorer(path),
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
                SidebarAction::RemoveRepos(paths) => {
                    let ctx = ui.ctx().clone();
                    self.remove_repos(&ctx, &paths);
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
                        repos_to_assign: Vec::new(),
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
                SidebarAction::MoveGroup(id, step) => {
                    self.move_level_item(LevelItemKey::Group(&id), step);
                }
                SidebarAction::DeleteGroup(id) => {
                    let group_stats = self.group_stats();
                    let repo_count = group_stats.get(&id).map_or(0, |s| s.repos);
                    let subgroup_count = self
                        .config
                        .repo_groups
                        .iter()
                        .filter(|g| g.id != id && self.config.is_group_descendant(&g.id, &id))
                        .count();
                    if repo_count == 0 && subgroup_count == 0 {
                        self.config.delete_group(&id);
                        self.save_config();
                    } else {
                        let name = self
                            .config
                            .repo_groups
                            .iter()
                            .find(|g| g.id == id)
                            .map(|g| g.name.clone())
                            .unwrap_or_default();
                        self.dialog = Some(Dialog::DeleteRepoGroup {
                            id,
                            name,
                            repo_count,
                            subgroup_count,
                            action: crate::ui::dialogs::DeleteGroupAction::Ungroup,
                            target_group_id: None,
                        });
                    }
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
        has_next_child: bool,
        worktree_count: usize,
        worktrees_collapsed: bool,
        selected: bool,
        multi_selected: bool,
        hover: bool,
    ) -> (Option<Rect>, Option<Rect>) {
        let p = Palette::of(ui);
        let painter = ui.painter();
        paint_indent_guides(painter, rect, depth, &p);
        let mut rect = rect;
        let indent = depth as f32 * 14.0;
        if indent > 0.0 {
            rect.min.x += indent;
        }
        if child {
            // Tree connector to the parent repository above.
            let line = Stroke::new(1.0, p.text_dim.gamma_multiply(0.32));
            let x = rect.left() + 10.0;
            let bottom_y = if has_next_child { rect.bottom() } else { rect.center().y };
            painter.line_segment([pos2(x, rect.top()), pos2(x, bottom_y)], line);
            painter.line_segment([pos2(x, rect.center().y), pos2(x + 9.0, rect.center().y)], line);
            rect.min.x += 20.0;
        }
        let single_line = rect.height() < 34.0;
        let card = rect.shrink2(vec2(2.0, if single_line { 1.5 } else { 2.0 }));
        if selected {
            painter.rect_filled(card, Radius::MD, p.selected);
            painter.rect_stroke(
                card,
                Radius::MD,
                Stroke::new(
                    1.0,
                    p.accent.gamma_multiply(if multi_selected { 0.65 } else { 0.40 }),
                ),
                StrokeKind::Inside,
            );
            let inset = (card.height() * 0.20).clamp(4.0, 8.0);
            let bar = Rect::from_min_size(
                card.min + vec2(0.0, inset),
                vec2(3.0, (card.height() - inset * 2.0).max(4.0)),
            );
            painter.rect_filled(bar, 2.0, p.accent);
        } else if multi_selected {
            painter.rect_filled(card, Radius::MD, p.accent.gamma_multiply(0.14));
            painter.rect_stroke(
                card,
                Radius::MD,
                Stroke::new(1.0, p.accent.gamma_multiply(0.55)),
                StrokeKind::Inside,
            );
        } else if hover {
            painter.rect_filled(card, Radius::MD, p.hover.gamma_multiply(0.80));
            if !child {
                painter.rect_stroke(
                    card,
                    Radius::MD,
                    Stroke::new(1.0, p.border.gamma_multiply(0.65)),
                    StrokeKind::Inside,
                );
            }
        } else if !child {
            painter.rect_filled(card, Radius::MD, p.raised.gamma_multiply(0.55));
            painter.rect_stroke(
                card,
                Radius::MD,
                Stroke::new(1.0, p.border.gamma_multiply(0.45)),
                StrokeKind::Inside,
            );
        }
        let Some(state) = self.repos.get(path) else {
            return (None, None);
        };

        let dot_color = if state.error.is_some() {
            p.deleted
        } else if state.operation.is_some() {
            p.conflict
        } else if state.status.as_ref().is_some_and(|s| s.change_count() > 0) {
            p.modified
        } else if state.status.as_ref().is_some_and(|s| s.ahead > 0) {
            p.added
        } else if selected {
            p.accent
        } else {
            p.text_dim.gamma_multiply(0.35)
        };

        if single_line {
            let cy = card.center().y;
            let mut right = card.right() - 8.0;

            if let Some(status) = &state.status {
                if status.ahead > 0 || status.behind > 0 {
                    let sync_color = if status.ahead > 0 { p.added } else { p.accent };
                    right -= widgets::sync_badge(
                        painter,
                        right,
                        cy,
                        status.ahead as usize,
                        status.behind as usize,
                        sync_color.gamma_multiply(0.18),
                        sync_color,
                    ) + 4.0;
                } else if status.upstream.is_none() && !status.detached && !status.head.is_empty() {
                    let width = 20.0;
                    let pill_rect = Rect::from_min_size(
                        pos2(right - width, cy - 8.0),
                        vec2(width, 16.0),
                    );
                    painter.rect_filled(pill_rect, 8.0, p.added.gamma_multiply(0.18));
                    let icon_rect = Rect::from_center_size(pill_rect.center(), vec2(11.0, 11.0));
                    widgets::paint_icon(painter, icon_rect, Icon::Publish, p.added);
                    right -= width + 4.0;
                }
                let count = status.change_count();
                if count > 0 {
                    right -= widgets::badge(
                        painter,
                        right,
                        cy,
                        &count.to_string(),
                        p.modified.gamma_multiply(0.18),
                        p.modified,
                    ) + 4.0;
                }
            }
            if state.busy() {
                let spot = Rect::from_center_size(pos2(right - 6.0, cy), vec2(11.0, 11.0));
                egui::Spinner::new().paint_at(ui, spot);
                right -= 16.0;
            }
            let mut wt_pill_rect = None;
            if !child && worktree_count > 0 {
                let text = worktree_count.to_string();
                let galley = painter.layout_no_wrap(text, semibold(TextSize::XS), p.accent);
                let pill_w = 13.0 + galley.size().x + 8.0;
                let pill_h = 16.0;
                let pill_rect = Rect::from_min_size(
                    pos2(right - pill_w, cy - pill_h / 2.0),
                    vec2(pill_w, pill_h),
                );
                painter.rect_filled(pill_rect, 8.0, p.accent.gamma_multiply(0.14));
                let chevron = if worktrees_collapsed {
                    Icon::ChevronRight
                } else {
                    Icon::ChevronDown
                };
                let icon_rect = Rect::from_center_size(
                    pos2(pill_rect.left() + 8.0, pill_rect.center().y),
                    vec2(9.0, 9.0),
                );
                widgets::paint_icon(painter, icon_rect, chevron, p.accent);
                painter.galley(
                    pos2(pill_rect.left() + 14.0, pill_rect.center().y - galley.size().y / 2.0),
                    galley,
                    p.accent,
                );
                right -= pill_w + 4.0;
                wt_pill_rect = Some(pill_rect);
            }

            let icon_x = card.left() + 12.0;
            if favorite {
                widgets::paint_star(painter, pos2(icon_x, cy), 4.5, p.modified, true);
            } else {
                painter.circle_filled(pos2(icon_x, cy), 2.8, dot_color);
            }
            let left = card.left() + 22.0;
            let avail = (right - left).max(0.0);
            let name_galley = painter.layout_no_wrap(name.to_owned(), semibold(TextSize::SM), p.text);
            let name_w = name_galley.size().x.min(avail * 0.62);
            widgets::text_line(
                painter,
                pos2(left, cy),
                name_w.max(0.0),
                &[(name, semibold(TextSize::SM), p.text)],
            );

            let (line, color) = if let Some(operation) = state.operation {
                (format!("{operation}"), p.conflict)
            } else if state.error.is_some() {
                ("unavailable".to_owned(), p.deleted)
            } else if let Some(status) = &state.status {
                let detached = if status.detached { "detached: " } else { "" };
                (format!("{detached}{}", status.branch), p.text_dim)
            } else {
                ("…".to_owned(), p.text_dim)
            };
            let branch_x = left + name_w + 6.0;
            let branch_avail = (right - branch_x).max(0.0);
            let mut branch_rect = None;
            if branch_avail > 18.0 {
                widgets::text_line(
                    painter,
                    pos2(branch_x, cy),
                    branch_avail,
                    &[(&line, FontId::proportional(TextSize::XS), color)],
                );
                let switchable = state.operation.is_none()
                    && state.error.is_none()
                    && state.status.as_ref().is_some_and(|s| !s.detached);
                branch_rect = switchable.then(|| {
                    let text_w = painter
                        .layout_no_wrap(line, FontId::proportional(TextSize::XS), color)
                        .size()
                        .x;
                    Rect::from_min_size(
                        pos2(branch_x - 2.0, cy - 8.0),
                        vec2((text_w + 4.0).min(branch_avail + 2.0), 16.0),
                    )
                });
            }
            return (wt_pill_rect, branch_rect);
        }

        let top = card.top() + (card.height() * 0.31).clamp(11.0, 15.0);
        let bottom = card.bottom() - (card.height() * 0.27).clamp(10.0, 14.0);
        let mut right = card.right() - 8.0;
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
            if status.ahead > 0 || status.behind > 0 {
                let sync_color = if status.ahead > 0 { p.added } else { p.accent };
                right_bottom -= widgets::sync_badge(
                    painter,
                    right_bottom,
                    bottom,
                    status.ahead as usize,
                    status.behind as usize,
                    sync_color.gamma_multiply(0.18),
                    sync_color,
                ) + 6.0;
            } else if status.upstream.is_none() && !status.detached && !status.head.is_empty() {
                let width = 20.0;
                let pill_rect = Rect::from_min_size(
                    pos2(right_bottom - width, bottom - 8.0),
                    vec2(width, 16.0),
                );
                painter.rect_filled(pill_rect, 8.0, p.added.gamma_multiply(0.18));
                let icon_rect = Rect::from_center_size(pill_rect.center(), vec2(11.0, 11.0));
                widgets::paint_icon(painter, icon_rect, Icon::Publish, p.added);
                right_bottom -= width + 6.0;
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
            let galley = painter.layout_no_wrap(text, semibold(TextSize::XS), p.accent);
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

        let icon_x = card.left() + 13.0;
        if favorite {
            widgets::paint_star(painter, pos2(icon_x, top), 4.8, p.modified, true);
        } else {
            painter.circle_filled(pos2(icon_x, top), 3.0, dot_color);
        }
        let left = card.left() + 23.0;
        let name_color = if child && !selected {
            p.text.gamma_multiply(0.92)
        } else {
            p.text
        };
        widgets::text_line(
            painter,
            pos2(left, top),
            (right - left).max(0.0),
            &[(name, semibold(TextSize::MD), name_color)],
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
        widgets::paint_icon(
            painter,
            Rect::from_center_size(pos2(icon_x, bottom), vec2(10.5, 10.5)),
            Icon::Branch,
            color.gamma_multiply(0.8),
        );
        widgets::text_line(
            painter,
            pos2(left, bottom),
            (right_bottom - left).max(0.0),
            &[(&line, FontId::proportional(TextSize::XS), color)],
        );
        // Clickable only while there is a branch to switch from.
        let switchable = state.operation.is_none()
            && state.error.is_none()
            && state.status.as_ref().is_some_and(|s| !s.detached);
        let branch_rect = switchable.then(|| {
            let text_w = painter
                .layout_no_wrap(line, FontId::proportional(TextSize::XS), color)
                .size()
                .x;
            Rect::from_min_size(
                pos2(icon_x - 6.0, bottom - 8.5),
                vec2((left - icon_x + 6.0 + text_w + 4.0).min((right_bottom - icon_x + 6.0).max(0.0)), 17.0),
            )
        });
        (wt_pill_rect, branch_rect)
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
            github_host: "github.com".into(),
            github_owner: String::new(),
            github_filter: String::new(),
            github_loading: false,
            github_repos: None,
        });
    }
}

fn paint_indent_guides(painter: &egui::Painter, rect: Rect, depth: usize, p: &Palette) {
    if depth == 0 {
        return;
    }
    let guide = Stroke::new(1.0, p.text_dim.gamma_multiply(0.20));
    for d in 0..depth {
        let x = rect.left() + d as f32 * 14.0 + 10.0;
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], guide);
    }
}

fn paint_favorites_header(ui: &egui::Ui, rect: Rect, count: usize, collapsed: bool, hover: bool) {
    let p = Palette::of(ui);
    let painter = ui.painter();
    let card = rect.shrink2(vec2(2.0, 1.5));
    if hover {
        painter.rect_filled(card, Radius::MD, p.hover.gamma_multiply(0.75));
    }
    let y = card.center().y;
    let chevron = if collapsed { Icon::ChevronRight } else { Icon::ChevronDown };
    widgets::paint_icon(
        painter,
        Rect::from_center_size(pos2(rect.left() + 10.0, y), vec2(11.0, 11.0)),
        chevron,
        p.text_dim,
    );
    widgets::paint_star(painter, pos2(rect.left() + 24.0, y), 4.8, p.modified, true);
    let mut right = card.right() - 8.0;
    if count > 0 {
        right -= widgets::badge(
            painter,
            right,
            y,
            &count.to_string(),
            p.control.gamma_multiply(0.8),
            p.text_dim,
        ) + 6.0;
    }
    widgets::text_line(
        painter,
        pos2(rect.left() + 35.0, y),
        (right - (rect.left() + 35.0)).max(0.0),
        &[("FAVORITES", semibold(TextSize::XS), p.text_dim)],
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
    dirty_count: usize,
    ahead_commits: usize,
    hover: bool,
) {
    let p = Palette::of(ui);
    let painter = ui.painter();
    paint_indent_guides(painter, rect, depth, &p);
    let mut rect = rect;
    rect.min.x += depth as f32 * 14.0;
    let card = rect.shrink2(vec2(2.0, 1.5));
    if hover {
        painter.rect_filled(card, Radius::MD, p.hover.gamma_multiply(0.75));
    }
    let y = card.center().y;
    let chevron = if collapsed { Icon::ChevronRight } else { Icon::ChevronDown };
    widgets::paint_icon(
        painter,
        Rect::from_center_size(pos2(rect.left() + 10.0, y), vec2(11.0, 11.0)),
        chevron,
        p.text_dim,
    );
    let folder_color = if collapsed {
        p.text_dim
    } else {
        p.accent.gamma_multiply(0.85)
    };
    widgets::paint_icon(
        painter,
        Rect::from_center_size(pos2(rect.left() + 24.0, y), vec2(13.0, 13.0)),
        Icon::Folder,
        folder_color,
    );
    let mut right = card.right() - 8.0;
    if dirty_count > 0 {
        right -= widgets::badge(
            painter,
            right,
            y,
            &format!("{dirty_count}/{repo_count}"),
            p.modified.gamma_multiply(0.15),
            p.modified,
        ) + 6.0;
    } else if repo_count > 0 {
        right -= widgets::badge(
            painter,
            right,
            y,
            &repo_count.to_string(),
            p.control.gamma_multiply(0.8),
            p.text_dim,
        ) + 6.0;
    }
    if ahead_commits > 0 {
        right -= widgets::sync_badge(
            painter,
            right,
            y,
            ahead_commits,
            0,
            p.added.gamma_multiply(0.18),
            p.added,
        ) + 6.0;
    }
    widgets::text_line(
        painter,
        pos2(rect.left() + 36.0, y),
        (right - (rect.left() + 36.0)).max(0.0),
        &[(name, semibold(TextSize::SM), p.text)],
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

    #[test]
    fn groups_and_repos_can_be_reordered_together_in_manual_mode() {
        let mut cfg = crate::config::Config {
            repo_sort: RepoSort::Manual,
            ..Default::default()
        };
        let gid = cfg.create_group("AI".into(), None);
        cfg.repos.push(entry(r"C:\r\alpha", false, None, 1));
        cfg.repos.push(entry(r"C:\r\beta", false, None, 2));
        let repos = HashMap::new();

        let labels = |c: &crate::config::Config| -> Vec<String> {
            build_rows(c, &repos, "", false)
                .into_iter()
                .map(|r| match r {
                    ListRow::Group { name, .. } => format!("G:{name}"),
                    ListRow::Repo { name, .. } => format!("R:{name}"),
                    ListRow::FavoritesHeader { .. } => "FAV".into(),
                })
                .collect()
        };

        assert_eq!(labels(&cfg), vec!["G:AI", "R:alpha", "R:beta"]);

        assert!(move_level_item_in(&mut cfg, &repos, LevelItemKey::Group(&gid), MoveStep::Down));
        assert_eq!(labels(&cfg), vec!["R:alpha", "G:AI", "R:beta"]);

        assert!(move_level_item_in(&mut cfg, &repos, LevelItemKey::Group(&gid), MoveStep::Bottom));
        assert_eq!(labels(&cfg), vec!["R:alpha", "R:beta", "G:AI"]);

        assert!(move_level_item_in(&mut cfg, &repos, LevelItemKey::Group(&gid), MoveStep::Up));
        assert_eq!(labels(&cfg), vec!["R:alpha", "G:AI", "R:beta"]);

        assert!(move_level_item_in(&mut cfg, &repos, LevelItemKey::Group(&gid), MoveStep::Top));
        assert_eq!(labels(&cfg), vec!["G:AI", "R:alpha", "R:beta"]);

        assert!(move_level_item_relative_in(
            &mut cfg,
            LevelItemKey::Repo(Path::new(r"C:\r\beta")),
            LevelItemKey::Group(&gid),
            false,
        ));
        assert_eq!(labels(&cfg), vec!["R:beta", "G:AI", "R:alpha"]);

        assert!(move_level_item_relative_in(
            &mut cfg,
            LevelItemKey::Group(&gid),
            LevelItemKey::Repo(Path::new(r"C:\r\alpha")),
            true,
        ));
        assert_eq!(labels(&cfg), vec!["R:beta", "R:alpha", "G:AI"]);
    }

    #[test]
    fn bulk_reorder_selected_preserves_relative_order() {
        let mut items = vec![0, 1, 2, 3, 4];
        let is_sel = |x: &i32| *x == 2 || *x == 4;

        assert!(reorder_selected(&mut items, MoveStep::Up, is_sel));
        assert_eq!(items, vec![0, 2, 1, 4, 3]);

        assert!(reorder_selected(&mut items, MoveStep::Top, is_sel));
        assert_eq!(items, vec![2, 4, 0, 1, 3]);

        assert!(reorder_selected(&mut items, MoveStep::Down, is_sel));
        assert_eq!(items, vec![0, 2, 4, 1, 3]);

        assert!(reorder_selected(&mut items, MoveStep::Bottom, is_sel));
        assert_eq!(items, vec![0, 1, 3, 2, 4]);
    }

    #[test]
    fn group_stats_tracks_dirty_and_ahead_commits() {
        let mut cfg = crate::config::Config::default();
        let gid = cfg.create_group("AI".into(), None);
        cfg.repos.push(entry(r"C:\r\clean", false, Some(&gid), 0));
        cfg.repos.push(entry(r"C:\r\ahead_only", false, Some(&gid), 1));
        cfg.repos.push(entry(r"C:\r\both", false, Some(&gid), 2));

        let mut repos = HashMap::new();
        repos.insert(PathBuf::from(r"C:\r\clean"), state_with_branch("main", 0));
        repos.insert(PathBuf::from(r"C:\r\ahead_only"), state_with_branch("main", 3));
        let mut both = state_with_branch("main", 11);
        both.status.as_mut().unwrap().unstaged.push(crate::model::FileChange {
            path: "a.rs".into(),
            old_path: None,
            kind: crate::model::ChangeKind::Modified,
        });
        repos.insert(PathBuf::from(r"C:\r\both"), both);

        let stats = group_stats_in(&cfg, &repos);
        let s = stats.get(&gid).copied().unwrap();
        assert_eq!(s.repos, 3);
        assert_eq!(s.dirty, 1);
        assert_eq!(s.ahead_commits, 14);
        assert_eq!(s.work, 2);
    }

    #[test]
    fn only_changes_includes_repos_with_commits_to_pull() {
        let mut cfg = crate::config::Config::default();
        cfg.repos.push(entry(r"C:\r\clean", false, None, 0));
        cfg.repos.push(entry(r"C:\r\behind", false, None, 1));
        cfg.repos.push(entry(r"C:\r\ahead", false, None, 2));

        let mut repos = HashMap::new();
        repos.insert(PathBuf::from(r"C:\r\clean"), state_with_branch("main", 0));
        let mut behind = state_with_branch("main", 0);
        behind.status.as_mut().unwrap().behind = 2;
        repos.insert(PathBuf::from(r"C:\r\behind"), behind);
        repos.insert(PathBuf::from(r"C:\r\ahead"), state_with_branch("main", 1));

        let visible: Vec<String> = build_rows(&cfg, &repos, "", true)
            .into_iter()
            .filter_map(|r| match r {
                ListRow::Repo { name, .. } => Some(name),
                _ => None,
            })
            .collect();
        assert_eq!(visible, vec!["ahead", "behind"]);
    }
}
