//! The canvas (spec §15), Penpot "Canvas" → "Canvas — overview" and "Canvas — empty": a card
//! per agent of its Workspace and a hub per channel on a dotted plane, an edge per membership,
//! with the toolbar and the zoom controls over it.
//!
//! The [`WorkspaceView`](crate::workspace::WorkspaceView) holding it hands it the panes and
//! channels it reads and carries out what a card or a hub asks for ([`CanvasRequest`]). The
//! canvas follows the panes' `state`, `exit` and `activity` messages itself, and reads and saves
//! where its nodes are.
//!
//! A node with no place gets the free one nearest the middle of the view, which is saved, as
//! a drag is once it ends. How far it is panned and zoomed is the GUI's own state.
//!
//! Dragging from a card's port draws an edge: dropped on a hub, the agent joins that channel;
//! dropped on empty canvas, New channel opens there (Penpot "Connect interaction").
//!
//! From 80% zoom each agent on screen is its live terminal, in its card's place ([`Live`]).
//!
//! With one node selected it has a detail panel ([`CanvasView::panel`]), an agent's or a
//! channel's, which the Workspace's view draws beside it. One to three agents selected can be
//! focused: the Workspace's view then shows their live terminals in the canvas's place.
//!
//! A canvas where nothing changes draws nothing: nothing on it is animated, and it sleeps until
//! a card's time next says something else.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use agentdeck_client::types::{CanvasNode, Channel, ChannelMember, CodexRule, Pane, PullRequest};
use agentdeck_client::ws;
use agentdeck_core::ws::{Entity as Changed, ServerMessage};
use agentdeck_core::{Agent, AgentState, ChannelId, ChannelRole, PaneId, WorkspaceId};
use brrritscold_core_gpui::{
    ActiveTheme as _, Button, ButtonSize, ButtonVariant, DropdownMenu, IconName, Separator,
    SeparatorOrientation, TooltipContent,
};
use brrritscold_core_gpui_tokens::primitive::{font_size, font_weight, line_height, shadow, space};
use chrono::{DateTime, Utc};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, AnyView, App, AppContext as _, Bounds, Context, CursorStyle, DispatchPhase,
    Div, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, PinchEvent, Pixels, Point, Render, ScrollEvent, SharedString, Styled as _,
    Subscription, Task, Window, anchored, canvas, deferred, div, point, px, relative, size,
};

use super::agent_panel::AgentPanel;
use super::camera::Camera;
use super::card::{self, AgentCard, Card, Frame};
use super::channel_panel::ChannelPanel;
use super::edge::{Edge, PORT, Port, Stroke};
use super::grid;
use super::hub::{self, HubPill, Ring, join_hint, paused_note};
use super::live::Live;
use super::menu::{Closed, ContextMenu, Item, dropdown};
use super::message_box::MessageBox;
use super::minimap::{self, Map};
use super::new_channel::{self, First, NewChannelForm};
use super::panel::{ChannelChip, Listed, PanelEvent};
use super::places::{Node, Place, Rect, around};
use super::selection::Selection;
use super::tidy::{Members, tidied};
use super::workers::Workers;
use crate::api::Api;
use crate::connection::{Connection, DaemonEvent};
use crate::gui_state;
use crate::keymap::{self, ClearSelection, NextCard, OpenCard, PreviousCard};
use crate::new_agent::NewAgent;
use crate::notice::{Notice, NoticeAction};
use crate::pane;
use crate::pane_header::PaneHeader;
use crate::rereads::Rereads;
use crate::suggestion_strip::{RowAction, Sentence, suggestion_row};
use crate::terminal;
use crate::workspace::failed;

/// How far the pointer moves with the button down before a press is a drag.
const DRAG_FROM: f32 = 4.;

/// How far one line of a wheel scrolls.
const LINE: Pixels = px(40.);

/// How long the canvas stays put before where it was left is written.
const SAVE_AFTER: Duration = Duration::from_millis(400);

/// The most agents Focus shows at once (spec §15).
const FOCUS_MAX: usize = 3;

/// What a card's `…` and its context menu hold (spec §15); Focus only while it `can_focus`.
/// `mark` is whether its agent is an orchestrator, `None` where the daemon can't mark one.
fn card_menu(can_focus: bool, mark: Option<bool>) -> Vec<Item<CardItem>> {
    let mut items = vec![
        Item::new("Focus", CardItem::Focus).disabled(!can_focus),
        Item::new("Show in Panes", CardItem::Ask(CardAction::Show)),
        Item::new("Rename agent", CardItem::Ask(CardAction::Rename)),
    ];
    if let Some(marked) = mark {
        let action = CardAction::Orchestrate(!marked);
        items.push(Item::new(mark_label(marked), CardItem::Ask(action)));
    }
    items.extend([
        Item::new("Copy pane id", CardItem::Ask(CardAction::CopyId)),
        Item::destructive("Close pane", CardItem::Ask(CardAction::Close)),
    ]);
    items
}

/// What the item that marks an agent as an orchestrator reads, or once it is `marked` the one
/// that takes the mark off (spec §16).
pub fn mark_label(marked: bool) -> &'static str {
    match marked {
        true => "Remove as orchestrator",
        false => "Make orchestrator",
    }
}

/// What the menu of `channel`'s hub holds, and its panel's (spec §15): Resume in Pause's place
/// while it is paused, and no Pause under a daemon that can't.
pub fn hub_menu(channel: &Channel, can_pause: bool) -> Vec<Item<HubItem>> {
    let mut items = vec![Item::new(
        "Rename channel",
        HubItem::Ask(ChannelAction::Rename),
    )];
    if channel.paused {
        items.push(Item::new("Resume channel", HubItem::Resume));
    } else if can_pause {
        items.push(Item::new("Pause channel", HubItem::Pause));
    }
    items.push(Item::destructive(
        "Delete channel",
        HubItem::Ask(ChannelAction::Delete),
    ));
    items
}

/// An edge's width, and a selected one's; Penpot's strokes. Then the least either draws at.
const EDGE: Pixels = px(1.5);
const EDGE_SELECTED: Pixels = px(2.);
const EDGE_MIN: Pixels = px(1.);

/// How much wider than a port the part of the card's edge is that a press takes as one on it.
const PORT_REACH: f32 = 2.;

/// How far below a paused hub what it says of that is.
const PAUSED_BELOW: Pixels = space::S1_5;

/// How wide the column holding it is, so its middle is the hub's.
const PAUSED_WIDTH: Pixels = px(240.);

/// How far below its hub that reaches, at the most.
const PAUSED_REACH: Pixels = px(64.);

/// What a channel New channel would make is called until it has a name.
const NO_NAME: &str = "…";

/// How far above a new channel's hub its form is.
const FORM_ABOVE: Pixels = px(18.);

/// What a hub's menu asks of the Workspace's view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelAction {
    /// Name the channel something else.
    Rename,
    /// Delete it, asking first.
    Delete,
}

/// An item of a hub's menu, which its panel has too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubItem {
    /// Hold what agents post until it is resumed.
    Pause,
    /// Send what it holds.
    Resume,
    /// Ask this of the Workspace's view.
    Ask(ChannelAction),
}

/// What a card asks of the Workspace's view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardAction {
    /// Show its pane on the Panes side.
    Show,
    /// Name its agent something else.
    Rename,
    /// Mark its agent as an orchestrator, or take the mark off (spec §16).
    Orchestrate(bool),
    /// Copy its pane's id.
    CopyId,
    /// Close its pane, asking first while it runs.
    Close,
}

/// An item of a card's menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CardItem {
    /// Focus its agent, or all those selected when it is one of them.
    Focus,
    /// Ask this of the Workspace's view.
    Ask(CardAction),
}

/// What the canvas asks of the Workspace's view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CanvasRequest {
    /// Show these agents' live terminals in its place: one to three of them.
    Focus(Vec<PaneId>),
    /// This pane's card asks.
    Card(PaneId, CardAction),
    /// This channel's hub does.
    Channel(ChannelId, ChannelAction),
    /// Ask whether to let Codex post without asking.
    AllowCodex,
}

/// Where the nodes are, as read.
enum Places {
    /// Not read yet.
    Reading,
    /// The read failed; why.
    Failed(SharedString),
    /// Read. A node left out has no place yet.
    Read(HashMap<Node, Place>),
}

/// The left button is down.
#[derive(Debug, Clone, Copy)]
enum Gesture {
    /// On the plane: it pans, or, once let go unmoved, clears the selection.
    Pan {
        from: Point<Pixels>,
        camera: Camera,
        moved: bool,
    },
    /// On a card or a hub: it moves.
    Drag {
        node: Node,
        from: Point<Pixels>,
        /// Where it was.
        start: Place,
        /// Where it is now; `None` until the pointer has moved far enough.
        at: Option<Place>,
    },
    /// On a card's port: an edge follows the pointer.
    Connect {
        pane: PaneId,
        port: Port,
        from: Point<Pixels>,
        /// Where the pointer is, in the window; `None` until it has moved far enough.
        to: Option<Point<Pixels>>,
        /// What the agent would join as: a listener while Alt is held.
        role: ChannelRole,
    },
    /// On the minimap: the part of the canvas in view follows the pointer.
    Look {
        /// The minimap as it was pressed: it stays so, or it would shrink under the pointer.
        map: Map,
        /// From the place under the pointer to the middle of the view, in the canvas's units.
        grip: (f64, f64),
    },
}

/// Why nodes are saved where they are.
enum Moved {
    /// New ones got a free place.
    Found,
    /// The user dragged this one.
    Dragged(SharedString),
    /// Tidy laid them all out; how it all was before.
    Tidied(Before),
    /// Undo put them back where Tidy found them.
    Untidied,
}

/// A canvas before it was tidied.
#[derive(Clone)]
struct Before {
    nodes: Vec<(Node, Place)>,
    camera: Option<Camera>,
}

/// How high the toolbar, the zoom controls and the Codex offer are.
const BAR: Pixels = px(40.);

/// How wide the Codex offer is.
const OFFER: Pixels = px(504.);

/// What an Undo that fails says.
const UNTIDY_FAILED: &str = "Couldn't put the canvas back";

/// An edge dropped on empty canvas: where New channel puts the channel it makes.
#[derive(Debug, Clone, Copy)]
struct Dropped {
    pane: PaneId,
    port: Port,
    place: Place,
}

/// New channel, open.
struct Making {
    form: Entity<NewChannelForm>,
    /// Where the edge was dropped that opened it; `None` from + Channel.
    dropped: Option<Dropped>,
    _form: [Subscription; 2],
}

/// The detail panel, open on `node`.
struct Panel {
    node: Node,
    view: PanelView,
    /// Its box.
    message: Entity<MessageBox>,
    _events: Subscription,
}

/// The form of the panel its node has.
enum PanelView {
    Agent(Entity<AgentPanel>),
    Channel(Entity<ChannelPanel>),
}

/// The edges to draw, each with how.
type Edges = Vec<(Edge, Stroke)>;

/// An edge's width, and with it its arrowheads', beside a card whose size is `scale` of the
/// normal one: `width` there, and never too thin to see.
fn edge_width(width: Pixels, scale: f32) -> Pixels {
    (width * scale).max(EDGE_MIN)
}

/// One Workspace's canvas.
pub struct CanvasView {
    workspace: WorkspaceId,
    api: Arc<dyn Api>,
    /// The Workspace's panes, in tab and layout order, as last read, with the messages since;
    /// `None` until read.
    panes: Option<Vec<Pane>>,
    /// The Workspace's channels, by name.
    channels: Vec<Channel>,
    /// The pull requests PR sync keeps.
    prs: Vec<PullRequest>,
    /// The rule that lets Codex post without asking; `None` when the daemon can't say.
    codex_rule: Option<CodexRule>,
    places: Places,
    /// Places not saved yet, which win over `places`.
    unsaved: HashMap<Node, Place>,
    /// Where it is looked at from; `None` until it first shows a node, fitted.
    camera: Option<Camera>,
    /// Where the plane is in the window, as last drawn.
    bounds: Bounds<Pixels>,
    selected: Selection,
    /// The node to bring into view once it has a place.
    to_reveal: Option<Node>,
    /// The node the last press was on, which a second one opens wherever it lands: selecting
    /// the node may have put the panel there, or moved the view.
    pressed: Option<Node>,
    /// Whether the panel shows when there is something for it to.
    panel_open: bool,
    /// The panel, while it shows.
    panel: Option<Panel>,
    /// The box that writes to each node a panel has been on, with what is typed in it.
    messages: HashMap<Node, Entity<MessageBox>>,
    /// The live terminals of the agents on screen, from 80% zoom.
    live: Live,
    gesture: Option<Gesture>,
    /// A card's or a hub's context menu.
    menu: Option<(AnyView, Subscription)>,
    making: Option<Making>,
    /// Whether its daemon can mark an agent as an orchestrator.
    can_mark: bool,
    /// Whether its daemon can pause a channel when asked.
    can_pause: bool,
    /// Whether it is the side showing.
    shown: bool,
    focus: FocusHandle,
    rereads: Rereads,
    reading: Option<Task<()>>,
    /// Draws it again once a card's time says something else.
    tick: Option<Task<()>>,
    /// Writes the camera once it rests; `None` while it is written.
    saving: Option<Task<()>>,
    _events: Subscription,
}

impl EventEmitter<CanvasRequest> for CanvasView {}

impl CanvasView {
    /// `workspace`'s canvas, hidden, following `connection`'s messages and attaching over its
    /// socket through `sender`.
    pub fn new(
        workspace: WorkspaceId,
        api: Arc<dyn Api>,
        connection: &Entity<Connection>,
        sender: ws::Sender,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let events = cx.subscribe_in(connection, window, |this, _, event, window, cx| {
            if let DaemonEvent::Message(message) = event {
                this.on_message(message, window, cx);
            }
        });
        // Leaving the Workspace before the camera is written writes it now.
        cx.on_release(|this, cx| {
            if this.saving.is_some() {
                this.write_camera(cx);
            }
        })
        .detach();
        let camera = gui_state::read(cx, |state| state.camera(workspace));
        CanvasView {
            workspace,
            api,
            panes: None,
            channels: Vec::new(),
            prs: Vec::new(),
            codex_rule: None,
            places: Places::Reading,
            unsaved: HashMap::new(),
            camera,
            bounds: Bounds::default(),
            selected: Selection::default(),
            to_reveal: None,
            pressed: None,
            panel_open: true,
            panel: None,
            messages: HashMap::new(),
            live: Live::new(connection.clone(), sender),
            gesture: None,
            menu: None,
            making: None,
            can_mark: connection.read(cx).marks_orchestrators(),
            can_pause: connection.read(cx).pauses_channels(),
            shown: false,
            focus: cx.focus_handle(),
            rereads: Rereads::default(),
            reading: None,
            tick: None,
            saving: None,
            _events: events,
        }
    }

    /// Shows it, reading where its nodes are, or hides it, dropping what the pointer was at.
    pub fn set_shown(&mut self, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = shown;
        self.gesture = None;
        self.pressed = None;
        self.menu = None;
        self.making = None;
        self.sleep(window, cx);
        self.update_panel(window, cx);
        if shown {
            self.reread(window, cx);
            cx.notify();
        } else {
            self.sync_live(window, cx);
        }
    }

    /// Its live terminals.
    pub(super) fn live_mut(&mut self) -> &mut Live {
        &mut self.live
    }

    /// The pane whose live terminal here has the keyboard.
    pub fn keyboard(&self, window: &Window, cx: &App) -> Option<PaneId> {
        self.live.keyboard(window, cx).filter(|_| self.shown)
    }

    /// Takes a fresh read of the Workspace's panes.
    pub fn set_panes(&mut self, panes: Vec<Pane>, window: &mut Window, cx: &mut Context<Self>) {
        let has = |id: PaneId| (panes.iter()).any(|p| p.id == id && card::agent(p).is_some());
        self.forget(|node| matches!(node, Node::Agent(pane) if !has(pane)));
        for pane in &panes {
            self.live.follow(pane, cx);
        }
        self.panes = Some(panes);
        self.changed(window, cx);
    }

    /// Takes a fresh read of every Workspace's channels, for its own.
    pub fn set_channels(
        &mut self,
        channels: &[Channel],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let own = |channel: &&Channel| channel.workspace_id == self.workspace;
        let channels: Vec<Channel> = channels.iter().filter(own).cloned().collect();
        if self.channels == channels {
            return;
        }
        let has = |id: ChannelId| channels.iter().any(|channel| channel.id == id);
        self.forget(|node| matches!(node, Node::Channel(channel) if !has(channel)));
        self.channels = channels;
        self.changed(window, cx);
    }

    /// Drops what is kept of each node `gone` says went: its place in the selection, what is
    /// typed to it, and what the pointer is at.
    fn forget(&mut self, gone: impl Fn(Node) -> bool) {
        self.selected = self.selected.without(&gone);
        self.messages.retain(|node, _| !gone(*node));
        let held = match self.gesture {
            Some(Gesture::Drag { node, .. }) => Some(node),
            Some(Gesture::Connect { pane, .. }) => Some(Node::Agent(pane)),
            Some(Gesture::Pan { .. } | Gesture::Look { .. }) | None => None,
        };
        if held.is_some_and(gone) {
            self.gesture = None;
        }
    }

    /// Takes the pull requests PR sync keeps, for the cards' counts.
    pub fn set_prs(&mut self, prs: &[PullRequest], cx: &mut Context<Self>) {
        if self.prs != prs {
            self.prs = prs.to_vec();
            cx.notify();
        }
    }

    /// Takes the rule that lets Codex post without asking, as last read.
    pub fn set_codex_rule(&mut self, rule: Option<&CodexRule>, cx: &mut Context<Self>) {
        if self.codex_rule.as_ref() != rule {
            self.codex_rule = rule.cloned();
            cx.notify();
        }
    }

    /// The rule that lets Codex post without asking.
    pub fn codex_rule(&self) -> Option<&CodexRule> {
        self.codex_rule.as_ref()
    }

    /// Whether to offer that rule: Codex runs as a member of a channel here and hasn't the
    /// rule, and the offer wasn't told Not now. A listener never posts.
    fn offers_codex_rule(&self, cx: &App) -> bool {
        let posts = |member: &ChannelMember| {
            member.role == ChannelRole::Member
                && self.pane(member.pane).and_then(pane::running_agent) == Some(Agent::Codex)
        };
        self.codex_rule.as_ref().is_some_and(|rule| !rule.added)
            && self.channels.iter().flat_map(|c| &c.members).any(posts)
            && !gui_state::read(cx, |state| state.codex_offer_dismissed)
    }

    /// The pane `id` as it last heard of it.
    pub fn pane(&self, id: PaneId) -> Option<&Pane> {
        self.panes.iter().flatten().find(|pane| pane.id == id)
    }

    /// The channel `id` as last read.
    pub fn channel(&self, id: ChannelId) -> Option<&Channel> {
        self.channels.iter().find(|channel| channel.id == id)
    }

    /// The channels `pane`'s agent is in, by name, each with its role.
    pub fn channels_of(&self, pane: PaneId) -> Vec<ChannelChip> {
        (self.channels.iter())
            .filter_map(|channel| {
                Some(ChannelChip {
                    name: channel.name.clone().into(),
                    role: role_in(channel, pane)?,
                })
            })
            .collect()
    }

    /// Selects `node` alone; one it hasn't read yet shows selected once it has.
    pub fn select(&mut self, node: Node, window: &mut Window, cx: &mut Context<Self>) {
        self.set_selected(node.into(), window, cx);
    }

    fn set_selected(&mut self, selected: Selection, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = selected;
        self.update_panel(window, cx);
        cx.notify();
    }

    /// Selects `node` and brings it into view, once it has a place.
    pub fn show(&mut self, node: Node, window: &mut Window, cx: &mut Context<Self>) {
        self.to_reveal = Some(node);
        self.select(node, window, cx);
        self.changed(window, cx);
    }

    /// [`CanvasView::show`]s `node` with its panel, even if that was closed.
    pub fn show_with_panel(&mut self, node: Node, window: &mut Window, cx: &mut Context<Self>) {
        self.panel_open = true;
        self.show(node, window, cx);
    }

    /// The one node selected.
    #[cfg(test)]
    pub fn selected(&self) -> Option<Node> {
        self.selected.only()
    }

    /// Whether it has `node`: a card or a hub.
    fn has(&self, node: Node) -> bool {
        self.nodes().any(|other| other == node)
    }

    /// The detail panel, while it shows, for the Workspace's view to draw beside the canvas.
    pub fn panel(&self) -> Option<AnyView> {
        self.panel.as_ref().map(|panel| match &panel.view {
            PanelView::Agent(view) => view.clone().into(),
            PanelView::Channel(view) => view.clone().into(),
        })
    }

    /// Whether the panel shows; `None` while there is nothing for it to.
    pub fn panel_shows(&self) -> Option<bool> {
        let node = self.selected.only()?;
        self.has(node).then_some(self.panel_open)
    }

    /// Shows the panel, or closes it until it is asked for again. The canvas has the keyboard
    /// then, not the button pressed for it.
    pub fn toggle_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.panel_open = !self.panel_open;
        self.update_panel(window, cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Has the panel show the one node selected, as last heard of. It waits for the pointer to
    /// let go, and for a menu to close, so it never opens under either.
    fn update_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.gesture.is_some() || self.menu.is_some() {
            return;
        }
        let node =
            (self.selected.only()).filter(|node| self.shown && self.panel_open && self.has(*node));
        if self.panel.as_ref().map(|panel| panel.node) != node {
            let last = self.panel.take();
            if let Some(last) = &last
                && last.message.focus_handle(cx).contains_focused(window, cx)
            {
                window.focus(&self.focus, cx);
            }
            if let Some(node) = node {
                if last.is_none() {
                    // It may cover the node.
                    self.to_reveal = Some(node);
                }
                self.panel = self.open_panel(node, window, cx);
            }
            cx.notify();
        }
        self.feed_panel(window, cx);
    }

    /// The panel on `node`.
    fn open_panel(
        &mut self,
        node: Node,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Panel> {
        let (api, name) = (self.api.clone(), self.name(node)?);
        let message = match self.messages.get(&node) {
            Some(message) => message.clone(),
            None => {
                let api = api.clone();
                let message = cx.new(|cx| MessageBox::new(node, name, api, window, cx));
                self.messages.insert(node, message.clone());
                message
            }
        };
        let (view, _events) = match node {
            Node::Agent(pane) => {
                let (pane, channels) = (self.pane(pane)?.clone(), self.channels.clone());
                let message = message.clone();
                let view = cx.new(|_| AgentPanel::new(pane, channels, message, api));
                let events = cx.subscribe_in(&view, window, Self::on_panel);
                (PanelView::Agent(view), events)
            }
            Node::Channel(channel) => {
                let (channel, listed) = (self.channel(channel)?.clone(), self.listed());
                let message = message.clone();
                let can_pause = self.can_pause;
                let view =
                    cx.new(|cx| ChannelPanel::new(channel, listed, can_pause, message, api, cx));
                let events = cx.subscribe_in(&view, window, Self::on_panel);
                (PanelView::Channel(view), events)
            }
        };
        Some(Panel {
            node,
            view,
            message,
            _events,
        })
    }

    /// Every pane, as a channel's panel lists them.
    fn listed(&self) -> Vec<Listed> {
        self.panes.iter().flatten().map(Listed::of).collect()
    }

    /// Gives the panel what it is on as last heard of.
    fn feed_panel(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = &self.panel else {
            return;
        };
        let mut paused = false;
        match (&panel.view, panel.node) {
            (PanelView::Agent(view), Node::Agent(pane)) => {
                if let Some(pane) = self.pane(pane) {
                    view.update(cx, |view, cx| view.set(pane, &self.channels, cx));
                }
            }
            (PanelView::Channel(view), Node::Channel(channel)) => {
                if let Some(channel) = self.channel(channel) {
                    paused = channel.paused;
                    view.update(cx, |view, cx| view.set(channel, self.listed(), cx));
                }
            }
            _ => {}
        }
        if let Some(name) = self.name(panel.node) {
            (panel.message).update(cx, |message, cx| message.set(name, paused, window, cx));
        }
    }

    /// Carries out what the panel asks for.
    fn on_panel<V>(
        &mut self,
        _: &Entity<V>,
        event: &PanelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match *event {
            PanelEvent::Close => self.toggle_panel(window, cx),
            PanelEvent::Leave => window.focus(&self.focus, cx),
            PanelEvent::Select(node) => {
                window.focus(&self.focus, cx);
                self.show(node, window, cx);
            }
            PanelEvent::Focus(pane) => self.focus_on(vec![pane], cx),
            PanelEvent::Channel(item) => {
                if let Some(Node::Channel(channel)) = self.panel.as_ref().map(|panel| panel.node) {
                    self.pick_hub(channel, item, window, cx);
                }
            }
        }
    }

    fn on_message(&mut self, message: &ServerMessage, window: &mut Window, cx: &mut Context<Self>) {
        match message {
            ServerMessage::Changed {
                entity: Changed::Canvas,
                id,
            } if *id == self.workspace.to_string() => self.reread(window, cx),
            ServerMessage::Changed {
                entity: Changed::Channel,
                id,
            } => self.reread_posts(Some(id), cx),
            ServerMessage::Resync => {
                self.reread(window, cx);
                self.reread_posts(None, cx);
            }
            ServerMessage::Activity { pane, line, at } => {
                self.patch(*pane, window, cx, |pane| {
                    pane.last_line = line.clone();
                    pane.active_at = at.clone();
                });
            }
            ServerMessage::State { pane, state } => {
                self.patch(*pane, window, cx, |pane| {
                    if pane.state != *state {
                        pane.state = *state;
                        pane.state_at = Some(Utc::now().to_rfc3339());
                    }
                });
            }
            ServerMessage::Exit { pane, code } => {
                self.patch(*pane, window, cx, |pane| {
                    pane.state = AgentState::Exited;
                    pane.exit_code = *code;
                });
            }
            _ => {}
        }
    }

    /// Has a channel's panel read its posts again, if it is on the channel `id` or that is
    /// `None`.
    fn reread_posts(&self, id: Option<&str>, cx: &mut Context<Self>) {
        let Some(PanelView::Channel(panel)) = self.panel.as_ref().map(|panel| &panel.view) else {
            return;
        };
        panel.update(cx, |panel, cx| {
            if id.is_none_or(|id| id == panel.channel().to_string()) {
                panel.reread(cx);
            }
        });
    }

    /// Changes the pane `id` with `f`, drawing its card again if that changed it.
    fn patch(
        &mut self,
        id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Pane),
    ) {
        let Some(pane) = (self.panes.iter_mut().flatten()).find(|pane| pane.id == id) else {
            return;
        };
        let before = pane.clone();
        f(pane);
        self.live.follow(pane, cx);
        if *pane != before && card::agent(pane).is_some() {
            self.sleep(window, cx);
            self.feed_panel(window, cx);
            if self.shown {
                cx.notify();
            }
        }
    }

    /// Reads where its nodes are while it shows, or once more after the read in flight.
    fn reread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shown || !self.rereads.ask() {
            return;
        }
        let reading = self.api.canvas(self.workspace, cx);
        self.reading = Some(cx.spawn_in(window, async move |this, cx| {
            let read = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.places = match read {
                    Ok(nodes) => Places::Read(places(&nodes)),
                    Err(err) => Places::Failed(format!("Couldn't read the canvas: {err:#}").into()),
                };
                this.changed(window, cx);
                if this.rereads.landed() {
                    this.reread(window, cx);
                }
            });
        }));
    }

    /// Something it shows changed: places what has no place, sets the clock and draws.
    fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown {
            self.settle(window, cx);
            self.update_panel(window, cx);
            cx.notify();
        }
        self.sleep(window, cx);
    }

    /// Where `node` is, if it has a place.
    fn place(&self, node: Node) -> Option<Place> {
        if let Some(Gesture::Drag {
            node: dragged,
            at: Some(at),
            ..
        }) = self.gesture
            && dragged == node
        {
            return Some(at);
        }
        let unsaved = self.unsaved.get(&node);
        let read = match &self.places {
            Places::Read(places) => places.get(&node),
            Places::Reading | Places::Failed(_) => None,
        };
        unsaved.or(read).copied()
    }

    /// The panes with a card, in tab and layout order.
    fn agents(&self) -> impl Iterator<Item = &Pane> {
        (self.panes.iter().flatten()).filter(|pane| card::agent(pane).is_some())
    }

    /// Its cards, in tab and layout order, then its hubs, by name.
    fn nodes(&self) -> impl Iterator<Item = Node> {
        let hubs = self
            .channels
            .iter()
            .map(|channel| Node::Channel(channel.id));
        self.agents().map(|pane| Node::Agent(pane.id)).chain(hubs)
    }

    /// What its nodes take of the canvas.
    fn rects(&self) -> impl Iterator<Item = Rect> {
        self.nodes()
            .filter_map(|node| Some(node.rect(self.place(node)?)))
    }

    /// Whether `pane`'s agent is an orchestrator (spec §16).
    fn is_orchestrator(&self, pane: PaneId) -> bool {
        self.pane(pane).is_some_and(|pane| pane.orchestrator)
    }

    /// What the menu of `pane`'s card holds.
    fn card_menu(&self, pane: PaneId) -> Vec<Item<CardItem>> {
        let mark = self.can_mark.then(|| self.is_orchestrator(pane));
        card_menu(self.focus_from(pane).is_some(), mark)
    }

    /// Where `pane`'s card or live terminal draws, once it has a place.
    fn agent_frame(&self, pane: PaneId) -> Option<Frame> {
        let (place, camera) = (self.place(Node::Agent(pane))?, self.camera?);
        Some(match camera.live() {
            true => Frame::live(place, camera),
            false => Frame::card(place, self.is_orchestrator(pane), camera),
        })
    }

    /// The agents whose nodes are in view, the one dragged or selected last.
    fn on_screen(&self) -> Vec<&Pane> {
        let Some(camera) = self.camera else {
            return Vec::new();
        };
        let shown = camera.visible(self.bounds.size);
        let in_view = |pane: &&Pane| {
            let place = self.place(Node::Agent(pane.id));
            place.is_some_and(|place| Rect::agent(place).overlaps(shown))
        };
        let mut panes: Vec<&Pane> = self.agents().filter(in_view).collect();
        panes.sort_by_key(|pane| self.selected.has(Node::Agent(pane.id)));
        panes
    }

    /// Attaches the agents on screen while they are live terminals, and lets the others go. A
    /// terminal that no longer shows gives the canvas the keyboard. Runs as it draws, so what
    /// draws is what is attached.
    fn sync_live(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let camera = self.camera.filter(|camera| self.shown && camera.live());
        let shown: Vec<Pane> = match camera {
            Some(_) => self.on_screen().into_iter().cloned().collect(),
            None => Vec::new(),
        };
        let keyboard = self.live.keyboard(window, cx);
        let zoom = camera.unwrap_or_default().zoom as f32;
        self.live.show(&shown, zoom, window, cx);
        if self.shown
            && let Some(pane) = keyboard
        {
            let still = shown.iter().any(|shown| shown.id == pane);
            // One attached afresh for a pane started again takes it over.
            let to = (self.live.focus_handle(pane, cx))
                .filter(|_| still)
                .unwrap_or_else(|| self.focus.clone());
            if !to.is_focused(window) {
                cx.defer_in(window, move |_, window, cx| window.focus(&to, cx));
            }
        }
    }

    /// Where `channel`'s hub draws, once it has a place.
    fn hub_frame(&self, channel: &Channel, window: &Window) -> Option<Frame> {
        let place = self.place(Node::Channel(channel.id))?;
        self.hub_frame_at(place, &channel.name, channel.members.len(), window)
    }

    /// Where the hub of a channel called `name`, with `members`, draws at `place`.
    fn hub_frame_at(
        &self,
        place: Place,
        name: &str,
        members: usize,
        window: &Window,
    ) -> Option<Frame> {
        let normal = hub::normal_size(name, members, window);
        Some(Frame::centred(place, normal, self.camera?))
    }

    /// The channel whose hub draws at `at`, a point from the plane's top left corner.
    fn hub_at(&self, at: Point<Pixels>, window: &Window) -> Option<&Channel> {
        // The selected one draws on top.
        let on_top = self.channels.iter().rev().filter(|c| self.has_selected(c));
        let rest = self.channels.iter().rev().filter(|c| !self.has_selected(c));
        on_top.chain(rest).find(|channel| {
            let frame = self.hub_frame(channel, window);
            frame.is_some_and(|frame| frame.bounds.contains(&at))
        })
    }

    fn has_selected(&self, channel: &Channel) -> bool {
        self.selected.has(Node::Channel(channel.id))
    }

    /// Gives each node with no place a free one near the middle of the view, and saves it; then
    /// looks at them all if this canvas was never looked at. Waits until the panes, the places
    /// and the view's size are all known.
    fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Places::Read(read) = &self.places else {
            return;
        };
        if self.panes.is_none() || self.bounds.size.width <= px(0.) {
            return;
        }
        let middle = match self.camera {
            Some(camera) => camera.visible(self.bounds.size).middle(),
            None => around(self.rects()).map_or(Place { x: 0., y: 0. }, Rect::middle),
        };
        // A shell's place stays taken while it hosts nothing: its card comes back there.
        let mut taken: Vec<Rect> = (read.iter())
            .filter(|(node, _)| !self.unsaved.contains_key(node))
            .chain(self.unsaved.iter())
            .map(|(node, place)| node.rect(*place))
            .collect();
        let new: Vec<(Node, Place)> = (self.nodes())
            .filter(|node| self.place(*node).is_none())
            .map(|node| {
                let place = node.free_place(middle, &taken);
                taken.push(node.rect(place));
                (node, place)
            })
            .collect();
        if !new.is_empty() {
            self.save(new, Moved::Found, window, cx);
        }
        if self.camera.is_none() {
            self.fit(cx);
        }
        if let Some(node) = self.to_reveal
            && self.place(node).is_some()
        {
            self.to_reveal = None;
            self.reveal(node, window, cx);
        }
    }

    /// Saves where `nodes` are now, `moved` saying why. What the user did and was refused goes
    /// back with a toast; a place found for a new node and refused is kept unsaved, with no
    /// toast, since the user did nothing. Tidy toasts its Undo.
    fn save(
        &mut self,
        nodes: Vec<(Node, Place)>,
        moved: Moved,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.unsaved.extend(nodes.iter().copied());
        let saved = nodes.iter().map(|(node, place)| node.saved(*place));
        let saving = self.api.place(self.workspace, saved.collect(), cx);
        cx.spawn_in(window, async move |this, cx| {
            let saved = saving.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match (saved, moved) {
                    (Ok(nodes), moved) => {
                        this.places = Places::Read(places(&nodes));
                        if let Moved::Tidied(before) = moved {
                            let undo = this.undo_tidy(before, cx);
                            Notice::new("Canvas tidied").action(undo).show(window, cx);
                        }
                    }
                    (Err(err), Moved::Found) => {
                        tracing::warn!("saving where new nodes are on the canvas: {err:#}");
                        return;
                    }
                    (Err(err), Moved::Dragged(name)) => {
                        failed(format!("Couldn't move {name}"), &err, window, cx);
                    }
                    (Err(err), Moved::Tidied(before)) => {
                        failed("Couldn't tidy the canvas", &err, window, cx);
                        this.look_again(before.camera, cx);
                    }
                    (Err(err), Moved::Untidied) => failed(UNTIDY_FAILED, &err, window, cx),
                }
                // One moved again since keeps its newer place, whose own save is on its way.
                for (node, place) in nodes {
                    if this.unsaved.get(&node) == Some(&place) {
                        this.unsaved.remove(&node);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Lays every node out again and looks at them all, as Tidy does. A shell whose agent left
    /// keeps a place after the rest, so its card comes back clear of the others.
    fn tidy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Places::Read(read) = &self.places else {
            return;
        };
        let mut agents: Vec<PaneId> = self.agents().map(|pane| pane.id).collect();
        let left = (self.panes.iter().flatten())
            .map(|pane| pane.id)
            .filter(|pane| !agents.contains(pane) && read.contains_key(&Node::Agent(*pane)));
        agents.extend(left.collect::<Vec<_>>());
        let channels: Vec<Members> = (self.channels.iter())
            .map(|channel| Members {
                channel: channel.id,
                panes: (channel.members.iter())
                    .map(|member| member.pane)
                    .filter(|pane| agents.contains(pane))
                    .collect(),
            })
            .collect();
        let nodes = tidied(&agents, &channels);
        let before = Before {
            nodes: (nodes.iter())
                .filter_map(|(node, _)| Some((*node, self.place(*node)?)))
                .collect(),
            camera: self.camera,
        };
        if before.nodes != nodes {
            self.save(nodes, Moved::Tidied(before), window, cx);
        }
        self.fit(cx);
    }

    /// The button that puts it all back as it was `before` it was tidied, even once another
    /// Workspace shows.
    fn undo_tidy(&self, before: Before, cx: &mut Context<Self>) -> NoticeAction {
        let (workspace, api) = (self.workspace, self.api.clone());
        let this = cx.weak_entity();
        NoticeAction::new("Undo", move |window, cx| {
            let undone = this.update(cx, |this, cx| {
                // One closed or deleted since can't be placed.
                let nodes = (before.nodes.iter().copied()).filter(|(node, _)| match *node {
                    Node::Agent(pane) => this.pane(pane).is_some(),
                    Node::Channel(channel) => this.channel(channel).is_some(),
                });
                let nodes = nodes.collect();
                this.save(nodes, Moved::Untidied, window, cx);
                this.look_again(before.camera, cx);
            });
            if undone.is_err() {
                let saved = (before.nodes.iter()).map(|(node, place)| node.saved(*place));
                let placing = api.place(workspace, saved.collect(), cx);
                let placing = window.spawn(cx, async move |cx| {
                    if let Err(err) = placing.await {
                        let _ = cx.update(|window, cx| failed(UNTIDY_FAILED, &err, window, cx));
                    }
                });
                placing.detach();
            }
        })
    }

    /// Looks at the canvas from `camera` again, if it was looked at from one.
    fn look_again(&mut self, camera: Option<Camera>, cx: &mut Context<Self>) {
        if let Some(camera) = camera {
            self.look(camera, cx);
        }
    }

    /// Looks at the canvas from `camera`, and remembers it once it rests.
    fn look(&mut self, camera: Camera, cx: &mut Context<Self>) {
        if self.camera == Some(camera) {
            return;
        }
        self.camera = Some(camera);
        self.saving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |this, cx| {
                this.saving = None;
                this.write_camera(cx);
            });
        }));
        cx.notify();
    }

    fn write_camera(&self, cx: &mut App) {
        let (workspace, camera) = (self.workspace, self.camera);
        gui_state::update(cx, |state| state.set_camera(workspace, camera));
    }

    /// Looks at the canvas from `f` of where it is looked at from now.
    fn move_camera(&mut self, f: impl FnOnce(Camera) -> Camera, cx: &mut Context<Self>) {
        self.look(f(self.camera.unwrap_or_default()), cx);
    }

    /// Zooms to `zoom` about the middle of the view, as − and + do.
    fn zoom_to(&mut self, zoom: f64, cx: &mut Context<Self>) {
        let middle = point(self.bounds.size.width / 2., self.bounds.size.height / 2.);
        self.move_camera(|camera| camera.zoomed_to(zoom, middle), cx);
    }

    /// Looks at every node, as Fit does.
    pub fn fit(&mut self, cx: &mut Context<Self>) {
        let nodes: Vec<Rect> = self.rects().collect();
        // The minimap and the zoom controls over it.
        let corner = size(
            minimap::SIZE.width + space::S4,
            space::S4 + minimap::SIZE.height + space::S2 + BAR,
        );
        if let Some(camera) = Camera::fitting(&nodes, self.bounds.size, corner) {
            self.look(camera, cx);
        }
    }

    /// Sleeps until a card's time next says something else, then draws, while it shows.
    fn sleep(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = Utc::now();
        let next = (self.agents())
            .filter_map(|pane| card::until_next_time(pane, now))
            .min();
        self.tick = next.filter(|_| self.shown).map(|next| {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(next).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.sleep(window, cx);
                    cx.notify();
                });
            })
        });
    }

    /// The plane was laid out at `bounds`. Runs while the window draws, when GPUI drops a
    /// `notify`, so what follows from new bounds waits until it has drawn.
    fn laid_out(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.bounds != bounds {
            self.bounds = bounds;
            cx.defer_in(window, |this, window, cx| this.changed(window, cx));
        }
    }

    /// `at`, a point in the window, from the plane's top left corner.
    fn on_plane(&self, at: Point<Pixels>) -> Point<Pixels> {
        at - self.bounds.origin
    }

    /// `bounds`, from the plane's top left corner, in the window.
    fn in_window(&self, bounds: Bounds<Pixels>) -> Bounds<Pixels> {
        Bounds::new(bounds.origin + self.bounds.origin, bounds.size)
    }

    /// The agents Focus on `pane`'s card shows: all those selected when it is one of them, else
    /// its own; none when they are too many.
    fn focus_from(&self, pane: PaneId) -> Option<Vec<PaneId>> {
        let panes = match self.selected.has(Node::Agent(pane)) {
            true => self.selected.agents().to_vec(),
            false => vec![pane],
        };
        (panes.len() <= FOCUS_MAX).then_some(panes)
    }

    /// Asks for the live terminals of `panes`, one to three of them.
    fn focus_on(&self, panes: Vec<PaneId>, cx: &mut Context<Self>) {
        cx.emit(CanvasRequest::Focus(panes));
    }

    /// Does what `item` of the menu of `pane`'s card says.
    fn pick(&mut self, pane: PaneId, item: CardItem, cx: &mut Context<Self>) {
        match item {
            CardItem::Ask(action) => cx.emit(CanvasRequest::Card(pane, action)),
            CardItem::Focus => {
                if let Some(panes) = self.focus_from(pane) {
                    self.focus_on(panes, cx);
                }
            }
        }
    }

    /// Does what `item` of the menu of `channel`'s hub or panel says.
    fn pick_hub(
        &mut self,
        channel: ChannelId,
        item: HubItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match item {
            HubItem::Ask(action) => cx.emit(CanvasRequest::Channel(channel, action)),
            HubItem::Pause => self.pause(channel, window, cx),
            HubItem::Resume => self.resume(channel, window, cx),
        }
    }

    /// The left button went down on the plane.
    fn press_plane(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.gesture = Some(Gesture::Pan {
            from: event.position,
            camera: self.camera.unwrap_or_default(),
            moved: false,
        });
        cx.notify();
    }

    /// The left button went down on `node`: selects it, or with Shift adds or removes it, and
    /// may start a drag.
    fn press_node(
        &mut self,
        node: Node,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        window.focus(&self.focus, cx);
        self.gesture = self.place(node).map(|start| Gesture::Drag {
            node,
            from: event.position,
            start,
            at: None,
        });
        let selected = match event.modifiers.shift {
            true => self.selected.toggled(node),
            false => {
                self.pressed = Some(node);
                node.into()
            }
        };
        self.set_selected(selected, window, cx);
    }

    /// The left button went down anywhere in the window, for the `clicks`th time there: twice
    /// opens the node the first was on. Whether it did, which leaves nothing for what is there.
    fn press_again(&mut self, clicks: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let node = self.pressed.take().filter(|node| self.has(*node));
        match node {
            Some(node) if clicks == 2 => {
                self.gesture = None;
                self.set_selected(node.into(), window, cx);
                self.open_selected(window, cx);
                true
            }
            _ => false,
        }
    }

    /// Opens what is selected, as a double-click and Enter do: the live terminals of up to
    /// three agents, or a channel's panel with the keyboard in its box.
    fn open_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.selected {
            Selection::Agents(panes) if panes.len() <= FOCUS_MAX => {
                self.focus_on(panes.clone(), cx);
            }
            Selection::Channel(_) => {
                self.panel_open = true;
                self.update_panel(window, cx);
                if let Some(panel) = &self.panel {
                    (panel.message).update(cx, |message, cx| message.focus(window, cx));
                }
            }
            Selection::Agents(_) | Selection::Nothing => {}
        }
    }

    /// The left button went down on `port` of `pane`'s card: an edge may follow the pointer.
    fn press_port(
        &mut self,
        pane: PaneId,
        port: Port,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Or the card is dragged.
        cx.stop_propagation();
        window.focus(&self.focus, cx);
        self.gesture = Some(Gesture::Connect {
            pane,
            port,
            from: event.position,
            to: None,
            role: joins_as(event.modifiers.alt),
        });
        cx.notify();
    }

    /// The pointer moved with the left button down, `alt` held or not.
    fn drag(&mut self, to: Point<Pixels>, alt: bool, cx: &mut Context<Self>) {
        let far = |from: Point<Pixels>| (to - from).magnitude() >= f64::from(DRAG_FROM);
        match &mut self.gesture {
            Some(Gesture::Pan {
                from,
                camera,
                moved,
            }) if *moved || far(*from) => {
                *moved = true;
                let camera = camera.panned(to - *from);
                self.look(camera, cx);
            }
            Some(Gesture::Drag {
                from, start, at, ..
            }) if at.is_some() || far(*from) => {
                let by = to - *from;
                let zoom = self.camera.unwrap_or_default().zoom;
                *at = Some(Place {
                    x: (start.x + f64::from(by.x) / zoom).round(),
                    y: (start.y + f64::from(by.y) / zoom).round(),
                });
                cx.notify();
            }
            Some(Gesture::Connect {
                from, to: at, role, ..
            }) if at.is_some() || far(*from) => {
                *at = Some(to);
                *role = joins_as(alt);
                cx.notify();
            }
            Some(Gesture::Look { map, grip }) => {
                let (map, grip) = (*map, *grip);
                self.look_on(map, grip, to, cx);
            }
            _ => {}
        }
    }

    /// The minimap: every node and the part of the canvas in view; `None` with no nodes.
    fn map(&self) -> Option<Map> {
        match self.gesture {
            Some(Gesture::Look { map, .. }) => Some(map),
            _ => Map::of(self.rects(), self.camera?.visible(self.bounds.size)),
        }
    }

    /// Where the minimap is in the window: the plane's bottom right corner.
    fn map_origin(&self) -> Point<Pixels> {
        let corner = self.bounds.bottom_right() - point(space::S4, space::S4);
        corner - point(minimap::SIZE.width, minimap::SIZE.height)
    }

    /// The left button went down on the minimap: on what is in view it takes hold of that,
    /// anywhere else it looks there first.
    fn press_map(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        window.focus(&self.focus, cx);
        let (Some(map), Some(camera)) = (self.map(), self.camera) else {
            return;
        };
        let under = map.place(event.position - self.map_origin());
        let shown = camera.visible(self.bounds.size);
        let middle = shown.middle();
        let grip = match shown.contains(under) {
            true => (middle.x - under.x, middle.y - under.y),
            false => (0., 0.),
        };
        self.gesture = Some(Gesture::Look { map, grip });
        self.look_on(map, grip, event.position, cx);
        cx.notify();
    }

    /// Looks at the place under `at`, in the window, on `map`, `grip` away from it.
    fn look_on(&mut self, map: Map, (x, y): (f64, f64), at: Point<Pixels>, cx: &mut Context<Self>) {
        let under = map.place(at - self.map_origin());
        let middle = Place {
            x: under.x + x,
            y: under.y + y,
        };
        let view = self.bounds.size;
        self.move_camera(|camera| camera.centred_on(middle, view), cx);
    }

    /// Alt went down or up: an edge being drawn joins as the other role.
    fn modifiers_changed(&mut self, event: &ModifiersChangedEvent, cx: &mut Context<Self>) {
        if let Some(Gesture::Connect { role, .. }) = &mut self.gesture {
            *role = joins_as(event.modifiers.alt);
            cx.notify();
        }
    }

    /// The left button came up: a node that moved is saved where it is, an edge joins what it
    /// was dropped on, and a press that never moved off the plane clears the selection.
    fn release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.gesture.take() {
            Some(Gesture::Drag {
                node, at: Some(at), ..
            }) => {
                let name = self.name(node).unwrap_or_default();
                self.save(vec![(node, at)], Moved::Dragged(name), window, cx);
            }
            Some(Gesture::Pan { moved: false, .. }) => self.selected = Selection::Nothing,
            Some(Gesture::Connect {
                pane,
                port,
                to: Some(to),
                role,
                ..
            }) => self.connect(pane, port, to, role, window, cx),
            _ => {}
        }
        self.update_panel(window, cx);
        cx.notify();
    }

    /// An edge from `port` of `pane`'s card was dropped at `to`, in the window: on a hub its
    /// agent joins that channel as `role`; on empty canvas New channel opens there; on a card,
    /// or off the canvas, nothing comes of it.
    fn connect(
        &mut self,
        pane: PaneId,
        port: Port,
        to: Point<Pixels>,
        role: ChannelRole,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.bounds.contains(&to) {
            return;
        }
        let at = self.on_plane(to);
        if let Some(channel) = self.hub_at(at, window) {
            if role_in(channel, pane) != Some(role) {
                self.join(channel.clone(), pane, role, window, cx);
            }
            return;
        }
        let on_card = (self.agents())
            .filter_map(|pane| self.agent_frame(pane.id))
            .any(|frame| frame.bounds.contains(&at));
        if !on_card {
            let place = self.camera.unwrap_or_default().to_canvas(at);
            let dropped = Dropped { pane, port, place };
            self.open_form(Some((dropped, role)), window, cx);
        }
    }

    /// Has `pane`'s agent join `channel` as `role`. The edge draws once the channel is read
    /// again.
    fn join(
        &self,
        channel: Channel,
        pane: PaneId,
        role: ChannelRole,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let agent = self.name(Node::Agent(pane)).unwrap_or_default();
        let title = format!("Couldn't add {agent} to #{}", channel.name);
        let joining = self.api.join_channel(channel.id, pane, role, cx);
        toast_failure(joining, title, window, cx);
    }

    /// Pauses `channel`; its hub says so once it is read again.
    fn pause(&self, channel: ChannelId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channel) = self.channel(channel) else {
            return;
        };
        let title = format!("Couldn't pause #{}", channel.name);
        let pausing = self.api.pause_channel(channel.id, cx);
        toast_failure(pausing, title, window, cx);
    }

    /// Resumes `channel`; its hub stops saying it is paused once it is read again.
    fn resume(&self, channel: ChannelId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channel) = self.channel(channel) else {
            return;
        };
        let title = format!("Couldn't resume #{}", channel.name);
        let resuming = self.api.resume_channel(channel.id, cx);
        toast_failure(resuming, title, window, cx);
    }

    /// Opens New channel: over where an edge was dropped, that agent joining it first as the
    /// role given, or under + Channel with nobody in it.
    fn open_form(
        &mut self,
        dropped: Option<(Dropped, ChannelRole)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let first = dropped.map(|(Dropped { pane, .. }, role)| First {
            pane,
            name: self.name(Node::Agent(pane)).unwrap_or_default(),
            role,
        });
        let dropped = dropped.map(|(dropped, _)| dropped);
        let (workspace, api) = (self.workspace, self.api.clone());
        let form = cx.new(|cx| NewChannelForm::new(workspace, first, api, window, cx));
        let _form = [
            // The hub it would make draws the name typed.
            cx.observe(&form, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &form,
                window,
                move |this, _, new_channel::Closed(made), window, cx| {
                    this.making = None;
                    window.focus(&this.focus, cx);
                    if let Some(channel) = made {
                        this.made(channel.clone(), dropped, window, cx);
                    }
                    cx.notify();
                },
            ),
        ];
        self.making = Some(Making {
            form,
            dropped,
            _form,
        });
        self.set_selected(Selection::Nothing, window, cx);
    }

    /// Shows `channel`, just made, selected: where the edge was dropped, or in a free place.
    fn made(
        &mut self,
        channel: Channel,
        dropped: Option<Dropped>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let node = Node::Channel(channel.id);
        if let Some(Dropped { place, .. }) = dropped {
            self.save(vec![(node, place)], Moved::Found, window, cx);
        }
        if self.channel(channel.id).is_none() {
            self.channels.push(channel);
        }
        self.show(node, window, cx);
    }

    /// What `node` is called, a channel with its `#`.
    fn name(&self, node: Node) -> Option<SharedString> {
        match node {
            Node::Agent(pane) => {
                let pane = self.pane(pane)?;
                Some(card::name(pane, card::agent(pane)?))
            }
            Node::Channel(channel) => {
                let channel = self.channel(channel)?;
                Some(format!("#{}", channel.name).into())
            }
        }
    }

    /// The wheel or two fingers pan; with ctrl (cmd on macOS) the wheel zooms about the pointer.
    fn scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let by = event.delta.pixel_delta(LINE);
        let at = self.on_plane(event.position);
        match event.modifiers.secondary(cx) {
            true => self.move_camera(|camera| camera.wheeled(by.y, at), cx),
            false => self.move_camera(|camera| camera.panned(by), cx),
        }
    }

    fn pinch(&mut self, event: &PinchEvent, cx: &mut Context<Self>) {
        let at = self.on_plane(event.position);
        let by = 1. + f64::from(event.delta);
        self.move_camera(|camera| camera.zoomed_to(camera.zoom * by, at), cx);
    }

    /// Opens `node`'s context menu of `items` at `at`, in the window, selecting it unless it
    /// is among those selected; `pick` does what is picked.
    fn open_menu<A: Copy + 'static>(
        &mut self,
        node: Node,
        items: &[Item<A>],
        pick: impl Fn(&mut Self, A, &mut Window, &mut Context<Self>) + 'static,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.selected.has(node) {
            self.selected = node.into();
        }
        self.gesture = None;
        let menu = cx.new(|cx| ContextMenu::new(items.to_vec(), at, cx));
        window.focus(&menu.focus_handle(cx), cx);
        let closed = cx.subscribe_in(
            &menu,
            window,
            move |this, _, Closed(picked): &Closed<A>, window, cx| {
                this.menu = None;
                window.focus(&this.focus, cx);
                this.update_panel(window, cx);
                if let Some(action) = picked {
                    pick(this, *action, window, cx);
                }
                cx.notify();
            },
        );
        self.menu = Some((menu.into(), closed));
        cx.notify();
    }

    /// Selects the node `step` along from the one selected last, wrapping around, and brings it
    /// into view.
    fn step(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let nodes: Vec<Node> = self.nodes().collect();
        if nodes.is_empty() {
            return;
        }
        let last = self.selected.last();
        let at = last.and_then(|node| nodes.iter().position(|other| *other == node));
        let to = match at {
            Some(at) => (at as isize + step).rem_euclid(nodes.len() as isize) as usize,
            None if step > 0 => 0,
            None => nodes.len() - 1,
        };
        self.set_selected(nodes[to].into(), window, cx);
        self.reveal(nodes[to], window, cx);
    }

    /// Pans to put `node` in the middle, unless all of it that draws shows.
    fn reveal(&mut self, node: Node, window: &Window, cx: &mut Context<Self>) {
        let (Some(place), Some(camera)) = (self.place(node), self.camera) else {
            return;
        };
        let frame = match node {
            Node::Agent(pane) => self.agent_frame(pane),
            Node::Channel(id) => {
                (self.channel(id)).and_then(|channel| self.hub_frame(channel, window))
            }
        };
        let plane = Bounds::new(Point::default(), self.bounds.size);
        if !frame.is_some_and(|frame| frame.bounds.is_contained_within(&plane)) {
            let middle = node.rect(place).middle();
            self.look(camera.centred_on(middle, self.bounds.size), cx);
        }
    }

    /// The edges that show, the selected ones on top.
    fn edges(&self, window: &Window, cx: &App) -> Edges {
        let s = cx.theme().semantic();
        let shown = Bounds::new(Point::default(), self.bounds.size);
        let mut edges: Vec<(bool, Edge, Stroke)> = Vec::new();
        for channel in &self.channels {
            let Some(hub) = self.hub_frame(channel, window) else {
                continue;
            };
            for member in &channel.members {
                let card = (self.agents())
                    .find(|pane| pane.id == member.pane)
                    .and_then(|pane| Some((pane, self.agent_frame(pane.id)?)));
                let Some((pane, card)) = card else {
                    continue;
                };
                let selected =
                    self.has_selected(channel) || self.selected.has(Node::Agent(pane.id));
                let (color, width) = match (pane.state, selected) {
                    (AgentState::Blocked, _) => (s.destructive, EDGE),
                    (_, true) => (s.foreground, EDGE_SELECTED),
                    (_, false) => (s.ring, EDGE),
                };
                let edge = Edge::between(card.ports, card.scale, hub.bounds);
                let stroke = Stroke {
                    color,
                    width: edge_width(width, card.scale),
                    dashed: false,
                    at_card: true,
                    at_hub: member.role == ChannelRole::Member,
                };
                edges.push((selected, edge, stroke));
            }
        }
        edges.retain(|(_, edge, _)| edge.bounds().intersects(&shown));
        edges.sort_by_key(|(selected, ..)| *selected);
        (edges.into_iter())
            .map(|(_, edge, stroke)| (edge, stroke))
            .collect()
    }

    /// The edge being drawn, to the hub or the pointer it is at, or to the channel New channel
    /// would make.
    fn drawn_edge(&self, window: &Window, cx: &App) -> Option<(Edge, Stroke)> {
        let stroke = |card: Frame, role| Stroke {
            color: cx.theme().semantic().muted_foreground,
            width: edge_width(EDGE_SELECTED, card.scale),
            dashed: true,
            at_card: role == ChannelRole::Listener,
            at_hub: role == ChannelRole::Member,
        };
        if let Some(Gesture::Connect {
            pane,
            port,
            to: Some(to),
            role,
            ..
        }) = self.gesture
        {
            let (card, to) = (self.agent_frame(pane)?, self.on_plane(to));
            let hub = self
                .hub_at(to, window)
                .and_then(|hub| self.hub_frame(hub, window));
            let edge = match hub {
                Some(hub) => Edge::from_port(card.ports, card.scale, port, hub.bounds),
                None => Edge::loose(card.ports, card.scale, port, to),
            };
            return Some((edge, stroke(card, role)));
        }
        let making = self.making.as_ref()?;
        let Dropped { pane, port, .. } = making.dropped?;
        let (card, (_, hub)) = (self.agent_frame(pane)?, self.hub_to_make(window, cx)?);
        let edge = Edge::from_port(card.ports, card.scale, port, hub.bounds);
        Some((edge, stroke(card, making.form.read(cx).first()?.role)))
    }

    /// The name and the frame of the hub New channel would make where an edge was dropped.
    fn hub_to_make(&self, window: &Window, cx: &App) -> Option<(SharedString, Frame)> {
        let making = self.making.as_ref()?;
        let place = making.dropped?.place;
        let name = making.form.read(cx).name(cx);
        let name = name.unwrap_or_else(|| NO_NAME.into());
        let frame = self.hub_frame_at(place, &name, 1, window)?;
        Some((name, frame))
    }

    /// The plane itself: it tells the view its bounds, draws the grid's dots and `edges`, and
    /// follows the pointer anywhere in the window while the button is down.
    fn plane(&self, edges: Edges, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (camera, pressed) = (self.camera.unwrap_or_default(), self.gesture.is_some());
        let (laid_out, moves, ups) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        let downs = cx.weak_entity();
        canvas(
            move |bounds, window, cx| {
                let _ = laid_out.update(cx, |this, cx| this.laid_out(bounds, window, cx));
            },
            move |bounds, (), window, cx| {
                grid::paint(bounds, camera, window, cx);
                for (edge, stroke) in edges {
                    edge.paint(bounds.origin, stroke, window);
                }
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                        return;
                    }
                    let opened = downs.update(cx, |this, cx| {
                        this.press_again(event.click_count, window, cx)
                    });
                    if opened.unwrap_or_default() {
                        cx.stop_propagation();
                    }
                });
                if !pressed {
                    return;
                }
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let _ = moves.update(cx, |this, cx| match event.pressed_button {
                        Some(MouseButton::Left) => {
                            this.drag(event.position, event.modifiers.alt, cx);
                        }
                        // The button came up where the window couldn't see it.
                        _ => this.release(window, cx),
                    });
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                        let _ = ups.update(cx, |this, cx| this.release(window, cx));
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    /// The cards, or the live terminals, that show, the one dragged or selected on top.
    fn cards(&self, now: DateTime<Utc>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let live = self.camera.is_some_and(Camera::live);
        (self.on_screen().into_iter())
            .filter_map(|pane| {
                let frame = self.agent_frame(pane.id)?;
                match live {
                    true => self.live_terminal(pane, frame, cx),
                    false => {
                        let panes = self.panes.as_deref().unwrap_or_default();
                        let workers = Workers::of(pane, panes, &self.channels);
                        Some(self.card(Card::of(pane, &self.prs, workers, now)?, frame, cx))
                    }
                }
            })
            .collect()
    }

    /// The hubs that show, over the cards, the one dragged or selected on top.
    fn hubs(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut shown = Bounds::new(Point::default(), self.bounds.size);
        // A paused one above the view still hangs into it.
        shown.origin.y -= PAUSED_REACH;
        shown.size.height += PAUSED_REACH;
        let mut hubs: Vec<(&Channel, Frame)> = (self.channels.iter())
            .filter_map(|channel| Some((channel, self.hub_frame(channel, window)?)))
            .filter(|(_, frame)| frame.bounds.intersects(&shown))
            .collect();
        hubs.sort_by_key(|(channel, _)| self.has_selected(channel));
        (hubs.into_iter())
            .flat_map(|(channel, frame)| self.hub(channel, frame, window, cx))
            .collect()
    }

    /// `channel`'s hub, with what pressing it does, what a paused one says below it, and what
    /// dropping the edge at it does; tests find it as `hub <name>`.
    fn hub(
        &self,
        channel: &Channel,
        frame: Frame,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let (id, name) = (channel.id, channel.name.clone());
        let Frame { bounds, scale, .. } = frame;
        let joining = match self.gesture {
            Some(Gesture::Connect {
                pane,
                to: Some(to),
                role,
                ..
            }) => (self.hub_at(self.on_plane(to), window))
                .filter(|hub| hub.id == id)
                .map(|hub| join_hint(&hub.name, role_in(hub, pane), role)),
            _ => None,
        };
        let ring = match (&joining, channel.paused, self.has_selected(channel)) {
            (Some(_), ..) => Ring::Selected,
            (None, true, _) => Ring::Paused,
            (None, false, true) => Ring::Selected,
            (None, false, false) => Ring::Plain,
        };
        let pill = HubPill::new(name.clone(), channel.members.len(), bounds.size, scale);
        let hub = div()
            .id(SharedString::from(format!("hub-{id}")))
            .debug_selector(move || format!("hub {name}"))
            .absolute()
            .left(bounds.left())
            .top(bounds.top())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event, window, cx| {
                    this.press_node(Node::Channel(id), event, window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    // Or the plane takes the keyboard back from the menu.
                    cx.stop_propagation();
                    let (node, at) = (Node::Channel(id), event.position);
                    let Some(channel) = this.channel(id) else {
                        return;
                    };
                    let menu = hub_menu(channel, this.can_pause);
                    let pick = move |this: &mut Self,
                                     item,
                                     window: &mut Window,
                                     cx: &mut Context<Self>| {
                        this.pick_hub(id, item, window, cx);
                    };
                    this.open_menu(node, &menu, pick, at, window, cx);
                }),
            )
            .child(pill.ring(ring))
            .into_any_element();
        let paused = (channel.paused).then(|| self.paused(channel, bounds, cx).into_any_element());
        let hint = joining.map(|hint| {
            // Placed like core-gpui's `Tooltip`, which shows on a hover only.
            deferred(
                anchored()
                    .attach(self.in_window(bounds), Anchor::TopCenter)
                    .anchor(Anchor::BottomCenter)
                    .offset(point(px(0.), -space::S1_5))
                    .child(
                        div()
                            .debug_selector(|| "join hint".into())
                            .child(TooltipContent::new(hint)),
                    ),
            )
            .into_any_element()
        });
        [Some(hub), paused, hint].into_iter().flatten().collect()
    }

    /// Penpot `Paused`: what hangs below a paused `channel`'s hub, at its normal size however
    /// small the hub is, so it can always be resumed.
    fn paused(&self, channel: &Channel, hub: Bounds<Pixels>, cx: &mut Context<Self>) -> Div {
        let s = cx.theme().semantic();
        let (id, name) = (channel.id, channel.name.clone());
        // Filled, so it can be read over the cards it may cover once they are small.
        let note = div()
            .p(space::S1)
            .rounded(s.radius_md)
            .bg(s.background)
            .flex()
            .flex_col()
            .items_center()
            .gap(space::S1)
            .line_height(relative(line_height::NORMAL))
            .child(
                div()
                    .debug_selector({
                        let name = name.clone();
                        move || format!("paused {name}")
                    })
                    .text_size(font_size::XS)
                    .text_color(s.warning)
                    .child(paused_note(channel)),
            )
            .child(
                div()
                    .debug_selector(move || format!("resume {name}"))
                    // A press on it isn't one on the plane.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Button::new(SharedString::from(format!("resume-{id}")))
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Xs)
                            .label("Resume")
                            .on_click(
                                cx.listener(move |this, _, window, cx| this.resume(id, window, cx)),
                            ),
                    ),
            );
        div()
            .absolute()
            .left(hub.center().x - PAUSED_WIDTH / 2.)
            .top(hub.bottom() + PAUSED_BELOW - space::S1)
            .w(PAUSED_WIDTH)
            .flex()
            .justify_center()
            .child(note)
    }

    /// The hub New channel would make where an edge was dropped, and the form over it.
    fn new_channel(&self, window: &Window, cx: &App) -> Option<(AnyElement, AnyElement)> {
        let making = self.making.as_ref()?;
        let (name, Frame { bounds, scale, .. }) = self.hub_to_make(window, cx)?;
        let hub = div()
            .debug_selector(|| "hub to make".into())
            .absolute()
            .left(bounds.left())
            .top(bounds.top())
            .child(HubPill::new(name, 1, bounds.size, scale).ring(Ring::Selected));
        let form = anchored()
            .attach(self.in_window(bounds), Anchor::TopCenter)
            .anchor(Anchor::BottomCenter)
            .offset(point(px(0.), -FORM_ABOVE))
            .snap_to_window_with_margin(space::S2)
            .child(making.form.clone());
        let form = deferred(form).with_priority(1);
        Some((hub.into_any_element(), form.into_any_element()))
    }

    /// One card, with what pressing it does; tests find it as `card <name>`.
    fn card(&self, card: Card, frame: Frame, cx: &mut Context<Self>) -> AnyElement {
        let (pane, name) = (card.pane, card.name.clone());
        let can_focus = self.focus_from(pane).is_some();
        // A press on a button isn't one on the card.
        let buttons = || {
            div()
                .flex_none()
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
        };
        let actions = vec![
            buttons()
                .debug_selector(|| "focus card".into())
                .child(
                    icon_button("focus-card", IconName::Maximize2)
                        .disabled(!can_focus)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pick(pane, CardItem::Focus, cx);
                        })),
                )
                .into_any_element(),
            buttons()
                .debug_selector(|| "card menu".into())
                .child(self.dropdown_menu(pane, cx))
                .into_any_element(),
        ];
        let card = AgentCard::new(card, frame.scale)
            .selected(self.selected.has(Node::Agent(pane)))
            .actions(actions);
        self.agent_node("card", pane, name, frame, card, cx)
    }

    /// `pane`'s live terminal, in its card's place (Penpot "Canvas — zoomed in"): under its
    /// header, which is pressed as a card is, and ringed as one. A press in the terminal is the
    /// terminal's; tests find it all as `live <name>` and the terminal as `terminal <name>`.
    fn live_terminal(
        &self,
        pane: &Pane,
        frame: Frame,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let s = cx.theme().semantic();
        let (id, name) = (pane.id, card::name(pane, card::agent(pane)?));
        let view = self.live.terminal(id)?.clone();
        let header = PaneHeader::new(name.clone())
            .state(pane.state, pane.exit_code)
            .in_shell(pane::in_shell(pane))
            .orchestrator(pane.orchestrator)
            .menu(self.dropdown_menu(id, cx));
        let ring = match (pane.state, self.selected.has(Node::Agent(id))) {
            (AgentState::Blocked, _) => Some(s.destructive),
            (_, true) => Some(s.ring),
            (_, false) => None,
        };
        let selector = format!("terminal {name}");
        let terminal = div()
            .debug_selector(move || selector.clone())
            .size_full()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(terminal::cached(view));
        let framed = pane::framed(header, None, terminal, s.radius_lg, ring, cx)
            .w(frame.bounds.size.width)
            .h(frame.bounds.size.height);
        Some(self.agent_node("live", id, name, frame, framed, cx))
    }

    /// The `…` of `pane`'s card or header, opening its menu.
    fn dropdown_menu(&self, pane: PaneId, cx: &mut Context<Self>) -> DropdownMenu {
        let this = cx.weak_entity();
        let items = self.card_menu(pane);
        let menu = dropdown(&items, move |item, _, cx| {
            let _ = this.update(cx, |this, cx| this.pick(pane, item, cx));
        });
        DropdownMenu::new("card-menu")
            .trigger(icon_button("card-menu-trigger", IconName::Ellipsis))
            .content(menu)
    }

    /// `drawn`, the card or the live terminal of `pane`'s agent, in `frame` with its ports, and
    /// what pressing it does; tests find it as `<what> <name>`.
    fn agent_node(
        &self,
        what: &'static str,
        pane: PaneId,
        name: SharedString,
        frame: Frame,
        drawn: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ports = [Port::Left, Port::Right].map(|port| self.port(pane, &name, port, frame, cx));
        div()
            .id(SharedString::from(format!("{what}-{pane}")))
            .debug_selector(move || format!("{what} {name}"))
            .absolute()
            .left(frame.bounds.left())
            .top(frame.bounds.top())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event, window, cx| {
                    this.press_node(Node::Agent(pane), event, window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    // Or the plane takes the keyboard back from the menu.
                    cx.stop_propagation();
                    let (node, at) = (Node::Agent(pane), event.position);
                    let pick =
                        move |this: &mut Self, item, _: &mut Window, cx: &mut Context<Self>| {
                            this.pick(pane, item, cx);
                        };
                    let menu = this.card_menu(pane);
                    this.open_menu(node, &menu, pick, at, window, cx);
                }),
            )
            .child(drawn)
            .children(ports)
            .into_any_element()
    }

    /// Penpot `PortIn` and `PortOut`: where an edge from `pane`'s card in `card` starts. It is
    /// lit under the pointer and while its edge is drawn; tests find it as `port left <name>`.
    fn port(
        &self,
        pane: PaneId,
        name: &SharedString,
        port: Port,
        card: Frame,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let s = cx.theme().semantic();
        let (dot, reach) = (PORT * card.scale, PORT * PORT_REACH * card.scale);
        let side = match port {
            Port::Left => "left",
            Port::Right => "right",
        };
        let from = match (&self.gesture, &self.making) {
            (Some(Gesture::Connect { pane, port, .. }), _) => Some((*pane, *port)),
            (_, Some(making)) => making.dropped.map(|dropped| (dropped.pane, dropped.port)),
            _ => None,
        };
        let lit = from == Some((pane, port));
        let at = port.middle(card.ports) - card.bounds.origin;
        let (selector, group) = (format!("port {side} {name}"), format!("port-{side}-{pane}"));
        div()
            .id(SharedString::from(group.clone()))
            .group(SharedString::from(group.clone()))
            .debug_selector(move || selector.clone())
            .absolute()
            .left(at.x - px(reach / 2.))
            .top(at.y - px(reach / 2.))
            .size(px(reach))
            .flex()
            .items_center()
            .justify_center()
            .cursor(CursorStyle::Crosshair)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event, window, cx| {
                    this.press_port(pane, port, event, window, cx);
                }),
            )
            .child(
                div()
                    .size(px(dot))
                    .rounded_full()
                    .border(px(1.5 * card.scale))
                    .border_color(if lit { s.ring } else { s.muted_foreground })
                    .bg(if lit { s.foreground } else { s.card })
                    .group_hover(SharedString::from(group), |dot| {
                        dot.border_color(s.ring).bg(s.foreground)
                    }),
            )
    }

    /// What lies over the canvas: `card`, a `border` stroke inside, `radius-md`, `shadow.sm`.
    fn over(&self, cx: &App) -> Div {
        let s = cx.theme().semantic();
        div()
            .absolute()
            .rounded(s.radius_md)
            .border_1()
            .border_color(s.border)
            .bg(s.card)
            .shadow(shadow::SM.to_vec())
            .occlude()
    }

    /// Penpot `CanvasToolbar` and `ZoomControls`: 40px high with `space.1` around its buttons.
    fn bar(&self, cx: &App) -> Div {
        self.over(cx)
            .h(BAR)
            .flex()
            .items_center()
            // The stroke takes a pixel of the padding.
            .p(space::S1 - px(1.))
    }

    /// Penpot `CodexOffer`, at the bottom left; none on a canvas too narrow for it. `above` is
    /// how far up the zoom controls are.
    fn codex_offer(&self, above: Pixels, cx: &mut Context<Self>) -> Option<AnyElement> {
        let room = self.bounds.size.width - space::S4 * 2.;
        if room < OFFER || !self.offers_codex_rule(cx) {
            return None;
        }
        // Above the zoom controls and the minimap where it doesn't fit beside them.
        let up = match room < OFFER + space::S2 + minimap::SIZE.width {
            true => above + BAR + space::S2,
            false => px(0.),
        };
        let canvas = cx.entity().downgrade();
        let allow = {
            let canvas = canvas.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = canvas.update(cx, |_, cx| cx.emit(CanvasRequest::AllowCodex));
            }
        };
        let not_now = move |_: &mut Window, cx: &mut App| {
            gui_state::update(cx, |state| state.codex_offer_dismissed = true);
            let _ = canvas.update(cx, |_, cx| cx.notify());
        };
        let row = suggestion_row(
            "codex offer".into(),
            IconName::Hash,
            Sentence {
                selector: "codex offer text".into(),
                lead: "",
                name: "".into(),
                tail: "Codex may ask you before each post.".into(),
            },
            [
                RowAction {
                    id: "codex-offer-allow".into(),
                    label: "Always allow",
                    selector: "codex offer allow".into(),
                    on_click: Rc::new(allow),
                },
                RowAction {
                    id: "codex-offer-not-now".into(),
                    label: "Not now",
                    selector: "codex offer not now".into(),
                    on_click: Rc::new(not_now),
                },
            ],
            cx,
        );
        let bar = self.bar(cx).bottom(space::S4 + up).left(space::S4);
        let bar = bar.w(OFFER).pl(space::S3 - px(1.));
        Some(
            bar.child(div().flex_1().min_w_0().child(row))
                .into_any_element(),
        )
    }

    /// The rule between a bar's groups of buttons.
    fn bar_rule() -> Div {
        div()
            .h(space::S4)
            .flex()
            .child(Separator::new().orientation(SeparatorOrientation::Vertical))
    }

    /// Penpot `Minimap`: every node, a blocked agent in `destructive`, and the part of the
    /// canvas in view, which can be dragged. Tests find that as `minimap view` and a node as
    /// `minimap <name>`.
    fn minimap(&self, map: Map, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let s = cx.theme().semantic();
        // The stroke takes a pixel at the left and the top.
        let part = |part: Rect| {
            let Bounds { origin, size } = map.bounds(part);
            div()
                .absolute()
                .left(origin.x - px(1.))
                .top(origin.y - px(1.))
                .w(size.width)
                .h(size.height)
        };
        let nodes: Vec<Div> = (self.nodes())
            .filter_map(|node| {
                let (rect, name) = (node.rect(self.place(node)?), self.name(node)?);
                let (color, radius) = match node {
                    Node::Agent(pane) => match self.pane(pane)?.state {
                        AgentState::Blocked => (s.destructive, s.radius_xs),
                        _ => (s.ring, s.radius_xs),
                    },
                    Node::Channel(_) => (s.muted_foreground, s.radius_sm),
                };
                let node = part(rect).rounded(radius).bg(color);
                Some(node.debug_selector(move || format!("minimap {name}")))
            })
            .collect();
        let shown = self.camera.unwrap_or_default().visible(self.bounds.size);
        let view = part(shown)
            .debug_selector(|| "minimap view".into())
            .rounded(s.radius_sm)
            .border_1()
            .border_color(s.foreground);
        self.over(cx)
            .debug_selector(|| "minimap".into())
            .bottom(space::S4)
            .right(space::S4)
            .w(minimap::SIZE.width)
            .h(minimap::SIZE.height)
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press_map))
            .children(nodes)
            .child(view)
    }

    /// The toolbar, at the top left: + Agent and + Channel, with New channel under it while it
    /// is open from there, then Tidy.
    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let button = |id: &'static str, label: &'static str| {
            Button::new(id)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Sm)
                .label(label)
        };
        let form = (self.making.as_ref())
            .filter(|making| making.dropped.is_none())
            .map(|making| {
                div().absolute().top_full().left_0().child(
                    deferred(
                        anchored()
                            .offset(point(px(0.), space::S2))
                            .child(making.form.clone()),
                    )
                    .with_priority(1),
                )
            });
        self.bar(cx)
            .top(space::S4)
            .left(space::S4)
            .child(div().debug_selector(|| "canvas new agent".into()).child(
                button("canvas-new-agent", "+ Agent").on_click(|_, window, cx| {
                    window.dispatch_action(Box::new(NewAgent), cx);
                }),
            ))
            .child(
                div()
                    .relative()
                    .debug_selector(|| "canvas new channel".into())
                    .child(button("canvas-new-channel", "+ Channel").on_click(
                        cx.listener(|this, _, window, cx| this.open_form(None, window, cx)),
                    ))
                    .children(form),
            )
            .child(Self::bar_rule())
            .child(
                div().debug_selector(|| "canvas tidy".into()).child(
                    button("canvas-tidy", "Tidy")
                        .on_click(cx.listener(|this, _, window, cx| this.tidy(window, cx))),
                ),
            )
    }

    /// The zoom controls, at the bottom right, `above` that much there: −, the level, + and Fit.
    fn zoom_controls(&self, above: Pixels, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let camera = self.camera.unwrap_or_default();
        let s = cx.theme().semantic();
        let button = |id: &'static str, icon: IconName| {
            Button::new(id)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::IconSm)
                .icon(icon)
        };
        self.bar(cx)
            .bottom(space::S4 + above)
            .right(space::S4)
            .gap(space::S0_5)
            .child(div().debug_selector(|| "zoom out".into()).child(
                button("zoom-out", IconName::Minus).on_click(
                    cx.listener(move |this, _, _, cx| this.zoom_to(camera.step_out(), cx)),
                ),
            ))
            // As wide as "100%", so − stays under the pointer as the level changes.
            .child(
                div()
                    .debug_selector(|| "zoom level".into())
                    .min_w(space::S8)
                    .flex()
                    .justify_center()
                    .text_size(font_size::XS)
                    .text_color(s.muted_foreground)
                    .child(camera.level()),
            )
            .child(div().debug_selector(|| "zoom in".into()).child(
                button("zoom-in", IconName::Plus).on_click(
                    cx.listener(move |this, _, _, cx| this.zoom_to(camera.step_in(), cx)),
                ),
            ))
            .child(Self::bar_rule())
            .child(
                div().debug_selector(|| "zoom fit".into()).child(
                    button("zoom-fit", IconName::Scan)
                        .on_click(cx.listener(|this, _, _, cx| this.fit(cx))),
                ),
            )
    }

    /// Penpot "Canvas — empty": why there is nothing on it, and New agent.
    fn empty(&self, cx: &App) -> Div {
        let s = cx.theme().semantic();
        self.centred()
            .debug_selector(|| "canvas empty".into())
            .gap(space::S2)
            .child(
                div()
                    .text_size(font_size::SM)
                    .font_weight(font_weight::MEDIUM)
                    .text_color(s.foreground)
                    .child("No agents here yet"),
            )
            .child(
                div()
                    .text_size(font_size::XS)
                    .text_color(s.muted_foreground)
                    .child("Start one, or run an agent in one of this workspace's shells."),
            )
            .child(
                div().pt(space::S3).child(
                    Button::new("canvas-empty-new-agent")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .label("New agent")
                        .on_click(|_, window, cx| window.dispatch_action(Box::new(NewAgent), cx)),
                ),
            )
    }

    /// A column in the middle of the plane.
    fn centred(&self) -> Div {
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .text_center()
            .p(space::S8)
            .line_height(relative(line_height::NORMAL))
    }
}

/// A ghost icon-xs button in a card's header or a live terminal's.
fn icon_button(id: &'static str, icon: IconName) -> Button {
    Button::new(id)
        .variant(ButtonVariant::Ghost)
        .size(ButtonSize::IconXs)
        .icon(icon)
}

/// What an agent dragged to a channel joins it as: a listener with `alt` held.
fn joins_as(alt: bool) -> ChannelRole {
    match alt {
        true => ChannelRole::Listener,
        false => ChannelRole::Member,
    }
}

/// What `pane`'s agent is in `channel`, if it is in it.
pub fn role_in(channel: &Channel, pane: PaneId) -> Option<ChannelRole> {
    let member = channel.members.iter().find(|member| member.pane == pane)?;
    Some(member.role)
}

/// Lets `write` finish, and says `title` in a toast if it fails.
pub fn toast_failure<V: 'static>(
    write: Task<anyhow::Result<()>>,
    title: String,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    cx.spawn_in(window, async move |this, cx| {
        if let Err(err) = write.await {
            let _ = this.update_in(cx, |_, window, cx| failed(title, &err, window, cx));
        }
    })
    .detach();
}

/// Where each of `nodes` is.
fn places(nodes: &[CanvasNode]) -> HashMap<Node, Place> {
    (nodes.iter())
        .filter_map(|node| {
            let place = Place {
                x: node.x,
                y: node.y,
            };
            Some((Node::of(node)?, place))
        })
        .collect()
}

impl Focusable for CanvasView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for CanvasView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_live(window, cx);
        let s = cx.theme().semantic();
        let empty = self.panes.is_some() && self.nodes().next().is_none();
        let failure = match &self.places {
            Places::Failed(why) => Some(why.clone()),
            Places::Reading | Places::Read(_) => None,
        };
        let cursor = match self.gesture {
            Some(
                Gesture::Pan { moved: true, .. }
                | Gesture::Drag { at: Some(_), .. }
                | Gesture::Look { .. },
            ) => Some(CursorStyle::ClosedHand),
            Some(Gesture::Connect { .. }) => Some(CursorStyle::Crosshair),
            _ => None,
        };
        let edges = self.edges(window, cx);
        let cards = self.cards(Utc::now(), cx);
        // Over the cards it crosses, so where it goes can always be seen.
        let drawn_edge = (self.drawn_edge(window, cx)).map(|(edge, stroke)| {
            let paint = move |bounds: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
                edge.paint(bounds.origin, stroke, window);
            };
            canvas(|_, _, _| (), paint).absolute().inset_0()
        });
        let hubs = self.hubs(window, cx);
        let (hub_to_make, form) = self.new_channel(window, cx).unzip();
        let plane = div()
            .debug_selector(|| "canvas".into())
            .key_context(keymap::CANVAS)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &NextCard, window, cx| this.step(1, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousCard, window, cx| {
                this.step(-1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenCard, window, cx| {
                this.open_selected(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ClearSelection, window, cx| {
                // A drag under way is given up, its node back where it was.
                if this.gesture.take().is_none() {
                    this.selected = Selection::Nothing;
                }
                this.update_panel(window, cx);
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press_plane))
            .on_scroll(cx.listener(|this, event, _, cx| this.scroll(event, cx)))
            .on_pinch(cx.listener(|this, event, _, cx| this.pinch(event, cx)))
            .on_modifiers_changed(
                cx.listener(|this, event, _, cx| this.modifiers_changed(event, cx)),
            )
            .when_some(cursor, |plane, cursor| plane.cursor(cursor))
            .absolute()
            .inset_0()
            .overflow_hidden()
            .bg(s.background)
            .child(self.plane(edges, cx))
            .children(cards)
            .children(drawn_edge)
            .children(hubs)
            .children(hub_to_make);
        let map = self.map();
        let above = map.map_or(px(0.), |_| minimap::SIZE.height + space::S2);
        // The bars are beside the plane, not in it, so Tab and Enter are a focused button's.
        div()
            .relative()
            .size_full()
            .child(plane)
            .map(|view| match failure {
                Some(why) => view.child(
                    self.centred()
                        .text_size(font_size::SM)
                        .text_color(s.muted_foreground)
                        .child(why),
                ),
                None if empty => view.child(self.empty(cx)),
                None => view,
            })
            .child(self.toolbar(cx))
            .child(self.zoom_controls(above, cx))
            .children(self.codex_offer(above, cx))
            .children(map.map(|map| self.minimap(map, cx)))
            .children(self.menu.as_ref().map(|(menu, _)| menu.clone()))
            .children(form)
    }
}

/// Its tests, and the harness the panels' tests share.
#[cfg(test)]
pub(super) mod tests {
    use std::cell::RefCell;

    use agentdeck_client::ws::{Event, Outgoing, Remote};
    use agentdeck_core::PaneKind;
    use agentdeck_core::ws::{ClientMessage, StreamId};
    use brrritscold_core_gpui::Root;
    use gpui::{Modifiers, ScrollDelta, TestAppContext, TouchPhase, VisualTestContext, size};

    use super::*;
    use crate::api::fake::FakeApi;
    use crate::connection::fake::FakeConnector;
    use crate::connection::{Connector, Status};
    use crate::notice;
    use crate::overview::Snapshot;
    use crate::overview::fixtures::{self, id};
    use crate::pane::fixtures::shell_pane;

    const WORKSPACE: u32 = 1;

    /// The canvas with its panel beside it, as the Workspace's view shows them.
    struct Beside(Entity<CanvasView>);

    impl Render for Beside {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .flex()
                .child(div().flex_1().min_w_0().child(self.0.clone()))
                .children(self.0.read(cx).panel())
        }
    }

    pub struct Harness {
        pub api: Arc<FakeApi>,
        remote: Remote,
        _connection: Entity<Connection>,
        view: Entity<CanvasView>,
        requests: Rc<RefCell<Vec<CanvasRequest>>>,
        _requests: Subscription,
    }

    /// What became of a pane's stream.
    #[derive(Debug, PartialEq)]
    enum Attached {
        /// It was asked for.
        To(PaneId, StreamId),
        /// It was ended.
        No(StreamId),
    }

    /// An agent called `name` in pane `n`.
    pub fn agent(n: u32, name: &str) -> Pane {
        Pane {
            kind: PaneKind::Agent,
            agent: Some(Agent::Claude),
            name: Some(name.into()),
            ..shell_pane(n, id(WORKSPACE))
        }
    }

    pub fn node(pane: u32, x: f64, y: f64) -> CanvasNode {
        CanvasNode {
            pane: Some(id(pane)),
            channel: None,
            x,
            y,
        }
    }

    /// The canvas's origin at the view's top left corner, at 50%: its agents are cards.
    const CARDS: Camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 0.5,
    };

    /// The same at 100%: they are live terminals.
    const FULL: Camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
    };

    /// The canvas of workspace 1 showing `panes`, whose nodes are `nodes`, in a 1200×800
    /// window it fills, looked at from its origin at 50%.
    fn open(
        panes: Vec<Pane>,
        nodes: Vec<CanvasNode>,
        cx: &mut TestAppContext,
    ) -> (Harness, &mut VisualTestContext) {
        open_at(CARDS, panes, nodes, cx)
    }

    /// [`open`], looked at from `camera`.
    fn open_at(
        camera: Camera,
        panes: Vec<Pane>,
        nodes: Vec<CanvasNode>,
        cx: &mut TestAppContext,
    ) -> (Harness, &mut VisualTestContext) {
        cx.update(|cx| {
            brrritscold_core_gpui::init(cx);
            gui_state::update(cx, |state| state.set_camera(id(WORKSPACE), Some(camera)));
        });
        open_as_left(panes, nodes, cx)
    }

    /// [`open`], looked at from where the GUI's state has it.
    fn open_as_left(
        panes: Vec<Pane>,
        nodes: Vec<CanvasNode>,
        cx: &mut TestAppContext,
    ) -> (Harness, &mut VisualTestContext) {
        cx.update(brrritscold_core_gpui::init);
        cx.update(keymap::init);
        let api = Arc::new(FakeApi::default());
        api.set_canvas(id(WORKSPACE), nodes);
        let connector = Rc::new(FakeConnector::default());
        let remote = connector.then_connect_to(api.clone());
        let connector: Rc<dyn Connector> = connector;
        let connection = cx.update(|cx| cx.new(|cx| Connection::new(connector, cx)));
        cx.run_until_parked();
        let mut view = None;
        let sender = match connection.read_with(cx, |c, _| c.status().clone()) {
            Status::Connected(session) => session.sender,
            _ => panic!("the fake connects"),
        };
        let window = cx.add_window(|window, cx| {
            let canvas = cx.new(|cx| {
                CanvasView::new(id(WORKSPACE), api.clone(), &connection, sender, window, cx)
            });
            view = Some(canvas.clone());
            let beside = cx.new(|_| Beside(canvas));
            Root::new(beside, window, cx)
        });
        let cx = VisualTestContext::from_window(*window, cx).into_mut();
        cx.simulate_resize(size(px(1200.), px(800.)));
        let view = view.unwrap();
        let requests = Rc::new(RefCell::new(Vec::new()));
        let seen = requests.clone();
        let _requests = cx.update(|_, cx| {
            cx.subscribe(&view, move |_, request: &CanvasRequest, _| {
                seen.borrow_mut().push(request.clone());
            })
        });
        let harness = Harness {
            api,
            remote,
            _connection: connection,
            view,
            requests,
            _requests,
        };
        harness.act(
            |canvas, window, cx| {
                window.activate_window();
                window.focus(&canvas.focus, cx);
                canvas.set_shown(true, window, cx);
                canvas.set_panes(panes, window, cx);
            },
            cx,
        );
        (harness, cx)
    }

    impl Harness {
        /// Runs `f` on the canvas in its window, then lets what it started finish and draws.
        pub fn act(
            &self,
            f: impl FnOnce(&mut CanvasView, &mut Window, &mut Context<CanvasView>),
            cx: &mut VisualTestContext,
        ) {
            cx.update(|window, cx| self.view.update(cx, |canvas, cx| f(canvas, window, cx)));
            settle(cx);
        }

        pub fn deliver(&self, message: ServerMessage, cx: &mut VisualTestContext) {
            (self.remote.events.try_send(Event::Message(message))).unwrap();
            settle(cx);
        }

        fn read<T>(&self, cx: &mut VisualTestContext, f: impl FnOnce(&CanvasView) -> T) -> T {
            self.view.read_with(cx, |canvas, _| f(canvas))
        }

        fn place(&self, n: u32, cx: &mut VisualTestContext) -> Option<(f64, f64)> {
            self.read(cx, |canvas| {
                canvas.place(Node::Agent(id(n))).map(|at| (at.x, at.y))
            })
        }

        pub fn selected(&self, cx: &mut VisualTestContext) -> Option<Node> {
            self.read(cx, |canvas| canvas.selected())
        }

        fn camera(&self, cx: &mut VisualTestContext) -> Camera {
            self.read(cx, |canvas| canvas.camera).expect("a camera")
        }

        /// What it sent over the socket since this was last asked.
        fn sent(&mut self) -> Vec<Outgoing> {
            std::iter::from_fn(|| self.remote.sent.try_recv().ok()).collect()
        }

        /// The panes attached and the streams detached since it was last asked, in order.
        fn attached(&mut self) -> Vec<Attached> {
            (self.sent().into_iter())
                .filter_map(|sent| match sent {
                    Outgoing::Message(ClientMessage::Attach { pane, channel }) => {
                        Some(Attached::To(pane, channel))
                    }
                    Outgoing::Message(ClientMessage::Detach { channel }) => {
                        Some(Attached::No(channel))
                    }
                    _ => None,
                })
                .collect()
        }

        /// Plays the daemon's side of the attach on `stream`: a 200×60 pane holding `screen`.
        fn answer(&self, stream: StreamId, screen: &str, cx: &mut VisualTestContext) {
            let attached = ServerMessage::Attached {
                channel: stream,
                pane: id(1),
                cols: 200,
                rows: 60,
                title: "claude".into(),
                state: AgentState::Idle,
            };
            for event in [
                Event::Message(attached),
                Event::Output(stream, screen.as_bytes().to_vec()),
            ] {
                (self.remote.events.try_send(event)).unwrap();
            }
            settle(cx);
        }

        /// The pane whose live terminal has the keyboard.
        fn keyboard(&self, cx: &mut VisualTestContext) -> Option<PaneId> {
            cx.update(|window, cx| self.view.read(cx).keyboard(window, cx))
        }

        /// The titles of the toasts shown.
        fn toasts(&self, cx: &mut VisualTestContext) -> Vec<SharedString> {
            let shown = cx.update(|_, cx| notice::shown(cx));
            shown.into_iter().map(|notice| notice.title).collect()
        }

        pub fn requests(&self) -> Vec<CanvasRequest> {
            self.requests.borrow().clone()
        }

        /// The places saved, in order: the node, x and y.
        fn placed(&self) -> Vec<(Node, f64, f64)> {
            (self.api.placed.lock().unwrap().iter().flatten())
                .map(|node| (Node::of(node).expect("a node"), node.x, node.y))
                .collect()
        }

        /// Reads the channels again, as the shell does on each `changed`.
        pub fn read_channels(&self, cx: &mut VisualTestContext) {
            let channels = self.api.snapshot_now().channels;
            self.act(
                |canvas, window, cx| canvas.set_channels(&channels, window, cx),
                cx,
            );
        }

        /// The edges it draws, each with how.
        fn edges(&self, cx: &mut VisualTestContext) -> Edges {
            cx.update(|window, cx| {
                let view = self.view.read(cx);
                let mut edges = view.edges(window, cx);
                edges.extend(view.drawn_edge(window, cx));
                edges
            })
        }
    }

    /// Channel `n` of workspace 1, called `name`, with `members`: each one's pane and role.
    pub fn channel(n: u32, name: &str, members: &[(u32, ChannelRole)]) -> Channel {
        let members = members.iter().map(|(pane, role)| ChannelMember {
            pane: id(*pane),
            role: *role,
            name: format!("agent-{pane}"),
        });
        Channel {
            members: members.collect(),
            ..fixtures::channel(n, id(WORKSPACE), name, false)
        }
    }

    /// The node of channel `n`'s hub, its middle at `x`, `y`.
    pub fn hub(n: u32, x: f64, y: f64) -> CanvasNode {
        Node::Channel(id(n)).saved(Place { x, y })
    }

    /// [`open`] with `channels` too.
    pub fn open_with(
        panes: Vec<Pane>,
        channels: Vec<Channel>,
        nodes: Vec<CanvasNode>,
        cx: &mut TestAppContext,
    ) -> (Harness, &mut VisualTestContext) {
        open_with_at(CARDS, panes, channels, nodes, cx)
    }

    /// [`open_with`], looked at from `camera`.
    fn open_with_at(
        camera: Camera,
        panes: Vec<Pane>,
        channels: Vec<Channel>,
        nodes: Vec<CanvasNode>,
        cx: &mut TestAppContext,
    ) -> (Harness, &mut VisualTestContext) {
        let (harness, cx) = open_at(camera, panes, nodes, cx);
        harness.api.set(Snapshot {
            channels,
            ..Snapshot::default()
        });
        harness.read_channels(cx);
        (harness, cx)
    }

    /// Lets what is under way finish and draws, twice, since a draw tells it its bounds.
    pub fn settle(cx: &mut VisualTestContext) {
        for _ in 0..2 {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
        cx.run_until_parked();
    }

    /// The middle of what is drawn as `selector`.
    pub fn middle(selector: &'static str, cx: &mut VisualTestContext) -> Point<Pixels> {
        let bounds = cx.debug_bounds(selector);
        bounds.unwrap_or_else(|| panic!("{selector}")).center()
    }

    /// Clicks the middle of what is drawn as `selector`.
    pub fn click(selector: &'static str, cx: &mut VisualTestContext) {
        let at = middle(selector, cx);
        cx.simulate_click(at, Modifiers::none());
        settle(cx);
    }

    /// Double-clicks what is drawn as `selector`, where the first click found it.
    pub fn double_click(selector: &'static str, cx: &mut VisualTestContext) {
        let at = middle(selector, cx);
        for clicks in [1, 2] {
            cx.simulate_event(MouseDownEvent {
                button: MouseButton::Left,
                position: at,
                click_count: clicks,
                ..Default::default()
            });
            cx.simulate_event(MouseUpEvent {
                button: MouseButton::Left,
                position: at,
                click_count: clicks,
                ..Default::default()
            });
            settle(cx);
        }
    }

    /// Clicks the middle of what is drawn as `selector` with Shift held.
    fn shift_click(selector: &'static str, cx: &mut VisualTestContext) {
        let at = middle(selector, cx);
        cx.simulate_click(at, Modifiers::shift());
        settle(cx);
    }

    /// Presses the left button at `from`, moves by `by` and lets go.
    fn drag(from: Point<Pixels>, by: Point<Pixels>, cx: &mut VisualTestContext) {
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        settle(cx);
        cx.simulate_mouse_move(from + by, MouseButton::Left, Modifiers::none());
        settle(cx);
        cx.simulate_mouse_up(from + by, MouseButton::Left, Modifiers::none());
        settle(cx);
    }

    mod cards {
        use super::*;

        #[gpui::test]
        fn should_draw_one_per_agent_and_none_for_a_plain_shell(cx: &mut TestAppContext) {
            let panes = vec![
                agent(1, "impl"),
                shell_pane(2, id(WORKSPACE)),
                agent(3, "fix"),
            ];

            let (harness, cx) = open(panes, vec![node(1, 0., 0.), node(3, 640., 0.)], cx);

            assert!(cx.debug_bounds("card impl").is_some());
            assert!(cx.debug_bounds("card fix").is_some());
            assert_eq!(harness.read(cx, |canvas| canvas.agents().count()), 2);
            assert!(cx.debug_bounds("canvas empty").is_none());
        }

        #[gpui::test]
        fn should_put_a_card_in_the_middle_of_its_node(cx: &mut TestAppContext) {
            let (_, cx) = open(vec![agent(1, "impl")], vec![node(1, 100., 60.)], cx);

            let card = cx.debug_bounds("card impl").expect("the card");

            assert_eq!(card.size.width, px(256.));
            // The node shows 300×196 from (50, 30).
            assert!((card.center().x - px(200.)).abs() <= px(1.), "{card:?}");
            assert!((card.center().y - px(128.)).abs() <= px(1.), "{card:?}");
        }

        #[gpui::test]
        fn should_leave_out_one_out_of_view(cx: &mut TestAppContext) {
            let (harness, cx) = open(vec![agent(1, "impl")], vec![node(1, 5000., 0.)], cx);

            assert!(cx.debug_bounds("card impl").is_none());
            let there = Camera { x: 4800., ..CARDS };
            harness.act(|canvas, _, cx| canvas.look(there, cx), cx);
            assert!(cx.debug_bounds("card impl").is_some());
        }

        #[gpui::test]
        fn should_follow_activity_and_state_between_reads(cx: &mut TestAppContext) {
            let (harness, cx) = open(vec![agent(1, "impl")], vec![node(1, 0., 0.)], cx);

            harness.deliver(
                ServerMessage::Activity {
                    pane: id(1),
                    line: Some("Editing tabs.tsx".into()),
                    at: Some("2026-12-25T12:00:00Z".into()),
                },
                cx,
            );
            harness.deliver(
                ServerMessage::State {
                    pane: id(1),
                    state: AgentState::Blocked,
                },
                cx,
            );

            let pane = harness
                .read(cx, |canvas| canvas.pane(id(1)).cloned())
                .unwrap();
            assert_eq!(pane.last_line.as_deref(), Some("Editing tabs.tsx"));
            assert_eq!(pane.state, AgentState::Blocked);
            assert!(pane.state_at.is_some());
        }

        #[gpui::test]
        fn should_say_how_to_get_one_when_there_is_none(cx: &mut TestAppContext) {
            let (_, cx) = open(vec![shell_pane(1, id(WORKSPACE))], Vec::new(), cx);

            assert!(cx.debug_bounds("canvas empty").is_some());
        }

        #[gpui::test]
        fn should_wake_only_while_it_shows(cx: &mut TestAppContext) {
            let (harness, cx) = open(vec![agent(1, "impl")], vec![node(1, 0., 0.)], cx);
            harness.deliver(
                ServerMessage::Activity {
                    pane: id(1),
                    line: None,
                    at: Some(Utc::now().to_rfc3339()),
                },
                cx,
            );
            assert!(harness.read(cx, |canvas| canvas.tick.is_some()));

            harness.act(|canvas, window, cx| canvas.set_shown(false, window, cx), cx);

            assert!(harness.read(cx, |canvas| canvas.tick.is_none()));
        }
    }

    mod live {
        use super::*;
        use crate::canvas::live::DETACH_AFTER;

        const SECOND: Duration = Duration::from_secs(1);

        /// `impl` at the top left, attached on stream 1 with 100 lines and a prompt, and `far`
        /// out of view, at 100%.
        fn one(cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
            let panes = vec![agent(1, "impl"), agent(2, "far")];
            let nodes = vec![node(1, 100., 60.), node(2, 5000., 0.)];
            let (mut harness, cx) = open_at(FULL, panes, nodes, cx);
            assert_eq!(harness.attached(), [Attached::To(id(1), 1)]);
            let lines: String = (0..100).map(|n| format!("{n}\r\n")).collect();
            harness.answer(1, &format!("{lines}> "), cx);
            (harness, cx)
        }

        fn pan(harness: &Harness, x: f64, cx: &mut VisualTestContext) {
            harness.act(|canvas, _, cx| canvas.look(Camera { x, ..FULL }, cx), cx);
        }

        fn pass(time: Duration, cx: &mut VisualTestContext) {
            cx.executor().advance_clock(time);
            settle(cx);
        }

        /// Turns the wheel three lines up over `impl`'s terminal.
        fn wheel(modifiers: Modifiers, cx: &mut VisualTestContext) {
            let position = middle("terminal impl", cx);
            cx.simulate_event(ScrollEvent {
                position,
                delta: ScrollDelta::Lines(point(0., 3.)),
                modifiers,
                ..Default::default()
            });
            settle(cx);
        }

        fn typed(sent: Vec<Outgoing>) -> String {
            let input = sent.into_iter().filter_map(|sent| match sent {
                Outgoing::Input(1, bytes) => Some(String::from_utf8(bytes).unwrap()),
                _ => None,
            });
            input.collect()
        }

        #[gpui::test]
        fn should_take_the_cards_place_from_80_percent(cx: &mut TestAppContext) {
            let nodes = vec![node(1, 100., 60.)];
            let (mut harness, cx) = open(vec![agent(1, "impl")], nodes, cx);
            let zoom = |zoom| Camera { zoom, ..FULL };

            harness.act(|canvas, _, cx| canvas.look(zoom(0.79), cx), cx);
            assert!(cx.debug_bounds("card impl").is_some());
            assert_eq!(harness.attached(), []);
            harness.act(|canvas, _, cx| canvas.look(zoom(0.8), cx), cx);

            assert!(cx.debug_bounds("card impl").is_none());
            let live = cx.debug_bounds("live impl").expect("the terminal");
            assert_eq!(live.origin, point(px(80.), px(48.)));
            assert_eq!(live.size.width, px(480.));
            assert!((live.size.height - px(313.6)).abs() < px(0.5), "{live:?}");
            assert_eq!(harness.attached(), [Attached::To(id(1), 1)]);
        }

        #[gpui::test]
        fn should_attach_only_what_is_on_screen(cx: &mut TestAppContext) {
            let (mut harness, cx) = one(cx);
            assert!(cx.debug_bounds("live far").is_none());

            pan(&harness, 4500., cx);

            assert!(cx.debug_bounds("live far").is_some());
            assert_eq!(harness.attached(), [Attached::To(id(2), 2)]);
        }

        #[gpui::test]
        fn should_detach_once_out_of_view_for_a_while(cx: &mut TestAppContext) {
            let (mut harness, cx) = one(cx);

            pan(&harness, 2000., cx);
            pass(DETACH_AFTER - SECOND, cx);
            pan(&harness, 0., cx);
            pass(DETACH_AFTER, cx);
            assert_eq!(harness.attached(), [], "a pan back is free");

            // Zoomed out it is a card again, which needs none.
            harness.act(|canvas, _, cx| canvas.look(CARDS, cx), cx);
            pass(DETACH_AFTER - SECOND, cx);
            assert_eq!(harness.attached(), []);
            pass(SECOND, cx);
            assert_eq!(harness.attached(), [Attached::No(1)]);
        }

        #[gpui::test]
        fn should_detach_once_another_side_shows_for_a_while(cx: &mut TestAppContext) {
            let (mut harness, cx) = one(cx);

            harness.act(|canvas, window, cx| canvas.set_shown(false, window, cx), cx);
            assert_eq!(harness.attached(), []);
            pass(DETACH_AFTER, cx);

            assert_eq!(harness.attached(), [Attached::No(1)]);
        }

        #[gpui::test]
        fn should_never_resize_its_pane(cx: &mut TestAppContext) {
            let (mut harness, cx) = one(cx);

            for zoom in [0.8, 1.2, 1.5] {
                harness.act(|canvas, _, cx| canvas.look(Camera { zoom, ..FULL }, cx), cx);
            }
            click("terminal impl", cx);
            cx.deactivate_window();
            cx.update(|window, _| window.activate_window());
            settle(cx);

            assert_eq!(harness.sent(), []);
        }

        #[gpui::test]
        fn should_take_the_keyboard_on_a_click_and_every_key_with_it(cx: &mut TestAppContext) {
            let (mut harness, cx) = one(cx);
            assert_eq!(harness.keyboard(cx), None);

            click("terminal impl", cx);

            assert_eq!(harness.keyboard(cx), Some(id(1)));
            assert_eq!(harness.selected(cx), None, "its header selects it");
            cx.simulate_keystrokes("tab enter escape");
            settle(cx);
            assert_eq!(typed(harness.sent()), "\t\r\x1b");
            assert_eq!(harness.requests(), []);
            cx.simulate_click(point(px(900.), px(600.)), Modifiers::none());
            settle(cx);
            assert_eq!(harness.keyboard(cx), None, "the canvas has it back");
        }

        #[gpui::test]
        fn should_leave_the_wheel_to_the_canvas_without_the_keyboard(cx: &mut TestAppContext) {
            let (mut harness, cx) = one(cx);
            let top = |harness: &Harness, cx: &mut VisualTestContext| {
                harness.view.read_with(cx, |canvas, cx| {
                    let terminal = canvas.live.terminal(id(1)).expect("attached");
                    terminal.read(cx).text().expect("live").remove(0)
                })
            };
            let bottom = top(&harness, cx);

            wheel(Modifiers::none(), cx);
            assert_eq!(harness.camera(cx).y, -120.);
            assert_eq!(top(&harness, cx), bottom);

            // The rows cut off come first, then the scrollback.
            click("terminal impl", cx);
            for _ in 0..30 {
                wheel(Modifiers::none(), cx);
            }
            assert_eq!(harness.camera(cx).y, -120., "it scrolls the terminal");
            assert_ne!(top(&harness, cx), bottom);

            let ctrl = cx.update(|_, cx| Modifiers::secondary_key(cx));
            wheel(ctrl, cx);
            assert!(harness.camera(cx).zoom > 1., "ctrl still zooms");
            assert_eq!(typed(harness.sent()), "");
        }

        #[gpui::test]
        fn should_give_the_canvas_the_keyboard_once_out_of_view(cx: &mut TestAppContext) {
            let (harness, cx) = one(cx);
            click("terminal impl", cx);

            pan(&harness, 2000., cx);

            assert_eq!(harness.keyboard(cx), None);
            // The canvas steps to its first node.
            cx.simulate_keystrokes("tab");
            settle(cx);
            assert_eq!(harness.selected(cx), Some(Node::Agent(id(1))));
        }

        #[gpui::test]
        fn should_be_pressed_by_its_header_as_a_card_is(cx: &mut TestAppContext) {
            let (harness, cx) = one(cx);
            let header = point(px(400.), px(60. + 18.));

            drag(header, point(px(50.), px(20.)), cx);

            assert_eq!(harness.placed(), [(Node::Agent(id(1)), 150., 80.)]);
            assert_eq!(harness.selected(cx), Some(Node::Agent(id(1))));
            assert!(cx.debug_bounds("pane ring").is_some());
            double_click("pane menu", cx);
            assert_eq!(harness.requests(), [], "its buttons aren't the header");
        }

        #[gpui::test]
        fn should_open_its_menu_from_its_header_unselected(cx: &mut TestAppContext) {
            let (harness, cx) = one(cx);

            click("pane menu", cx);
            assert_eq!(harness.selected(cx), None);
            let menu = cx.debug_bounds("dropdown-menu-content").expect("it opens");
            // The first item, Focus.
            let at = point(menu.center().x, menu.top() + px(20.));
            cx.simulate_click(at, Modifiers::none());
            settle(cx);

            assert_eq!(harness.requests(), [CanvasRequest::Focus(vec![id(1)])]);
        }

        #[gpui::test]
        fn should_open_in_focus_on_a_double_click_on_its_header(cx: &mut TestAppContext) {
            let (harness, cx) = one(cx);
            let at = point(px(400.), px(60. + 18.));

            for click_count in [1, 2] {
                cx.simulate_event(MouseDownEvent {
                    position: at,
                    click_count,
                    ..Default::default()
                });
                cx.simulate_event(MouseUpEvent {
                    position: at,
                    click_count,
                    ..Default::default()
                });
                settle(cx);
            }

            assert_eq!(harness.requests(), [CanvasRequest::Focus(vec![id(1)])]);
        }

        #[gpui::test]
        fn should_open_its_menu_on_a_right_click_its_program_does_not_hear(
            cx: &mut TestAppContext,
        ) {
            let (harness, cx) = one(cx);
            let right_click = |cx: &mut VisualTestContext| {
                let at = middle("terminal impl", cx);
                cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
                cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
                settle(cx);
            };

            right_click(cx);
            assert!(cx.debug_bounds("context menu").is_some());
            cx.simulate_keystrokes("escape");
            settle(cx);

            // It asks for the mouse.
            let asks = Event::Output(1, b"\x1b[?1000h\x1b[?1006h".to_vec());
            harness.remote.events.try_send(asks).unwrap();
            settle(cx);
            right_click(cx);
            assert!(cx.debug_bounds("context menu").is_none());
        }

        #[gpui::test]
        fn should_attach_again_once_its_pane_runs_something_new(cx: &mut TestAppContext) {
            let (mut harness, cx) = one(cx);
            click("terminal impl", cx);

            let (pane, code) = (id(1), Some(1));
            harness.deliver(ServerMessage::Exit { pane, code }, cx);
            assert_eq!(harness.attached(), [], "it shows its last screen");
            let state = AgentState::Idle;
            harness.deliver(ServerMessage::State { pane, state }, cx);

            let attached = harness.attached();
            assert!(attached.contains(&Attached::To(id(1), 2)), "{attached:?}");
            assert!(attached.contains(&Attached::No(1)), "{attached:?}");
            assert_eq!(harness.keyboard(cx), Some(id(1)), "it keeps the keyboard");
        }

        #[gpui::test]
        fn should_join_its_edges_level_with_its_header(cx: &mut TestAppContext) {
            let channels = vec![channel(5, "review", &[(1, MEMBER)])];
            let nodes = vec![node(1, 100., 60.), hub(5, 1000., 400.)];
            let panes = vec![agent(1, "impl")];

            let (harness, cx) = open_with_at(FULL, panes, channels, nodes, cx);

            let (edge, _) = harness.edges(cx)[0];
            assert_eq!(edge.card.at, point(px(705.), px(78.)));
            assert_eq!(middle("port right impl", cx), point(px(700.), px(78.)));
        }
    }

    mod minimap {
        use super::*;

        fn bounds(selector: &'static str, cx: &mut VisualTestContext) -> Bounds<Pixels> {
            cx.debug_bounds(selector).expect(selector)
        }

        /// `impl`, far to the right and below the view, and the channel `review` in it.
        fn far(cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
            let nodes = vec![node(1, 6000., 3000.), hub(5, 400., 400.)];
            let channels = vec![channel(5, "review", &[])];
            open_with(vec![agent(1, "impl")], channels, nodes, cx)
        }

        #[gpui::test]
        fn should_show_every_node_and_what_is_in_view_under_the_zoom_controls(
            cx: &mut TestAppContext,
        ) {
            let (_, cx) = far(cx);

            let map = bounds("minimap", cx);
            assert_eq!(map.bottom_right(), point(px(1184.), px(784.)));
            for part in ["minimap impl", "minimap #review", "minimap view"] {
                assert!(bounds(part, cx).is_contained_within(&map), "{part}");
            }
            assert!(bounds("zoom fit", cx).bottom() < map.top());
            let (hub, view) = (bounds("minimap #review", cx), bounds("minimap view", cx));
            assert!(hub.is_contained_within(&view));
        }

        #[gpui::test]
        fn should_not_show_on_an_empty_canvas(cx: &mut TestAppContext) {
            let (_, cx) = open(Vec::new(), Vec::new(), cx);

            assert!(cx.debug_bounds("minimap").is_none());
            assert!(bounds("zoom fit", cx).bottom() > px(770.));
        }

        #[gpui::test]
        fn should_look_where_its_view_is_dragged(cx: &mut TestAppContext) {
            let (harness, cx) = far(cx);
            let (view, node) = (bounds("minimap view", cx), bounds("minimap impl", cx));
            // Held off its middle, which stays as far from the pointer.
            let from = view.center() + point(px(5.), px(4.));

            drag(from, node.center() - view.center(), cx);

            let shown = harness.camera(cx).visible(size(px(1200.), px(800.)));
            let middle = shown.middle();
            let off = (middle.x - 6300.).abs().max((middle.y - 3196.).abs());
            assert!(off < 60., "{middle:?}");
            assert!(cx.debug_bounds("card impl").is_some());
            assert_eq!(harness.placed(), [], "nothing moved");
        }

        #[gpui::test]
        fn should_look_where_it_is_pressed(cx: &mut TestAppContext) {
            let (_, cx) = far(cx);
            assert!(cx.debug_bounds("card impl").is_none());

            click("minimap impl", cx);

            assert!(cx.debug_bounds("card impl").is_some());
        }
    }

    mod tidying {
        use super::*;

        /// Two agents one over the other, both in the channel `review`, and one in none.
        fn piled(cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
            let panes = vec![agent(1, "impl"), agent(2, "fix"), agent(3, "docs")];
            let channels = vec![channel(5, "review", &[(1, MEMBER), (2, MEMBER)])];
            let nodes = vec![
                node(1, 0., 0.),
                node(2, 20., 20.),
                node(3, 40., 40.),
                hub(5, 60., 60.),
            ];
            open_with(panes, channels, nodes, cx)
        }

        fn rects(harness: &Harness, cx: &mut VisualTestContext) -> Vec<Rect> {
            harness.read(cx, |canvas| canvas.rects().collect())
        }

        fn undo(cx: &mut VisualTestContext) {
            let toast = cx.update(|_, cx| notice::shown(cx)).pop().expect("a toast");
            let undo = toast.action.expect("an Undo");
            assert_eq!(undo.label, "Undo");
            cx.update(|window, cx| undo.run(window, cx));
            settle(cx);
        }

        #[gpui::test]
        fn should_lay_every_node_out_again_all_in_view(cx: &mut TestAppContext) {
            let (harness, cx) = piled(cx);

            click("canvas tidy", cx);

            let rects = rects(&harness, cx);
            for (at, rect) in rects.iter().enumerate() {
                assert!(!rects[at + 1..].iter().any(|other| rect.overlaps(*other)));
            }
            let shown = harness.camera(cx).visible(size(px(1200.), px(800.)));
            let all = around(rects.iter().copied().chain([shown]));
            assert_eq!(all, Some(shown));
            // The controls hide none of them.
            let controls = cx.debug_bounds("zoom fit").expect("the controls");
            for card in ["card impl", "card fix", "card docs"] {
                let card = cx.debug_bounds(card).expect(card);
                assert!(card.bottom() < controls.top() || card.right() < px(984.));
            }
            assert_eq!(harness.placed().len(), 4, "saved in one go");
            assert_eq!(harness.toasts(cx), ["Canvas tidied"]);
        }

        #[gpui::test]
        fn should_put_it_all_back_on_undo(cx: &mut TestAppContext) {
            let (harness, cx) = piled(cx);
            let (before, camera) = (rects(&harness, cx), harness.camera(cx));
            click("canvas tidy", cx);
            assert_ne!(rects(&harness, cx), before);

            undo(cx);

            assert_eq!(rects(&harness, cx), before);
            assert_eq!(harness.camera(cx), camera);
        }

        #[gpui::test]
        fn should_leave_out_of_an_undo_what_went_since(cx: &mut TestAppContext) {
            let (harness, cx) = piled(cx);
            click("canvas tidy", cx);
            let left = vec![agent(1, "impl"), agent(2, "fix")];
            harness.act(|canvas, window, cx| canvas.set_panes(left, window, cx), cx);

            undo(cx);

            let undone = harness.placed().split_off(4);
            let nodes: Vec<Node> = undone.into_iter().map(|(node, ..)| node).collect();
            assert_eq!(nodes.len(), 3);
            assert!(!nodes.contains(&Node::Agent(id(3))));
        }

        #[gpui::test]
        fn should_change_nothing_the_second_time(cx: &mut TestAppContext) {
            let (harness, cx) = piled(cx);
            click("canvas tidy", cx);
            let tidied = rects(&harness, cx);

            click("canvas tidy", cx);

            assert_eq!(rects(&harness, cx), tidied);
            assert_eq!(harness.placed().len(), 4);
            assert_eq!(harness.toasts(cx).len(), 1);
        }

        #[gpui::test]
        fn should_go_back_with_a_toast_when_refused(cx: &mut TestAppContext) {
            let (harness, cx) = piled(cx);
            let (before, camera) = (rects(&harness, cx), harness.camera(cx));
            harness.api.refuse_next("internal", "disk full");

            click("canvas tidy", cx);

            assert_eq!(rects(&harness, cx), before);
            assert_eq!(harness.camera(cx), camera);
            assert_eq!(harness.toasts(cx), ["Couldn't tidy the canvas"]);
        }

        #[gpui::test]
        fn should_keep_the_place_of_a_shell_whose_agent_left_clear(cx: &mut TestAppContext) {
            let panes = vec![agent(1, "impl"), shell_pane(2, id(WORKSPACE))];
            let nodes = vec![node(1, 0., 0.), node(2, 20., 20.)];
            let (harness, cx) = open(panes, nodes, cx);

            click("canvas tidy", cx);

            let place = |n, cx: &mut VisualTestContext| {
                let (x, y) = harness.place(n, cx).expect("a place");
                Rect::agent(Place { x, y })
            };
            assert!(!place(1, cx).overlaps(place(2, cx)));
        }
    }

    mod placing {
        use super::*;

        #[gpui::test]
        fn should_give_a_new_card_a_free_place_by_the_middle_and_save_it(cx: &mut TestAppContext) {
            let panes = vec![agent(1, "impl"), agent(2, "fix")];

            // The node of pane 1 is in the middle of the 1200×800 view.
            let (harness, cx) = open(panes, vec![node(1, 300., 204.)], cx);

            let placed = harness.placed();
            assert_eq!(placed.len(), 1, "{placed:?}");
            let (pane, x, y) = placed[0];
            assert_eq!(pane, Node::Agent(id(2)));
            assert_eq!(harness.place(2, cx), Some((x, y)));
            let at = Rect::agent(Place { x, y });
            assert!(!at.overlaps(Rect::agent(Place { x: 300., y: 204. })));
        }

        #[gpui::test]
        fn should_keep_the_place_of_a_shell_whose_agent_left(cx: &mut TestAppContext) {
            let left = shell_pane(1, id(WORKSPACE));

            let (harness, cx) = open(vec![left, agent(2, "fix")], vec![node(1, 300., 204.)], cx);

            let (x, y) = harness.place(2, cx).expect("a place");
            let at = Rect::agent(Place { x, y });
            assert!(!at.overlaps(Rect::agent(Place { x: 300., y: 204. })));
        }

        #[gpui::test]
        fn should_place_nothing_until_it_shows(cx: &mut TestAppContext) {
            let (harness, cx) = open(Vec::new(), Vec::new(), cx);
            harness.act(|canvas, window, cx| canvas.set_shown(false, window, cx), cx);

            let one = vec![agent(1, "impl")];
            harness.act(|canvas, window, cx| canvas.set_panes(one, window, cx), cx);
            assert!(harness.placed().is_empty());

            harness.act(|canvas, window, cx| canvas.set_shown(true, window, cx), cx);
            assert_eq!(harness.placed().len(), 1);
        }

        #[gpui::test]
        fn should_keep_showing_a_new_card_whose_place_isnt_saved(cx: &mut TestAppContext) {
            let (harness, cx) = open(Vec::new(), Vec::new(), cx);
            harness.api.refuse_next("internal", "disk full");

            let one = vec![agent(1, "impl")];
            harness.act(|canvas, window, cx| canvas.set_panes(one, window, cx), cx);

            assert!(cx.debug_bounds("card impl").is_some());
            assert!(cx.update(|_, cx| notice::shown(cx)).is_empty());
        }

        #[gpui::test]
        fn should_show_every_card_when_never_looked_at(cx: &mut TestAppContext) {
            let panes = vec![agent(1, "impl"), agent(2, "fix")];
            let nodes = vec![node(1, 0., 0.), node(2, 3000., 2000.)];

            let (_, cx) = open_as_left(panes, nodes, cx);

            assert!(cx.debug_bounds("card impl").is_some());
            assert!(cx.debug_bounds("card fix").is_some());
        }

        #[gpui::test]
        fn should_draw_again_once_it_knows_its_size(cx: &mut TestAppContext) {
            let (harness, cx) = open(vec![agent(1, "impl")], vec![node(1, 0., 0.)], cx);

            // As when its cards were read before it was first drawn.
            cx.update(|_, cx| {
                harness.view.update(cx, |canvas, cx| {
                    canvas.bounds = Bounds::default();
                    canvas.camera = None;
                    cx.notify();
                });
            });
            cx.run_until_parked();

            // Fitted, so at its full size.
            assert!(cx.debug_bounds("live impl").is_some());
        }

        #[gpui::test]
        fn should_follow_places_another_window_saves(cx: &mut TestAppContext) {
            let (harness, cx) = open(vec![agent(1, "impl")], vec![node(1, 0., 0.)], cx);
            let moved = |workspace: u32| ServerMessage::Changed {
                entity: Changed::Canvas,
                id: id::<WorkspaceId>(workspace).to_string(),
            };
            (harness.api).set_canvas(id(WORKSPACE), vec![node(1, 80., 40.)]);

            harness.deliver(moved(2), cx);
            assert_eq!(harness.place(1, cx), Some((0., 0.)), "another workspace's");
            harness.deliver(moved(WORKSPACE), cx);
            assert_eq!(harness.place(1, cx), Some((80., 40.)));
        }

        #[gpui::test]
        fn should_say_why_when_its_places_cant_be_read(cx: &mut TestAppContext) {
            let (harness, cx) = open(vec![agent(1, "impl")], vec![node(1, 0., 0.)], cx);
            harness.api.fail_next_read("no answer");

            harness.act(
                |canvas, window, cx| {
                    canvas.set_shown(false, window, cx);
                    canvas.set_shown(true, window, cx);
                },
                cx,
            );

            let said = harness.read(cx, |canvas| match &canvas.places {
                Places::Failed(why) => Some(why.to_string()),
                _ => None,
            });
            assert_eq!(said.as_deref(), Some("Couldn't read the canvas: no answer"));
            assert!(harness.placed().is_empty());
        }
    }

    mod dragging {
        use super::*;

        #[gpui::test]
        fn should_move_a_card_and_save_it_once_let_go(cx: &mut TestAppContext) {
            let (harness, cx) = open(vec![agent(1, "impl")], vec![node(1, 100., 60.)], cx);
            let from = middle("card impl", cx);

            cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
            settle(cx);
            for x in [10., 30., 50.] {
                let to = from + point(px(x), px(20.));
                cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
                settle(cx);
            }
            assert_eq!(harness.place(1, cx), Some((200., 100.)));
            assert!(harness.placed().is_empty(), "saved while it moves");
            let to = from + point(px(50.), px(20.));
            cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
            settle(cx);

            assert_eq!(harness.placed(), [(Node::Agent(id(1)), 200., 100.)]);
            assert_eq!(harness.selected(cx), Some(Node::Agent(id(1))));
        }

        #[gpui::test]
        fn should_move_as_far_on_the_canvas_as_the_zoom_says(cx: &mut TestAppContext) {
            let (harness, cx) = open(vec![agent(1, "impl")], vec![node(1, 100., 60.)], cx);
            let quarter = Camera {
                zoom: 0.25,
                ..CARDS
            };
            harness.act(|canvas, _, cx| canvas.look(quarter, cx), cx);

            drag(middle("card impl", cx), point(px(50.), px(20.)), cx);

            assert_eq!(harness.placed(), [(Node::Agent(id(1)), 300., 140.)]);
        }

        #[gpui::test]
        fn should_only_select_on_a_press_that_barely_moves(cx: &mut TestAppContext) {
            let (harness, cx) = open(vec![agent(1, "impl")], vec![node(1, 100., 60.)], cx);

            drag(middle("card impl", cx), point(px(2.), px(1.)), cx);

            assert!(harness.placed().is_empty());
            assert_eq!(harness.selected(cx), Some(Node::Agent(id(1))));
        }

        #[gpui::test]
        fn should_go_back_with_a_toast_when_refused(cx: &mut TestAppContext) {
            let (harness, cx) = open(vec![agent(1, "impl")], vec![node(1, 100., 60.)], cx);
            harness.api.refuse_next("internal", "disk full");

            drag(middle("card impl", cx), point(px(50.), px(20.)), cx);

            assert_eq!(harness.place(1, cx), Some((100., 60.)));
            let shown = cx.update(|_, cx| notice::shown(cx));
            assert_eq!(shown.last().expect("a toast").title, "Couldn't move impl");
        }

        #[gpui::test]
        fn should_give_up_on_escape(cx: &mut TestAppContext) {
            let (harness, cx) = open(vec![agent(1, "impl")], vec![node(1, 100., 60.)], cx);
            let from = middle("card impl", cx);
            let to = from + point(px(50.), px(20.));
            cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
            settle(cx);
            cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
            settle(cx);

            cx.simulate_keystrokes("escape");
            cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
            settle(cx);

            assert_eq!(harness.place(1, cx), Some((100., 60.)));
            assert!(harness.placed().is_empty());
        }
    }

    mod looking {
        use super::*;

        fn scroll(by: Point<Pixels>, modifiers: Modifiers, cx: &mut VisualTestContext) {
            cx.simulate_event(ScrollEvent {
                position: point(px(600.), px(400.)),
                delta: ScrollDelta::Pixels(by),
                modifiers,
                ..Default::default()
            });
            settle(cx);
        }

        #[gpui::test]
        fn should_pan_with_the_wheel_and_by_dragging_the_plane(cx: &mut TestAppContext) {
            let (harness, cx) = open_at(FULL, Vec::new(), Vec::new(), cx);

            scroll(point(px(-30.), px(-10.)), Modifiers::none(), cx);
            let camera = harness.camera(cx);
            assert_eq!((camera.x, camera.y), (30., 10.));

            drag(point(px(200.), px(600.)), point(px(20.), px(-40.)), cx);
            let camera = harness.camera(cx);
            assert_eq!((camera.x, camera.y), (10., 50.));
        }

        #[gpui::test]
        fn should_zoom_about_the_pointer_with_ctrl_and_by_pinching(cx: &mut TestAppContext) {
            let (harness, cx) = open_at(FULL, Vec::new(), Vec::new(), cx);
            let at = point(px(600.), px(400.));
            let under = |camera: Camera| {
                let at = camera.to_canvas(at);
                (at.x.round(), at.y.round())
            };

            let ctrl = cx.update(|_, cx| Modifiers::secondary_key(cx));
            scroll(point(px(0.), px(-100.)), ctrl, cx);
            let out = harness.camera(cx);
            assert!(out.zoom < 1., "{out:?}");
            assert_eq!(under(out), (600., 400.));

            cx.simulate_event(PinchEvent {
                position: at,
                delta: 0.2,
                modifiers: Modifiers::none(),
                phase: TouchPhase::Moved,
            });
            settle(cx);
            let pinched = harness.camera(cx);
            assert!(pinched.zoom > out.zoom, "{pinched:?}");
            assert_eq!(under(pinched), (600., 400.));
        }

        #[gpui::test]
        fn should_zoom_and_fit_from_its_controls(cx: &mut TestAppContext) {
            let nodes = vec![node(1, 0., 0.)];
            let (harness, cx) = open_at(FULL, vec![agent(1, "impl")], nodes, cx);
            let press = |button: &'static str, cx: &mut VisualTestContext| {
                let at = middle(button, cx);
                cx.simulate_click(at, Modifiers::none());
                settle(cx);
            };

            press("zoom out", cx);
            assert_eq!(harness.camera(cx).level(), "90%");
            press("zoom in", cx);
            press("zoom in", cx);
            assert_eq!(harness.camera(cx).level(), "110%");
            press("zoom fit", cx);
            let fitted = harness.camera(cx);
            assert_eq!(fitted.level(), "100%");
            assert_eq!((fitted.x, fitted.y), (-300., -204.));
        }

        #[gpui::test]
        fn should_remember_where_it_was_left_once_it_rests(cx: &mut TestAppContext) {
            let (harness, cx) = open_at(FULL, Vec::new(), Vec::new(), cx);
            let left = |cx: &mut VisualTestContext| {
                let read = cx.update(|_, cx| gui_state::read(cx, |s| s.camera(id(WORKSPACE))));
                read.map(|camera| camera.x)
            };

            scroll(point(px(-30.), px(0.)), Modifiers::none(), cx);
            assert_eq!(left(cx), Some(0.), "written while it moves");
            cx.executor().advance_clock(SAVE_AFTER);
            settle(cx);

            assert_eq!(left(cx), Some(30.));
            assert!(harness.read(cx, |canvas| canvas.saving.is_none()));
        }
    }

    mod selecting {
        use super::*;

        fn two(cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
            let nodes = vec![node(1, 0., 0.), node(2, 0., 400.)];
            open(vec![agent(1, "impl"), agent(2, "fix")], nodes, cx)
        }

        #[gpui::test]
        fn should_step_through_the_cards_with_tab_and_wrap(cx: &mut TestAppContext) {
            let (harness, cx) = two(cx);

            let mut seen = Vec::new();
            for key in ["tab", "tab", "tab", "shift-tab"] {
                cx.simulate_keystrokes(key);
                settle(cx);
                seen.push(harness.selected(cx));
            }

            assert_eq!(seen, [1, 2, 1, 2].map(|n| Some(Node::Agent(id(n)))));
        }

        #[gpui::test]
        fn should_bring_a_card_stepped_to_into_view(cx: &mut TestAppContext) {
            let panes = vec![agent(1, "impl")];
            let (_, cx) = open(panes, vec![node(1, 5000., 3000.)], cx);

            cx.simulate_keystrokes("tab");
            settle(cx);

            let card = cx.debug_bounds("card impl").expect("the card");
            assert!((card.center().x - px(600.)).abs() <= px(1.), "{card:?}");
        }

        #[gpui::test]
        fn should_clear_on_escape_and_on_a_click_on_the_plane(cx: &mut TestAppContext) {
            let (harness, cx) = two(cx);
            for clear in ["escape", "click"] {
                harness.act(
                    |canvas, window, cx| canvas.select(Node::Agent(id(1)), window, cx),
                    cx,
                );
                match clear {
                    "click" => {
                        cx.simulate_click(point(px(700.), px(300.)), Modifiers::none());
                    }
                    key => cx.simulate_keystrokes(key),
                }
                settle(cx);
                assert_eq!(harness.selected(cx), None, "{clear}");
            }
        }

        #[gpui::test]
        fn should_add_and_remove_cards_with_shift(cx: &mut TestAppContext) {
            let (harness, cx) = two(cx);
            let agents = |cx: &mut VisualTestContext| {
                harness.read(cx, |canvas| canvas.selected.agents().to_vec())
            };

            click("card fix", cx);
            shift_click("card impl", cx);
            assert_eq!(agents(cx), [id(2), id(1)]);
            shift_click("card fix", cx);
            assert_eq!(agents(cx), [id(1)]);
            click("card fix", cx);
            assert_eq!(agents(cx), [id(2)], "a plain click selects it alone");
        }

        #[gpui::test]
        fn should_drop_a_card_that_went(cx: &mut TestAppContext) {
            let (harness, cx) = two(cx);
            harness.act(
                |canvas, window, cx| canvas.select(Node::Agent(id(1)), window, cx),
                cx,
            );

            let rest = vec![agent(2, "fix")];
            harness.act(|canvas, window, cx| canvas.set_panes(rest, window, cx), cx);

            assert_eq!(harness.selected(cx), None);
        }
    }

    mod asking {
        use super::*;

        fn one(cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
            open(vec![agent(1, "impl")], vec![node(1, 100., 60.)], cx)
        }

        #[gpui::test]
        fn should_ask_for_focus_on_a_double_click_enter_or_its_button(cx: &mut TestAppContext) {
            let (harness, cx) = one(cx);
            let focus = || CanvasRequest::Focus(vec![id(1)]);

            double_click("card impl", cx);
            assert_eq!(harness.requests(), [focus()]);
            cx.simulate_keystrokes("enter");
            settle(cx);
            assert_eq!(harness.requests(), [focus(), focus()]);
            click("focus card", cx);
            assert_eq!(harness.requests(), [focus(), focus(), focus()]);
        }

        /// Right-clicks the card, opening its menu.
        fn right_click(cx: &mut VisualTestContext) {
            let at = middle("card impl", cx);
            cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
            cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
            settle(cx);
        }

        #[gpui::test]
        fn should_offer_its_menu_on_a_right_click(cx: &mut TestAppContext) {
            let card = |action| CanvasRequest::Card(id(1), action);
            for (label, asked) in [
                ("menu Focus", CanvasRequest::Focus(vec![id(1)])),
                ("menu Show in Panes", card(CardAction::Show)),
                ("menu Rename agent", card(CardAction::Rename)),
                ("menu Copy pane id", card(CardAction::CopyId)),
                ("menu Close pane", card(CardAction::Close)),
            ] {
                let (harness, cx) = one(cx);
                right_click(cx);
                assert_eq!(harness.selected(cx), Some(Node::Agent(id(1))));

                let item = middle(label, cx);
                cx.simulate_click(item, Modifiers::none());
                settle(cx);

                assert_eq!(harness.requests(), [asked]);
                assert!(cx.debug_bounds("context menu").is_none(), "{label}");
            }
        }

        #[gpui::test]
        fn should_pick_from_its_menu_with_the_keyboard(cx: &mut TestAppContext) {
            let (harness, cx) = one(cx);
            right_click(cx);

            cx.simulate_keystrokes("down down down enter");
            settle(cx);

            let rename = CanvasRequest::Card(id(1), CardAction::Rename);
            assert_eq!(harness.requests(), [rename]);
            // The canvas has the keyboard back.
            cx.simulate_keystrokes("escape");
            settle(cx);
            assert_eq!(harness.selected(cx), None);
        }

        #[gpui::test]
        fn should_close_its_menu_on_escape_or_a_click_outside(cx: &mut TestAppContext) {
            let (harness, cx) = one(cx);

            right_click(cx);
            cx.simulate_keystrokes("escape");
            settle(cx);
            assert!(cx.debug_bounds("context menu").is_none());
            right_click(cx);
            cx.simulate_click(point(px(1000.), px(600.)), Modifiers::none());
            settle(cx);
            assert!(cx.debug_bounds("context menu").is_none());

            assert!(harness.requests().is_empty());
        }
    }

    mod focusing {
        use super::*;

        /// Agents 1 to 4, `a` to `d`, a row, with room between them.
        fn four(cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
            let agents = [(1, "a"), (2, "b"), (3, "c"), (4, "d")];
            let nodes = [(1, 0., 0.), (2, 600., 0.), (3, 0., 400.), (4, 600., 400.)];
            let (harness, cx) = open(
                agents.map(|(n, name)| agent(n, name)).to_vec(),
                nodes.map(|(n, x, y)| node(n, x, y)).to_vec(),
                cx,
            );
            // Or the panel covers `b` and `d`.
            harness.act(|canvas, window, cx| canvas.toggle_panel(window, cx), cx);
            (harness, cx)
        }

        #[gpui::test]
        fn should_take_all_those_selected_from_any_of_them(cx: &mut TestAppContext) {
            let (harness, cx) = four(cx);
            click("card c", cx);
            shift_click("card a", cx);
            shift_click("card b", cx);
            let all = CanvasRequest::Focus(vec![id(3), id(1), id(2)]);

            cx.simulate_keystrokes("enter");
            settle(cx);
            assert_eq!(harness.requests(), std::slice::from_ref(&all));

            let at = middle("card a", cx);
            cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
            settle(cx);
            click("menu Focus", cx);
            assert_eq!(harness.requests(), [all.clone(), all], "the menu's");

            double_click("card b", cx);
            let last = harness.requests().pop();
            assert_eq!(last, Some(CanvasRequest::Focus(vec![id(2)])));
        }

        #[gpui::test]
        fn should_take_only_a_card_that_is_not_selected(cx: &mut TestAppContext) {
            let (harness, cx) = four(cx);
            click("card a", cx);
            shift_click("card b", cx);

            harness.act(|canvas, _, cx| canvas.pick(id(3), CardItem::Focus, cx), cx);

            assert_eq!(harness.requests(), [CanvasRequest::Focus(vec![id(3)])]);
        }

        #[gpui::test]
        fn should_do_nothing_with_four_selected(cx: &mut TestAppContext) {
            let (harness, cx) = four(cx);
            click("card a", cx);
            for card in ["card b", "card c", "card d"] {
                shift_click(card, cx);
            }

            cx.simulate_keystrokes("enter");
            settle(cx);
            click("focus card", cx);
            let at = middle("card a", cx);
            cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
            settle(cx);
            click("menu Focus", cx);

            assert!(harness.requests().is_empty(), "{:?}", harness.requests());
            assert!(cx.debug_bounds("context menu").is_some(), "it is dead");
        }
    }

    mod panel {
        use super::*;

        fn shows(cx: &mut VisualTestContext) -> bool {
            cx.debug_bounds("detail panel").is_some()
        }

        /// `impl` and `low` at the left, `fix` and the channel `review` at the right, where the
        /// panel goes.
        fn three(cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
            let panes = vec![agent(1, "impl"), agent(2, "fix"), agent(3, "low")];
            let channels = vec![channel(5, "review", &[(1, MEMBER)])];
            let nodes = vec![
                node(1, 0., 0.),
                node(2, 600., 0.),
                node(3, 0., 400.),
                hub(5, 1000., 600.),
            ];
            open_with(panes, channels, nodes, cx)
        }

        #[gpui::test]
        fn should_open_on_the_one_node_selected_once_the_button_is_up(cx: &mut TestAppContext) {
            let (harness, cx) = three(cx);
            assert!(!shows(cx));

            let at = middle("card impl", cx);
            cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
            settle(cx);
            assert!(!shows(cx), "a drag may follow");
            cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
            settle(cx);
            assert!(shows(cx));

            shift_click("card low", cx);
            assert!(!shows(cx), "two are selected");
            assert_eq!(harness.read(cx, |canvas| canvas.panel_shows()), None);
        }

        #[gpui::test]
        fn should_stay_closed_until_asked_for(cx: &mut TestAppContext) {
            let (harness, cx) = three(cx);
            click("card impl", cx);
            assert_eq!(harness.read(cx, |canvas| canvas.panel_shows()), Some(true));

            click("close panel", cx);
            assert!(!shows(cx));
            click("card impl", cx);
            assert!(!shows(cx));
            assert_eq!(harness.read(cx, |canvas| canvas.panel_shows()), Some(false));

            harness.act(|canvas, window, cx| canvas.toggle_panel(window, cx), cx);
            assert!(shows(cx));
        }

        #[gpui::test]
        fn should_bring_the_node_it_covers_back_into_view(cx: &mut TestAppContext) {
            let (harness, cx) = three(cx);
            let before = harness.camera(cx);

            click("card impl", cx);
            assert_eq!(harness.camera(cx), before, "it covers another");
            click("close panel", cx);
            harness.act(|canvas, window, cx| canvas.toggle_panel(window, cx), cx);
            click("card fix", cx);
            assert_eq!(harness.camera(cx), before, "it was open already");
            click("canvas", cx);
            click("hub review", cx);

            let (hub, panel) = (
                cx.debug_bounds("hub review").expect("the hub"),
                cx.debug_bounds("detail panel").expect("the panel"),
            );
            assert!(hub.right() < panel.left(), "{hub:?} {panel:?}");
        }

        #[gpui::test]
        fn should_open_a_node_it_opened_over(cx: &mut TestAppContext) {
            let (harness, cx) = three(cx);
            let covered = CanvasRequest::Focus(vec![id(2)]);

            double_click("card fix", cx);

            assert_eq!(harness.requests(), [covered]);
        }

        #[gpui::test]
        fn should_give_a_channels_box_the_keyboard_on_a_double_click_or_enter(
            cx: &mut TestAppContext,
        ) {
            for key in [None, Some("enter")] {
                let (harness, cx) = three(cx);
                click("hub review", cx);
                click("close panel", cx);

                match key {
                    None => double_click("hub review", cx),
                    Some(key) => cx.simulate_keystrokes(key),
                }
                settle(cx);
                cx.simulate_input("hello");
                cx.simulate_keystrokes("enter");
                settle(cx);

                let posted = harness.api.posted.lock().unwrap().clone();
                assert_eq!(posted, [(id(5), "hello".to_owned())], "{key:?}");
            }
        }

        #[gpui::test]
        fn should_give_the_canvas_the_keyboard_back(cx: &mut TestAppContext) {
            let (harness, cx) = three(cx);
            let on_canvas = |cx: &mut VisualTestContext| {
                cx.update(|window, cx| harness.view.read(cx).focus.is_focused(window))
            };
            let focus_box = |cx: &mut VisualTestContext| {
                click("hub review", cx);
                cx.simulate_keystrokes("enter");
                settle(cx);
                assert!(!on_canvas(cx));
            };

            focus_box(cx);
            cx.simulate_keystrokes("escape");
            settle(cx);
            assert!(on_canvas(cx), "Escape");
            focus_box(cx);
            click("close panel", cx);
            assert!(on_canvas(cx), "closed");
            focus_box(cx);
            harness.api.set(Snapshot::default());
            harness.read_channels(cx);
            assert!(on_canvas(cx), "its channel went");
        }
    }

    pub const MEMBER: ChannelRole = ChannelRole::Member;
    pub const LISTENER: ChannelRole = ChannelRole::Listener;

    mod hubs {
        use super::*;

        #[gpui::test]
        fn should_show_its_workspaces_channels_with_their_members_counted(cx: &mut TestAppContext) {
            let elsewhere = fixtures::channel(6, id(2), "elsewhere", false);
            // Pane 9 is a shell that hosts no agent now: it counts, with no card to join.
            let members = [(1, MEMBER), (9, LISTENER)];
            let channels = vec![channel(5, "impl", &members), elsewhere];
            let nodes = vec![node(1, 0., 0.), hub(5, 800., 196.)];
            let panes = vec![agent(1, "lead"), shell_pane(9, id(WORKSPACE))];

            let (harness, cx) = open_with(panes, channels, nodes, cx);

            let hub = cx.debug_bounds("hub impl").expect("its hub");
            assert_eq!(hub.center(), point(px(400.), px(98.)));
            assert!(cx.debug_bounds("hub members 2").is_some());
            assert!(cx.debug_bounds("hub elsewhere").is_none());
            assert_eq!(harness.edges(cx).len(), 1);
        }

        #[gpui::test]
        fn should_not_be_empty_with_only_a_channel(cx: &mut TestAppContext) {
            let (_, cx) = open_with(vec![], vec![channel(5, "impl", &[])], vec![], cx);

            assert!(cx.debug_bounds("canvas empty").is_none());
            assert!(cx.debug_bounds("hub impl").is_some());
        }

        #[gpui::test]
        fn should_put_a_new_channel_in_a_free_place_and_save_it(cx: &mut TestAppContext) {
            // The agent's node is right in the middle of the view.
            let nodes = vec![node(1, 900., 604.)];
            let channels = vec![channel(5, "impl", &[])];

            let (harness, cx) = open_with(vec![agent(1, "lead")], channels, nodes, cx);

            assert_eq!(harness.placed(), [(Node::Channel(id(5)), 1200., 1076.)]);
            assert!(cx.debug_bounds("hub impl").is_some());
        }

        #[gpui::test]
        fn should_move_when_dragged_saved_once(cx: &mut TestAppContext) {
            let channels = vec![channel(5, "impl", &[])];
            let nodes = vec![hub(5, 800., 196.)];
            let (harness, cx) = open_with(vec![], channels, nodes, cx);

            drag(middle("hub impl", cx), point(px(-100.), px(54.)), cx);

            assert_eq!(harness.placed(), [(Node::Channel(id(5)), 600., 304.)]);
            assert_eq!(middle("hub impl", cx), point(px(300.), px(152.)));
            assert_eq!(harness.selected(cx), Some(Node::Channel(id(5))));
        }

        #[gpui::test]
        fn should_be_stepped_to_after_the_cards(cx: &mut TestAppContext) {
            let channels = vec![channel(5, "impl", &[]), channel(6, "review", &[])];
            let nodes = vec![node(1, 0., 0.), hub(5, 800., 196.), hub(6, 5000., 0.)];
            let (harness, cx) = open_with(vec![agent(1, "lead")], channels, nodes, cx);

            let mut seen = Vec::new();
            for _ in 0..4 {
                cx.simulate_keystrokes("tab");
                settle(cx);
                seen.push(harness.selected(cx).expect("one selected"));
            }

            let (lead, first) = (Node::Agent(id(1)), Node::Channel(id(5)));
            assert_eq!(seen, [lead, first, Node::Channel(id(6)), lead]);
        }

        #[gpui::test]
        fn should_come_into_view_selected_when_shown(cx: &mut TestAppContext) {
            let channels = vec![channel(5, "impl", &[])];
            let nodes = vec![hub(5, 5000., 3000.)];
            let (harness, cx) = open_with(vec![], channels, nodes, cx);
            assert!(cx.debug_bounds("hub impl").is_none(), "out of view");

            harness.act(
                |canvas, window, cx| canvas.show(Node::Channel(id(5)), window, cx),
                cx,
            );

            assert_eq!(middle("hub impl", cx), point(px(600.), px(400.)));
            assert_eq!(harness.selected(cx), Some(Node::Channel(id(5))));
        }

        #[gpui::test]
        fn should_ask_for_what_its_context_menu_offers(cx: &mut TestAppContext) {
            let channels = vec![channel(5, "impl", &[])];
            let nodes = vec![hub(5, 800., 196.)];
            let (harness, cx) = open_with(vec![], channels, nodes, cx);

            for (item, action) in [
                ("menu Rename channel", ChannelAction::Rename),
                ("menu Delete channel", ChannelAction::Delete),
            ] {
                let at = middle("hub impl", cx);
                cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
                settle(cx);
                click(item, cx);

                let asked = CanvasRequest::Channel(id(5), action);
                assert_eq!(harness.requests().last(), Some(&asked));
            }
            assert_eq!(harness.requests().len(), 2);
        }

        #[gpui::test]
        fn should_go_with_its_channel_and_its_selection(cx: &mut TestAppContext) {
            let channels = vec![channel(5, "impl", &[])];
            let (harness, cx) = open_with(vec![], channels, vec![hub(5, 800., 196.)], cx);
            click("hub impl", cx);

            harness.api.set(Snapshot::default());
            harness.read_channels(cx);

            assert!(cx.debug_bounds("hub impl").is_none());
            assert_eq!(harness.selected(cx), None);
        }
    }

    mod orchestrators {
        use super::*;

        /// `lead`, an orchestrator in `#impl` with `a`, in `state`, and `b`, idle.
        fn led(
            camera: Camera,
            state: AgentState,
            cx: &mut TestAppContext,
        ) -> (Harness, &mut VisualTestContext) {
            let lead = Pane {
                orchestrator: true,
                ..agent(1, "lead")
            };
            let a = Pane {
                state,
                ..agent(2, "a")
            };
            let panes = vec![lead, a, agent(3, "b")];
            let nodes = vec![node(1, 0., 0.), node(2, 700., 0.), node(3, 0., 500.)];
            let members = [(1, MEMBER), (2, MEMBER), (3, LISTENER)];
            open_with_at(camera, panes, vec![channel(5, "impl", &members)], nodes, cx)
        }

        const NEAR: Camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 0.6,
        };

        #[gpui::test]
        fn should_have_a_larger_card_with_a_badge_after_its_name(cx: &mut TestAppContext) {
            let (_harness, cx) = led(NEAR, AgentState::Idle, cx);

            let card = cx.debug_bounds("card lead").expect("its card");
            assert_eq!(card.size, size(px(320.), px(135.)));
            let badge = cx.debug_bounds("orchestrator badge").expect("its badge");
            assert!(card.contains(&badge.origin) && card.contains(&badge.bottom_right()));
            assert_eq!(cx.debug_bounds("card a").expect("a's").size.width, px(256.));
        }

        #[gpui::test]
        fn should_count_the_workers_that_work_and_are_blocked(cx: &mut TestAppContext) {
            let (harness, cx) = led(NEAR, AgentState::Working, cx);
            assert!(cx.debug_bounds("1 working").is_some());
            assert!(cx.debug_bounds("1 blocked").is_none());
            assert!(cx.debug_bounds("2 workers").is_none());

            for (state, says) in [
                (AgentState::Blocked, "1 blocked"),
                (AgentState::Idle, "2 workers"),
            ] {
                harness.deliver(ServerMessage::State { pane: id(2), state }, cx);
                assert!(cx.debug_bounds(says).is_some(), "{says}");
                assert!(cx.debug_bounds("1 working").is_none());
            }
        }

        #[gpui::test]
        fn should_badge_its_live_terminal_too(cx: &mut TestAppContext) {
            let (_harness, cx) = led(FULL, AgentState::Idle, cx);

            let live = cx.debug_bounds("live lead").expect("its terminal");
            let badge = cx.debug_bounds("orchestrator badge").expect("its badge");
            assert!(live.contains(&badge.origin));
            assert!(cx.debug_bounds("2 workers").is_none(), "on the card alone");
        }

        #[gpui::test]
        fn should_ask_to_be_marked_or_not_from_its_menu(cx: &mut TestAppContext) {
            let (harness, cx) = led(NEAR, AgentState::Idle, cx);

            for (card, item, pane, on) in [
                ("card a", "menu Make orchestrator", 2, true),
                ("card lead", "menu Remove as orchestrator", 1, false),
            ] {
                let at = middle(card, cx);
                cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
                settle(cx);
                click(item, cx);

                let asked = CanvasRequest::Card(id(pane), CardAction::Orchestrate(on));
                assert_eq!(harness.requests().last(), Some(&asked));
            }
        }

        #[test]
        fn should_not_be_offered_under_a_daemon_that_cannot_mark_one() {
            let labels = |mark| -> Vec<&str> {
                let items = card_menu(true, mark);
                items.into_iter().map(|item| item.label).collect()
            };

            assert_eq!(labels(None).len(), 5);
            assert_eq!(
                labels(Some(false))[2..4],
                ["Rename agent", "Make orchestrator"]
            );
            assert_eq!(labels(Some(true))[3], "Remove as orchestrator");
        }
    }

    mod edges {
        use super::*;

        /// `lead`, blocked, and `review` left and right of `#impl`, the one a member of it, the
        /// other a listener.
        fn joined(cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
            let lead = Pane {
                state: AgentState::Blocked,
                ..agent(1, "lead")
            };
            let panes = vec![lead, agent(2, "review")];
            let nodes = vec![node(1, -200., 0.), node(2, 800., 0.), hub(5, 600., 196.)];
            let channels = vec![channel(5, "impl", &[(1, MEMBER), (2, LISTENER)])];
            open_with(panes, channels, nodes, cx)
        }

        #[gpui::test]
        fn should_have_an_arrowhead_at_the_hub_only_for_a_member(cx: &mut TestAppContext) {
            let (harness, cx) = joined(cx);

            let heads: Vec<_> = (harness.edges(cx).iter())
                .map(|(_, stroke)| (stroke.at_card, stroke.at_hub, stroke.dashed))
                .collect();

            assert_eq!(heads, [(true, true, false), (true, false, false)]);
        }

        #[gpui::test]
        fn should_tell_a_blocked_agents_and_the_selected_ones(cx: &mut TestAppContext) {
            let (harness, cx) = joined(cx);
            let s = cx.update(|_, cx| *cx.theme().semantic());
            let colors = |harness: &Harness, cx: &mut VisualTestContext| {
                (harness.edges(cx).iter())
                    .map(|(_, stroke)| (stroke.color, stroke.width))
                    .collect::<Vec<_>>()
            };
            let blocked = (s.destructive, EDGE);

            assert_eq!(colors(&harness, cx), [blocked, (s.ring, EDGE)]);
            for node in [Node::Channel(id(5)), Node::Agent(id(2))] {
                harness.act(|canvas, window, cx| canvas.select(node, window, cx), cx);
                let selected = (s.foreground, EDGE_SELECTED);
                assert_eq!(colors(&harness, cx), [blocked, selected], "{node:?}");
            }
        }

        #[gpui::test]
        fn should_thin_with_the_cards_but_stay_visible(cx: &mut TestAppContext) {
            let (harness, cx) = joined(cx);
            harness.act(
                |canvas, window, cx| canvas.select(Node::Channel(id(5)), window, cx),
                cx,
            );

            let mut widths = |zoom| {
                harness.act(|canvas, _, cx| canvas.zoom_to(zoom, cx), cx);
                (harness.edges(cx).iter())
                    .map(|(_, stroke)| stroke.width)
                    .collect::<Vec<_>>()
            };

            let [blocked, selected] = widths(0.3)[..] else {
                panic!("two edges");
            };
            assert!(EDGE_MIN < blocked && blocked < EDGE, "{blocked:?}");
            assert!(
                blocked < selected && selected < EDGE_SELECTED,
                "{selected:?}"
            );
            assert_eq!(widths(0.2), [EDGE_MIN; 2]);
        }

        #[gpui::test]
        fn should_not_be_drawn_out_of_view(cx: &mut TestAppContext) {
            let (harness, cx) = joined(cx);

            let away = Camera {
                y: 1000.,
                ..Camera::default()
            };
            harness.act(|canvas, _, cx| canvas.look(away, cx), cx);

            assert!(harness.edges(cx).is_empty());
        }
    }

    mod joining {
        use super::*;

        /// `lead`, whose right port is at (428, 196), and `#review` right of it with `other` in it.
        fn apart(cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
            let panes = vec![agent(1, "lead"), agent(2, "other")];
            let nodes = vec![node(1, 0., 0.), node(2, 0., 400.), hub(5, 800., 196.)];
            open_with(panes, vec![channel(5, "review", &[(2, MEMBER)])], nodes, cx)
        }

        fn alt() -> Modifiers {
            Modifiers {
                alt: true,
                ..Modifiers::none()
            }
        }

        /// Presses `lead`'s right port and moves to `to`, keeping the button down.
        fn pull(to: Point<Pixels>, modifiers: Modifiers, cx: &mut VisualTestContext) {
            let from = middle("port right lead", cx);
            cx.simulate_mouse_down(from, MouseButton::Left, modifiers);
            settle(cx);
            cx.simulate_mouse_move(to, MouseButton::Left, modifiers);
            settle(cx);
        }

        fn let_go(at: Point<Pixels>, cx: &mut VisualTestContext) {
            cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
            settle(cx);
        }

        fn joined(harness: &Harness) -> Vec<(ChannelId, PaneId, ChannelRole)> {
            harness.api.joined_channels.lock().unwrap().clone()
        }

        fn is_making(harness: &Harness, cx: &mut VisualTestContext) -> bool {
            harness.read(cx, |canvas| canvas.making.is_some())
        }

        #[gpui::test]
        fn should_join_the_hub_an_edge_is_dropped_on(cx: &mut TestAppContext) {
            let (harness, cx) = apart(cx);
            let hub = middle("hub review", cx);

            pull(hub, Modifiers::none(), cx);

            assert!(cx.debug_bounds("join hint").is_some());
            let edges = harness.edges(cx);
            let (edge, stroke) = edges.last().expect("the edge drawn");
            assert!(stroke.dashed && stroke.at_hub && !stroke.at_card);
            assert_eq!(edge.card.at, point(px(283.), px(98.)));
            assert_eq!(edge.hub.at.y, px(98.), "it meets the hub's side");
            assert!(joined(&harness).is_empty(), "joined while it is dragged");

            let_go(hub, cx);
            assert_eq!(joined(&harness), [(id(5), id(1), MEMBER)]);
            assert!(cx.debug_bounds("join hint").is_none());
            assert_eq!(harness.edges(cx).len(), 1, "until it is read again");
            harness.read_channels(cx);
            assert_eq!(harness.edges(cx).len(), 2);
            assert_eq!(harness.placed(), [], "its card stayed");
        }

        #[gpui::test]
        fn should_listen_only_with_alt_held(cx: &mut TestAppContext) {
            let (harness, cx) = apart(cx);
            let hub = middle("hub review", cx);
            let role = |harness: &Harness, cx: &mut VisualTestContext| {
                harness.read(cx, |canvas| match canvas.gesture {
                    Some(Gesture::Connect { role, .. }) => role,
                    _ => panic!("no edge drawn"),
                })
            };

            pull(hub, alt(), cx);
            assert_eq!(role(&harness, cx), LISTENER);
            // Let go and pressed again without the pointer moving.
            cx.simulate_modifiers_change(Modifiers::none());
            assert_eq!(role(&harness, cx), MEMBER);
            cx.simulate_modifiers_change(alt());
            settle(cx);
            let_go(hub, cx);

            assert_eq!(joined(&harness), [(id(5), id(1), LISTENER)]);
        }

        #[gpui::test]
        fn should_change_the_role_of_one_in_it_but_not_ask_for_the_same(cx: &mut TestAppContext) {
            let (harness, cx) = apart(cx);
            let hub = middle("hub review", cx);
            let from = middle("port right other", cx);

            drag(from, hub - from, cx);
            assert!(joined(&harness).is_empty(), "a member already");

            cx.simulate_mouse_down(from, MouseButton::Left, alt());
            settle(cx);
            cx.simulate_mouse_move(hub, MouseButton::Left, alt());
            settle(cx);
            let_go(hub, cx);
            assert_eq!(joined(&harness), [(id(5), id(2), LISTENER)]);
        }

        #[gpui::test]
        fn should_come_to_nothing_on_a_card_off_the_canvas_or_given_up(cx: &mut TestAppContext) {
            let (harness, cx) = apart(cx);
            let (card, port) = (middle("card other", cx), middle("port right lead", cx));

            for to in [
                card,
                point(px(1300.), px(400.)),
                port + point(px(2.), px(0.)),
            ] {
                pull(to, Modifiers::none(), cx);
                let_go(to, cx);
                assert!(!is_making(&harness, cx), "dropped at {to:?}");
            }
            let hub = middle("hub review", cx);
            pull(hub, Modifiers::none(), cx);
            cx.simulate_keystrokes("escape");
            settle(cx);
            let_go(hub, cx);

            assert!(!is_making(&harness, cx));
            assert!(joined(&harness).is_empty());
        }

        #[gpui::test]
        fn should_toast_why_it_couldnt(cx: &mut TestAppContext) {
            let (harness, cx) = apart(cx);
            let hub = middle("hub review", cx);
            harness
                .api
                .refuse_next("no_agent", "that pane has no agent");

            pull(hub, Modifiers::none(), cx);
            let_go(hub, cx);

            let shown = cx.update(|_, cx| notice::shown(cx));
            let title = &shown.last().expect("a toast").title;
            assert_eq!(title, "Couldn't add lead to #review");
        }

        #[gpui::test]
        fn should_open_new_channel_where_it_is_dropped_on_nothing(cx: &mut TestAppContext) {
            let (harness, cx) = apart(cx);
            let at = point(px(700.), px(600.));

            pull(at, Modifiers::none(), cx);
            let_go(at, cx);

            assert!(is_making(&harness, cx));
            assert_eq!(middle("hub to make", cx), at);
            let form = cx.debug_bounds("new channel").expect("the form");
            assert!(form.bottom() < at.y, "over the hub: {form:?}");
            // The edge stays, to the hub it would make.
            let edges = harness.edges(cx);
            assert!(edges.last().expect("the edge drawn").1.dashed);

            cx.simulate_input("docs");
            cx.simulate_keystrokes("enter");
            settle(cx);

            let made = harness.api.made_channels.lock().unwrap().clone();
            assert_eq!(made, [("docs".to_owned(), Some((id(1), MEMBER)))]);
            assert!(!is_making(&harness, cx));
            assert_eq!(middle("hub docs", cx), at);
            let Some(Node::Channel(docs)) = harness.selected(cx) else {
                panic!("its hub isn't selected");
            };
            assert_eq!(harness.placed(), [(Node::Channel(docs), 1400., 1200.)]);
            assert_eq!(harness.edges(cx).len(), 2);
            // The canvas has the keyboard back.
            cx.simulate_keystrokes("escape");
            settle(cx);
            assert_eq!(harness.selected(cx), None);
        }

        #[gpui::test]
        fn should_make_a_listener_of_it_when_told_to(cx: &mut TestAppContext) {
            let (harness, cx) = apart(cx);
            let at = point(px(700.), px(600.));
            pull(at, Modifiers::none(), cx);
            let_go(at, cx);

            // Name, Member, Listener.
            cx.simulate_input("docs");
            for _ in 0..2 {
                cx.simulate_keystrokes("tab");
                settle(cx);
            }
            keymap::press_and_release(cx, "space");
            settle(cx);
            let (_, stroke) = *harness.edges(cx).last().expect("the edge drawn");
            assert!(stroke.at_card && !stroke.at_hub);
            click("create channel", cx);

            let made = harness.api.made_channels.lock().unwrap().clone();
            assert_eq!(made, [("docs".to_owned(), Some((id(1), LISTENER)))]);
        }
    }

    mod new_channel {
        use super::*;

        /// + Channel pressed, on a canvas with one agent.
        fn pressed(cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
            let nodes = vec![node(1, 0., 0.)];
            let (harness, cx) = open_with(vec![agent(1, "lead")], vec![], nodes, cx);
            click("canvas new channel", cx);
            (harness, cx)
        }

        fn problem(harness: &Harness, cx: &mut VisualTestContext) -> Option<SharedString> {
            harness.view.read_with(cx, |canvas, cx| {
                let making = canvas.making.as_ref().expect("the form");
                making.form.read(cx).problem()
            })
        }

        #[gpui::test]
        fn should_open_under_the_toolbar_with_nobody_in_it(cx: &mut TestAppContext) {
            let (harness, cx) = pressed(cx);
            let button = cx.debug_bounds("canvas new channel").expect("+ Channel");
            let form = cx.debug_bounds("new channel").expect("the form");
            assert!(form.top() > button.bottom());
            assert_eq!(form.left(), button.left());
            assert!(cx.debug_bounds("hub to make").is_none());

            cx.simulate_input("docs");
            cx.simulate_keystrokes("enter");
            settle(cx);

            let made = harness.api.made_channels.lock().unwrap().clone();
            assert_eq!(made, [("docs".to_owned(), None)]);
            // In a free place, saved once.
            assert_eq!(harness.placed().len(), 1);
            assert!(cx.debug_bounds("hub docs").is_some());
            assert!(matches!(harness.selected(cx), Some(Node::Channel(_))));
        }

        #[gpui::test]
        fn should_say_under_the_field_why_a_name_wont_do(cx: &mut TestAppContext) {
            let (harness, cx) = pressed(cx);

            cx.simulate_input("Docs here");
            cx.simulate_keystrokes("enter");
            settle(cx);
            let why = problem(&harness, cx).expect("a problem");
            assert!(why.starts_with("A name is 1 to 32"), "{why}");
            assert!(harness.api.made_channels.lock().unwrap().is_empty());

            cx.simulate_keystrokes("backspace");
            settle(cx);
            assert_eq!(problem(&harness, cx), None);

            harness.act(|canvas, window, cx| canvas.open_form(None, window, cx), cx);
            (harness.api).refuse_next("name_taken", "a channel here is already called docs");
            cx.simulate_input("docs");
            cx.simulate_keystrokes("enter");
            settle(cx);
            assert_eq!(
                problem(&harness, cx).as_deref(),
                Some("A channel here is already called docs.")
            );
            assert!(cx.update(|_, cx| notice::shown(cx)).is_empty());
        }

        #[gpui::test]
        fn should_close_on_escape_or_a_press_outside(cx: &mut TestAppContext) {
            let (harness, cx) = pressed(cx);

            cx.simulate_keystrokes("escape");
            settle(cx);
            assert!(cx.debug_bounds("new channel").is_none());

            click("canvas new channel", cx);
            assert!(cx.debug_bounds("new channel").is_some());
            cx.simulate_click(point(px(1000.), px(700.)), Modifiers::none());
            settle(cx);
            assert!(cx.debug_bounds("new channel").is_none());
            assert!(harness.api.made_channels.lock().unwrap().is_empty());
        }
    }

    mod codex_offer {
        use super::*;
        use crate::api::fake::codex_rule;

        /// Pane `n`, where Codex runs.
        fn codex(n: u32) -> Pane {
            Pane {
                agent: Some(Agent::Codex),
                ..agent(n, "codex")
            }
        }

        /// A canvas with `pane` in `#impl` as `role`, whose Codex has the rule once `added`.
        fn open_in(
            pane: Pane,
            role: ChannelRole,
            added: bool,
            cx: &mut TestAppContext,
        ) -> (Harness, &mut VisualTestContext) {
            let channels = vec![channel(5, "impl", &[(1, role)])];
            let nodes = vec![node(1, 100., 100.), hub(5, 600., 300.)];
            let (harness, cx) = open_with(vec![pane], channels, nodes, cx);
            read_rule(&harness, Some(codex_rule(added)), cx);
            (harness, cx)
        }

        fn read_rule(harness: &Harness, rule: Option<CodexRule>, cx: &mut VisualTestContext) {
            harness.act(|canvas, _, cx| canvas.set_codex_rule(rule.as_ref(), cx), cx);
        }

        fn shows(cx: &mut VisualTestContext) -> bool {
            cx.debug_bounds("codex offer").is_some()
        }

        #[gpui::test]
        fn should_show_while_codex_is_a_member_without_the_rule(cx: &mut TestAppContext) {
            let (harness, cx) = open_in(codex(1), ChannelRole::Member, false, cx);
            assert!(shows(cx));

            click("codex offer allow", cx);
            assert_eq!(harness.requests(), [CanvasRequest::AllowCodex]);
            assert!(shows(cx), "until the rule is added");

            read_rule(&harness, Some(codex_rule(true)), cx);
            assert!(!shows(cx));
        }

        #[gpui::test]
        fn should_show_for_codex_hosted_in_a_shell(cx: &mut TestAppContext) {
            let hosted = Pane {
                hosted_agent: Some(Agent::Codex),
                ..shell_pane(1, id(WORKSPACE))
            };
            let (_harness, cx) = open_in(hosted, ChannelRole::Member, false, cx);

            assert!(shows(cx));
        }

        #[gpui::test]
        fn should_not_show_for_a_listener(cx: &mut TestAppContext) {
            let (_harness, cx) = open_in(codex(1), ChannelRole::Listener, false, cx);

            assert!(!shows(cx));
        }

        #[gpui::test]
        fn should_not_show_for_another_agent(cx: &mut TestAppContext) {
            let (_harness, cx) = open_in(agent(1, "claude"), ChannelRole::Member, false, cx);

            assert!(!shows(cx));
        }

        #[gpui::test]
        fn should_not_show_under_a_daemon_that_cant_say(cx: &mut TestAppContext) {
            let (harness, cx) = open_in(codex(1), ChannelRole::Member, false, cx);

            read_rule(&harness, None, cx);

            assert!(!shows(cx));
        }

        #[gpui::test]
        fn should_stay_away_once_told_not_now(cx: &mut TestAppContext) {
            let (harness, cx) = open_in(codex(1), ChannelRole::Member, false, cx);

            click("codex offer not now", cx);

            assert!(!shows(cx));
            assert_eq!(harness.requests(), []);
            assert!(cx.update(|_, cx| gui_state::read(cx, |state| state.codex_offer_dismissed)));
        }

        #[gpui::test]
        fn should_keep_clear_of_the_zoom_controls_and_the_minimap(cx: &mut TestAppContext) {
            let (_harness, cx) = open_in(codex(1), ChannelRole::Member, false, cx);
            for (width, shown) in [
                (1200., true),
                (744., true),
                (743., true),
                (536., true),
                (535., false),
            ] {
                cx.simulate_resize(size(px(width), px(800.)));
                settle(cx);

                assert_eq!(shows(cx), shown, "{width}");
                let Some(offer) = cx.debug_bounds("codex offer") else {
                    continue;
                };
                assert!(offer.right() <= px(width) - space::S4, "{width}");
                for other in ["zoom out", "minimap view"] {
                    let other = cx.debug_bounds(other).expect("it shows");
                    assert!(!offer.intersects(&other), "{width}: {offer:?} {other:?}");
                }
            }
        }
    }

    mod paused {
        use super::*;

        /// `#impl`, paused with three posts held.
        fn paused(cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
            let paused = Channel {
                paused: true,
                held: 3,
                ..channel(5, "impl", &[])
            };
            open_with(vec![], vec![paused], vec![hub(5, 600., 300.)], cx)
        }

        #[gpui::test]
        fn should_say_so_below_its_hub_until_it_is_resumed(cx: &mut TestAppContext) {
            let (harness, cx) = paused(cx);
            let hub = cx.debug_bounds("hub impl").expect("its hub");
            let note = cx.debug_bounds("paused impl").expect("its note");
            assert!(note.top() > hub.bottom());
            assert_eq!(note.center().x, hub.center().x);

            click("resume impl", cx);

            assert_eq!(*harness.api.resumed_channels.lock().unwrap(), [id(5)]);
            harness.read_channels(cx);
            assert!(cx.debug_bounds("paused impl").is_none());
            assert_eq!(cx.debug_bounds("hub impl"), Some(hub), "it moved");
        }

        #[gpui::test]
        fn should_be_resumed_however_small_its_hub_is(cx: &mut TestAppContext) {
            let (harness, cx) = paused(cx);
            let resume = cx.debug_bounds("resume impl").expect("Resume").size;

            harness.act(|canvas, _, cx| canvas.zoom_to(0.2, cx), cx);

            let small = cx.debug_bounds("resume impl").expect("Resume");
            assert_eq!(small.size, resume);
        }

        #[gpui::test]
        fn should_pause_and_resume_from_its_hubs_menu(cx: &mut TestAppContext) {
            let channels = vec![channel(5, "impl", &[])];
            let (harness, cx) = open_with(vec![], channels, vec![hub(5, 600., 300.)], cx);
            let pick = |item, cx: &mut VisualTestContext| {
                let at = middle("hub impl", cx);
                cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
                settle(cx);
                click(item, cx);
                harness.read_channels(cx);
            };

            pick("menu Pause channel", cx);

            assert_eq!(*harness.api.paused_channels.lock().unwrap(), [id(5)]);
            assert!(cx.debug_bounds("paused impl").is_some());

            pick("menu Resume channel", cx);

            assert_eq!(*harness.api.resumed_channels.lock().unwrap(), [id(5)]);
            assert!(cx.debug_bounds("paused impl").is_none());
            assert_eq!(harness.requests(), [], "the canvas does both itself");
        }

        #[gpui::test]
        fn should_toast_why_it_couldnt_be_paused(cx: &mut TestAppContext) {
            let channels = vec![channel(5, "impl", &[])];
            let (harness, cx) = open_with(vec![], channels, vec![hub(5, 600., 300.)], cx);
            harness.api.fail_next("no daemon");

            let at = middle("hub impl", cx);
            cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
            settle(cx);
            click("menu Pause channel", cx);

            let shown = cx.update(|_, cx| notice::shown(cx));
            let title = &shown.last().expect("a toast").title;
            assert_eq!(title, "Couldn't pause #impl");
        }

        #[test]
        fn should_be_offered_only_where_the_daemon_can_and_resume_always() {
            let labels = |paused, can_pause| -> Vec<&str> {
                let channel = Channel {
                    paused,
                    ..channel(5, "impl", &[])
                };
                let items = hub_menu(&channel, can_pause);
                items.into_iter().map(|item| item.label).collect()
            };

            let paused = ["Rename channel", "Resume channel", "Delete channel"];
            assert_eq!(labels(true, true), paused);
            assert_eq!(labels(true, false), paused);
            let running = ["Rename channel", "Pause channel", "Delete channel"];
            assert_eq!(labels(false, true), running);
            assert_eq!(labels(false, false), ["Rename channel", "Delete channel"]);
        }

        #[gpui::test]
        fn should_toast_why_it_couldnt_be_resumed(cx: &mut TestAppContext) {
            let (harness, cx) = paused(cx);
            harness.api.fail_next("no daemon");

            click("resume impl", cx);

            let shown = cx.update(|_, cx| notice::shown(cx));
            let title = &shown.last().expect("a toast").title;
            assert_eq!(title, "Couldn't resume #impl");
        }
    }
}
