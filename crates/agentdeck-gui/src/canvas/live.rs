//! The live terminals on a canvas (spec §15): one per agent on screen from 80% zoom, attached
//! beside whatever else shows its pane. One that leaves the view stays attached a while, so a
//! pan back is free.

use std::collections::HashMap;
use std::time::Duration;

use agentdeck_client::types::Pane;
use agentdeck_client::ws;
use agentdeck_core::{AgentState, PaneId};
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, Subscription, Task, Window,
};

use super::view::CanvasView;
use crate::connection::Connection;
use crate::terminal::TerminalView;

/// How long one stays attached once it is out of view.
pub const DETACH_AFTER: Duration = Duration::from_secs(5);

/// One agent's.
struct Terminal {
    view: Entity<TerminalView>,
    /// Whether what its pane runs had exited, as last heard.
    exited: bool,
    /// Its pane runs something new since, which only a new attachment shows.
    stale: bool,
    /// Detaches it, once it is out of view.
    leaving: Option<Task<()>>,
    _keyboard: Subscription,
}

/// A canvas's live terminals, by pane.
pub struct Live {
    connection: Entity<Connection>,
    sender: ws::Sender,
    terminals: HashMap<PaneId, Terminal>,
}

impl Live {
    /// None yet; they attach over `connection`'s socket, through `sender`.
    pub fn new(connection: Entity<Connection>, sender: ws::Sender) -> Self {
        Live {
            connection,
            sender,
            terminals: HashMap::new(),
        }
    }

    /// `pane`'s, if it is attached.
    pub fn terminal(&self, pane: PaneId) -> Option<&Entity<TerminalView>> {
        self.terminals.get(&pane).map(|terminal| &terminal.view)
    }

    /// The pane of the one with the keyboard.
    pub fn keyboard(&self, window: &Window, cx: &App) -> Option<PaneId> {
        (self.terminals.iter())
            .find(|(_, terminal)| terminal.view.focus_handle(cx).is_focused(window))
            .map(|(pane, _)| *pane)
    }

    /// Where `pane`'s takes the keyboard.
    pub fn focus_handle(&self, pane: PaneId, cx: &App) -> Option<FocusHandle> {
        self.terminal(pane).map(|view| view.focus_handle(cx))
    }

    /// Takes `pane` as last heard of.
    pub fn follow(&mut self, pane: &Pane, cx: &mut App) {
        let Some(terminal) = self.terminals.get_mut(&pane.id) else {
            return;
        };
        let exited = pane.state == AgentState::Exited;
        terminal.stale |= terminal.exited && !exited;
        terminal.exited = exited;
        let folder = pane.folder.clone().into();
        (terminal.view).update(cx, |view, _| view.set_folder(folder));
    }

    /// Detaches `pane`'s.
    pub fn detach(&mut self, pane: PaneId) {
        self.terminals.remove(&pane);
    }

    /// Has the agents of `shown` attached, their text `zoom` times its normal size, and lets
    /// each other go once it has been out of view for [`DETACH_AFTER`].
    pub fn show(
        &mut self,
        shown: &[Pane],
        zoom: f32,
        window: &mut Window,
        cx: &mut Context<CanvasView>,
    ) {
        self.terminals.retain(|_, terminal| !terminal.stale);
        for (id, terminal) in &mut self.terminals {
            let id = *id;
            if shown.iter().any(|pane| pane.id == id) {
                terminal.leaving = None;
            } else if terminal.leaving.is_none() {
                terminal.leaving = Some(cx.spawn(async move |canvas, cx| {
                    cx.background_executor().timer(DETACH_AFTER).await;
                    let _ = canvas.update(cx, |canvas, _| canvas.live_mut().detach(id));
                }));
            }
        }
        for pane in shown {
            if !self.terminals.contains_key(&pane.id) {
                let terminal = self.attach(pane, window, cx);
                self.terminals.insert(pane.id, terminal);
            }
            let view = &self.terminals[&pane.id].view;
            view.update(cx, |view, cx| view.set_zoom(zoom, cx));
        }
    }

    fn attach(&self, pane: &Pane, window: &mut Window, cx: &mut Context<CanvasView>) -> Terminal {
        let (connection, sender) = (&self.connection, self.sender.clone());
        let (id, folder) = (pane.id, pane.folder.clone().into());
        let view = cx.new(|cx| TerminalView::new(id, folder, connection, sender, window, cx));
        // Its pane counts as seen from then on. This runs at the end of a draw, when a notify is
        // dropped.
        let keyboard = cx.on_focus_in(&view.focus_handle(cx), window, |_, window, cx| {
            cx.defer_in(window, |_, _, cx| cx.notify());
        });
        Terminal {
            view,
            exited: pane.state == AgentState::Exited,
            stale: false,
            leaving: None,
            _keyboard: keyboard,
        }
    }
}
