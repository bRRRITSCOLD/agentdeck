//! The selected workspace (spec §11), Penpot "Main window" `Centre`: its [`TopBar`], then one
//! of its sides, switched in the top bar or with a shortcut: its Canvas, `secondary-shift-m`,
//! its agents as cards (spec §15, [`CanvasView`]); its Panes, a row of tabs over the selected
//! tab's split tree, a [`PaneView`] at each leaf; or its Pull requests, `secondary-shift-p`
//! (Penpot "Workspace · Pull requests"), a [`PullRequestsView`] over the Repositories it links.
//! Either shortcut shows the Panes when its side shows already. Each workspace opens
//! on the side it showed last, remembered in the GUI's own state ([`gui_state`]); a new one
//! opens on its Panes. Its Pull requests' asks, to open another Workspace's Pull requests,
//! Settings or New workspace with a Repository picked, go on to the window.
//!
//! It reads the workspace's tabs and panes when it opens and again whenever the daemon reports
//! a tab or pane `changed`. Each shown pane keeps its view, and so its
//! terminal, across reads; leaving a tab drops its panes' views, which detaches them.
//! A tab still titled "shell" reads as the agent a pane in it hosts ([`tab_label`]).
//!
//! It handles the tab and pane shortcuts in [`keymap`]'s workspace context, opens a tab with a
//! shell from its `NewTab` button or shortcut, and carries out each pane menu's
//! [`PaneRequest`], or the same request by shortcut on the focused pane. Closing a pane that is
//! still running asks first. Restart agent and Open shell start an exited agent pane again in
//! place; its view is made afresh, so it attaches the new
//! process. A workspace with no tabs when it opens gets a shell tab.
//!
//! A new pane starts where the user is ([`WorkspaceView::new_pane_folder`], spec §11): a split
//! in the current folder of the pane it splits, a new tab or agent in the focused pane's, or
//! the last pane here that had the keyboard, else in `~`: a workspace has no folder.
//!
//! While its Canvas or its Pull requests show, its panes stay attached but out of view: the tab
//! and pane shortcuts do nothing, and its panes count as unseen for alerts. A workspace with no
//! tabs gets its shell tab once its Panes first show.
//!
//! The Canvas has its detail panel beside it, down the whole height. **Focus** (spec §15) shows
//! one to three agents' panes side by side in the canvas's place, the same views the Panes side
//! has, so each pane stays attached once and takes the size of where it shows. It is a view:
//! leaving the Canvas or the workspace ends it.
//!
//! An archived workspace shows only its top bar, with no switch, over a note saying so: it
//! reads no tabs and attaches no terminals. The window opens a fresh view when that changes.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use agentdeck_client::types::{Pane, PaneRun, Tab};
use agentdeck_client::ws;
use agentdeck_core::ws::{Entity as Changed, ServerMessage};
use agentdeck_core::{AgentState, ChannelId, Layout, PaneId, SplitDirection, TabId, WorkspaceId};
use brrritscold_core_gpui::{
    ActiveTheme as _, AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent,
    AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle, Button,
    ButtonSize, ButtonVariant, DialogHandle, IconName, Separator, SeparatorOrientation, Tabs,
    TabsList, TabsListVariant, TabsTrigger,
};
use brrritscold_core_gpui_tokens::primitive::{font_size, font_weight, space};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, FocusHandle,
    Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, Task, Window, div, relative,
};

use crate::api::{Api, PaneAt, Split, WorkspacePanes};
use crate::canvas::{
    self, CanvasRequest, CanvasView, CardAction, ChannelAction, Node, agent_label, card_agent,
    toast_failure,
};
use crate::codex_rule::CodexRuleDialog;
use crate::connection::{Connection, DaemonEvent};
use crate::delete_channel::DeleteChannelDialog;
use crate::group_menu::NewWorkspaceLinking;
use crate::gui_state::{self, Side};
use crate::keymap::{
    self, ClosePane, NewTab, NextPane, NextTab, PreviousPane, PreviousTab, SelectTab, SplitDown,
    SplitRight,
};
use crate::new_agent::{agent_name, home_folder};
use crate::notice::Notice;
use crate::overview::Snapshot;
use crate::pane::{PaneRequest, PaneView, Setting};
use crate::pull_requests::{OpenWorkspace, PullRequestsView, Scope};
use crate::rename::{self, RenameDialog};
use crate::rereads::Rereads;
use crate::sync_parts::OpenSettings;
use crate::top_bar::{OnCanvas, TopBar};

/// Where the read stands.
enum Status {
    /// Reading.
    Loading,
    /// The read failed; why.
    Failed(SharedString),
    /// Showing what was read.
    Ready,
}

/// One workspace's tabs and panes.
pub struct WorkspaceView {
    workspace: WorkspaceId,
    top_bar: TopBar,
    api: Arc<dyn Api>,
    connection: Entity<Connection>,
    sender: ws::Sender,
    status: Status,
    /// The last read.
    read: WorkspacePanes,
    /// The tab shown.
    selected: Option<TabId>,
    /// The selected tab's panes, and those in Focus.
    panes: HashMap<PaneId, Entity<PaneView>>,
    /// The agents in Focus, in tab and layout order; none while the canvas itself shows.
    in_focus: Vec<PaneId>,
    /// Each shown pane's menu requests.
    requests: HashMap<PaneId, Subscription>,
    /// A pane to focus once a read shows it: the new side of a split.
    focus_next: Option<PaneId>,
    /// The pane here that last had the keyboard, for where a new pane starts.
    last_focused: Option<PaneId>,
    /// Each shown pane's focus watch, which keeps `last_focused`.
    focus_watches: HashMap<PaneId, Subscription>,
    /// Panes started again whose views the next read makes afresh, so they attach the new
    /// process.
    renew: HashSet<PaneId>,
    /// The running pane the close confirmation asks about, while it is open.
    closing: Option<PaneAt>,
    /// Opens and closes the close confirmation.
    close_dialog: DialogHandle,
    /// The panes whose close is under way; asking again meanwhile does nothing.
    closing_now: HashSet<PaneId>,
    /// Names an agent or a channel something else.
    rename: Entity<RenameDialog>,
    /// Deletes a channel, asking first.
    delete_channel: Entity<DeleteChannelDialog>,
    codex_rule: Entity<CodexRuleDialog>,
    /// The last read started.
    reading: Option<Task<()>>,
    /// Whether a read has landed yet.
    read_once: bool,
    /// Whether its Panes have shown a read yet: the first time, an empty workspace gets a
    /// shell tab.
    panes_seen: bool,
    rereads: Rereads,
    /// Holds the keyboard while the tab shown has no pane to, and while its Pull requests
    /// show.
    focus: FocusHandle,
    /// The side shown.
    side: Side,
    /// Its Canvas.
    canvas: Entity<CanvasView>,
    /// Its Pull requests.
    pull_requests: Entity<PullRequestsView>,
    _events: Subscription,
    /// Carries out what a card or a hub asks for.
    _canvas: [Subscription; 2],
    /// Passes its Pull requests' asks on to the window.
    _pull_requests: [Subscription; 3],
}

impl EventEmitter<OpenWorkspace> for WorkspaceView {}
impl EventEmitter<OpenSettings> for WorkspaceView {}
impl EventEmitter<NewWorkspaceLinking> for WorkspaceView {}

impl WorkspaceView {
    /// `workspace`, headed by `top_bar`, read through `api` and attached over `connection`'s
    /// socket through `sender`. It starts reading at once.
    pub fn new(
        workspace: WorkspaceId,
        top_bar: TopBar,
        api: Arc<dyn Api>,
        connection: Entity<Connection>,
        sender: ws::Sender,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let events = cx.subscribe_in(&connection, window, |this, _, event, window, cx| {
            if this.top_bar.is_archived() {
                return;
            }
            if let DaemonEvent::Message(
                ServerMessage::Changed {
                    entity: Changed::Tab | Changed::Pane,
                    ..
                }
                | ServerMessage::Resync,
            ) = event
            {
                this.reread(window, cx);
            }
        });
        let side = gui_state::read(cx, |state| state.side(workspace));
        let pull_requests =
            cx.new(|cx| PullRequestsView::new(api.clone(), Scope::Workspace(workspace), cx));
        let asks = [
            cx.subscribe(&pull_requests, |_, _, ask: &OpenWorkspace, cx| {
                cx.emit(*ask)
            }),
            cx.subscribe(&pull_requests, |_, _, ask: &OpenSettings, cx| cx.emit(*ask)),
            cx.subscribe(&pull_requests, |_, _, ask: &NewWorkspaceLinking, cx| {
                cx.emit(ask.clone());
            }),
        ];
        let canvas = cx.new(|cx| {
            let sender = sender.clone();
            CanvasView::new(workspace, api.clone(), &connection, sender, window, cx)
        });
        let asked = [
            cx.subscribe_in(&canvas, window, |this, _, request, window, cx| {
                this.on_canvas_request(request, window, cx);
            }),
            // One of its live terminals may have the keyboard now, its pane seen with it.
            cx.observe(&canvas, |_, _, cx| cx.notify()),
        ];
        let rename = cx.new(|cx| RenameDialog::new(api.clone(), window, cx));
        let delete_channel = cx.new(|_| DeleteChannelDialog::new(api.clone()));
        let codex_rule = cx.new(|_| CodexRuleDialog::new(api.clone()));
        let mut view = WorkspaceView {
            workspace,
            top_bar,
            api,
            connection,
            sender,
            status: Status::Loading,
            read: WorkspacePanes::default(),
            selected: None,
            panes: HashMap::new(),
            in_focus: Vec::new(),
            requests: HashMap::new(),
            focus_next: None,
            last_focused: None,
            focus_watches: HashMap::new(),
            renew: HashSet::new(),
            closing: None,
            close_dialog: DialogHandle::new(false),
            closing_now: HashSet::new(),
            rename,
            delete_channel,
            codex_rule,
            reading: None,
            read_once: false,
            panes_seen: false,
            rereads: Rereads::default(),
            focus: cx.focus_handle(),
            side,
            canvas,
            pull_requests,
            _events: events,
            _canvas: asked,
            _pull_requests: asks,
        };
        if !view.top_bar.is_archived() {
            view.reread(window, cx);
            view.show_canvas(window, cx);
            if side == Side::PullRequests {
                window.focus(&view.focus, cx);
            }
        }
        view
    }

    /// The side it shows.
    #[cfg(test)]
    pub fn side(&self) -> Side {
        self.side
    }

    /// Shows `side`, remembering it for the next start: its Canvas and its Pull requests take the
    /// keyboard, so the shortcut toggles back; its Panes give it to the pane that last had it.
    /// An archived workspace has no sides.
    pub fn set_side(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        if self.top_bar.is_archived() || self.side == side {
            return;
        }
        if !std::mem::take(&mut self.in_focus).is_empty() {
            self.sync(window, cx);
        }
        self.side = side;
        let workspace = self.workspace;
        gui_state::update(cx, |state| state.set_side(workspace, side));
        self.show_canvas(window, cx);
        match side {
            Side::Canvas => {}
            Side::PullRequests => window.focus(&self.focus, cx),
            Side::Panes => {
                let shown = self.shown();
                let last =
                    (self.last_focused).and_then(|id| shown.iter().find(|p| p.read(cx).id() == id));
                match last.or(shown.first()) {
                    Some(pane) => window.focus(&pane.focus_handle(cx), cx),
                    None => window.focus(&self.focus, cx),
                }
                self.open_first_tab(window, cx);
            }
        }
        cx.notify();
    }

    /// Shows `side`, or its Panes when `side` shows already.
    pub fn toggle_side(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        self.set_side(self.side.toggled(side), window, cx);
    }

    /// Tells its Canvas whether it shows, giving it the keyboard when it does.
    fn show_canvas(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.side == Side::Canvas;
        (self.canvas).update(cx, |canvas, cx| canvas.set_shown(shown, window, cx));
        if shown {
            window.focus(&self.canvas.focus_handle(cx), cx);
        }
    }

    /// Whether the canvas itself shows: the side it shows, focusing no agent.
    pub fn shows_canvas(&self) -> bool {
        self.side == Side::Canvas && self.in_focus.is_empty()
    }

    /// Whether the user can see `pane`'s terminal: in the tab shown or in Focus, or on the
    /// canvas with the keyboard.
    pub fn shows_pane(&self, pane: PaneId, window: &Window, cx: &App) -> bool {
        let shown = self.shown();
        (shown.iter()).any(|shown| shown.read(cx).id() == pane)
            || self.canvas.read(cx).keyboard(window, cx) == Some(pane)
    }

    /// Opens or closes its Canvas's detail panel.
    pub fn toggle_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.canvas).update(cx, |canvas, cx| canvas.toggle_panel(window, cx));
        cx.notify();
    }

    /// Shows the live terminals of `panes`, one to three agents, in place of the canvas, the
    /// first with the keyboard.
    fn focus_on(&mut self, panes: &[PaneId], window: &mut Window, cx: &mut Context<Self>) {
        self.in_focus = (self.read.panes.iter())
            .map(|pane| pane.id)
            .filter(|pane| panes.contains(pane))
            .collect();
        let Some(first) = self.in_focus.first() else {
            return;
        };
        self.focus_next = Some(*first);
        (self.canvas).update(cx, |canvas, cx| canvas.set_shown(false, window, cx));
        self.sync(window, cx);
        cx.notify();
    }

    /// Shows the canvas again, as it was left, in place of the agents it focuses.
    pub fn leave_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.in_focus).is_empty() {
            return;
        }
        self.sync(window, cx);
        self.show_canvas(window, cx);
        cx.notify();
    }

    /// Shows `snapshot` on its Pull requests, its cards' counts and its hubs.
    pub fn set_snapshot(
        &mut self,
        snapshot: Snapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.canvas.update(cx, |canvas, cx| {
            canvas.set_prs(&snapshot.prs, cx);
            canvas.set_channels(&snapshot.channels, window, cx);
            canvas.set_codex_rule(snapshot.codex_rule.as_ref(), cx);
        });
        (self.pull_requests).update(cx, |view, cx| view.set_snapshot(snapshot, cx));
    }

    /// Opens a shell tab the first time its Panes show a read with none (spec §11); one emptied
    /// while shown stays empty.
    fn open_first_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.side != Side::Panes || !self.read_once || self.panes_seen {
            return;
        }
        self.panes_seen = true;
        if self.read.tabs.is_empty() {
            self.new_tab(window, cx);
        }
    }

    /// The workspace it shows.
    pub fn workspace(&self) -> WorkspaceId {
        self.workspace
    }

    /// Heads it with `top_bar`, as the workspace now reads.
    pub fn set_top_bar(&mut self, top_bar: TopBar, cx: &mut Context<Self>) {
        if self.top_bar != top_bar {
            self.top_bar = top_bar;
            cx.notify();
        }
    }

    /// The bar heading it.
    pub fn top_bar(&self) -> &TopBar {
        &self.top_bar
    }

    /// Where a new pane here starts (spec §11): the current folder of the pane with the
    /// keyboard, else of the pane here that last had it; `~` when neither is still here.
    pub fn new_pane_folder(&self, window: &Window, cx: &App) -> String {
        let focused = (self.shown().into_iter())
            .find(|pane| pane.focus_handle(cx).contains_focused(window, cx))
            .map(|pane| pane.read(cx).id());
        (focused.or(self.last_focused))
            .and_then(|id| self.read.panes.iter().find(|pane| pane.id == id))
            .map_or_else(home_folder, |pane| pane.folder.clone())
    }

    /// The current folders of the panes here, as last read, each once, in tab and layout
    /// order: what New agent offers beside where a new pane starts.
    pub fn pane_folders(&self) -> Vec<String> {
        let mut folders: Vec<String> = Vec::new();
        for pane in &self.read.panes {
            if !folders.contains(&pane.folder) {
                folders.push(pane.folder.clone());
            }
        }
        folders
    }

    /// What the agents here are called, as last read: names the next one can't have.
    pub fn agent_names(&self) -> Vec<String> {
        (self.read.panes.iter())
            .filter_map(|pane| pane.name.clone())
            .collect()
    }

    /// Shows `channel` on its Canvas, selected and in view, with its panel.
    pub fn show_channel(
        &mut self,
        channel: ChannelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_side(Side::Canvas, window, cx);
        self.leave_focus(window, cx);
        (self.canvas).update(cx, |canvas, cx| {
            canvas.show_with_panel(Node::Channel(channel), window, cx);
        });
    }

    /// What its Canvas has selected.
    #[cfg(test)]
    pub fn selected_on_canvas(&self, cx: &App) -> Option<Node> {
        self.canvas.read(cx).selected()
    }

    /// Carries out what its Canvas asks for.
    fn on_canvas_request(
        &mut self,
        request: &CanvasRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match request {
            CanvasRequest::Focus(panes) => self.focus_on(panes, window, cx),
            CanvasRequest::Card(pane, action) => self.on_card(*pane, *action, window, cx),
            CanvasRequest::Channel(channel, action) => self.on_hub(*channel, *action, window, cx),
            CanvasRequest::AllowCodex => {
                if let Some(rule) = self.canvas.read(cx).codex_rule().cloned() {
                    (self.codex_rule).update(cx, |dialog, cx| dialog.open(rule, window, cx));
                }
            }
        }
    }

    /// Carries out what a hub's menu asks for.
    fn on_hub(
        &mut self,
        id: ChannelId,
        action: ChannelAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(channel) = self.canvas.read(cx).channel(id).cloned() else {
            return;
        };
        match action {
            ChannelAction::Rename => self.rename.update(cx, |dialog, cx| {
                let subject = rename::Subject::Channel(id);
                dialog.open(subject, channel.name.into(), window, cx);
            }),
            ChannelAction::Delete => {
                (self.delete_channel).update(cx, |dialog, cx| dialog.open(channel, window, cx));
            }
        }
    }

    /// Carries out what a card asks for.
    fn on_card(
        &mut self,
        id: PaneId,
        action: CardAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The canvas's copy of the pane has heard the messages since the last read.
        let Some(pane) = self.canvas.read(cx).pane(id).cloned() else {
            return;
        };
        match action {
            CardAction::Show => self.reveal_pane(id, window, cx),
            CardAction::Rename => self.rename(&pane, window, cx),
            CardAction::Orchestrate(on) => self.orchestrate(&pane, on, window, cx),
            CardAction::CopyId => copy_id(id, window, cx),
            CardAction::Close => self.ask_to_close(&pane, window, cx),
        }
    }

    /// Opens Rename agent on `pane`'s agent, if it has one.
    fn rename(&mut self, pane: &Pane, window: &mut Window, cx: &mut Context<Self>) {
        let Some(agent) = card_agent(pane) else {
            return;
        };
        let (subject, name) = (rename::Subject::Agent(pane.id), agent_label(pane, agent));
        (self.rename).update(cx, |dialog, cx| dialog.open(subject, name, window, cx));
    }

    /// Marks `pane`'s agent as an orchestrator (spec §16), or takes the mark off, if it has one.
    fn orchestrate(&self, pane: &Pane, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(agent) = card_agent(pane) else {
            return;
        };
        let name = agent_label(pane, agent);
        let title = match on {
            true => format!("Couldn't make {name} an orchestrator"),
            false => format!("Couldn't remove {name} as an orchestrator"),
        };
        let marking = self.api.mark_orchestrator(pane.id, on, cx);
        toast_failure(marking, title, window, cx);
    }

    /// Closes `pane`, asking first while it runs.
    fn ask_to_close(&mut self, pane: &Pane, window: &mut Window, cx: &mut Context<Self>) {
        let at = PaneAt {
            workspace: self.workspace,
            tab: pane.tab_id,
            pane: pane.id,
        };
        if pane.state == AgentState::Exited {
            self.close_pane(at, window, cx);
            return;
        }
        self.closing = Some(at);
        self.close_dialog.open(window, cx);
        cx.notify();
    }

    /// Opens a tab with a shell where a new pane starts ([`WorkspaceView::new_pane_folder`]),
    /// then shows it.
    pub fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self.new_pane_folder(window, cx);
        let opening = (self.api).new_shell_tab(self.workspace, folder, cx);
        cx.spawn_in(window, async move |this, cx| {
            let opened = opening.await;
            let _ = this.update_in(cx, |this, window, cx| match opened {
                Ok(tab) => {
                    this.selected = Some(tab);
                    this.reread(window, cx);
                }
                Err(err) => failed("Couldn't open a tab", &err, window, cx),
            });
        })
        .detach();
    }

    /// Carries out `request` on the pane that has the keyboard, if one has: a shortcut.
    fn on_focused(&mut self, request: PaneRequest, window: &mut Window, cx: &mut Context<Self>) {
        let focused = (self.shown().into_iter())
            .find(|pane| pane.focus_handle(cx).contains_focused(window, cx));
        if let Some(pane) = focused {
            self.on_request(&pane, request, window, cx);
        }
    }

    fn on_request(
        &mut self,
        pane: &Entity<PaneView>,
        request: PaneRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = pane.clone();
        let pane = pane.read(cx).pane();
        let at = PaneAt {
            workspace: self.workspace,
            tab: pane.tab_id,
            pane: pane.id,
        };
        match request {
            PaneRequest::Split(direction) => {
                let cwd = pane.folder.clone();
                self.split_pane(Split { at, direction, cwd }, window, cx);
            }
            PaneRequest::Close => {
                let pane = pane.clone();
                self.ask_to_close(&pane, window, cx);
            }
            PaneRequest::Rename => {
                let pane = pane.clone();
                self.rename(&pane, window, cx);
            }
            PaneRequest::Orchestrate(on) => {
                let pane = pane.clone();
                self.orchestrate(&pane, on, window, cx);
            }
            PaneRequest::RestartAgent => {
                let Some(agent) = crate::pane::exited_agent(pane) else {
                    return;
                };
                let failure = format!("Couldn't restart {}", agent_name(agent));
                self.respawn(pane.id, PaneRun::Agent, failure, window, cx);
            }
            PaneRequest::CopyId => copy_id(at.pane, window, cx),
            PaneRequest::ResumeHosted => {
                let Some(last) = crate::pane::hosted_exit(pane) else {
                    return;
                };
                let (agent, id) = (last.agent, pane.id);
                let Some(command) = crate::pane::resume_command(last, &pane.folder) else {
                    return;
                };
                let failure = format!("Couldn't resume {}", agent_name(agent));
                self.resume_hosted(&view, id, command, failure, window, cx);
            }
            PaneRequest::StartHostedFresh => {
                let Some(last) = crate::pane::hosted_exit(pane) else {
                    return;
                };
                let (agent, id) = (last.agent, pane.id);
                let Some(command) = crate::pane::fresh_command(last, &pane.folder) else {
                    return;
                };
                let failure = format!("Couldn't start {}", agent_name(agent));
                self.resume_hosted(&view, id, command, failure, window, cx);
            }
            PaneRequest::OpenShell => {
                let id = pane.id;
                self.respawn(
                    id,
                    PaneRun::Shell,
                    "Couldn't open a shell".into(),
                    window,
                    cx,
                );
            }
        }
    }

    /// Types `command`, which resumes or starts the agent the shell hosted last, into shell
    /// `pane` (shown by `view`) and submits it, then focuses the pane, whose shell then hosts
    /// the agent (spec §11). A failure toasts `failure` with why and shows the pane's hosted
    /// agent exited strip again.
    fn resume_hosted(
        &mut self,
        view: &Entity<PaneView>,
        pane: PaneId,
        command: String,
        failure: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let typing = self.api.run_in_shell(pane, command, cx);
        let shown = view.downgrade();
        cx.spawn_in(window, async move |this, cx| {
            let Err(err) = typing.await else {
                return;
            };
            let _ = this.update_in(cx, |_, window, cx| {
                failed(failure, &err, window, cx);
                let _ = shown.update(cx, |pane, cx| pane.show_hosted_exit(cx));
            });
        })
        .detach();
        window.focus(&view.focus_handle(cx), cx);
    }

    /// Starts exited `pane` again in place running `run`, then shows it afresh and focuses
    /// it; a failure toasts `failure` with why.
    fn respawn(
        &mut self,
        pane: PaneId,
        run: PaneRun,
        failure: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let respawning = self.api.respawn_pane(pane, run, cx);
        cx.spawn_in(window, async move |this, cx| {
            let respawned = respawning.await;
            let _ = this.update_in(cx, |this, window, cx| match respawned {
                Ok(()) => {
                    this.renew.insert(pane);
                    this.focus_next = Some(pane);
                    this.reread(window, cx);
                }
                Err(err) => failed(failure, &err, window, cx),
            });
        })
        .detach();
    }

    /// Splits a pane as `split` says, then focuses the new side.
    fn split_pane(&mut self, split: Split, window: &mut Window, cx: &mut Context<Self>) {
        let splitting = self.api.split_pane(split, cx);
        cx.spawn_in(window, async move |this, cx| {
            let split = splitting.await;
            let _ = this.update_in(cx, |this, window, cx| match split {
                Ok(pane) => {
                    this.focus_next = Some(pane);
                    this.reread(window, cx);
                }
                Err(err) => failed("Couldn't split the pane", &err, window, cx),
            });
        })
        .detach();
    }

    /// Closes the pane the confirmation asks about: what its Close pane button and Enter do.
    pub fn confirm_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.closing.take();
        self.close_dialog.close(window, cx);
        if let Some(pane) = pane {
            self.close_pane(pane, window, cx);
        }
        cx.notify();
    }

    /// The running pane the close confirmation asks about, while it is open.
    #[cfg(test)]
    pub fn closing(&self) -> Option<PaneId> {
        let open = self.close_dialog.is_open();
        self.closing.filter(|_| open).map(|at| at.pane)
    }

    /// Closes `at`, dimming it until it goes. A close already under way isn't repeated.
    fn close_pane(&mut self, at: PaneAt, window: &mut Window, cx: &mut Context<Self>) {
        if !self.closing_now.insert(at.pane) {
            return;
        }
        self.set_closing(at.pane, true, cx);
        let closing = self.api.close_pane(at, cx);
        cx.spawn_in(window, async move |this, cx| {
            let closed = closing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.closing_now.remove(&at.pane);
                match closed {
                    Ok(()) => this.reread(window, cx),
                    Err(err) => {
                        this.set_closing(at.pane, false, cx);
                        failed("Couldn't close the pane", &err, window, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn set_closing(&self, pane: PaneId, closing: bool, cx: &mut Context<Self>) {
        if let Some(view) = self.panes.get(&pane) {
            view.update(cx, |view, cx| view.set_closing(closing, cx));
        }
    }

    /// Shows an agent just started: on the Canvas its card selected, else `pane` in `tab`.
    pub fn show_launched(
        &mut self,
        tab: TabId,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.side != Side::Canvas {
            return self.show_pane(tab, pane, window, cx);
        }
        self.selected = Some(tab);
        self.leave_focus(window, cx);
        (self.canvas).update(cx, |canvas, cx| {
            canvas.select(Node::Agent(pane), window, cx);
        });
        self.reread(window, cx);
    }

    /// Shows `tab` and focuses `pane` in it once a read has both: a pane just placed there.
    /// Its Panes show.
    pub fn show_pane(
        &mut self,
        tab: TabId,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_side(Side::Panes, window, cx);
        self.selected = Some(tab);
        self.focus_next = Some(pane);
        self.reread(window, cx);
    }

    /// Shows the tab holding `pane` and focuses it, once a read has it. Its Panes show.
    pub fn reveal_pane(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        self.set_side(Side::Panes, window, cx);
        self.focus_next = Some(pane);
        self.reread(window, cx);
    }

    /// Shows the tab `tab`, if the workspace has it.
    pub fn select(&mut self, tab: TabId, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected != Some(tab) && self.read.tabs.iter().any(|t| t.id == tab) {
            self.selected = Some(tab);
            self.sync(window, cx);
            cx.notify();
        }
    }

    /// What each tab's trigger reads, in order.
    #[cfg(test)]
    pub fn tab_labels(&self) -> Vec<SharedString> {
        (self.read.tabs.iter())
            .map(|tab| tab_label(tab, &self.read.panes))
            .collect()
    }

    /// The tab it shows.
    #[cfg(test)]
    pub fn selected(&self) -> Option<TabId> {
        self.selected
    }

    /// Shows the tab `step` places along from the one shown, wrapping around.
    fn step_tab(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let tabs = &self.read.tabs;
        let Some(at) =
            (self.selected).and_then(|selected| tabs.iter().position(|tab| tab.id == selected))
        else {
            return;
        };
        let to = (at as isize + step).rem_euclid(tabs.len() as isize) as usize;
        self.select(tabs[to].id, window, cx);
    }

    /// Shows the tab at `index`, if there is one.
    fn select_index(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.read.tabs.get(index) {
            self.select(tab.id, window, cx);
        }
    }

    /// Focuses the pane `step` places along from the focused one in layout order, wrapping
    /// around; the first or last pane when none has focus.
    fn step_pane(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.shown();
        let focused = shown
            .iter()
            .position(|pane| pane.focus_handle(cx).contains_focused(window, cx));
        let to = match focused {
            Some(at) => (at as isize + step).rem_euclid(shown.len() as isize) as usize,
            None if step > 0 => 0,
            None => shown.len().wrapping_sub(1),
        };
        if let Some(pane) = shown.get(to) {
            window.focus(&pane.focus_handle(cx), cx);
        }
    }

    /// The panes it shows, left to right and top to bottom: the tab's, or those in Focus.
    pub fn shown(&self) -> Vec<Entity<PaneView>> {
        let shown = match self.side {
            Side::Panes => self.layout().map(Layout::panes).unwrap_or_default(),
            Side::Canvas => self.in_focus.clone(),
            Side::PullRequests => Vec::new(),
        };
        (shown.iter())
            .filter_map(|pane| self.panes.get(pane).cloned())
            .collect()
    }

    /// Reads the tabs and panes, or once more after the read in flight.
    fn reread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.rereads.ask() {
            return;
        }
        let reading = self.api.panes(self.workspace, cx);
        self.reading = Some(cx.spawn_in(window, async move |this, cx| {
            let result = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.show(result, window, cx);
                cx.notify();
                if this.rereads.landed() {
                    this.reread(window, cx);
                }
            });
        }));
    }

    fn show(
        &mut self,
        read: anyhow::Result<WorkspacePanes>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut read = match read {
            Ok(read) => read,
            Err(err) => {
                self.status = Status::Failed(format!("Couldn't read the tabs: {err:#}").into());
                self.panes.clear();
                return;
            }
        };
        read.tabs.sort_by_key(|tab| tab.position);
        self.read = read;
        let panes = self.read.panes.clone();
        (self.canvas).update(cx, |canvas, cx| canvas.set_panes(panes, window, cx));
        self.status = Status::Ready;
        let kept = self
            .selected
            .filter(|selected| self.read.tabs.iter().any(|tab| tab.id == *selected));
        // The tab holding a pane waiting for focus wins, so a pane can be shown by id alone; one
        // in Focus leaves the tabs as they are.
        let waiting = self.focus_next.filter(|_| self.in_focus.is_empty());
        let holding = waiting.and_then(|pane| {
            let holds = |tab: &&Tab| tab.layout.as_ref().is_some_and(|l| l.contains(pane));
            self.read.tabs.iter().find(holds).map(|tab| tab.id)
        });
        self.selected = (holding.or(kept)).or_else(|| self.read.tabs.first().map(|tab| tab.id));
        self.sync(window, cx);
        self.read_once = true;
        // A workspace opened with no tabs gets a shell; one emptied while shown stays empty.
        self.open_first_tab(window, cx);
    }

    /// The selected tab's layout, if it has a pane.
    fn layout(&self) -> Option<&Layout> {
        let selected = self.selected?;
        let tab = self.read.tabs.iter().find(|tab| tab.id == selected)?;
        tab.layout.as_ref()
    }

    /// Makes `panes` the selected tab's and those in Focus: keeps and updates the views of
    /// panes still among them, makes the new ones, and drops the rest. A pane waiting for focus
    /// gets it once shown; else a tab shown afresh focuses its first pane, or the workspace
    /// itself when it has none, so the shortcuts still reach it.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut wanted = self.layout().map(Layout::panes).unwrap_or_default();
        let fresh = !wanted.iter().any(|pane| self.panes.contains_key(pane));
        let first = wanted.first().copied();
        for pane in &self.in_focus {
            if !wanted.contains(pane) {
                wanted.push(*pane);
            }
        }
        let had_keyboard = (self.shown().into_iter())
            .any(|pane| pane.focus_handle(cx).contains_focused(window, cx));
        let mut panes = HashMap::new();
        for id in &wanted {
            let Some(pane) = self.read.panes.iter().find(|pane| pane.id == *id).cloned() else {
                continue;
            };
            // A pane started again, here or by another client, attaches its new process.
            let restarted = |view: &Entity<PaneView>, cx: &App| {
                view.read(cx).pane().state == AgentState::Exited && pane.state != AgentState::Exited
            };
            let kept = (self.panes.remove(id))
                .filter(|view| !self.renew.remove(id) && !restarted(view, cx));
            let view = match kept {
                Some(view) => {
                    view.update(cx, |view, cx| view.update(pane, cx));
                    view
                }
                None => {
                    let (connection, sender) = (&self.connection, self.sender.clone());
                    let view = cx.new(|cx| PaneView::new(pane, connection, sender, window, cx));
                    let requests = cx.subscribe_in(&view, window, |this, pane, request, w, cx| {
                        this.on_request(pane, *request, w, cx);
                    });
                    self.requests.insert(*id, requests);
                    let pane = *id;
                    let focused =
                        cx.on_focus_in(&view.focus_handle(cx), window, move |this, _, _| {
                            this.last_focused = Some(pane);
                        });
                    self.focus_watches.insert(*id, focused);
                    view
                }
            };
            let setting = match self.in_focus.contains(id) {
                true => Setting::Focus,
                false => Setting::Tab,
            };
            view.update(cx, |view, cx| view.set_setting(setting, cx));
            panes.insert(*id, view);
        }
        self.panes = panes;
        // A renewed pane not shown now gets a fresh view whenever it is shown again.
        self.renew.clear();
        self.requests.retain(|id, _| self.panes.contains_key(id));
        self.focus_watches
            .retain(|id, _| self.panes.contains_key(id));
        let waiting = self
            .focus_next
            .and_then(|pane| self.panes.get(&pane))
            .cloned();
        if !self.in_focus.is_empty() {
            self.in_focus.retain(|id| self.panes.contains_key(id));
            if self.in_focus.is_empty() {
                // The last one was closed.
                return self.show_canvas(window, cx);
            }
            let shown = self.shown();
            let has_keyboard =
                (shown.iter()).any(|pane| pane.focus_handle(cx).contains_focused(window, cx));
            // The one that had the keyboard was closed, or started again.
            let next =
                (waiting.as_ref()).or(shown.first().filter(|_| had_keyboard && !has_keyboard));
            if let Some(pane) = next {
                self.focus_next = None;
                window.focus(&pane.focus_handle(cx), cx);
            }
            return;
        }
        // Another side keeps the keyboard while it shows.
        if self.side != Side::Panes {
            return;
        }
        if let Some(pane) = waiting {
            self.focus_next = None;
            window.focus(&pane.focus_handle(cx), cx);
        } else if fresh {
            match first.and_then(|pane| self.panes.get(&pane)) {
                Some(first) => window.focus(&first.focus_handle(cx), cx),
                None => window.focus(&self.focus, cx),
            }
        }
    }

    /// Penpot "Archived workspace": "\<name> is archived" over how to open it again, centred
    /// in the space under the top bar, `space.1` apart.
    fn archived_note(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = cx.theme().semantic();
        div()
            .debug_selector(|| "archived".into())
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(space::S1)
            .p(space::S8)
            .text_size(font_size::SM)
            .text_center()
            .child(
                div()
                    .font_weight(font_weight::MEDIUM)
                    .text_color(s.foreground)
                    .child(format!("{} is archived", self.top_bar.name())),
            )
            .child(
                div()
                    .text_color(s.muted_foreground)
                    .child("Unarchive it to open its tabs and start agents here again."),
            )
            .into_any_element()
    }

    /// `text` centred in the space left, wrapping within it.
    fn message(&self, text: impl Into<SharedString>, cx: &mut Context<Self>) -> AnyElement {
        div()
            .size_full()
            .min_w_0()
            .flex()
            .items_center()
            .justify_center()
            .p(space::S8)
            .text_sm()
            .text_color(cx.theme().semantic().muted_foreground)
            .child(div().max_w_full().text_center().child(text.into()))
            .into_any_element()
    }

    /// Penpot `TabsRow`: a `line` tab list, then `NewTab`, `space.2` apart and `space.4` in
    /// from each side.
    fn tabs_row(&self, cx: &mut Context<Self>) -> Div {
        let list = self.read.tabs.iter().fold(
            TabsList::new().variant(TabsListVariant::Line),
            |list, tab: &Tab| {
                let label = tab_label(tab, &self.read.panes);
                list.trigger(TabsTrigger::new(tab.id.to_string(), label))
            },
        );
        let on_select = cx.listener(|this, value: &SharedString, window, cx| {
            if let Ok(tab) = value.parse() {
                this.select(tab, window, cx);
            }
        });
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(space::S2)
            .px(space::S4)
            .child(
                Tabs::new("workspace-tabs")
                    .when_some(self.selected, |tabs, tab| tabs.value(tab.to_string()))
                    .list(list)
                    .on_value_change(on_select),
            )
            // Penpot `NewTab`: ghost, icon-xs, `Plus`.
            .child(
                Button::new("new-tab")
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::IconXs)
                    .icon(IconName::Plus)
                    .on_click(cx.listener(|this, _, window, cx| this.new_tab(window, cx))),
            )
    }

    /// Asks before closing a running pane: core-react's `AlertDialog`, opened by
    /// [`PaneRequest::Close`]. Close pane's `on_click` runs on every confirm: the button, Enter
    /// on it, or Enter on the dialog, each closing the pane once.
    fn close_confirmation(&self, cx: &mut Context<Self>) -> Div {
        let title = self.closing.and_then(|at| match self.side {
            // What its card calls it.
            Side::Canvas => {
                let pane = self.read.panes.iter().find(|pane| pane.id == at.pane)?;
                Some(agent_label(pane, card_agent(pane)?))
            }
            _ => self.panes.get(&at.pane).map(|pane| pane.read(cx).title()),
        });
        let what = title.map_or("What runs there".into(), |title| format!("“{title}”"));
        div().child(
            AlertDialog::new("close-pane")
                .handle(self.close_dialog.clone())
                .content(
                    AlertDialogContent::new()
                        .header(
                            AlertDialogHeader::new()
                                .title(AlertDialogTitle::new("Close this pane?"))
                                .description(AlertDialogDescription::new(format!(
                                    "{what} is still running. Closing the pane ends it."
                                ))),
                        )
                        .footer(
                            AlertDialogFooter::new()
                                .child(AlertDialogCancel::new("close-pane-cancel", "Cancel"))
                                .child(
                                    AlertDialogAction::new("close-pane-confirm", "Close pane")
                                        .variant(ButtonVariant::Destructive)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.confirm_close(window, cx)
                                        })),
                                ),
                        ),
                ),
        )
    }

    /// The subtree `layout`, taking `grow` shares of its split's free space.
    fn split(&self, layout: &Layout, grow: f32) -> Div {
        let mut side = div().flex().min_w_0().min_h_0().flex_basis(relative(0.));
        side.style().flex_grow = Some(grow);
        match layout {
            Layout::Pane { pane } => side.children(self.panes.get(pane).cloned()),
            // Penpot `Panes` and `Stack`: the sides `space.2` apart.
            Layout::Split { split, ratio, a, b } => side
                .gap(space::S2)
                .when(*split == SplitDirection::Vertical, |side| side.flex_col())
                .child(self.split(a, ratio.get()))
                .child(self.split(b, 1. - ratio.get())),
        }
    }
}

/// The title a tab opened with a shell gets (`+`, `agentdeck`'s `new_shell_tab`).
const SHELL_TAB: &str = "shell";

/// What `tab`'s trigger in the tabs row reads: its title, except that a tab still titled
/// "shell" names the agent the first pane in it, in layout order, hosts, as `agent new` names
/// a tab (spec §11, Penpot "Screens · Main" → "Pane · hosted agent · shell tab"). Display
/// only: the saved title stays "shell".
pub fn tab_label(tab: &Tab, panes: &[Pane]) -> SharedString {
    let hosted = || {
        let layout = tab.layout.as_ref()?;
        layout.panes().into_iter().find_map(|id| {
            let pane = panes.iter().find(|pane| pane.id == id)?;
            crate::pane::in_shell(pane)
                .then_some(pane.hosted_agent)
                .flatten()
        })
    };
    match (tab.title == SHELL_TAB).then(hosted).flatten() {
        Some(agent) => agent.as_str().into(),
        None => tab.title.clone().into(),
    }
}

/// Copies `pane`'s id, for `agentdeck agent send <pane>` and the like.
fn copy_id(pane: PaneId, window: &mut Window, cx: &mut App) {
    crate::notice::copy(pane.to_string(), "Copied pane id", window, cx);
}

/// Reports a failed action in a toast.
pub fn failed(
    title: impl Into<SharedString>,
    err: &anyhow::Error,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    Notice::error(title, format!("{err:#}")).show(window, cx);
}

impl WorkspaceView {
    /// The bar as the side shown has it.
    fn bar(&self, cx: &App) -> TopBar {
        if self.top_bar.is_archived() {
            return self.top_bar.clone();
        }
        let canvas = self.canvas.read(cx);
        let on_canvas = match self.in_focus[..] {
            [] => OnCanvas::Plane(canvas.panel_shows()),
            [pane] => OnCanvas::Focus(canvas.channels_of(pane)),
            _ => OnCanvas::Focus(Vec::new()),
        };
        (self.top_bar.clone()).side(self.side).canvas(on_canvas)
    }

    /// Penpot "Canvas — focused node" `Canvas`: the panes in Focus side by side, as wide as each
    /// other, `space.4` apart and in from the edges, with the plane's dots between them.
    fn focus_row(&self, cx: &App) -> Div {
        div()
            .debug_selector(|| "canvas focus".into())
            .relative()
            .flex_1()
            .min_h_0()
            .bg(cx.theme().semantic().background)
            .child(canvas::dots())
            .child(
                div()
                    .size_full()
                    .flex()
                    .gap(space::S4)
                    .p(space::S4)
                    .children(self.shown()),
            )
    }

    /// What it shows under its bar on the side shown.
    fn under_bar(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.top_bar.is_archived() {
            return vec![self.archived_note(cx)];
        }
        if self.side == Side::PullRequests {
            return vec![
                div()
                    .debug_selector(|| "workspace pull requests".into())
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.pull_requests.clone())
                    .into_any_element(),
            ];
        }
        let rule = || Separator::new().into_any_element();
        match (&self.status, self.side) {
            (Status::Failed(reason), _) => vec![self.message(reason.clone(), cx)],
            // Penpot "Canvas — overview": TopBar / Separator / Canvas.
            (_, Side::Canvas) if self.in_focus.is_empty() => vec![
                rule(),
                (div().flex_1().min_h_0().child(self.canvas.clone())).into_any_element(),
            ],
            (_, Side::Canvas) => vec![rule(), self.focus_row(cx).into_any_element()],
            (Status::Loading, _) => Vec::new(),
            // Penpot `Centre` on its Panes: TopBar / TabsRow / Separator / Panes, the panes
            // `space.2` in.
            (Status::Ready, _) => vec![
                self.tabs_row(cx).into_any_element(),
                rule(),
                match self.layout() {
                    Some(layout) => self.split(layout, 1.).p(space::S2).into_any_element(),
                    None if self.read.tabs.is_empty() => {
                        self.message("No tabs in this workspace yet", cx)
                    }
                    None => self.message("No panes in this tab yet", cx),
                },
            ],
        }
    }

    /// `view` with the tab and pane shortcuts, which only the Panes side has.
    fn with_shortcuts(view: Div, cx: &mut Context<Self>) -> Div {
        view.on_action(cx.listener(|this, _: &NextTab, window, cx| this.step_tab(1, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
                this.step_tab(-1, window, cx);
            }))
            .on_action(
                cx.listener(|this, SelectTab(index): &SelectTab, window, cx| {
                    this.select_index(*index, window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &NextPane, window, cx| this.step_pane(1, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousPane, window, cx| {
                this.step_pane(-1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NewTab, window, cx| this.new_tab(window, cx)))
            .on_action(cx.listener(|this, _: &SplitRight, window, cx| {
                this.on_focused(PaneRequest::Split(SplitDirection::Horizontal), window, cx);
            }))
            .on_action(cx.listener(|this, _: &SplitDown, window, cx| {
                this.on_focused(PaneRequest::Split(SplitDirection::Vertical), window, cx);
            }))
            .on_action(cx.listener(|this, _: &ClosePane, window, cx| {
                this.on_focused(PaneRequest::Close, window, cx);
            }))
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Penpot `Centre`: TopBar, then a side.
        let centre = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.bar(cx))
            .child(self.close_confirmation(cx))
            .child(self.rename.clone())
            .child(self.delete_channel.clone())
            .child(self.codex_rule.clone())
            .children(self.under_bar(cx));
        let panel = (self.canvas.read(cx).panel()).filter(|_| self.side == Side::Canvas);
        let shortcuts = !self.top_bar.is_archived() && self.side == Side::Panes;
        div()
            .key_context(keymap::WORKSPACE)
            .track_focus(&self.focus)
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .when(shortcuts, |view| Self::with_shortcuts(view, cx))
            .child(centre)
            // Penpot "Canvas — selection": PanelEdge / DetailPanel, beside the bar too.
            .when_some(panel, |view, panel| {
                view.child(Separator::new().orientation(SeparatorOrientation::Vertical))
                    .child(panel)
            })
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

    use agentdeck_client::types::{CanvasNode, Pane};
    use agentdeck_client::ws::{Event, Remote};
    use agentdeck_core::{Agent, AgentState, PaneKind, Ratio};
    use brrritscold_core_gpui::{Root, Theme, ThemePreference};
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::api::fake::FakeApi;
    use crate::connection::fake::FakeConnector;
    use crate::connection::{Connector, Status as Connected};
    use crate::keymap::press_and_release;
    use crate::overview::fixtures::{id, tab};
    use crate::pane::fixtures::shell_pane;

    /// The window's centre, which the view fills as it does in the shell.
    struct Centre(Entity<WorkspaceView>);

    impl Render for Centre {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().flex().child(self.0.clone())
        }
    }

    struct Harness {
        api: Arc<FakeApi>,
        remote: Remote,
        _connection: Entity<Connection>,
        view: Entity<WorkspaceView>,
    }

    impl Harness {
        /// A window on workspace 1, whose tabs are `tabs` and whose panes are `panes`.
        fn open(
            tabs: Vec<Tab>,
            panes: Vec<Pane>,
            cx: &mut TestAppContext,
        ) -> (Harness, &mut VisualTestContext) {
            Harness::open_with(TopBar::new("agentdeck"), tabs, panes, cx)
        }

        /// [`Harness::open`], headed by `top_bar`.
        fn open_with(
            top_bar: TopBar,
            tabs: Vec<Tab>,
            panes: Vec<Pane>,
            cx: &mut TestAppContext,
        ) -> (Harness, &mut VisualTestContext) {
            cx.update(brrritscold_core_gpui::init);
            cx.update(crate::terminal::init);
            cx.update(crate::keymap::init);
            let api = Arc::new(FakeApi::default());
            api.set_tabs(id(1), tabs);
            api.set_panes(panes);
            let connector = Rc::new(FakeConnector::default());
            let remote = connector.then_connect_to(api.clone());
            let connector: Rc<dyn Connector> = connector;
            let connection = cx.update(|cx| cx.new(|cx| Connection::new(connector, cx)));
            cx.run_until_parked();
            let Connected::Connected(session) = connection.read_with(cx, |c, _| c.status().clone())
            else {
                panic!("the fake connects");
            };
            let mut view = None;
            let window = cx.add_window(|window, cx| {
                let workspace = cx.new(|cx| {
                    WorkspaceView::new(
                        id(1),
                        top_bar,
                        session.api,
                        connection.clone(),
                        session.sender,
                        window,
                        cx,
                    )
                });
                view = Some(workspace.clone());
                let centre = cx.new(|_| Centre(workspace));
                Root::new(centre, window, cx)
            });
            let cx = VisualTestContext::from_window(*window, cx).into_mut();
            cx.run_until_parked();
            let harness = Harness {
                api,
                remote,
                _connection: connection,
                view: view.unwrap(),
            };
            (harness, cx)
        }

        /// The panes shown, in layout order.
        fn shown(&self, cx: &mut VisualTestContext) -> Vec<PaneId> {
            self.view.read_with(cx, |view, cx| {
                view.shown().iter().map(|pane| pane.read(cx).id()).collect()
            })
        }

        fn pane(&self, n: usize, cx: &mut VisualTestContext) -> Entity<PaneView> {
            self.view.read_with(cx, |view, _| view.shown()[n].clone())
        }

        /// The folder a relative file path in the `n`th pane shown resolves against.
        fn paths_dir(&self, n: usize, cx: &mut VisualTestContext) -> PathBuf {
            let terminal = self.pane(n, cx).read_with(cx, |pane, _| pane.terminal());
            terminal.read_with(cx, |terminal, _| terminal.paths_dir())
        }

        fn selected(&self, cx: &mut VisualTestContext) -> Option<TabId> {
            self.view.read_with(cx, |view, _| view.selected())
        }

        /// The pane whose terminal has the keyboard.
        fn focused(&self, cx: &mut VisualTestContext) -> Option<PaneId> {
            let shown = self.view.read_with(cx, |view, _| view.shown());
            cx.update(|window, cx| {
                shown
                    .iter()
                    .find(|pane| pane.focus_handle(cx).is_focused(window))
                    .map(|pane| pane.read(cx).id())
            })
        }

        fn select(&self, tab: TabId, cx: &mut VisualTestContext) {
            cx.update(|window, cx| {
                self.view
                    .update(cx, |view, cx| view.select(tab, window, cx));
            });
            cx.run_until_parked();
        }

        /// Runs `f` on the view in its window, then lets what it started finish.
        fn act(
            &self,
            f: impl FnOnce(&mut WorkspaceView, &mut Window, &mut Context<WorkspaceView>),
            cx: &mut VisualTestContext,
        ) {
            cx.update(|window, cx| self.view.update(cx, |view, cx| f(view, window, cx)));
            cx.run_until_parked();
        }

        /// Asks the `n`th pane shown for `request`, as its header menu does.
        fn request(&self, n: usize, request: PaneRequest, cx: &mut VisualTestContext) {
            let pane = self.pane(n, cx);
            pane.update(cx, |pane, cx| pane.request(request, cx));
            cx.run_until_parked();
        }

        /// The pane waiting on the close confirmation.
        fn closing(&self, cx: &mut VisualTestContext) -> Option<PaneId> {
            self.view.read_with(cx, |view, _| view.closing())
        }

        fn closed(&self) -> Vec<PaneId> {
            self.api.closed.lock().unwrap().clone()
        }

        fn deliver(&self, message: ServerMessage, cx: &mut VisualTestContext) {
            self.remote
                .events
                .try_send(Event::Message(message))
                .unwrap();
            cx.run_until_parked();
        }

        fn changed(&self, entity: Changed, cx: &mut VisualTestContext) {
            self.deliver(
                ServerMessage::Changed {
                    entity,
                    id: "x".into(),
                },
                cx,
            );
        }

        fn draw(&self, cx: &mut VisualTestContext) {
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
    }

    /// Tab `n` at `position`, split side by side between panes `a` and `b`.
    fn split_tab(n: u32, position: i64, a: u32, b: u32) -> Tab {
        Tab {
            layout: Some(Layout::Split {
                split: SplitDirection::Horizontal,
                ratio: Ratio::HALF,
                a: Box::new(Layout::single(id(a))),
                b: Box::new(Layout::single(id(b))),
            }),
            ..tab(n, id(1), position, None)
        }
    }

    mod archived {
        use super::*;

        fn archived(cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
            let top_bar = TopBar::new("old").archived(true);
            let tabs = vec![tab(1, id(1), 0, Some(id(11)))];
            let (harness, cx) = Harness::open_with(top_bar, tabs, vec![shell_pane(11, id(1))], cx);
            harness.draw(cx);
            (harness, cx)
        }

        #[gpui::test]
        fn should_say_it_is_archived_in_place_of_tabs_and_panes(cx: &mut TestAppContext) {
            let (harness, cx) = archived(cx);

            assert!(cx.debug_bounds("archived").is_some());
            assert!(harness.shown(cx).is_empty());
        }

        #[gpui::test]
        fn should_offer_unarchive_in_place_of_new_agent(cx: &mut TestAppContext) {
            let (_harness, cx) = archived(cx);

            assert!(cx.debug_bounds("unarchive").is_some());
            assert!(cx.debug_bounds("new agent").is_none());
            assert!(
                cx.debug_bounds("workspace menu").is_some(),
                "Delete still applies"
            );
        }

        #[gpui::test]
        fn should_read_no_tabs_even_when_they_change(cx: &mut TestAppContext) {
            let (harness, cx) = archived(cx);

            harness.changed(Changed::Tab, cx);

            assert_eq!(harness.api.pane_reads(), 0);
        }

        #[gpui::test]
        fn should_show_new_agent_and_the_menu_while_live(cx: &mut TestAppContext) {
            let (harness, cx) = Harness::open(vec![], vec![], cx);
            harness.draw(cx);

            assert!(cx.debug_bounds("new agent").is_some());
            assert!(cx.debug_bounds("workspace menu").is_some());
            assert!(cx.debug_bounds("unarchive").is_none());
            assert!(cx.debug_bounds("archived").is_none());
        }
    }

    mod tabs {
        use super::*;

        #[gpui::test]
        fn should_show_the_lowest_positioned_tab_first(cx: &mut TestAppContext) {
            let tabs = vec![
                tab(1, id(1), 1, Some(id(11))),
                tab(2, id(1), 0, Some(id(21))),
            ];
            let panes = vec![shell_pane(11, id(1)), shell_pane(21, id(2))];

            let (harness, cx) = Harness::open(tabs, panes, cx);

            assert_eq!(harness.selected(cx), Some(id(2)));
            assert_eq!(harness.shown(cx), [id(21)]);
        }

        #[gpui::test]
        fn should_show_the_panes_of_the_tab_selected(cx: &mut TestAppContext) {
            let tabs = vec![tab(1, id(1), 0, Some(id(11))), split_tab(2, 1, 21, 22)];
            let panes = vec![
                shell_pane(11, id(1)),
                shell_pane(21, id(2)),
                shell_pane(22, id(2)),
            ];
            let (harness, cx) = Harness::open(tabs, panes, cx);

            harness.select(id(2), cx);

            assert_eq!(harness.shown(cx), [id(21), id(22)]);
        }

        #[gpui::test]
        fn should_read_at_most_twice_more_for_a_burst_of_changes(cx: &mut TestAppContext) {
            let (harness, cx) = Harness::open(vec![tab(1, id(1), 0, None)], vec![], cx);
            let before = harness.api.pane_reads();
            harness
                .api
                .set_tabs(id(1), vec![tab(1, id(1), 0, None), tab(2, id(1), 1, None)]);

            for _ in 0..10 {
                harness
                    .remote
                    .events
                    .try_send(Event::Message(ServerMessage::Changed {
                        entity: Changed::Pane,
                        id: "x".into(),
                    }))
                    .unwrap();
            }
            cx.run_until_parked();

            let reads = harness.api.pane_reads() - before;
            assert!(reads <= 2, "{reads} reads");
            let tabs = harness.view.read_with(cx, |view, _| view.read.tabs.len());
            assert_eq!(tabs, 2);
        }

        #[gpui::test]
        fn should_keep_the_selected_tab_across_reads(cx: &mut TestAppContext) {
            let tabs = vec![tab(1, id(1), 0, None), tab(2, id(1), 1, None)];
            let (harness, cx) = Harness::open(tabs, vec![], cx);
            harness.select(id(2), cx);

            harness.changed(Changed::Tab, cx);

            assert_eq!(harness.selected(cx), Some(id(2)));
        }

        #[gpui::test]
        fn should_show_the_first_tab_once_the_selected_one_is_gone(cx: &mut TestAppContext) {
            let tabs = vec![tab(1, id(1), 0, None), tab(2, id(1), 1, None)];
            let (harness, cx) = Harness::open(tabs, vec![], cx);
            harness.select(id(2), cx);
            harness.api.set_tabs(id(1), vec![tab(1, id(1), 0, None)]);

            harness.changed(Changed::Tab, cx);

            assert_eq!(harness.selected(cx), Some(id(1)));
        }

        #[gpui::test]
        fn should_ignore_a_tab_the_workspace_lacks(cx: &mut TestAppContext) {
            let (harness, cx) = Harness::open(vec![tab(1, id(1), 0, None)], vec![], cx);

            harness.select(id(9), cx);

            assert_eq!(harness.selected(cx), Some(id(1)));
        }
    }

    mod panes {
        use super::*;

        #[gpui::test]
        fn should_show_every_pane_of_a_split(cx: &mut TestAppContext) {
            let panes = vec![shell_pane(7, id(1)), shell_pane(8, id(1))];

            let (harness, cx) = Harness::open(vec![split_tab(1, 0, 7, 8)], panes, cx);

            assert_eq!(harness.shown(cx), [id(7), id(8)]);
            harness.draw(cx);
        }

        #[gpui::test]
        fn should_show_no_pane_when_the_tab_has_none(cx: &mut TestAppContext) {
            let (harness, cx) = Harness::open(vec![tab(1, id(1), 0, None)], vec![], cx);

            assert!(harness.shown(cx).is_empty());
            harness.draw(cx);
        }

        #[gpui::test]
        fn should_keep_each_panes_view_across_reads(cx: &mut TestAppContext) {
            let panes = vec![shell_pane(7, id(1)), shell_pane(8, id(1))];
            let (harness, cx) = Harness::open(vec![split_tab(1, 0, 7, 8)], panes, cx);
            let before = harness.pane(1, cx);

            harness.changed(Changed::Pane, cx);

            assert_eq!(harness.pane(1, cx), before);
        }

        #[gpui::test]
        fn should_keep_a_panes_view_when_its_tab_is_split(cx: &mut TestAppContext) {
            let panes = vec![shell_pane(7, id(1)), shell_pane(8, id(1))];
            let (harness, cx) = Harness::open(vec![tab(1, id(1), 0, Some(id(7)))], panes, cx);
            let before = harness.pane(0, cx);
            harness.api.set_tabs(id(1), vec![split_tab(1, 0, 7, 8)]);

            harness.changed(Changed::Tab, cx);

            assert_eq!(harness.shown(cx), [id(7), id(8)]);
            assert_eq!(harness.pane(0, cx), before);
        }

        #[gpui::test]
        fn should_resolve_file_paths_against_each_panes_folder_as_last_read(
            cx: &mut TestAppContext,
        ) {
            let launched = Pane {
                cwd: "/w".into(),
                folder: "/w".into(),
                ..shell_pane(7, id(1))
            };
            let (harness, cx) = Harness::open(
                vec![tab(1, id(1), 0, Some(id(7)))],
                vec![launched.clone()],
                cx,
            );
            assert_eq!(harness.paths_dir(0, cx), Path::new("/w"));
            harness.api.set_panes(vec![Pane {
                folder: "/w/moved".into(),
                ..launched
            }]);

            harness.changed(Changed::Pane, cx);

            assert_eq!(harness.paths_dir(0, cx), Path::new("/w/moved"));
        }

        #[gpui::test]
        fn should_not_read_again_for_other_changes(cx: &mut TestAppContext) {
            let (harness, cx) = Harness::open(
                vec![tab(1, id(1), 0, Some(id(7)))],
                vec![shell_pane(7, id(1))],
                cx,
            );
            harness
                .api
                .set_tabs(id(1), vec![tab(1, id(1), 0, Some(id(8)))]);
            harness.api.set_panes(vec![shell_pane(8, id(1))]);

            harness.changed(Changed::Settings, cx);

            assert_eq!(harness.shown(cx), [id(7)]);
        }

        #[gpui::test]
        fn should_focus_the_first_pane_of_a_tab_it_shows(cx: &mut TestAppContext) {
            let tabs = vec![tab(1, id(1), 0, Some(id(11))), split_tab(2, 1, 21, 22)];
            let panes = vec![
                shell_pane(11, id(1)),
                shell_pane(21, id(2)),
                shell_pane(22, id(2)),
            ];
            let (harness, cx) = Harness::open(tabs, panes, cx);

            harness.select(id(2), cx);

            let first = harness.pane(0, cx);
            let focused = cx.update(|window, cx| first.focus_handle(cx).is_focused(window));
            assert!(focused);
        }

        #[gpui::test]
        fn should_draw_a_split_in_both_themes(cx: &mut TestAppContext) {
            let tab = Tab {
                layout: Some(Layout::Split {
                    split: SplitDirection::Horizontal,
                    ratio: Ratio::HALF,
                    a: Box::new(Layout::single(id(7))),
                    b: Box::new(Layout::Split {
                        split: SplitDirection::Vertical,
                        ratio: Ratio::HALF,
                        a: Box::new(Layout::single(id(8))),
                        b: Box::new(Layout::single(id(9))),
                    }),
                }),
                ..tab(1, id(1), 0, None)
            };
            let panes = (7..=9).map(|n| shell_pane(n, id(1))).collect();
            let (harness, cx) = Harness::open(vec![tab], panes, cx);

            for preference in [ThemePreference::Light, ThemePreference::Dark] {
                cx.update(|_, cx| Theme::set_preference(preference, cx));
                harness.draw(cx);
            }

            assert_eq!(harness.shown(cx), [id(7), id(8), id(9)]);
        }
    }

    mod shortcuts {
        use super::*;

        /// Tabs 1, 2 and 3, at positions 0, 1 and 2, with panes 11, 21 + 22 and 31.
        fn three_tabs(cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
            let tabs = vec![
                tab(1, id(1), 0, Some(id(11))),
                split_tab(2, 1, 21, 22),
                tab(3, id(1), 2, Some(id(31))),
            ];
            let panes = vec![
                shell_pane(11, id(1)),
                shell_pane(21, id(2)),
                shell_pane(22, id(2)),
                shell_pane(31, id(3)),
            ];
            Harness::open(tabs, panes, cx)
        }

        mod tabs {
            use super::*;

            #[gpui::test]
            fn should_show_the_next_tab_and_wrap_to_the_first(cx: &mut TestAppContext) {
                let (harness, cx) = three_tabs(cx);

                cx.simulate_keystrokes("ctrl-pagedown ctrl-tab");
                assert_eq!(harness.selected(cx), Some(id(3)));

                cx.simulate_keystrokes("ctrl-pagedown");
                assert_eq!(harness.selected(cx), Some(id(1)));
            }

            #[gpui::test]
            fn should_show_the_previous_tab_and_wrap_to_the_last(cx: &mut TestAppContext) {
                let (harness, cx) = three_tabs(cx);

                cx.simulate_keystrokes("ctrl-pageup");
                assert_eq!(harness.selected(cx), Some(id(3)));

                cx.simulate_keystrokes("ctrl-shift-tab");
                assert_eq!(harness.selected(cx), Some(id(2)));
            }

            #[gpui::test]
            fn should_show_the_tab_by_its_number(cx: &mut TestAppContext) {
                let (harness, cx) = three_tabs(cx);

                cx.simulate_keystrokes("alt-3");

                assert_eq!(harness.selected(cx), Some(id(3)));
            }

            #[gpui::test]
            fn should_ignore_a_number_past_the_last_tab(cx: &mut TestAppContext) {
                let (harness, cx) = three_tabs(cx);

                cx.simulate_keystrokes("alt-2 alt-9");

                assert_eq!(harness.selected(cx), Some(id(2)));
            }

            #[gpui::test]
            fn should_keep_the_keyboard_on_a_tab_with_no_panes(cx: &mut TestAppContext) {
                let tabs = vec![tab(1, id(1), 0, None), tab(2, id(1), 1, Some(id(21)))];
                let (harness, cx) = Harness::open(tabs, vec![shell_pane(21, id(2))], cx);

                cx.simulate_keystrokes("ctrl-tab");

                assert_eq!(harness.selected(cx), Some(id(2)));
            }
        }

        mod panes {
            use super::*;

            #[gpui::test]
            fn should_focus_the_next_pane_and_wrap_to_the_first(cx: &mut TestAppContext) {
                let (harness, cx) = three_tabs(cx);
                cx.simulate_keystrokes("alt-2");

                cx.simulate_keystrokes("secondary-shift-down");
                assert_eq!(harness.focused(cx), Some(id(22)));

                cx.simulate_keystrokes("secondary-shift-down");
                assert_eq!(harness.focused(cx), Some(id(21)));
            }

            #[gpui::test]
            fn should_focus_the_previous_pane_and_wrap_to_the_last(cx: &mut TestAppContext) {
                let (harness, cx) = three_tabs(cx);
                cx.simulate_keystrokes("alt-2");

                cx.simulate_keystrokes("secondary-shift-up");
                assert_eq!(harness.focused(cx), Some(id(22)));

                cx.simulate_keystrokes("secondary-shift-up");
                assert_eq!(harness.focused(cx), Some(id(21)));
            }
        }
        mod pane_actions {
            use super::*;

            /// A split of `a` and `b` in `direction`, half each.
            fn halves(direction: SplitDirection, a: Layout, b: Layout) -> Layout {
                Layout::Split {
                    split: direction,
                    ratio: Ratio::HALF,
                    a: Box::new(a),
                    b: Box::new(b),
                }
            }

            #[gpui::test]
            fn should_open_a_tab_with_a_shell(cx: &mut TestAppContext) {
                let (harness, cx) = three_tabs(cx);

                cx.simulate_keystrokes("secondary-shift-t");

                assert_eq!(harness.selected(cx), Some(id(101)));
                assert_eq!(harness.focused(cx), Some(id(102)));
            }

            #[gpui::test]
            fn should_split_the_focused_pane_right(cx: &mut TestAppContext) {
                let (harness, cx) = three_tabs(cx);

                cx.simulate_keystrokes("secondary-shift-e");

                assert_eq!(
                    harness.api.layout(id(1), id(1)),
                    Some(halves(
                        SplitDirection::Horizontal,
                        Layout::single(id(11)),
                        Layout::single(id(101))
                    ))
                );
                assert_eq!(harness.focused(cx), Some(id(101)));
            }

            #[gpui::test]
            fn should_split_the_focused_pane_down(cx: &mut TestAppContext) {
                let (harness, cx) = three_tabs(cx);
                cx.simulate_keystrokes("alt-2 secondary-shift-down");

                cx.simulate_keystrokes("secondary-shift-o");

                assert_eq!(
                    harness.api.layout(id(1), id(2)),
                    Some(halves(
                        SplitDirection::Horizontal,
                        Layout::single(id(21)),
                        halves(
                            SplitDirection::Vertical,
                            Layout::single(id(22)),
                            Layout::single(id(101))
                        )
                    ))
                );
            }

            #[gpui::test]
            fn should_ask_before_closing_the_focused_running_pane(cx: &mut TestAppContext) {
                let (harness, cx) = three_tabs(cx);
                cx.simulate_keystrokes("alt-2 secondary-shift-down");

                cx.simulate_keystrokes("secondary-shift-w");

                assert_eq!(harness.closing(cx), Some(id(22)));
                assert_eq!(harness.closed(), []);
            }

            #[gpui::test]
            fn should_close_the_focused_exited_pane_at_once(cx: &mut TestAppContext) {
                let tabs = vec![tab(1, id(1), 0, Some(id(11)))];
                let pane = Pane {
                    state: AgentState::Exited,
                    ..shell_pane(11, id(1))
                };
                let (harness, cx) = Harness::open(tabs, vec![pane], cx);

                cx.simulate_keystrokes("secondary-shift-w");

                assert_eq!(harness.closed(), [id(11)]);
            }

            #[gpui::test]
            fn should_do_nothing_to_panes_on_a_tab_with_none(cx: &mut TestAppContext) {
                let (harness, cx) = Harness::open(vec![tab(1, id(1), 0, None)], vec![], cx);

                cx.simulate_keystrokes("secondary-shift-e secondary-shift-w");

                assert_eq!(harness.api.layout(id(1), id(1)), None);
                assert_eq!(harness.closed(), []);
            }
        }
    }

    mod new_tab {
        use super::*;

        fn one_tab(cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
            let tabs = vec![tab(1, id(1), 0, Some(id(11)))];
            Harness::open(tabs, vec![shell_pane(11, id(1))], cx)
        }

        #[gpui::test]
        fn should_open_a_tab_with_a_shell_and_show_it(cx: &mut TestAppContext) {
            let (harness, cx) = one_tab(cx);

            harness.act(WorkspaceView::new_tab, cx);

            // The fake makes the tab first, then its pane.
            assert_eq!(harness.selected(cx), Some(id(101)));
            assert_eq!(harness.shown(cx), [id(102)]);
            assert_eq!(harness.focused(cx), Some(id(102)));
        }

        /// Two panes side by side in tab 1: 11 in `/w/web`, 12 in `/srv/notes`, each
        /// launched in `/w`.
        fn two_panes(cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
            let panes = vec![
                Pane {
                    folder: "/w/web".into(),
                    ..shell_pane(11, id(1))
                },
                Pane {
                    folder: "/srv/notes".into(),
                    ..shell_pane(12, id(1))
                },
            ];
            Harness::open(vec![split_tab(1, 0, 11, 12)], panes, cx)
        }

        /// The shell the new tab shows started in.
        fn started_in(harness: &Harness, cx: &mut VisualTestContext) -> String {
            harness
                .pane(0, cx)
                .read_with(cx, |pane, _| pane.pane().cwd.clone())
        }

        #[gpui::test]
        fn should_start_the_shell_in_the_focused_panes_current_folder(cx: &mut TestAppContext) {
            let (harness, cx) = two_panes(cx);
            let second = harness.pane(1, cx);
            cx.update(|window, cx| window.focus(&second.focus_handle(cx), cx));

            harness.act(WorkspaceView::new_tab, cx);

            assert_eq!(started_in(&harness, cx), "/srv/notes");
        }

        #[gpui::test]
        fn should_start_the_shell_where_the_pane_that_last_had_the_keyboard_is(
            cx: &mut TestAppContext,
        ) {
            let (harness, cx) = two_panes(cx);
            // Focus events need an active window.
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked();
            let second = harness.pane(1, cx);
            cx.update(|window, cx| window.focus(&second.focus_handle(cx), cx));
            harness.draw(cx);
            // The keyboard leaves the panes, as for a button in the top bar.
            let view = harness.view.clone();
            cx.update(|window, cx| window.focus(&view.read(cx).focus.clone(), cx));
            harness.draw(cx);

            harness.act(WorkspaceView::new_tab, cx);

            assert_eq!(started_in(&harness, cx), "/srv/notes");
        }

        #[gpui::test]
        fn should_open_one_in_home_when_the_workspace_has_none(cx: &mut TestAppContext) {
            let (harness, cx) = Harness::open(vec![], vec![], cx);

            assert_eq!(harness.selected(cx), Some(id(101)));
            assert_eq!(harness.shown(cx), [id(102)]);
            assert_eq!(started_in(&harness, cx), home_folder());
        }

        #[gpui::test]
        fn should_know_each_panes_folder_once_in_layout_order(cx: &mut TestAppContext) {
            let (harness, cx) = two_panes(cx);

            let folders = harness.view.read_with(cx, |view, _| view.pane_folders());

            assert_eq!(folders, ["/w/web", "/srv/notes"]);
        }

        #[gpui::test]
        fn should_leave_the_workspace_empty_once_its_last_tab_closes(cx: &mut TestAppContext) {
            let pane = Pane {
                state: AgentState::Exited,
                ..shell_pane(11, id(1))
            };
            let (harness, cx) = Harness::open(vec![tab(1, id(1), 0, Some(id(11)))], vec![pane], cx);

            cx.simulate_keystrokes("secondary-shift-w");

            assert_eq!(harness.selected(cx), None);
        }

        #[gpui::test]
        fn should_keep_the_tab_shown_when_one_cant_open(cx: &mut TestAppContext) {
            let (harness, cx) = one_tab(cx);
            harness.api.fail_next("no such dir");

            harness.act(WorkspaceView::new_tab, cx);

            assert_eq!(harness.selected(cx), Some(id(1)));
            harness.draw(cx);
        }
    }

    mod pane_menu {
        use agentdeck_core::AgentState;

        use super::*;

        fn one_pane(
            state: AgentState,
            cx: &mut TestAppContext,
        ) -> (Harness, &mut VisualTestContext) {
            let pane = Pane {
                state,
                ..shell_pane(7, id(1))
            };
            Harness::open(vec![tab(1, id(1), 0, Some(id(7)))], vec![pane], cx)
        }

        fn split(direction: SplitDirection, a: u32, b: u32) -> Layout {
            Layout::Split {
                split: direction,
                ratio: Ratio::HALF,
                a: Box::new(Layout::single(id(a))),
                b: Box::new(Layout::single(id(b))),
            }
        }

        mod split {
            use super::*;

            #[gpui::test]
            fn should_split_right_with_a_shell_in_the_panes_current_folder(
                cx: &mut TestAppContext,
            ) {
                let pane = Pane {
                    folder: "/w/web".into(),
                    ..shell_pane(7, id(1))
                };
                let (harness, cx) =
                    Harness::open(vec![tab(1, id(1), 0, Some(id(7)))], vec![pane], cx);

                harness.request(0, PaneRequest::Split(SplitDirection::Horizontal), cx);

                assert_eq!(
                    harness.api.layout(id(1), id(1)),
                    Some(split(SplitDirection::Horizontal, 7, 101))
                );
                assert_eq!(harness.shown(cx), [id(7), id(101)]);
                let cwd = harness
                    .pane(1, cx)
                    .read_with(cx, |pane, _| pane.pane().cwd.clone());
                assert_eq!(cwd, "/w/web");
            }

            #[gpui::test]
            fn should_split_down(cx: &mut TestAppContext) {
                let (harness, cx) = one_pane(AgentState::Idle, cx);

                harness.request(0, PaneRequest::Split(SplitDirection::Vertical), cx);

                assert_eq!(
                    harness.api.layout(id(1), id(1)),
                    Some(split(SplitDirection::Vertical, 7, 101))
                );
            }

            #[gpui::test]
            fn should_focus_the_new_pane(cx: &mut TestAppContext) {
                let (harness, cx) = one_pane(AgentState::Idle, cx);

                harness.request(0, PaneRequest::Split(SplitDirection::Horizontal), cx);

                assert_eq!(harness.focused(cx), Some(id(101)));
            }

            #[gpui::test]
            fn should_keep_the_layout_when_the_split_fails(cx: &mut TestAppContext) {
                let (harness, cx) = one_pane(AgentState::Idle, cx);
                harness.api.fail_next("refused");

                harness.request(0, PaneRequest::Split(SplitDirection::Horizontal), cx);

                assert_eq!(harness.shown(cx), [id(7)]);
                harness.draw(cx);
            }
        }

        mod copy_id {
            use super::*;

            #[gpui::test]
            fn should_copy_the_panes_id_and_say_so(cx: &mut TestAppContext) {
                let (harness, cx) = one_pane(AgentState::Idle, cx);

                harness.request(0, PaneRequest::CopyId, cx);

                let copied = cx.read_from_clipboard().and_then(|item| item.text());
                assert_eq!(copied, Some(id::<PaneId>(7).to_string()));
                let shown = cx.update(|_, cx| crate::notice::shown(cx));
                let toast = shown.last().expect("a toast");
                assert_eq!(toast.title, "Copied pane id");
                assert_eq!(toast.description, None);
            }

            #[gpui::test]
            fn should_copy_an_exited_panes_id_too(cx: &mut TestAppContext) {
                let (harness, cx) = one_pane(AgentState::Exited, cx);

                harness.request(0, PaneRequest::CopyId, cx);

                let copied = cx.read_from_clipboard().and_then(|item| item.text());
                assert_eq!(copied, Some(id::<PaneId>(7).to_string()));
                assert!(harness.closed().is_empty());
            }
        }

        mod close {
            use super::*;

            #[gpui::test]
            fn should_close_an_exited_pane_at_once(cx: &mut TestAppContext) {
                let (harness, cx) = one_pane(AgentState::Exited, cx);

                harness.request(0, PaneRequest::Close, cx);

                assert_eq!(harness.closed(), [id(7)]);
                assert_eq!(harness.closing(cx), None);
                assert!(harness.shown(cx).is_empty());
            }

            #[gpui::test]
            fn should_close_a_pane_once_however_often_asked(cx: &mut TestAppContext) {
                let (harness, cx) = one_pane(AgentState::Exited, cx);
                let pane = harness.pane(0, cx);

                // Asked again before the first close finishes, as a slow daemon invites.
                pane.update(cx, |pane, cx| {
                    pane.request(PaneRequest::Close, cx);
                    pane.request(PaneRequest::Close, cx);
                });
                cx.run_until_parked();

                assert_eq!(harness.closed(), [id(7)]);
            }

            #[gpui::test]
            fn should_dim_a_pane_while_it_closes(cx: &mut TestAppContext) {
                let (harness, cx) = one_pane(AgentState::Exited, cx);
                let pane = harness.pane(0, cx);

                pane.update(cx, |pane, cx| pane.request(PaneRequest::Close, cx));

                assert!(pane.read_with(cx, |pane, _| pane.is_closing()));
                harness.draw(cx);
            }

            #[gpui::test]
            fn should_give_its_sibling_the_space(cx: &mut TestAppContext) {
                let panes = vec![
                    Pane {
                        state: AgentState::Exited,
                        ..shell_pane(7, id(1))
                    },
                    shell_pane(8, id(1)),
                ];
                let (harness, cx) = Harness::open(vec![split_tab(1, 0, 7, 8)], panes, cx);

                harness.request(0, PaneRequest::Close, cx);

                assert_eq!(
                    harness.api.layout(id(1), id(1)),
                    Some(Layout::single(id(8)))
                );
                assert_eq!(harness.shown(cx), [id(8)]);
            }

            #[gpui::test]
            fn should_take_the_tab_with_its_last_pane(cx: &mut TestAppContext) {
                let tabs = vec![
                    tab(1, id(1), 0, Some(id(11))),
                    tab(2, id(1), 1, Some(id(21))),
                ];
                let panes = vec![
                    shell_pane(11, id(1)),
                    Pane {
                        state: AgentState::Exited,
                        ..shell_pane(21, id(2))
                    },
                ];
                let (harness, cx) = Harness::open(tabs, panes, cx);
                harness.select(id(2), cx);

                harness.request(0, PaneRequest::Close, cx);

                assert_eq!(harness.selected(cx), Some(id(1)));
                assert_eq!(harness.shown(cx), [id(11)]);
            }

            #[gpui::test]
            fn should_ask_before_closing_a_running_pane(cx: &mut TestAppContext) {
                let (harness, cx) = one_pane(AgentState::Working, cx);

                harness.request(0, PaneRequest::Close, cx);

                assert_eq!(harness.closed(), []);
                assert_eq!(harness.closing(cx), Some(id(7)));
                harness.draw(cx);
            }

            #[gpui::test]
            fn should_close_a_running_pane_once_confirmed(cx: &mut TestAppContext) {
                let (harness, cx) = one_pane(AgentState::Working, cx);
                harness.request(0, PaneRequest::Close, cx);

                harness.act(WorkspaceView::confirm_close, cx);

                assert_eq!(harness.closed(), [id(7)]);
                assert_eq!(harness.closing(cx), None);
            }

            #[gpui::test]
            fn should_keep_a_running_pane_when_cancelled(cx: &mut TestAppContext) {
                let (harness, cx) = one_pane(AgentState::Working, cx);
                harness.request(0, PaneRequest::Close, cx);

                // What the dialog's Cancel and Escape do.
                harness.act(|view, window, cx| view.close_dialog.close(window, cx), cx);

                assert_eq!(harness.closed(), []);
                assert_eq!(harness.closing(cx), None);
                assert_eq!(harness.shown(cx), [id(7)]);
            }

            #[gpui::test]
            fn should_close_a_running_pane_on_enter(cx: &mut TestAppContext) {
                let (harness, cx) = one_pane(AgentState::Working, cx);
                harness.request(0, PaneRequest::Close, cx);
                harness.draw(cx);

                cx.simulate_keystrokes("enter");
                cx.run_until_parked();

                assert_eq!(harness.closed(), [id(7)]);
                assert_eq!(harness.closing(cx), None);
            }

            #[gpui::test]
            fn should_keep_a_running_pane_on_enter_on_the_focused_cancel(cx: &mut TestAppContext) {
                let (harness, cx) = one_pane(AgentState::Working, cx);
                harness.request(0, PaneRequest::Close, cx);
                harness.draw(cx);

                press_and_release(cx, "tab");
                press_and_release(cx, "enter");

                assert_eq!(harness.closed(), []);
                assert_eq!(harness.closing(cx), None);
                assert_eq!(harness.shown(cx), [id(7)]);
            }

            #[gpui::test]
            fn should_close_a_running_pane_once_on_enter_on_the_focused_action(
                cx: &mut TestAppContext,
            ) {
                let (harness, cx) = one_pane(AgentState::Working, cx);
                harness.request(0, PaneRequest::Close, cx);
                harness.draw(cx);

                press_and_release(cx, "tab");
                press_and_release(cx, "tab");
                press_and_release(cx, "enter");

                assert_eq!(harness.closed(), [id(7)]);
                assert_eq!(harness.closing(cx), None);
            }

            #[gpui::test]
            fn should_keep_a_running_pane_on_escape(cx: &mut TestAppContext) {
                let (harness, cx) = one_pane(AgentState::Working, cx);
                harness.request(0, PaneRequest::Close, cx);
                harness.draw(cx);

                cx.simulate_keystrokes("escape");
                cx.run_until_parked();

                assert_eq!(harness.closed(), []);
                assert_eq!(harness.closing(cx), None);
                assert_eq!(harness.shown(cx), [id(7)]);
            }
        }
    }

    mod canvas {
        use gpui::{Modifiers, MouseButton};

        use super::*;
        use crate::overview::fixtures::channel;
        use crate::rename::Subject;

        /// `impl` in pane 7, in tab 1 beside a shell, pane 8, and `codex` in pane 9, in tab 2,
        /// each with its place; the Canvas shown, drawn only as often as it asks to be.
        fn open(cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
            let agent = |n: u32, name: &str| Pane {
                agent: Some(Agent::Claude),
                kind: PaneKind::Agent,
                name: Some(name.into()),
                ..shell_pane(n, id(1))
            };
            let codex = Pane {
                tab_id: id(2),
                ..agent(9, "codex")
            };
            let tabs = vec![split_tab(1, 0, 7, 8), tab(2, id(1), 1, Some(id(9)))];
            let panes = vec![agent(7, "impl"), shell_pane(8, id(1)), codex];
            // Zoomed out, so its agents are cards.
            let out = crate::canvas::Camera {
                zoom: 0.5,
                ..Default::default()
            };
            cx.update(|cx| gui_state::update(cx, |state| state.set_camera(id(1), Some(out))));
            let (harness, cx) = Harness::open(tabs, panes, cx);
            let node = |pane: u32, y| CanvasNode {
                pane: Some(id(pane)),
                channel: None,
                x: 0.,
                y,
            };
            harness
                .api
                .set_canvas(id(1), vec![node(7, 0.), node(9, 440.)]);
            harness.act(
                |view, window, cx| view.set_side(Side::Canvas, window, cx),
                cx,
            );
            (harness, cx)
        }

        fn settle(harness: &Harness, cx: &mut VisualTestContext) {
            for _ in 0..2 {
                harness.draw(cx);
                cx.run_until_parked();
            }
        }

        /// Picks `item` in the menu a right-click on `card` opens.
        fn pick(
            harness: &Harness,
            card: &'static str,
            item: &'static str,
            cx: &mut VisualTestContext,
        ) {
            let at = cx.debug_bounds(card).expect(card).center();
            cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
            settle(harness, cx);
            let at = cx.debug_bounds(item).expect(item).center();
            cx.simulate_click(at, Modifiers::none());
            settle(harness, cx);
        }

        #[gpui::test]
        fn should_show_a_card_per_agent_and_no_pane(cx: &mut TestAppContext) {
            let (harness, cx) = open(cx);

            assert!(cx.debug_bounds("card impl").is_some());
            assert!(cx.debug_bounds("card codex").is_some());
            assert!(harness.shown(cx).is_empty());
            assert_eq!(harness.focused(cx), None);
        }

        #[gpui::test]
        fn should_show_a_cards_pane_focused_in_its_tab(cx: &mut TestAppContext) {
            let (harness, cx) = open(cx);

            pick(&harness, "card codex", "menu Show in Panes", cx);

            assert_eq!(
                harness.view.read_with(cx, |view, _| view.side()),
                Side::Panes
            );
            assert_eq!(harness.selected(cx), Some(id(2)));
            assert_eq!(harness.focused(cx), Some(id(9)));
        }

        #[gpui::test]
        fn should_open_rename_agent_from_a_card_or_a_panes_menu(cx: &mut TestAppContext) {
            let (harness, cx) = open(cx);
            let naming = |cx: &mut VisualTestContext| {
                let dialog = harness.view.read_with(cx, |view, _| view.rename.clone());
                dialog.read_with(cx, |dialog, cx| dialog.naming(cx))
            };

            pick(&harness, "card impl", "menu Rename agent", cx);
            assert_eq!(naming(cx), Some((Subject::Agent(id(7)), "impl".into())));
            cx.simulate_keystrokes("escape");
            settle(&harness, cx);
            assert_eq!(naming(cx), None);

            harness.act(
                |view, window, cx| view.set_side(Side::Panes, window, cx),
                cx,
            );
            harness.request(0, PaneRequest::Rename, cx);
            assert_eq!(naming(cx), Some((Subject::Agent(id(7)), "impl".into())));
        }

        #[gpui::test]
        fn should_mark_an_orchestrator_from_a_card_or_a_panes_menu(cx: &mut TestAppContext) {
            let (harness, cx) = open(cx);
            let marked = || harness.api.marked_agents.lock().unwrap().clone();

            pick(&harness, "card impl", "menu Make orchestrator", cx);
            assert_eq!(marked(), [(id(7), true)]);

            harness.act(
                |view, window, cx| view.set_side(Side::Panes, window, cx),
                cx,
            );
            harness.request(0, PaneRequest::Orchestrate(false), cx);
            assert_eq!(marked(), [(id(7), true), (id(7), false)]);
        }

        #[gpui::test]
        fn should_toast_a_mark_that_fails(cx: &mut TestAppContext) {
            let (harness, cx) = open(cx);

            for (on, title) in [
                (true, "Couldn't make impl an orchestrator"),
                (false, "Couldn't remove impl as an orchestrator"),
            ] {
                harness.api.fail_next("no daemon");
                harness.act(
                    |view, window, cx| {
                        view.on_card(id(7), CardAction::Orchestrate(on), window, cx);
                    },
                    cx,
                );
                settle(&harness, cx);

                let shown = cx.update(|_, cx| crate::notice::shown(cx));
                let shown = shown.last().map(|notice| notice.title.to_string());
                assert_eq!(shown.as_deref(), Some(title));
            }
        }

        #[gpui::test]
        fn should_badge_an_orchestrator_in_focus_and_not_among_the_panes(cx: &mut TestAppContext) {
            let (harness, cx) = open(cx);
            pick(&harness, "card impl", "menu Make orchestrator", cx);
            harness.act(|view, window, cx| view.reread(window, cx), cx);
            settle(&harness, cx);

            harness.act(
                |view, window, cx| view.set_side(Side::Panes, window, cx),
                cx,
            );
            settle(&harness, cx);
            assert!(cx.debug_bounds("orchestrator badge").is_none());

            harness.act(
                |view, window, cx| {
                    view.set_side(Side::Canvas, window, cx);
                    view.focus_on(&[id(7)], window, cx);
                },
                cx,
            );
            settle(&harness, cx);
            assert!(cx.debug_bounds("orchestrator badge").is_some());
        }

        #[gpui::test]
        fn should_close_a_cards_pane_after_asking(cx: &mut TestAppContext) {
            let (harness, cx) = open(cx);

            // Its tab was never shown, so it has no view of its own to name it.
            pick(&harness, "card codex", "menu Close pane", cx);
            assert_eq!(harness.closing(cx), Some(id(9)));
            assert!(harness.closed().is_empty());

            harness.act(|view, window, cx| view.confirm_close(window, cx), cx);
            settle(&harness, cx);
            assert_eq!(harness.closed(), [id(9)]);
            assert!(cx.debug_bounds("card codex").is_none());
        }

        #[gpui::test]
        fn should_keep_showing_when_an_agent_is_launched_and_select_it(cx: &mut TestAppContext) {
            let (harness, cx) = open(cx);

            harness.act(
                |view, window, cx| view.show_launched(id(2), id(9), window, cx),
                cx,
            );

            assert_eq!(
                harness.view.read_with(cx, |view, _| view.side()),
                Side::Canvas
            );
            let canvas = harness.view.read_with(cx, |view, _| view.canvas.clone());
            assert_eq!(
                canvas.read_with(cx, |canvas, _| canvas.selected()),
                Some(Node::Agent(id(9)))
            );
        }

        #[gpui::test]
        fn should_rename_or_delete_a_channel_from_its_hub(cx: &mut TestAppContext) {
            let (harness, cx) = open(cx);
            let snapshot = Snapshot {
                channels: vec![channel(5, id(1), "review", false)],
                ..Snapshot::default()
            };
            harness.api.set(snapshot.clone());
            harness.act(
                |view, window, cx| view.set_snapshot(snapshot, window, cx),
                cx,
            );
            settle(&harness, cx);

            pick(&harness, "hub review", "menu Rename channel", cx);
            let naming = harness
                .view
                .read_with(cx, |view, cx| view.rename.read(cx).naming(cx));
            let review = Subject::Channel(id(5));
            assert_eq!(naming, Some((review, "review".into())));
            cx.simulate_keystrokes("escape");
            settle(&harness, cx);

            pick(&harness, "hub review", "menu Delete channel", cx);
            let dialog = (harness.view).read_with(cx, |view, _| view.delete_channel.clone());
            assert_eq!(
                dialog.read_with(cx, |dialog, _| dialog.asking()),
                Some(id(5))
            );
            let deleted = || harness.api.deleted_channels.lock().unwrap().clone();
            assert!(deleted().is_empty());
            cx.update(|window, cx| dialog.update(cx, |d, cx| d.delete(window, cx)));
            settle(&harness, cx);
            assert_eq!(deleted(), [id(5)]);
            assert_eq!(dialog.read_with(cx, |dialog, _| dialog.asking()), None);
        }

        #[gpui::test]
        fn should_ask_before_letting_codex_post(cx: &mut TestAppContext) {
            let (harness, cx) = open(cx);
            let snapshot = Snapshot {
                codex_rule: Some(crate::api::fake::codex_rule(false)),
                ..Snapshot::default()
            };
            harness.act(
                |view, window, cx| {
                    view.set_snapshot(snapshot, window, cx);
                    view.on_canvas_request(&CanvasRequest::AllowCodex, window, cx);
                },
                cx,
            );
            settle(&harness, cx);

            let dialog = (harness.view).read_with(cx, |view, _| view.codex_rule.clone());
            assert!(dialog.read_with(cx, |dialog, _| dialog.is_open()));
            assert_eq!(harness.api.codex_rules_added(), 0);
        }

        mod focus {
            use agentdeck_client::ws::Outgoing;
            use agentdeck_core::ws::ClientMessage;

            use super::*;

            fn focus(harness: &Harness, panes: &[u32], cx: &mut VisualTestContext) {
                let panes: Vec<PaneId> = panes.iter().map(|n| id(*n)).collect();
                harness.act(|view, window, cx| view.focus_on(&panes, window, cx), cx);
                settle(harness, cx);
            }

            fn canvas_has_keyboard(harness: &Harness, cx: &mut VisualTestContext) -> bool {
                let canvas = harness.view.read_with(cx, |view, _| view.canvas.clone());
                cx.update(|window, cx| canvas.focus_handle(cx).is_focused(window))
            }

            /// How many panes were attached since it was last asked, less those detached.
            fn attached(harness: &mut Harness) -> i32 {
                let mut attached = 0;
                while let Ok(sent) = harness.remote.sent.try_recv() {
                    attached += match sent {
                        Outgoing::Message(ClientMessage::Attach { .. }) => 1,
                        Outgoing::Message(ClientMessage::Detach { .. }) => -1,
                        _ => 0,
                    };
                }
                attached
            }

            #[gpui::test]
            fn should_show_the_agents_side_by_side_in_the_canvass_place(cx: &mut TestAppContext) {
                let (harness, cx) = open(cx);

                focus(&harness, &[9, 7], cx);

                assert_eq!(harness.shown(cx), [id(7), id(9)], "in tab and layout order");
                assert_eq!(harness.focused(cx), Some(id(7)));
                assert!(cx.debug_bounds("canvas").is_none());
                assert!(cx.debug_bounds("back to canvas").is_some());
                assert_eq!(
                    harness.view.read_with(cx, |view, _| view.side()),
                    Side::Canvas
                );
                assert_eq!(
                    harness.selected(cx),
                    Some(id(1)),
                    "the tabs stay as they are"
                );
            }

            #[gpui::test]
            fn should_go_back_to_the_canvas_as_it_was_left(cx: &mut TestAppContext) {
                let (harness, cx) = open(cx);
                let card = cx.debug_bounds("card codex").expect("a card").center();
                cx.simulate_click(card, Modifiers::none());
                settle(&harness, cx);
                focus(&harness, &[9], cx);

                harness.act(|view, window, cx| view.leave_focus(window, cx), cx);
                settle(&harness, cx);

                assert!(harness.shown(cx).is_empty());
                assert!(cx.debug_bounds("card codex").is_some());
                let selected = (harness.view).read_with(cx, |view, cx| view.selected_on_canvas(cx));
                assert_eq!(selected, Some(Node::Agent(id(9))));
                assert!(canvas_has_keyboard(&harness, cx));
            }

            #[gpui::test]
            fn should_attach_each_pane_once_and_only_while_it_shows(cx: &mut TestAppContext) {
                let (mut harness, cx) = open(cx);
                attached(&mut harness);

                focus(&harness, &[7, 9], cx);
                assert_eq!(attached(&mut harness), 1, "7 is in the tab shown");
                harness.act(|view, window, cx| view.leave_focus(window, cx), cx);
                assert_eq!(attached(&mut harness), -1);
            }

            #[gpui::test]
            fn should_let_go_of_a_pane_that_is_closed_and_end_with_the_last(
                cx: &mut TestAppContext,
            ) {
                let (harness, cx) = open(cx);
                let close = |n: u32, cx: &mut VisualTestContext| {
                    let at = PaneAt {
                        workspace: id(1),
                        tab: id(if n == 9 { 2 } else { 1 }),
                        pane: id(n),
                    };
                    harness.act(|view, window, cx| view.close_pane(at, window, cx), cx);
                    settle(&harness, cx);
                };
                focus(&harness, &[7, 9], cx);

                close(7, cx);
                assert_eq!(harness.shown(cx), [id(9)]);
                assert_eq!(
                    harness.focused(cx),
                    Some(id(9)),
                    "the next has the keyboard"
                );
                close(9, cx);
                assert!(harness.shown(cx).is_empty());
                assert!(cx.debug_bounds("canvas").is_some());
                assert!(canvas_has_keyboard(&harness, cx));
            }

            #[gpui::test]
            fn should_end_when_another_side_shows(cx: &mut TestAppContext) {
                let (harness, cx) = open(cx);
                focus(&harness, &[9], cx);

                for side in [Side::Panes, Side::Canvas] {
                    harness.act(|view, window, cx| view.set_side(side, window, cx), cx);
                    settle(&harness, cx);
                }

                assert!(harness.shown(cx).is_empty());
                assert!(cx.debug_bounds("canvas").is_some());
            }

            #[gpui::test]
            fn should_restart_an_agent_in_place(cx: &mut TestAppContext) {
                let (harness, cx) = open(cx);
                focus(&harness, &[9], cx);
                let before = harness.pane(0, cx);
                before.update(cx, |pane, _| {
                    assert_eq!(pane.id(), id(9));
                });
                harness.deliver(
                    ServerMessage::Exit {
                        pane: id(9),
                        code: Some(0),
                    },
                    cx,
                );

                harness.request(0, PaneRequest::RestartAgent, cx);
                settle(&harness, cx);

                assert_ne!(harness.pane(0, cx), before, "it attaches the new process");
                assert_eq!(harness.focused(cx), Some(id(9)));
                assert_eq!(
                    harness.selected(cx),
                    Some(id(1)),
                    "the tabs stay as they are"
                );
            }

            #[gpui::test]
            fn should_show_a_channel_it_is_told_to(cx: &mut TestAppContext) {
                let (harness, cx) = open(cx);
                let snapshot = Snapshot {
                    channels: vec![channel(5, id(1), "review", false)],
                    ..Snapshot::default()
                };
                harness.act(
                    |view, window, cx| view.set_snapshot(snapshot, window, cx),
                    cx,
                );
                focus(&harness, &[9], cx);

                harness.act(|view, window, cx| view.show_channel(id(5), window, cx), cx);
                settle(&harness, cx);

                assert!(harness.shown(cx).is_empty());
                assert!(cx.debug_bounds("detail panel").is_some());
            }

            #[gpui::test]
            fn should_name_the_channels_of_an_agent_alone(cx: &mut TestAppContext) {
                let (harness, cx) = open(cx);
                let member = agentdeck_client::types::ChannelMember {
                    pane: id(9),
                    role: agentdeck_core::ChannelRole::Member,
                    name: "codex".into(),
                };
                let review = agentdeck_client::types::Channel {
                    members: vec![member],
                    ..channel(5, id(1), "review", false)
                };
                let snapshot = Snapshot {
                    channels: vec![review, channel(6, id(1), "plan", false)],
                    ..Snapshot::default()
                };
                harness.act(
                    |view, window, cx| view.set_snapshot(snapshot, window, cx),
                    cx,
                );

                focus(&harness, &[9], cx);
                assert!(cx.debug_bounds("chip review").is_some());
                assert!(cx.debug_bounds("chip plan").is_none());
                focus(&harness, &[7, 9], cx);
                assert!(cx.debug_bounds("chip review").is_none());
            }

            #[gpui::test]
            fn should_ring_a_blocked_agent_without_resizing_it(cx: &mut TestAppContext) {
                let (harness, cx) = open(cx);
                focus(&harness, &[7], cx);
                let before = cx.debug_bounds("pane terminal").expect("a terminal");
                assert!(cx.debug_bounds("pane ring").is_none());

                harness.deliver(
                    ServerMessage::State {
                        pane: id(7),
                        state: AgentState::Blocked,
                    },
                    cx,
                );
                settle(&harness, cx);

                assert!(cx.debug_bounds("pane ring").is_some());
                assert_eq!(cx.debug_bounds("pane terminal"), Some(before));
            }
        }

        #[gpui::test]
        fn should_name_the_agents_it_has(cx: &mut TestAppContext) {
            let (harness, cx) = open(cx);

            let names = harness.view.read_with(cx, |view, _| view.agent_names());

            assert_eq!(names, ["impl", "codex"]);
        }
    }

    mod exited_agent {
        use agentdeck_core::{Agent, PaneKind};

        use super::*;

        fn claude(state: AgentState) -> Pane {
            Pane {
                kind: PaneKind::Agent,
                agent: Some(Agent::Claude),
                argv: vec!["claude".into()],
                state,
                exit_code: (state == AgentState::Exited).then_some(0),
                ..shell_pane(7, id(1))
            }
        }

        fn open(pane: Pane, cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
            Harness::open(vec![tab(1, id(1), 0, Some(id(7)))], vec![pane], cx)
        }

        fn offers_both(harness: &Harness, cx: &mut VisualTestContext) -> (bool, bool) {
            harness.draw(cx);
            (
                cx.debug_bounds("Restart agent").is_some(),
                cx.debug_bounds("Open shell").is_some(),
            )
        }

        #[gpui::test]
        fn should_offer_restart_agent_and_open_shell_once_the_agent_exits(cx: &mut TestAppContext) {
            let (harness, cx) = open(claude(AgentState::Idle), cx);
            assert_eq!(offers_both(&harness, cx), (false, false));

            harness.deliver(
                ServerMessage::Exit {
                    pane: id(7),
                    code: Some(0),
                },
                cx,
            );

            assert_eq!(offers_both(&harness, cx), (true, true));
            let title = harness.pane(0, cx).read_with(cx, |pane, _| pane.title());
            assert_eq!(title, "Agent exited");
        }

        #[gpui::test]
        fn should_restart_the_agent_in_a_fresh_view_and_focus_it(cx: &mut TestAppContext) {
            let (harness, cx) = open(claude(AgentState::Exited), cx);
            let before = harness.pane(0, cx).entity_id();

            harness.request(0, PaneRequest::RestartAgent, cx);

            assert_eq!(
                *harness.api.respawned.lock().unwrap(),
                [(id(7), PaneRun::Agent)]
            );
            assert_ne!(harness.pane(0, cx).entity_id(), before, "attached afresh");
            assert_eq!(harness.focused(cx), Some(id(7)));
            assert_eq!(offers_both(&harness, cx), (false, false));
        }

        #[gpui::test]
        fn should_turn_the_pane_into_a_shell(cx: &mut TestAppContext) {
            let (harness, cx) = open(claude(AgentState::Exited), cx);

            harness.request(0, PaneRequest::OpenShell, cx);

            assert_eq!(
                *harness.api.respawned.lock().unwrap(),
                [(id(7), PaneRun::Shell)]
            );
            let pane = harness
                .pane(0, cx)
                .read_with(cx, |pane, _| pane.pane().clone());
            assert_eq!((pane.kind, pane.agent), (PaneKind::Shell, None));
            assert_eq!(harness.focused(cx), Some(id(7)));
        }

        #[gpui::test]
        fn should_toast_why_a_restart_failed(cx: &mut TestAppContext) {
            let (harness, cx) = open(claude(AgentState::Exited), cx);
            let before = harness.pane(0, cx).entity_id();
            harness
                .api
                .fail_next("`claude` isn't on agentdeckd's PATH.");

            harness.request(0, PaneRequest::RestartAgent, cx);

            let shown = cx.update(|_, cx| crate::notice::shown(cx));
            let toast = shown.last().expect("a toast");
            assert_eq!(toast.title, "Couldn't restart Claude Code");
            assert_eq!(harness.pane(0, cx).entity_id(), before);
        }

        #[gpui::test]
        fn should_attach_afresh_a_pane_another_client_started_again(cx: &mut TestAppContext) {
            let (harness, cx) = open(claude(AgentState::Exited), cx);
            let before = harness.pane(0, cx).entity_id();
            harness.api.set_panes(vec![claude(AgentState::Unknown)]);

            harness.changed(Changed::Pane, cx);

            assert_ne!(harness.pane(0, cx).entity_id(), before);
        }

        #[gpui::test]
        fn should_offer_neither_for_an_exited_shell(cx: &mut TestAppContext) {
            let shell = Pane {
                state: AgentState::Exited,
                ..shell_pane(7, id(1))
            };
            let (harness, cx) = open(shell, cx);

            assert_eq!(offers_both(&harness, cx), (false, false));
        }
    }

    mod header {
        use super::*;

        fn one_pane(pane: Pane, cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
            let shown = pane.id;
            Harness::open(vec![tab(1, id(1), 0, Some(shown))], vec![pane], cx)
        }

        #[gpui::test]
        fn should_title_a_pane_from_its_terminal(cx: &mut TestAppContext) {
            let (harness, cx) = one_pane(shell_pane(7, id(1)), cx);

            // The pane's terminal attaches on the connection's first channel.
            harness.deliver(
                ServerMessage::Attached {
                    channel: 1,
                    pane: id(7),
                    cols: 80,
                    rows: 24,
                    title: "✳ Claude Code".into(),
                    state: AgentState::Idle,
                },
                cx,
            );

            let title = harness.pane(0, cx).read_with(cx, |pane, _| pane.title());
            assert_eq!(title, "✳ Claude Code");
        }

        #[gpui::test]
        fn should_follow_state_broadcasts_between_reads(cx: &mut TestAppContext) {
            let (harness, cx) = one_pane(shell_pane(7, id(1)), cx);

            harness.deliver(
                ServerMessage::State {
                    pane: id(7),
                    state: AgentState::Blocked,
                },
                cx,
            );

            let state = harness
                .pane(0, cx)
                .read_with(cx, |pane, _| pane.pane().state);
            assert_eq!(state, AgentState::Blocked);
        }

        #[gpui::test]
        fn should_record_the_exit_code(cx: &mut TestAppContext) {
            let (harness, cx) = one_pane(shell_pane(7, id(1)), cx);

            harness.deliver(
                ServerMessage::Exit {
                    pane: id(7),
                    code: Some(1),
                },
                cx,
            );

            let pane = harness
                .pane(0, cx)
                .read_with(cx, |pane, _| pane.pane().clone());
            assert_eq!((pane.state, pane.exit_code), (AgentState::Exited, Some(1)));
        }

        #[gpui::test]
        fn should_ignore_another_panes_state(cx: &mut TestAppContext) {
            let (harness, cx) = one_pane(shell_pane(7, id(1)), cx);

            harness.deliver(
                ServerMessage::State {
                    pane: id(8),
                    state: AgentState::Blocked,
                },
                cx,
            );

            let state = harness
                .pane(0, cx)
                .read_with(cx, |pane, _| pane.pane().state);
            assert_eq!(state, AgentState::Idle);
        }

        #[gpui::test]
        fn should_show_a_shell_panes_state_title_badge_and_menu(cx: &mut TestAppContext) {
            let (harness, cx) = one_pane(shell_pane(7, id(1)), cx);

            let parts = harness
                .pane(0, cx)
                .update(cx, |pane, cx| pane.header(cx).parts());
            assert_eq!(parts, ["State", "Title", "StateBadge", "Spacer", "Menu"]);
            harness.draw(cx);
        }
    }

    mod hosted_agent {
        use agentdeck_core::Agent;

        use super::*;

        /// The title `agent` sets: Claude Code's; Codex sets none.
        fn title_of(agent: Agent) -> &'static str {
            match agent {
                Agent::Claude => "✳ Claude Code",
                _ => "",
            }
        }

        /// Pane 7, the shell in a tab still titled "shell", hosting `agent` as the daemon
        /// reports it: the agent's title and its rules' state.
        fn hosting(agent: Agent) -> Pane {
            Pane {
                hosted_agent: Some(agent),
                title: title_of(agent).into(),
                state: AgentState::Working,
                ..shell_pane(7, id(1))
            }
        }

        /// Pane 7 once its hosted `agent` left: the daemon still reports the title the agent
        /// set last, and the `shell` rules' state.
        fn left(agent: Agent) -> Pane {
            Pane {
                title: title_of(agent).into(),
                state: AgentState::Unknown,
                ..shell_pane(7, id(1))
            }
        }

        fn shell_tab() -> Tab {
            Tab {
                title: "shell".into(),
                ..tab(1, id(1), 0, Some(id(7)))
            }
        }

        fn open(pane: Pane, cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
            Harness::open(vec![shell_tab()], vec![pane], cx)
        }

        /// The daemon reports pane 7 as `pane` now, with a `changed` pane event.
        fn becomes(harness: &Harness, pane: Pane, cx: &mut VisualTestContext) {
            harness.api.set_panes(vec![pane]);
            harness.changed(Changed::Pane, cx);
        }

        /// What the header shows: its title, its state and whether it says "in shell".
        fn header(harness: &Harness, cx: &mut VisualTestContext) -> (String, AgentState, bool) {
            harness.draw(cx);
            let (title, state) = harness
                .pane(0, cx)
                .read_with(cx, |pane, _| (pane.title().to_string(), pane.pane().state));
            (title, state, cx.debug_bounds("in shell").is_some())
        }

        fn tab_labels(harness: &Harness, cx: &mut VisualTestContext) -> Vec<SharedString> {
            harness.view.read_with(cx, |view, _| view.tab_labels())
        }

        fn saved_titles(harness: &Harness, cx: &mut VisualTestContext) -> Vec<String> {
            harness.view.read_with(cx, |view, _| {
                view.read.tabs.iter().map(|tab| tab.title.clone()).collect()
            })
        }

        #[gpui::test]
        fn should_name_the_agent_in_the_header_once_the_pane_hosts_one(cx: &mut TestAppContext) {
            let (harness, cx) = open(shell_pane(7, id(1)), cx);

            becomes(&harness, hosting(Agent::Claude), cx);

            assert_eq!(
                header(&harness, cx),
                ("✳ Claude Code".into(), AgentState::Working, true)
            );
        }

        #[gpui::test]
        fn should_title_the_shell_tab_after_the_agent_once_the_pane_hosts_one(
            cx: &mut TestAppContext,
        ) {
            let (harness, cx) = open(shell_pane(7, id(1)), cx);

            becomes(&harness, hosting(Agent::Claude), cx);

            assert_eq!(tab_labels(&harness, cx), ["claude"]);
            assert_eq!(saved_titles(&harness, cx), ["shell"], "display only");
        }

        #[gpui::test]
        fn should_read_as_a_shell_again_once_the_agent_leaves(cx: &mut TestAppContext) {
            let (harness, cx) = open(shell_pane(7, id(1)), cx);
            becomes(&harness, hosting(Agent::Claude), cx);

            becomes(&harness, left(Agent::Claude), cx);

            assert_eq!(
                header(&harness, cx),
                ("sh".into(), AgentState::Unknown, false)
            );
            assert_eq!(tab_labels(&harness, cx), ["shell"]);
        }

        #[gpui::test]
        fn should_drop_the_title_the_agent_set_live_once_it_leaves(cx: &mut TestAppContext) {
            let (harness, cx) = open(shell_pane(7, id(1)), cx);
            // The pane's terminal attaches on the connection's first channel.
            harness.deliver(
                ServerMessage::Attached {
                    channel: 1,
                    pane: id(7),
                    cols: 80,
                    rows: 24,
                    title: String::new(),
                    state: AgentState::Unknown,
                },
                cx,
            );
            becomes(&harness, hosting(Agent::Claude), cx);
            let title = |title: &str| ServerMessage::Title {
                channel: 1,
                title: title.into(),
            };
            harness.deliver(title("✳ Claude Code"), cx);

            becomes(&harness, left(Agent::Claude), cx);

            assert_eq!(header(&harness, cx).0, "sh");
            harness.deliver(title("~/w"), cx);
            assert_eq!(header(&harness, cx).0, "~/w", "the shell's own title shows");
        }

        #[gpui::test]
        fn should_follow_an_agent_hosted_when_first_read(cx: &mut TestAppContext) {
            let (harness, cx) = open(hosting(Agent::Codex), cx);

            assert_eq!(
                header(&harness, cx),
                ("codex".into(), AgentState::Working, true)
            );
            assert_eq!(tab_labels(&harness, cx), ["codex"]);
        }

        #[gpui::test]
        fn should_read_as_a_shell_once_an_agent_hosted_when_first_read_leaves(
            cx: &mut TestAppContext,
        ) {
            let (harness, cx) = open(hosting(Agent::Codex), cx);

            becomes(&harness, left(Agent::Codex), cx);

            assert_eq!(
                header(&harness, cx),
                ("sh".into(), AgentState::Unknown, false)
            );
            assert_eq!(tab_labels(&harness, cx), ["shell"]);
        }
    }

    mod hosted_agent_exited {
        use agentdeck_client::types::LastHosted;
        use agentdeck_core::PaneKind;
        use gpui::Modifiers;

        use super::*;

        const SESSION: &str = "5973b6c0-94b8-487b-a530-2aeb6098ae0e";

        /// Pane 7, a shell whose hosted `agent` left at `left_at`, its session `session`.
        fn left(agent: Agent, session: Option<&str>, left_at: &str) -> Pane {
            Pane {
                last_hosted: Some(LastHosted {
                    agent,
                    session_id: session.map(str::to_owned),
                    left_at: left_at.into(),
                    folder: None,
                }),
                state: AgentState::Unknown,
                ..shell_pane(7, id(1))
            }
        }

        fn claude_left() -> Pane {
            left(Agent::Claude, Some(SESSION), "2026-11-27T10:00:00Z")
        }

        /// Pane 7 hosting `agent` again.
        fn hosting(agent: Agent) -> Pane {
            Pane {
                hosted_agent: Some(agent),
                state: AgentState::Working,
                ..shell_pane(7, id(1))
            }
        }

        fn open(pane: Pane, cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
            Harness::open(vec![tab(1, id(1), 0, Some(id(7)))], vec![pane], cx)
        }

        fn becomes(harness: &Harness, pane: Pane, cx: &mut VisualTestContext) {
            harness.api.set_panes(vec![pane]);
            harness.changed(Changed::Pane, cx);
        }

        fn shows_strip(harness: &Harness, cx: &mut VisualTestContext) -> bool {
            harness.draw(cx);
            cx.debug_bounds("hosted exit").is_some()
        }

        fn click(harness: &Harness, selector: &'static str, cx: &mut VisualTestContext) {
            harness.draw(cx);
            let at = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} shown"));
            cx.simulate_click(at.center(), Modifiers::default());
            cx.run_until_parked();
        }

        fn commands(harness: &Harness) -> Vec<(PaneId, String)> {
            harness.api.commands.lock().unwrap().clone()
        }

        #[gpui::test]
        fn should_offer_to_resume_once_a_hosted_agent_leaves(cx: &mut TestAppContext) {
            let (harness, cx) = open(shell_pane(7, id(1)), cx);
            becomes(&harness, hosting(Agent::Claude), cx);
            assert!(!shows_strip(&harness, cx), "not while it is hosted");

            becomes(&harness, claude_left(), cx);

            assert!(shows_strip(&harness, cx));
            assert!(cx.debug_bounds("hosted exit text").is_some());
            assert!(
                cx.debug_bounds("in shell").is_none(),
                "a shell's header again"
            );
            let offered = harness
                .pane(0, cx)
                .read_with(cx, |pane, _| pane.hosted_exit().map(|last| last.agent));
            assert_eq!(offered, Some(Agent::Claude));
        }

        #[gpui::test]
        fn should_not_offer_it_in_a_shell_that_hosted_no_agent(cx: &mut TestAppContext) {
            let (harness, cx) = open(shell_pane(7, id(1)), cx);

            assert!(!shows_strip(&harness, cx));
        }

        #[gpui::test]
        fn should_keep_the_exited_header_of_an_agent_pane(cx: &mut TestAppContext) {
            let exited = Pane {
                kind: PaneKind::Agent,
                agent: Some(Agent::Claude),
                state: AgentState::Exited,
                exit_code: Some(0),
                ..claude_left()
            };
            let (harness, cx) = open(exited, cx);

            assert!(!shows_strip(&harness, cx));
            assert!(cx.debug_bounds("Restart agent").is_some());
        }

        #[gpui::test]
        fn should_type_the_resume_command_into_the_shell_and_focus_it(cx: &mut TestAppContext) {
            let (harness, cx) = open(claude_left(), cx);

            click(&harness, "resume hosted", cx);

            assert_eq!(
                commands(&harness),
                [(id(7), format!("claude --resume {SESSION}"))]
            );
            assert!(!shows_strip(&harness, cx), "the strip goes");
            assert_eq!(harness.focused(cx), Some(id(7)));
        }

        /// `pane` whose hosted agent ran in `folder`.
        fn ran_in(pane: Pane, folder: &str) -> Pane {
            let last = pane.last_hosted.clone().expect("a hosted agent left");
            Pane {
                last_hosted: Some(LastHosted {
                    folder: Some(folder.into()),
                    ..last
                }),
                ..pane
            }
        }

        #[gpui::test]
        fn should_cd_into_the_agents_folder_first_once_the_shell_left_it(cx: &mut TestAppContext) {
            let folder = env!("CARGO_MANIFEST_DIR");
            let (harness, cx) = open(ran_in(claude_left(), folder), cx);

            click(&harness, "resume hosted", cx);

            assert_eq!(
                commands(&harness),
                [(id(7), format!("cd {folder} && claude --resume {SESSION}"))]
            );
        }

        #[gpui::test]
        fn should_offer_a_fresh_start_once_the_agents_folder_is_gone(cx: &mut TestAppContext) {
            let gone = concat!(env!("CARGO_MANIFEST_DIR"), "/no-such-folder");
            let (harness, cx) = open(ran_in(claude_left(), gone), cx);
            harness.draw(cx);
            assert!(cx.debug_bounds("resume hosted").is_none(), "no Resume");

            click(&harness, "start fresh hosted", cx);

            assert_eq!(commands(&harness), [(id(7), "claude".to_owned())]);
            assert!(!shows_strip(&harness, cx), "the strip goes");
            assert_eq!(harness.focused(cx), Some(id(7)));
        }

        #[gpui::test]
        fn should_toast_and_offer_it_again_when_the_fresh_start_fails(cx: &mut TestAppContext) {
            let gone = concat!(env!("CARGO_MANIFEST_DIR"), "/no-such-folder");
            let (harness, cx) = open(ran_in(claude_left(), gone), cx);
            harness.api.fail_next("pane 7's process has exited");

            click(&harness, "start fresh hosted", cx);

            let shown = cx.update(|_, cx| crate::notice::shown(cx));
            assert_eq!(
                shown.last().expect("a toast").title,
                "Couldn't start Claude Code"
            );
            assert!(shows_strip(&harness, cx));
        }

        #[gpui::test]
        fn should_resume_the_latest_session_without_a_known_one(cx: &mut TestAppContext) {
            let (harness, cx) = open(left(Agent::Codex, None, "2026-11-27T10:00:00Z"), cx);

            click(&harness, "resume hosted", cx);

            assert_eq!(
                commands(&harness),
                [(id(7), "codex resume --last".to_owned())]
            );
        }

        #[gpui::test]
        fn should_toast_and_offer_it_again_when_the_resume_fails(cx: &mut TestAppContext) {
            let (harness, cx) = open(claude_left(), cx);
            harness.api.fail_next("pane 7's process has exited");

            click(&harness, "resume hosted", cx);

            let shown = cx.update(|_, cx| crate::notice::shown(cx));
            let toast = shown.last().expect("a toast");
            assert_eq!(toast.title, "Couldn't resume Claude Code");
            assert!(shows_strip(&harness, cx));
        }

        #[gpui::test]
        fn should_hide_it_on_dismiss_until_an_agent_leaves_again(cx: &mut TestAppContext) {
            let (harness, cx) = open(claude_left(), cx);

            click(&harness, "dismiss hosted", cx);
            assert!(!shows_strip(&harness, cx));
            assert!(commands(&harness).is_empty(), "nothing typed");
            becomes(&harness, claude_left(), cx);
            assert!(!shows_strip(&harness, cx), "the same exit read again");

            becomes(&harness, hosting(Agent::Claude), cx);
            becomes(
                &harness,
                left(Agent::Claude, Some(SESSION), "2026-11-27T10:05:00Z"),
                cx,
            );

            assert!(shows_strip(&harness, cx));
        }

        /// Penpot "Pane · hosted agent exited": the strip takes the terminal's place under the
        /// header's rule, then a 1px rule, then the terminal; its row is `h-8`, padded
        /// `space.3` across, Dismiss's button ending `space.3` from the edge.
        #[gpui::test]
        fn should_sit_between_the_headers_rule_and_the_terminal(cx: &mut TestAppContext) {
            let (harness, cx) = open(claude_left(), cx);
            harness.draw(cx);
            let at = |selector: &'static str, cx: &mut VisualTestContext| {
                cx.debug_bounds(selector)
                    .unwrap_or_else(|| panic!("{selector} shown"))
            };
            let strip = at("hosted exit", cx);
            let row = at("hosted exit row", cx);
            let dismiss = at("dismiss hosted", cx);
            let terminal = at("pane terminal", cx);
            click(&harness, "dismiss hosted", cx);
            harness.draw(cx);
            let unstripped = at("pane terminal", cx);

            let px = f32::from;
            assert_eq!(
                px(strip.top()),
                px(unstripped.top()),
                "under the header's rule"
            );
            assert_eq!(px(row.size.height), 32.);
            assert_eq!(px(row.left() - strip.left()), 12.);
            assert_eq!(px(strip.right() - dismiss.right()), 12.);
            assert_eq!(px(terminal.top() - strip.bottom()), 1., "a 1px rule");
        }
    }

    mod tab_label {
        use agentdeck_core::{Agent, PaneKind};

        use super::*;

        fn hosting(n: u32, agent: Agent) -> Pane {
            Pane {
                hosted_agent: Some(agent),
                ..shell_pane(n, id(1))
            }
        }

        fn titled(title: &str, tab: Tab) -> Tab {
            Tab {
                title: title.into(),
                ..tab
            }
        }

        #[test]
        fn should_name_the_agent_the_first_pane_in_layout_order_hosts() {
            let tab = titled("shell", split_tab(1, 0, 7, 8));
            let panes = [hosting(8, Agent::Claude), hosting(7, Agent::Codex)];

            assert_eq!(tab_label(&tab, &panes), "codex");
        }

        #[test]
        fn should_skip_panes_hosting_no_agent() {
            let tab = titled("shell", split_tab(1, 0, 7, 8));
            let panes = [shell_pane(7, id(1)), hosting(8, Agent::Claude)];

            assert_eq!(tab_label(&tab, &panes), "claude");
        }

        #[test]
        fn should_keep_the_title_while_no_pane_hosts_an_agent() {
            let tab = titled("shell", split_tab(1, 0, 7, 8));
            let agent = Pane {
                kind: PaneKind::Agent,
                agent: Some(Agent::Claude),
                ..shell_pane(8, id(1))
            };

            assert_eq!(tab_label(&tab, &[shell_pane(7, id(1)), agent]), "shell");
        }

        #[test]
        fn should_keep_a_title_the_user_or_a_launch_gave() {
            let panes = [hosting(7, Agent::Codex)];

            for title in ["notes", "claude", "Shell"] {
                let tab = titled(title, tab(1, id(1), 0, Some(id(7))));
                assert_eq!(tab_label(&tab, &panes), title);
            }
        }
    }
}
