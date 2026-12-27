//! The GUI's own state, kept across restarts in `$XDG_STATE_HOME/agentdeck/gui.json`, beside
//! `window.json` (spec §11): GUI-only, never the daemon's. It holds which Repository groups
//! are collapsed, per view (the Pull requests view, and each Workspace's Pull requests), whether
//! Show finished is on, the side each Workspace last showed, how far its Canvas is panned and
//! zoomed, the Suggestions dismissed for each Workspace (told Not now, or unlinked in the GUI),
//! and whether the offer to let Codex post without asking was.
//!
//! Every field is optional in the file, and a field the GUI doesn't know is skipped, so a later
//! version adds its own without breaking an older file, and an older GUI reads a newer file. A
//! missing or broken file reads as the defaults.
//!
//! The state is a GPUI [`Global`] that `main` sets with [`init`]; a view reads it with
//! [`read`] and changes it with [`update`], which writes the file at once. Without [`init`]
//! (a view test that doesn't ask for it) the state lives in memory only.
//!
//! What it keeps by Workspace id goes with the Workspace: [`forget_workspace`] once the GUI
//! deletes one, [`keep_workspaces`] once a read lists them all. Repository ids stay, since a
//! Repository comes back with the same GitHub id once linked again.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use agentdeck_core::{RepositoryId, WorkspaceId};
use gpui::{App, Global};
use serde::{Deserialize, Serialize};

use crate::canvas::Camera;

/// The file's name in the GUI's state dir.
pub const FILE: &str = "gui.json";

/// What the GUI remembers of itself.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GuiState {
    /// The Repository groups collapsed, per view.
    pub collapsed: Collapsed,
    /// Show finished: whether PR lists show Finished pull requests too. One preference for
    /// every view; off by default.
    pub show_finished: bool,
    /// The side each Workspace showed last; a Workspace not named here opens on its Panes.
    pub last_side: BTreeMap<WorkspaceId, Side>,
    /// Where each Workspace's Canvas is looked at from; one not named here was never looked at.
    pub canvas: BTreeMap<WorkspaceId, Camera>,
    /// The Repositories each Workspace's Suggestions leave out, by GitHub's id: told Not now,
    /// or unlinked in the GUI. Forgotten only with the Workspace; the picker's Suggested
    /// section ignores them.
    pub dismissed: BTreeMap<WorkspaceId, BTreeSet<RepositoryId>>,
    /// Whether the Canvas's offer to let Codex post without asking was told Not now: for good,
    /// in every Workspace.
    pub codex_offer_dismissed: bool,
}

/// A Workspace's sides, switched in its top bar (spec §11).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// Its Canvas: its agents as cards (spec §15).
    Canvas,
    /// Its Panes: tabs of split terminals.
    #[default]
    Panes,
    /// A Workspace's Pull requests: those of the Repositories it links.
    PullRequests,
}

impl Side {
    /// The side `side`'s shortcut shows from this one: `side`, or the Panes when it is showing
    /// already.
    pub fn toggled(self, side: Side) -> Side {
        match self == side {
            true => Side::Panes,
            false => side,
        }
    }
}

impl GuiState {
    /// The side `workspace` opens on: the one it showed last, else its Panes.
    pub fn side(&self, workspace: WorkspaceId) -> Side {
        self.last_side.get(&workspace).copied().unwrap_or_default()
    }

    /// Remembers `side` as the one `workspace` showed last. Panes, the default, isn't written.
    pub fn set_side(&mut self, workspace: WorkspaceId, side: Side) {
        match side {
            Side::Panes => self.last_side.remove(&workspace),
            Side::Canvas | Side::PullRequests => self.last_side.insert(workspace, side),
        };
    }

    /// Where `workspace`'s Canvas is looked at from; `None` for one never looked at.
    pub fn camera(&self, workspace: WorkspaceId) -> Option<Camera> {
        self.canvas.get(&workspace).copied().map(Camera::held)
    }

    /// Remembers `camera` as where `workspace`'s Canvas is looked at from.
    pub fn set_camera(&mut self, workspace: WorkspaceId, camera: Option<Camera>) {
        match camera {
            Some(camera) => self.canvas.insert(workspace, camera),
            None => self.canvas.remove(&workspace),
        };
    }

    /// Leaves `repository` out of `workspace`'s Suggestions from now on.
    pub fn dismiss(&mut self, workspace: WorkspaceId, repository: RepositoryId) {
        self.dismissed
            .entry(workspace)
            .or_default()
            .insert(repository);
    }

    /// Whether `workspace`'s Suggestions leave `repository` out.
    pub fn is_dismissed(&self, workspace: WorkspaceId, repository: RepositoryId) -> bool {
        (self.dismissed.get(&workspace)).is_some_and(|ids| ids.contains(&repository))
    }

    /// The Workspaces it remembers anything of.
    pub fn workspaces(&self) -> BTreeSet<WorkspaceId> {
        let sides = self.last_side.keys();
        let collapsed = self.collapsed.workspaces.keys();
        let dismissed = self.dismissed.keys();
        let canvases = self.canvas.keys();
        (sides.chain(collapsed).chain(dismissed).chain(canvases))
            .copied()
            .collect()
    }

    /// Forgets all it remembers of `workspace`: its side, its Canvas's pan and zoom, its
    /// collapsed groups and its dismissed Suggestions.
    pub fn forget_workspace(&mut self, workspace: WorkspaceId) {
        self.last_side.remove(&workspace);
        self.canvas.remove(&workspace);
        self.collapsed.workspaces.remove(&workspace);
        self.dismissed.remove(&workspace);
    }
}

/// The Repository groups collapsed in each view that groups PRs by Repository. A group is
/// open unless named here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Collapsed {
    /// On the Pull requests view.
    pub pull_requests: BTreeSet<RepositoryId>,
    /// On each Workspace's Pull requests.
    pub workspaces: BTreeMap<WorkspaceId, BTreeSet<RepositoryId>>,
}

impl Collapsed {
    /// Collapses `repository`'s group on the Pull requests view, or opens it.
    pub fn set_pull_requests(&mut self, repository: RepositoryId, collapsed: bool) {
        set(&mut self.pull_requests, repository, collapsed);
    }

    /// The groups collapsed on `workspace`'s Pull requests.
    pub fn workspace(&self, workspace: WorkspaceId) -> BTreeSet<RepositoryId> {
        self.workspaces.get(&workspace).cloned().unwrap_or_default()
    }

    /// Collapses `repository`'s group on `workspace`'s Pull requests, or opens it.
    pub fn set_workspace(
        &mut self,
        workspace: WorkspaceId,
        repository: RepositoryId,
        collapsed: bool,
    ) {
        let groups = self.workspaces.entry(workspace).or_default();
        set(groups, repository, collapsed);
        if groups.is_empty() {
            self.workspaces.remove(&workspace);
        }
    }
}

/// Puts `repository` in `collapsed`, or takes it out.
fn set(collapsed: &mut BTreeSet<RepositoryId>, repository: RepositoryId, on: bool) {
    if on {
        collapsed.insert(repository);
    } else {
        collapsed.remove(&repository);
    }
}

/// The state in `text`; the defaults for anything it doesn't hold, or when it isn't JSON.
pub fn parse(text: &str) -> GuiState {
    serde_json::from_str(text).unwrap_or_else(|err| {
        tracing::warn!("{FILE} isn't the GUI's state, so it starts afresh: {err}");
        GuiState::default()
    })
}

/// Reads `path`; a missing or unreadable file is the defaults.
pub fn load(path: &Path) -> GuiState {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text),
        Err(_) => GuiState::default(),
    }
}

/// Writes `state` to `path` through a temp file, so a crash mid-write leaves the old file.
pub fn save(path: &Path, state: &GuiState) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(state).map_err(std::io::Error::other)?;
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, text)?;
    std::fs::rename(&temp, path)
}

/// The state, and where it is saved.
struct Store {
    /// `None`: memory only.
    path: Option<PathBuf>,
    state: GuiState,
}

impl Global for Store {}

/// Reads the state from `path` and saves every change there from now on; with no `path`, it
/// is kept in memory only.
pub fn init(path: Option<PathBuf>, cx: &mut App) {
    let state = path.as_deref().map(load).unwrap_or_default();
    cx.set_global(Store { path, state });
}

/// What `f` makes of the state.
pub fn read<R>(cx: &App, f: impl FnOnce(&GuiState) -> R) -> R {
    match cx.try_global::<Store>() {
        Some(store) => f(&store.state),
        None => f(&GuiState::default()),
    }
}

/// Changes the state with `f`, then saves it. A failed write is logged, not shown: the next
/// start just reads the defaults for what it lost.
pub fn update(cx: &mut App, f: impl FnOnce(&mut GuiState)) {
    if !cx.has_global::<Store>() {
        init(None, cx);
    }
    let store = cx.global_mut::<Store>();
    f(&mut store.state);
    if let Some(path) = &store.path
        && let Err(err) = save(path, &store.state)
    {
        tracing::warn!("saving the GUI's state to {}: {err}", path.display());
    }
}

/// Forgets `workspace`, once it is deleted.
pub fn forget_workspace(cx: &mut App, workspace: WorkspaceId) {
    forget_workspaces(cx, BTreeSet::from([workspace]));
}

/// Forgets every Workspace `listed` doesn't hold: those deleted since. `listed` must be a
/// successful read of every Workspace, archived ones included. The file is written only when
/// a Workspace was forgotten.
pub fn keep_workspaces(cx: &mut App, listed: &BTreeSet<WorkspaceId>) {
    let gone = read(cx, |state| &state.workspaces() - listed);
    forget_workspaces(cx, gone);
}

/// Forgets each of `gone`, writing the file once; not at all when it remembers none of them.
fn forget_workspaces(cx: &mut App, gone: BTreeSet<WorkspaceId>) {
    if read(cx, |state| state.workspaces().is_disjoint(&gone)) {
        return;
    }
    update(cx, |state| {
        for workspace in gone {
            state.forget_workspace(workspace);
        }
    });
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    fn collapsed(ids: &[u64]) -> GuiState {
        GuiState {
            collapsed: Collapsed {
                pull_requests: ids.iter().copied().map(RepositoryId::from).collect(),
                ..Collapsed::default()
            },
            ..GuiState::default()
        }
    }

    mod parse {
        use super::*;

        #[test]
        fn should_read_the_collapsed_groups_by_repository_id() {
            let state = parse(r#"{"collapsed":{"pull_requests":[1296269,42]}}"#);

            assert_eq!(state, collapsed(&[42, 1296269]));
        }

        #[test]
        fn should_read_show_finished() {
            let state = parse(r#"{"show_finished":true}"#);

            assert!(state.show_finished);
        }

        #[test]
        fn should_read_the_codex_offer_told_not_now() {
            let state = parse(r#"{"codex_offer_dismissed":true}"#);

            assert!(state.codex_offer_dismissed);
        }

        #[test]
        fn should_default_what_the_file_leaves_out() {
            assert_eq!(parse("{}"), GuiState::default());
            assert_eq!(parse(r#"{"collapsed":{}}"#), GuiState::default());
        }

        #[test]
        fn should_skip_what_a_later_version_adds() {
            let state = parse(r#"{"later":[],"collapsed":{"pull_requests":[7],"ws":{}}}"#);

            assert_eq!(state, collapsed(&[7]));
        }

        #[test]
        fn should_read_each_workspaces_collapsed_groups() {
            let ws = "00000000-0000-7000-8000-000000000001";
            let state = parse(&format!(
                r#"{{"collapsed":{{"workspaces":{{"{ws}":[7,9]}}}}}}"#
            ));

            let id: WorkspaceId = ws.parse().unwrap();
            assert_eq!(
                state.collapsed.workspace(id),
                BTreeSet::from([RepositoryId::from(7), RepositoryId::from(9)])
            );
            assert!(state.collapsed.pull_requests.is_empty());
        }

        #[test]
        fn should_read_each_workspaces_last_side() {
            let ws = "00000000-0000-7000-8000-000000000001";
            let state = parse(&format!(r#"{{"last_side":{{"{ws}":"pull_requests"}}}}"#));

            assert_eq!(state.side(ws.parse().unwrap()), Side::PullRequests);
        }

        #[test]
        fn should_start_afresh_from_a_broken_file() {
            assert_eq!(parse("{not json"), GuiState::default());
            assert_eq!(
                parse(r#"{"collapsed":{"pull_requests":"x"}}"#),
                GuiState::default()
            );
        }
    }

    mod side {
        use super::*;

        #[test]
        fn should_open_a_workspace_not_seen_before_on_its_panes() {
            assert_eq!(GuiState::default().side(ws(1)), Side::Panes);
        }

        #[test]
        fn should_remember_each_workspaces_side_apart() {
            let mut state = GuiState::default();

            state.set_side(ws(1), Side::PullRequests);

            assert_eq!(state.side(ws(1)), Side::PullRequests);
            assert_eq!(state.side(ws(2)), Side::Panes);
            state.set_side(ws(1), Side::Panes);
            assert_eq!(state, GuiState::default());
        }

        #[test]
        fn should_show_a_side_by_its_shortcut_and_the_panes_again() {
            for side in [Side::Canvas, Side::PullRequests] {
                assert_eq!(Side::Panes.toggled(side), side);
                assert_eq!(side.toggled(side), Side::Panes);
            }
            assert_eq!(Side::Canvas.toggled(Side::PullRequests), Side::PullRequests);
            assert_eq!(Side::PullRequests.toggled(Side::Canvas), Side::Canvas);
        }

        #[test]
        fn should_write_the_side_by_name() {
            let mut state = GuiState::default();
            state.set_side(ws(1), Side::PullRequests);

            let json = serde_json::to_string(&state).unwrap();

            assert!(
                json.contains(r#""00000000-0000-7000-8000-000000000001":"pull_requests""#),
                "{json}"
            );
            assert_eq!(parse(&json), state);
            state.set_side(ws(1), Side::Canvas);
            let json = serde_json::to_string(&state).unwrap();
            assert!(json.contains(r#""canvas"}"#), "{json}");
            assert_eq!(parse(&json), state);
        }
    }

    mod camera {
        use super::*;

        const LEFT: Camera = Camera {
            x: -120.5,
            y: 40.,
            zoom: 0.6,
        };

        #[test]
        fn should_remember_each_canvas_apart_until_its_workspace_goes() {
            let mut state = GuiState::default();

            state.set_camera(ws(1), Some(LEFT));

            assert_eq!(state.camera(ws(1)), Some(LEFT));
            assert_eq!(state.camera(ws(2)), None);
            let json = serde_json::to_string(&state).unwrap();
            assert_eq!(parse(&json), state);
            assert_eq!(state.workspaces(), BTreeSet::from([ws(1)]));
            state.forget_workspace(ws(1));
            assert_eq!(state, GuiState::default());
        }

        #[test]
        fn should_hold_a_zoom_no_canvas_has() {
            let mut state = GuiState::default();

            state.set_camera(ws(1), Some(Camera { zoom: 0., ..LEFT }));

            assert!(state.camera(ws(1)).unwrap().zoom > 0.);
        }
    }

    mod dismissed {
        use super::*;

        #[test]
        fn should_dismiss_a_repository_for_one_workspace_only() {
            let mut state = GuiState::default();

            state.dismiss(ws(1), RepositoryId::from(7));

            assert!(state.is_dismissed(ws(1), RepositoryId::from(7)));
            assert!(!state.is_dismissed(ws(2), RepositoryId::from(7)));
            assert!(!state.is_dismissed(ws(1), RepositoryId::from(8)));
        }

        #[test]
        fn should_write_each_workspaces_pairs_by_id() {
            let mut state = GuiState::default();
            state.dismiss(ws(1), RepositoryId::from(1296269));

            let json = serde_json::to_string(&state).unwrap();

            assert!(
                json.contains(r#""dismissed":{"00000000-0000-7000-8000-000000000001":[1296269]}"#),
                "{json}"
            );
            assert_eq!(parse(&json), state);
        }
    }

    mod collapsed {
        use super::*;

        #[test]
        fn should_keep_each_views_groups_apart() {
            let ws: WorkspaceId = "00000000-0000-7000-8000-000000000001".parse().unwrap();
            let mut collapsed = Collapsed::default();

            collapsed.set_workspace(ws, RepositoryId::from(7), true);

            assert!(collapsed.pull_requests.is_empty());
            assert_eq!(
                collapsed.workspace(ws),
                BTreeSet::from([RepositoryId::from(7)])
            );
            collapsed.set_workspace(ws, RepositoryId::from(7), false);
            assert_eq!(collapsed, Collapsed::default());
        }
    }

    /// Workspace `n`'s id.
    fn ws(n: u32) -> WorkspaceId {
        format!("00000000-0000-7000-8000-{n:012}").parse().unwrap()
    }

    /// What the GUI keeps for Workspaces `ns`: a side, a collapsed group and a dismissal
    /// each, beside a collapsed group on the Pull requests view and Show finished.
    fn remembering(ns: &[u32]) -> GuiState {
        let mut state = collapsed(&[7]);
        state.show_finished = true;
        for &n in ns {
            state.set_side(ws(n), Side::PullRequests);
            state
                .collapsed
                .set_workspace(ws(n), RepositoryId::from(7), true);
            state.dismiss(ws(n), RepositoryId::from(8));
        }
        state
    }

    mod forget_workspace {
        use super::*;

        #[test]
        fn should_forget_its_side_collapsed_groups_and_dismissals_only() {
            let mut state = remembering(&[1, 2]);

            state.forget_workspace(ws(1));

            assert_eq!(state, remembering(&[2]));
        }

        #[test]
        fn should_name_every_workspace_it_remembers_anything_of() {
            let mut state = remembering(&[]);
            state.set_side(ws(1), Side::PullRequests);
            state
                .collapsed
                .set_workspace(ws(2), RepositoryId::from(7), true);
            state.dismiss(ws(3), RepositoryId::from(8));

            assert_eq!(state.workspaces(), BTreeSet::from([ws(1), ws(2), ws(3)]));
        }
    }

    mod save {
        use super::*;

        #[test]
        fn should_be_read_back_by_load() {
            let dir = tempfile::tempdir().expect("a temp dir");
            let path = dir.path().join("agentdeck").join(FILE);

            save(&path, &collapsed(&[7, 9])).expect("save");

            assert_eq!(load(&path), collapsed(&[7, 9]));
        }

        #[test]
        fn should_load_the_defaults_without_a_file() {
            let dir = tempfile::tempdir().expect("a temp dir");

            assert_eq!(load(&dir.path().join(FILE)), GuiState::default());
        }
    }

    mod store {
        use super::*;

        #[gpui::test]
        fn should_write_each_change_for_the_next_start(cx: &mut TestAppContext) {
            let dir = tempfile::tempdir().expect("a temp dir");
            let path = dir.path().join(FILE);
            cx.update(|cx| init(Some(path.clone()), cx));

            cx.update(|cx| {
                update(cx, |state| {
                    state
                        .collapsed
                        .set_pull_requests(RepositoryId::from(7), true)
                })
            });

            assert_eq!(load(&path), collapsed(&[7]));
            cx.update(|cx| init(Some(path.clone()), cx));
            let read_back = cx.read(|cx| read(cx, Clone::clone));
            assert_eq!(read_back, collapsed(&[7]));
        }

        #[gpui::test]
        fn should_write_the_file_back_without_a_forgotten_workspace(cx: &mut TestAppContext) {
            let dir = tempfile::tempdir().expect("a temp dir");
            let path = dir.path().join(FILE);
            save(&path, &remembering(&[1, 2])).expect("save");
            cx.update(|cx| init(Some(path.clone()), cx));

            cx.update(|cx| forget_workspace(cx, ws(1)));

            assert_eq!(load(&path), remembering(&[2]));
        }

        #[gpui::test]
        fn should_write_the_file_back_with_only_the_workspaces_listed(cx: &mut TestAppContext) {
            let dir = tempfile::tempdir().expect("a temp dir");
            let path = dir.path().join(FILE);
            save(&path, &remembering(&[1, 2, 3])).expect("save");
            cx.update(|cx| init(Some(path.clone()), cx));

            cx.update(|cx| keep_workspaces(cx, &BTreeSet::from([ws(2), ws(4)])));

            assert_eq!(load(&path), remembering(&[2]));
            assert_eq!(cx.read(|cx| read(cx, Clone::clone)), remembering(&[2]));
        }

        #[gpui::test]
        fn should_not_write_when_every_workspace_is_listed(cx: &mut TestAppContext) {
            let dir = tempfile::tempdir().expect("a temp dir");
            let path = dir.path().join(FILE);
            cx.update(|cx| init(Some(path.clone()), cx));

            cx.update(|cx| keep_workspaces(cx, &BTreeSet::from([ws(1)])));

            assert!(
                !path.exists(),
                "nothing was forgotten, so nothing is written"
            );
        }

        #[gpui::test]
        fn should_keep_changes_in_memory_without_a_file(cx: &mut TestAppContext) {
            cx.update(|cx| {
                update(cx, |state| {
                    state
                        .collapsed
                        .set_pull_requests(RepositoryId::from(7), true)
                })
            });

            let state = cx.read(|cx| read(cx, Clone::clone));
            assert_eq!(state, collapsed(&[7]));
        }
    }
}
