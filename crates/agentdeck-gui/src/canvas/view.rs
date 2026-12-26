//! The canvas (spec §15), Penpot "Canvas" → "Canvas — overview" and "Canvas — empty": a card
//! per agent of its Workspace on a dotted plane, with the toolbar and the zoom controls over it.
//!
//! The [`WorkspaceView`](crate::workspace::WorkspaceView) holding it hands it the panes it reads
//! and carries out what a card asks for ([`CardRequest`]). The canvas follows their `state`,
//! `exit` and `activity` messages itself, and reads and saves where the cards are.
//!
//! An agent with no place gets the free one nearest the middle of the view, which is saved, as
//! a drag is once it ends. How far it is panned and zoomed is the GUI's own state.
//!
//! A canvas where nothing changes draws nothing: nothing on it is animated, and it sleeps until
//! a card's time next says something else.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use agentdeck_client::types::{CanvasNode, Pane, PullRequest};
use agentdeck_core::ws::{Entity as Changed, ServerMessage};
use agentdeck_core::{AgentState, PaneId, WorkspaceId};
use brrritscold_core_gpui::{
    ActiveTheme as _, Button, ButtonSize, ButtonVariant, DropdownMenu, IconName, Separator,
    SeparatorOrientation,
};
use brrritscold_core_gpui_tokens::primitive::{font_size, font_weight, line_height, shadow, space};
use chrono::{DateTime, Utc};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, CursorStyle, DispatchPhase, Div, Entity,
    EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, PinchEvent, Pixels, Point,
    Render, ScrollEvent, SharedString, Styled as _, Subscription, Task, Window, canvas, div, fill,
    point, px, relative, size,
};

use super::camera::Camera;
use super::card::{self, AgentCard, Card, Frame};
use super::menu::{Closed, ContextMenu, Item, dropdown};
use super::places::{Place, Rect, around, free_spot};
use crate::api::Api;
use crate::connection::{Connection, DaemonEvent};
use crate::gui_state;
use crate::keymap::{self, ClearSelection, NextCard, OpenCard, PreviousCard};
use crate::new_agent::NewAgent;
use crate::rereads::Rereads;
use crate::workspace::failed;

/// How far the pointer moves with the button down before a press is a drag.
const DRAG_FROM: f32 = 4.;

/// How far one line of a wheel scrolls.
const LINE: Pixels = px(40.);

/// How long the canvas stays put before where it was left is written.
const SAVE_AFTER: Duration = Duration::from_millis(400);

/// How wide a grid dot is. Raw in Penpot too, as its 24px step is.
const DOT: f32 = 2.;

/// What a card's `…` and its context menu hold (spec §15).
const CARD_MENU: [Item<CardAction>; 4] = [
    Item::new("Show in Panes", CardAction::Show),
    Item::new("Rename agent", CardAction::Rename),
    Item::new("Copy pane id", CardAction::CopyId),
    Item::destructive("Close pane", CardAction::Close),
];

/// What a card asks of the Workspace's view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardAction {
    /// Show its pane on the Panes side.
    Show,
    /// Name its agent something else.
    Rename,
    /// Copy its pane's id.
    CopyId,
    /// Close its pane, asking first while it runs.
    Close,
}

/// A card's request, for the Workspace's view to carry out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardRequest {
    /// The card's pane.
    pub pane: PaneId,
    /// What it asks.
    pub action: CardAction,
}

/// Where the cards are, as read.
enum Places {
    /// Not read yet.
    Reading,
    /// The read failed; why.
    Failed(SharedString),
    /// Read. A pane left out has no place yet.
    Read(HashMap<PaneId, Place>),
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
    /// On a card: it moves.
    Drag {
        pane: PaneId,
        from: Point<Pixels>,
        /// Where the card was.
        start: Place,
        /// Where it is now; `None` until the pointer has moved far enough.
        at: Option<Place>,
    },
}

/// One Workspace's canvas.
pub struct CanvasView {
    workspace: WorkspaceId,
    api: Arc<dyn Api>,
    /// The Workspace's panes, in tab and layout order, as last read, with the messages since;
    /// `None` until read.
    panes: Option<Vec<Pane>>,
    /// The pull requests PR sync keeps.
    prs: Vec<PullRequest>,
    places: Places,
    /// Places not saved yet, which win over `places`.
    unsaved: HashMap<PaneId, Place>,
    /// Where it is looked at from; `None` until it first shows a card, fitted.
    camera: Option<Camera>,
    /// Where the plane is in the window, as last drawn.
    bounds: Bounds<Pixels>,
    selected: Option<PaneId>,
    gesture: Option<Gesture>,
    menu: Option<(Entity<ContextMenu<CardAction>>, Subscription)>,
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

impl EventEmitter<CardRequest> for CanvasView {}

impl CanvasView {
    /// `workspace`'s canvas, hidden, following `connection`'s messages.
    pub fn new(
        workspace: WorkspaceId,
        api: Arc<dyn Api>,
        connection: &Entity<Connection>,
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
            prs: Vec::new(),
            places: Places::Reading,
            unsaved: HashMap::new(),
            camera,
            bounds: Bounds::default(),
            selected: None,
            gesture: None,
            menu: None,
            shown: false,
            focus: cx.focus_handle(),
            rereads: Rereads::default(),
            reading: None,
            tick: None,
            saving: None,
            _events: events,
        }
    }

    /// Shows it, reading where its cards are, or hides it, dropping what the pointer was at.
    pub fn set_shown(&mut self, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = shown;
        self.gesture = None;
        self.menu = None;
        self.sleep(window, cx);
        if shown {
            self.reread(window, cx);
            cx.notify();
        }
    }

    /// Takes a fresh read of the Workspace's panes.
    pub fn set_panes(&mut self, panes: Vec<Pane>, window: &mut Window, cx: &mut Context<Self>) {
        let has = |id: PaneId| (panes.iter()).any(|p| p.id == id && card::agent(p).is_some());
        self.selected = self.selected.filter(|id| has(*id));
        if let Some(Gesture::Drag { pane, .. }) = self.gesture
            && !has(pane)
        {
            self.gesture = None;
        }
        self.panes = Some(panes);
        self.changed(window, cx);
    }

    /// Takes the pull requests PR sync keeps, for the cards' counts.
    pub fn set_prs(&mut self, prs: &[PullRequest], cx: &mut Context<Self>) {
        if self.prs != prs {
            self.prs = prs.to_vec();
            cx.notify();
        }
    }

    /// The pane `id` as it last heard of it.
    pub fn pane(&self, id: PaneId) -> Option<&Pane> {
        self.panes.iter().flatten().find(|pane| pane.id == id)
    }

    /// Selects `pane`'s card; one it hasn't read yet shows selected once it has.
    pub fn select(&mut self, pane: PaneId, cx: &mut Context<Self>) {
        self.selected = Some(pane);
        cx.notify();
    }

    /// The pane whose card is selected.
    #[cfg(test)]
    pub fn selected(&self) -> Option<PaneId> {
        self.selected
    }

    fn on_message(&mut self, message: &ServerMessage, window: &mut Window, cx: &mut Context<Self>) {
        match message {
            ServerMessage::Changed {
                entity: Changed::Canvas,
                id,
            } if *id == self.workspace.to_string() => self.reread(window, cx),
            ServerMessage::Resync => self.reread(window, cx),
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
        if *pane != before && card::agent(pane).is_some() {
            self.sleep(window, cx);
            if self.shown {
                cx.notify();
            }
        }
    }

    /// Reads where its cards are while it shows, or once more after the read in flight.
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
            cx.notify();
        }
        self.sleep(window, cx);
    }

    /// Where `pane`'s card is, if it has a place.
    fn place(&self, pane: PaneId) -> Option<Place> {
        if let Some(Gesture::Drag {
            pane: dragged,
            at: Some(at),
            ..
        }) = self.gesture
            && dragged == pane
        {
            return Some(at);
        }
        let unsaved = self.unsaved.get(&pane);
        let read = match &self.places {
            Places::Read(places) => places.get(&pane),
            Places::Reading | Places::Failed(_) => None,
        };
        unsaved.or(read).copied()
    }

    /// The panes with a card, in tab and layout order.
    fn agents(&self) -> impl Iterator<Item = &Pane> {
        (self.panes.iter().flatten()).filter(|pane| card::agent(pane).is_some())
    }

    /// The nodes of its cards.
    fn nodes(&self) -> impl Iterator<Item = Rect> {
        (self.agents())
            .filter_map(|pane| self.place(pane.id))
            .map(Rect::agent)
    }

    /// Gives each card with no place a free one near the middle of the view, and saves it; then
    /// looks at them all if this canvas was never looked at. Waits until the panes, their
    /// places and the view's size are all known.
    fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Places::Read(read) = &self.places else {
            return;
        };
        if self.panes.is_none() || self.bounds.size.width <= px(0.) {
            return;
        }
        let middle = match self.camera {
            Some(camera) => camera.visible(self.bounds.size).middle(),
            None => around(self.nodes()).map_or(Place { x: 0., y: 0. }, Rect::middle),
        };
        // A shell's place stays taken while it hosts nothing: its card comes back there.
        let mut taken: Vec<Rect> = (read.iter())
            .filter(|(pane, _)| !self.unsaved.contains_key(pane))
            .map(|(_, place)| *place)
            .chain(self.unsaved.values().copied())
            .map(Rect::agent)
            .collect();
        let new: Vec<(PaneId, Place)> = (self.agents())
            .filter(|pane| self.place(pane.id).is_none())
            .map(|pane| {
                let place = free_spot(middle, &taken);
                taken.push(Rect::agent(place));
                (pane.id, place)
            })
            .collect();
        if !new.is_empty() {
            self.save(new, None, window, cx);
        }
        if self.camera.is_none()
            && let Some(all) = around(self.nodes())
        {
            self.look(Camera::fitting(all, self.bounds.size), cx);
        }
    }

    /// Saves where `cards` are now; `dragged` names the one the user moved, if they did. A
    /// refused drag goes back with a toast; a place found for a new card and refused is kept
    /// unsaved, with no toast, since the user did nothing.
    fn save(
        &mut self,
        cards: Vec<(PaneId, Place)>,
        dragged: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.unsaved.extend(cards.iter().copied());
        let nodes = (cards.iter())
            .map(|(pane, place)| CanvasNode {
                pane: Some(*pane),
                channel: None,
                x: place.x,
                y: place.y,
            })
            .collect();
        let saving = self.api.place(self.workspace, nodes, cx);
        cx.spawn_in(window, async move |this, cx| {
            let saved = saving.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match saved {
                    Ok(nodes) => this.places = Places::Read(places(&nodes)),
                    Err(err) => match dragged {
                        Some(name) => failed(format!("Couldn't move {name}"), &err, window, cx),
                        None => {
                            tracing::warn!("saving where new cards are on the canvas: {err:#}");
                            return;
                        }
                    },
                }
                // One moved again since keeps its newer place, whose own save is on its way.
                for (pane, place) in cards {
                    if this.unsaved.get(&pane) == Some(&place) {
                        this.unsaved.remove(&pane);
                    }
                }
                cx.notify();
            });
        })
        .detach();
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

    /// Looks at every card, as Fit does.
    pub fn fit(&mut self, cx: &mut Context<Self>) {
        if let Some(all) = around(self.nodes()) {
            self.look(Camera::fitting(all, self.bounds.size), cx);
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

    fn request(&self, pane: PaneId, action: CardAction, cx: &mut Context<Self>) {
        cx.emit(CardRequest { pane, action });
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

    /// The left button went down on `pane`'s card: selects it and may start a drag; twice
    /// opens it.
    fn press_card(
        &mut self,
        pane: PaneId,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        window.focus(&self.focus, cx);
        self.selected = Some(pane);
        cx.notify();
        if event.click_count == 2 {
            self.gesture = None;
            self.request(pane, CardAction::Show, cx);
            return;
        }
        self.gesture = self.place(pane).map(|start| Gesture::Drag {
            pane,
            from: event.position,
            start,
            at: None,
        });
    }

    /// The pointer moved to `at`, in the window, with the left button down.
    fn drag(&mut self, to: Point<Pixels>, cx: &mut Context<Self>) {
        let far = |from: Point<Pixels>| (to - from).magnitude() >= f64::from(DRAG_FROM);
        match self.gesture {
            Some(Gesture::Pan {
                from,
                camera,
                moved,
            }) if moved || far(from) => {
                self.gesture = Some(Gesture::Pan {
                    from,
                    camera,
                    moved: true,
                });
                self.look(camera.panned(to - from), cx);
            }
            Some(Gesture::Drag {
                pane,
                from,
                start,
                at,
            }) if at.is_some() || far(from) => {
                let by = to - from;
                let zoom = self.camera.unwrap_or_default().zoom;
                let at = Some(Place {
                    x: (start.x + f64::from(by.x) / zoom).round(),
                    y: (start.y + f64::from(by.y) / zoom).round(),
                });
                self.gesture = Some(Gesture::Drag {
                    pane,
                    from,
                    start,
                    at,
                });
                cx.notify();
            }
            _ => {}
        }
    }

    /// The left button came up: a card that moved is saved where it is, and a press that never
    /// moved off the plane clears the selection.
    fn release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.gesture.take() {
            Some(Gesture::Drag {
                pane, at: Some(at), ..
            }) => {
                let name = self.name(pane);
                self.save(vec![(pane, at)], name, window, cx);
            }
            Some(Gesture::Pan { moved: false, .. }) => self.selected = None,
            _ => {}
        }
        cx.notify();
    }

    /// What `pane`'s agent is called.
    fn name(&self, pane: PaneId) -> Option<SharedString> {
        let pane = self.pane(pane)?;
        Some(card::name(pane, card::agent(pane)?))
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

    /// Opens `pane`'s context menu at `at`, in the window, selecting its card.
    fn open_menu(
        &mut self,
        pane: PaneId,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected = Some(pane);
        self.gesture = None;
        let menu = cx.new(|cx| ContextMenu::new(CARD_MENU.to_vec(), at, cx));
        window.focus(&menu.focus_handle(cx), cx);
        let closed = cx.subscribe_in(
            &menu,
            window,
            move |this, _, Closed(picked): &Closed<CardAction>, window, cx| {
                this.menu = None;
                window.focus(&this.focus, cx);
                if let Some(action) = picked {
                    this.request(pane, *action, cx);
                }
                cx.notify();
            },
        );
        self.menu = Some((menu, closed));
        cx.notify();
    }

    /// Selects the card `step` along from the selected one, wrapping around, and brings it into
    /// view.
    fn step(&mut self, step: isize, cx: &mut Context<Self>) {
        let cards: Vec<PaneId> = self.agents().map(|pane| pane.id).collect();
        if cards.is_empty() {
            return;
        }
        let at = (self.selected).and_then(|id| cards.iter().position(|card| *card == id));
        let to = match at {
            Some(at) => (at as isize + step).rem_euclid(cards.len() as isize) as usize,
            None if step > 0 => 0,
            None => cards.len() - 1,
        };
        self.selected = Some(cards[to]);
        self.reveal(cards[to], cx);
        cx.notify();
    }

    /// Pans to put `pane`'s node in the middle, unless all of it shows.
    fn reveal(&mut self, pane: PaneId, cx: &mut Context<Self>) {
        let (Some(place), Some(camera)) = (self.place(pane), self.camera) else {
            return;
        };
        let (node, shown) = (Rect::agent(place), camera.visible(self.bounds.size));
        let within = node.x >= shown.x
            && node.y >= shown.y
            && node.x + node.w <= shown.x + shown.w
            && node.y + node.h <= shown.y + shown.h;
        if !within {
            let middle = node.middle();
            let camera = Camera {
                x: middle.x - shown.w / 2.,
                y: middle.y - shown.h / 2.,
                ..camera
            };
            self.look(camera, cx);
        }
    }

    /// The plane itself: it tells the view its bounds, draws the grid's dots, and follows the
    /// pointer anywhere in the window while the button is down.
    fn plane(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let color = cx.theme().semantic().border;
        let ((first, step), pressed) = (
            self.camera.unwrap_or_default().grid(),
            self.gesture.is_some(),
        );
        let (laid_out, moves, ups) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        canvas(
            move |bounds, window, cx| {
                let _ = laid_out.update(cx, |this, cx| this.laid_out(bounds, window, cx));
            },
            move |bounds, (), window, _| {
                let dots = |from: f64, length: Pixels| {
                    let count = ((f64::from(length) - from) / step).ceil().max(0.) as usize;
                    // On whole pixels, so every dot is as sharp as the next.
                    (0..count).map(move |at| px((from + at as f64 * step).round() as f32))
                };
                for y in dots(first.y, bounds.size.height) {
                    for x in dots(first.x, bounds.size.width) {
                        let dot = Bounds::new(
                            bounds.origin + point(x - px(DOT / 2.), y - px(DOT / 2.)),
                            size(px(DOT), px(DOT)),
                        );
                        window.paint_quad(fill(dot, color));
                    }
                }
                if !pressed {
                    return;
                }
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let _ = moves.update(cx, |this, cx| match event.pressed_button {
                        Some(MouseButton::Left) => this.drag(event.position, cx),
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

    /// The cards that show, the one dragged or selected on top.
    fn cards(&self, now: DateTime<Utc>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(camera) = self.camera else {
            return Vec::new();
        };
        let shown = camera.visible(self.bounds.size);
        let mut panes: Vec<(&Pane, Place)> = (self.agents())
            .filter_map(|pane| Some((pane, self.place(pane.id)?)))
            .filter(|(_, place)| Rect::agent(*place).overlaps(shown))
            .collect();
        panes.sort_by_key(|(pane, _)| self.selected == Some(pane.id));
        (panes.into_iter())
            .filter_map(|(pane, place)| {
                let card = Card::of(pane, &self.prs, now)?;
                Some(self.card(card, Frame::of(place, camera), cx))
            })
            .collect()
    }

    /// One card, with what pressing it does; tests find it as `card <name>`.
    fn card(&self, card: Card, frame: Frame, cx: &mut Context<Self>) -> AnyElement {
        let (pane, name) = (card.pane, card.name.clone());
        let this = cx.weak_entity();
        let menu = dropdown(&CARD_MENU, move |action, _, cx| {
            let _ = this.update(cx, |this, cx| this.request(pane, action, cx));
        });
        let button = |id: &'static str, icon: IconName| {
            Button::new(id)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::IconXs)
                .icon(icon)
        };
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
                .debug_selector(|| "open card".into())
                .child(button("open-card", IconName::Maximize2).on_click(
                    cx.listener(move |this, _, _, cx| this.request(pane, CardAction::Show, cx)),
                ))
                .into_any_element(),
            buttons()
                .debug_selector(|| "card menu".into())
                .child(
                    DropdownMenu::new("card-menu")
                        .trigger(button("card-menu-trigger", IconName::Ellipsis))
                        .content(menu),
                )
                .into_any_element(),
        ];
        let selected = self.selected == Some(pane);
        div()
            .id(SharedString::from(format!("card-{pane}")))
            .debug_selector(move || format!("card {name}"))
            .absolute()
            .left(frame.at.x)
            .top(frame.at.y)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event, window, cx| {
                    this.press_card(pane, event, window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    // Or the plane takes the keyboard back from the menu.
                    cx.stop_propagation();
                    this.open_menu(pane, event.position, window, cx);
                }),
            )
            .child(
                AgentCard::new(card, frame.scale)
                    .selected(selected)
                    .actions(actions),
            )
            .into_any_element()
    }

    /// Penpot `CanvasToolbar` and `ZoomControls`: `card`, a `border` stroke inside, `radius-md`,
    /// `shadow.sm`, 40px high with `space.1` around its buttons.
    fn bar(&self, cx: &App) -> Div {
        let s = cx.theme().semantic();
        div()
            .absolute()
            .flex()
            .items_center()
            // The stroke takes a pixel of the padding.
            .p(space::S1 - px(1.))
            .rounded(s.radius_md)
            .border_1()
            .border_color(s.border)
            .bg(s.card)
            .shadow(shadow::SM.to_vec())
            .occlude()
    }

    /// The toolbar, at the top left: + Agent.
    fn toolbar(&self, cx: &App) -> impl IntoElement + use<> {
        self.bar(cx).top(space::S4).left(space::S4).child(
            div().debug_selector(|| "canvas new agent".into()).child(
                Button::new("canvas-new-agent")
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Sm)
                    .label("+ Agent")
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(NewAgent), cx)),
            ),
        )
    }

    /// The zoom controls, at the bottom right: −, the level, + and Fit.
    fn zoom_controls(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let camera = self.camera.unwrap_or_default();
        let s = cx.theme().semantic();
        let button = |id: &'static str, icon: IconName| {
            Button::new(id)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::IconSm)
                .icon(icon)
        };
        self.bar(cx)
            .bottom(space::S4)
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
            .child(
                div()
                    .h(space::S4)
                    .flex()
                    .child(Separator::new().orientation(SeparatorOrientation::Vertical)),
            )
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

/// Where each card of `nodes` is.
fn places(nodes: &[CanvasNode]) -> HashMap<PaneId, Place> {
    (nodes.iter())
        .filter_map(|node| {
            let place = Place {
                x: node.x,
                y: node.y,
            };
            Some((node.pane?, place))
        })
        .collect()
}

impl Focusable for CanvasView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for CanvasView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = cx.theme().semantic();
        let empty = self.panes.is_some() && self.agents().next().is_none();
        let failure = match &self.places {
            Places::Failed(why) => Some(why.clone()),
            Places::Reading | Places::Read(_) => None,
        };
        let moving = matches!(
            self.gesture,
            Some(Gesture::Pan { moved: true, .. } | Gesture::Drag { at: Some(_), .. })
        );
        let cards = self.cards(Utc::now(), cx);
        let plane = div()
            .debug_selector(|| "canvas".into())
            .key_context(keymap::CANVAS)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &NextCard, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousCard, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &OpenCard, _, cx| {
                if let Some(pane) = this.selected {
                    this.request(pane, CardAction::Show, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ClearSelection, _, cx| {
                // A drag under way is given up, its card back where it was.
                if this.gesture.take().is_none() {
                    this.selected = None;
                }
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press_plane))
            .on_scroll(cx.listener(|this, event, _, cx| this.scroll(event, cx)))
            .on_pinch(cx.listener(|this, event, _, cx| this.pinch(event, cx)))
            .when(moving, |plane| plane.cursor(CursorStyle::ClosedHand))
            .absolute()
            .inset_0()
            .overflow_hidden()
            .bg(s.background)
            .child(self.plane(cx))
            .children(cards);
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
            .child(self.zoom_controls(cx))
            .children(self.menu.as_ref().map(|(menu, _)| menu.clone()))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use agentdeck_client::ws::{Event, Remote};
    use agentdeck_core::{Agent, PaneKind};
    use brrritscold_core_gpui::Root;
    use gpui::{Modifiers, ScrollDelta, TestAppContext, TouchPhase, VisualTestContext};

    use super::*;
    use crate::api::fake::FakeApi;
    use crate::connection::Connector;
    use crate::connection::fake::FakeConnector;
    use crate::notice;
    use crate::overview::fixtures::id;
    use crate::pane::fixtures::shell_pane;

    const WORKSPACE: u32 = 1;

    struct Harness {
        api: Arc<FakeApi>,
        remote: Remote,
        _connection: Entity<Connection>,
        view: Entity<CanvasView>,
        requests: Rc<RefCell<Vec<(PaneId, CardAction)>>>,
        _requests: Subscription,
    }

    /// An agent called `name` in pane `n`.
    fn agent(n: u32, name: &str) -> Pane {
        Pane {
            kind: PaneKind::Agent,
            agent: Some(Agent::Claude),
            name: Some(name.into()),
            ..shell_pane(n, id(WORKSPACE))
        }
    }

    fn node(pane: u32, x: f64, y: f64) -> CanvasNode {
        CanvasNode {
            pane: Some(id(pane)),
            channel: None,
            x,
            y,
        }
    }

    /// The canvas of workspace 1 showing `panes`, whose nodes are `nodes`, in a 1200×800
    /// window it fills, looked at from its origin at full size.
    fn open(
        panes: Vec<Pane>,
        nodes: Vec<CanvasNode>,
        cx: &mut TestAppContext,
    ) -> (Harness, &mut VisualTestContext) {
        cx.update(|cx| {
            brrritscold_core_gpui::init(cx);
            gui_state::update(cx, |state| {
                state.set_camera(id(WORKSPACE), Some(Camera::default()));
            });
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
        let window = cx.add_window(|window, cx| {
            let canvas =
                cx.new(|cx| CanvasView::new(id(WORKSPACE), api.clone(), &connection, window, cx));
            view = Some(canvas.clone());
            Root::new(canvas, window, cx)
        });
        let cx = VisualTestContext::from_window(*window, cx).into_mut();
        cx.simulate_resize(size(px(1200.), px(800.)));
        let view = view.unwrap();
        let requests = Rc::new(RefCell::new(Vec::new()));
        let seen = requests.clone();
        let _requests = cx.update(|_, cx| {
            cx.subscribe(&view, move |_, request: &CardRequest, _| {
                seen.borrow_mut().push((request.pane, request.action));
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
        fn act(
            &self,
            f: impl FnOnce(&mut CanvasView, &mut Window, &mut Context<CanvasView>),
            cx: &mut VisualTestContext,
        ) {
            cx.update(|window, cx| self.view.update(cx, |canvas, cx| f(canvas, window, cx)));
            settle(cx);
        }

        fn deliver(&self, message: ServerMessage, cx: &mut VisualTestContext) {
            (self.remote.events.try_send(Event::Message(message))).unwrap();
            settle(cx);
        }

        fn read<T>(&self, cx: &mut VisualTestContext, f: impl FnOnce(&CanvasView) -> T) -> T {
            self.view.read_with(cx, |canvas, _| f(canvas))
        }

        fn place(&self, n: u32, cx: &mut VisualTestContext) -> Option<(f64, f64)> {
            self.read(cx, |canvas| canvas.place(id(n)).map(|at| (at.x, at.y)))
        }

        fn selected(&self, cx: &mut VisualTestContext) -> Option<PaneId> {
            self.read(cx, |canvas| canvas.selected)
        }

        fn camera(&self, cx: &mut VisualTestContext) -> Camera {
            self.read(cx, |canvas| canvas.camera).expect("a camera")
        }

        fn requests(&self) -> Vec<(PaneId, CardAction)> {
            self.requests.borrow().clone()
        }

        /// The places saved, in order: the pane, x and y.
        fn placed(&self) -> Vec<(PaneId, f64, f64)> {
            (self.api.placed.lock().unwrap().iter().flatten())
                .map(|node| (node.pane.expect("a card"), node.x, node.y))
                .collect()
        }
    }

    /// Lets what is under way finish and draws, twice, since a draw tells it its bounds.
    fn settle(cx: &mut VisualTestContext) {
        for _ in 0..2 {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
        cx.run_until_parked();
    }

    /// The middle of what is drawn as `selector`.
    fn middle(selector: &'static str, cx: &mut VisualTestContext) -> Point<Pixels> {
        let bounds = cx.debug_bounds(selector);
        bounds.unwrap_or_else(|| panic!("{selector}")).center()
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
            // The node is 600×392 from (100, 60).
            assert!((card.center().x - px(400.)).abs() <= px(1.), "{card:?}");
            assert!((card.center().y - px(256.)).abs() <= px(1.), "{card:?}");
        }

        #[gpui::test]
        fn should_leave_out_one_out_of_view(cx: &mut TestAppContext) {
            let (harness, cx) = open(vec![agent(1, "impl")], vec![node(1, 5000., 0.)], cx);

            assert!(cx.debug_bounds("card impl").is_none());
            harness.act(|canvas, _, cx| canvas.fit(cx), cx);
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
            assert_eq!(pane, id(2));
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

            assert!(cx.debug_bounds("card impl").is_some());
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
            assert_eq!(harness.place(1, cx), Some((150., 80.)));
            assert!(harness.placed().is_empty(), "saved while it moves");
            let to = from + point(px(50.), px(20.));
            cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
            settle(cx);

            assert_eq!(harness.placed(), [(id(1), 150., 80.)]);
            assert_eq!(harness.selected(cx), Some(id(1)));
        }

        #[gpui::test]
        fn should_move_as_far_on_the_canvas_as_the_zoom_says(cx: &mut TestAppContext) {
            let (harness, cx) = open(vec![agent(1, "impl")], vec![node(1, 100., 60.)], cx);
            harness.act(
                |canvas, _, cx| {
                    let half = Camera {
                        zoom: 0.5,
                        ..Camera::default()
                    };
                    canvas.look(half, cx);
                },
                cx,
            );

            drag(middle("card impl", cx), point(px(50.), px(20.)), cx);

            assert_eq!(harness.placed(), [(id(1), 200., 100.)]);
        }

        #[gpui::test]
        fn should_only_select_on_a_press_that_barely_moves(cx: &mut TestAppContext) {
            let (harness, cx) = open(vec![agent(1, "impl")], vec![node(1, 100., 60.)], cx);

            drag(middle("card impl", cx), point(px(2.), px(1.)), cx);

            assert!(harness.placed().is_empty());
            assert_eq!(harness.selected(cx), Some(id(1)));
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
            let (harness, cx) = open(Vec::new(), Vec::new(), cx);

            scroll(point(px(-30.), px(-10.)), Modifiers::none(), cx);
            let camera = harness.camera(cx);
            assert_eq!((camera.x, camera.y), (30., 10.));

            drag(point(px(200.), px(600.)), point(px(20.), px(-40.)), cx);
            let camera = harness.camera(cx);
            assert_eq!((camera.x, camera.y), (10., 50.));
        }

        #[gpui::test]
        fn should_zoom_about_the_pointer_with_ctrl_and_by_pinching(cx: &mut TestAppContext) {
            let (harness, cx) = open(Vec::new(), Vec::new(), cx);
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
            let (harness, cx) = open(vec![agent(1, "impl")], vec![node(1, 0., 0.)], cx);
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
            let (harness, cx) = open(Vec::new(), Vec::new(), cx);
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

            assert_eq!(seen, [1, 2, 1, 2].map(|n| Some(id(n))));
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
                harness.act(|canvas, _, cx| canvas.select(id(1), cx), cx);
                match clear {
                    "click" => {
                        cx.simulate_click(point(px(900.), px(300.)), Modifiers::none());
                    }
                    key => cx.simulate_keystrokes(key),
                }
                settle(cx);
                assert_eq!(harness.selected(cx), None, "{clear}");
            }
        }

        #[gpui::test]
        fn should_drop_a_card_that_went(cx: &mut TestAppContext) {
            let (harness, cx) = two(cx);
            harness.act(|canvas, _, cx| canvas.select(id(1), cx), cx);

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
        fn should_show_its_pane_on_a_double_click_enter_or_its_button(cx: &mut TestAppContext) {
            let (harness, cx) = one(cx);
            let show = (id(1), CardAction::Show);

            let at = middle("card impl", cx);
            cx.simulate_event(MouseDownEvent {
                button: MouseButton::Left,
                position: at,
                click_count: 2,
                ..Default::default()
            });
            settle(cx);
            assert_eq!(harness.requests(), [show]);
            cx.simulate_keystrokes("enter");
            settle(cx);
            assert_eq!(harness.requests(), [show; 2]);
            let button = middle("open card", cx);
            cx.simulate_click(button, Modifiers::none());
            settle(cx);
            assert_eq!(harness.requests(), [show; 3]);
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
            for (label, action) in [
                ("menu Show in Panes", CardAction::Show),
                ("menu Rename agent", CardAction::Rename),
                ("menu Copy pane id", CardAction::CopyId),
                ("menu Close pane", CardAction::Close),
            ] {
                let (harness, cx) = one(cx);
                right_click(cx);
                assert_eq!(harness.selected(cx), Some(id(1)));

                let item = middle(label, cx);
                cx.simulate_click(item, Modifiers::none());
                settle(cx);

                assert_eq!(harness.requests(), [(id(1), action)]);
                assert!(cx.debug_bounds("context menu").is_none(), "{label}");
            }
        }

        #[gpui::test]
        fn should_pick_from_its_menu_with_the_keyboard(cx: &mut TestAppContext) {
            let (harness, cx) = one(cx);
            right_click(cx);

            cx.simulate_keystrokes("down down enter");
            settle(cx);

            assert_eq!(harness.requests(), [(id(1), CardAction::Rename)]);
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
}
