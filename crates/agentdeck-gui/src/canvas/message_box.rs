//! The box at the foot of the detail panel (spec §15): "Send to impl-tabs", which types into an
//! agent once it is idle, or "Post to #impl", which posts as the user.
//!
//! Enter, or its button, sends what is typed; Shift-Enter starts a new line. A refusal toasts
//! and leaves the text. The canvas keeps a node's box while the node is there, so text not sent
//! yet waits while something else is selected.

use std::sync::Arc;

use brrritscold_core_gpui::{ActiveTheme as _, Button, ButtonSize, Textarea, TextareaState};
use brrritscold_core_gpui_tokens::primitive::{font_size, space};
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, div,
};
use gpui_base::input::{Enter, InputEvent};

use super::panel::section;
use super::places::Node;
use crate::api::Api;
use crate::workspace::failed;

/// How many lines it grows to before it scrolls.
const LINES: usize = 8;

/// The box that writes to one agent or channel.
pub struct MessageBox {
    to: Node,
    /// What `to` is called, a channel with its `#`.
    name: SharedString,
    /// Whether the channel is paused, which posting ends.
    paused: bool,
    api: Arc<dyn Api>,
    text: Entity<TextareaState>,
    /// Whether what is typed is on its way; sending again waits for it.
    sending: bool,
    _text: Subscription,
}

impl MessageBox {
    /// An empty box that writes to `to`, called `name`.
    pub fn new(
        to: Node,
        name: SharedString,
        api: Arc<dyn Api>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, LINES)
                .submit_on_enter(true)
        });
        let _text = cx.subscribe_in(&text, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { shift: false, .. } => this.send(window, cx),
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } | InputEvent::Focus | InputEvent::Blur => {}
        });
        let mut message = MessageBox {
            to,
            name: SharedString::default(),
            paused: false,
            api,
            text,
            sending: false,
            _text,
        };
        message.set(name, false, window, cx);
        message
    }

    /// Takes what it writes to as last read: its name and whether it is paused.
    pub fn set(
        &mut self,
        name: SharedString,
        paused: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.name != name {
            let placeholder = match self.to {
                Node::Agent(_) => format!("Message {name}…"),
                Node::Channel(_) => "Write a post…".to_owned(),
            };
            (self.text).update(cx, |text, cx| text.set_placeholder(placeholder, window, cx));
            self.name = name;
            cx.notify();
        }
        if self.paused != paused {
            self.paused = paused;
            cx.notify();
        }
    }

    /// Gives it the keyboard.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.text.update(cx, |text, cx| text.focus(window, cx));
    }

    /// What is typed, unless that is blank.
    fn typed(&self, cx: &App) -> Option<String> {
        let text = self.text.read(cx).value();
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    }

    /// Sends what is typed: what its button and Enter do.
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.typed(cx).filter(|_| !self.sending) else {
            return;
        };
        self.sending = true;
        cx.notify();
        let typed = self.text.read(cx).value();
        let (sending, title) = match self.to {
            Node::Agent(pane) => (
                self.api.send_to_agent(pane, text, cx),
                format!("Couldn't send to {}", self.name),
            ),
            Node::Channel(channel) => (
                self.api.post(channel, text, cx),
                format!("Couldn't post to {}", self.name),
            ),
        };
        cx.spawn_in(window, async move |this, cx| {
            let sent = sending.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.sending = false;
                match sent {
                    Ok(()) => this.text.update(cx, |text, cx| {
                        // Unless it was typed in since.
                        if text.value() == typed {
                            text.set_value("", window, cx);
                        }
                    }),
                    Err(err) => failed(title, &err, window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// When what is sent gets there.
    fn hint(&self) -> SharedString {
        match (self.to, self.paused) {
            (Node::Agent(_), _) => format!("Typed in when {} is idle", self.name).into(),
            (Node::Channel(_), false) => "Each agent gets it once it is idle".into(),
            (Node::Channel(_), true) => format!("Posting resumes {}", self.name).into(),
        }
    }
}

impl Focusable for MessageBox {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.text.focus_handle(cx)
    }
}

impl Render for MessageBox {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, send) = match self.to {
            Node::Agent(_) => (format!("Send to {}", self.name), "Send"),
            Node::Channel(_) => (format!("Post to {}", self.name), "Post"),
        };
        let can_send = !self.sending && self.typed(cx).is_some();
        let hint = self.hint();
        // Penpot `Send`: its title, the box and `SendRow`.
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(space::S1)
            // The box hands Enter on once it has told of it; untaken, it comes back as text.
            .on_action(|_: &Enter, _, _| {})
            .child(section(title, None, cx))
            .child(
                div()
                    .debug_selector(|| "message box".into())
                    .child(Textarea::new(&self.text)),
            )
            .child(
                div()
                    .pl(space::S2)
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .child(
                        div()
                            .debug_selector({
                                let hint = hint.clone();
                                move || hint.to_string()
                            })
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(font_size::XS)
                            .text_color(cx.theme().semantic().muted_foreground)
                            .child(hint),
                    )
                    .child(
                        div()
                            .debug_selector(|| "send message".into())
                            .flex_none()
                            .child(
                                Button::new("send-message")
                                    .size(ButtonSize::Sm)
                                    .label(send)
                                    .disabled(!can_send)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.send(window, cx)),
                                    ),
                            ),
                    ),
            )
    }
}
