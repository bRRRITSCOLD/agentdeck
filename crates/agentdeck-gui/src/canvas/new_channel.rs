//! The New channel form (spec §15), Penpot "Connect interaction" → `New channel`: a name and,
//! when it was opened by dragging from an agent, what that agent joins as.
//!
//! Create channel, and Enter in the field, make it. A name no channel can have, or the daemon's
//! `invalid_name` or `name_taken`, shows under the field; any other failure toasts. The canvas
//! holds it and says where it shows; Escape, Cancel and a press outside close it.

use std::sync::Arc;

use agentdeck_client::types::Channel;
use agentdeck_core::channel::check_channel_name;
use agentdeck_core::{ChannelRole, PaneId, WorkspaceId};
use brrritscold_core_gpui::{
    Button, ButtonSize, ButtonVariant, Field, FieldDescription, FieldError, FieldLabel, Input,
    InputState, PopoverContent, PopoverDescription, PopoverHeader, PopoverTitle, ToggleGroup,
    ToggleGroupItem, ToggleGroupSpacing, ToggleVariant,
};
use brrritscold_core_gpui_tokens::primitive::space;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, div,
};
use gpui_base::actions::Cancel;
use gpui_base::input::{Enter, InputEvent};

use crate::api::Api;
use crate::keymap;
use crate::rename::{refused_name, sentence};
use crate::workspace::failed;

/// The form is done with: the channel it made, or none.
#[derive(Debug, Clone, PartialEq)]
pub struct Closed(pub Option<Channel>);

/// The agent that joins the channel first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct First {
    /// Its pane.
    pub pane: PaneId,
    /// What it is called.
    pub name: SharedString,
    /// What it joins as.
    pub role: ChannelRole,
}

/// The form, open.
pub struct NewChannelForm {
    workspace: WorkspaceId,
    api: Arc<dyn Api>,
    name: Entity<InputState>,
    first: Option<First>,
    /// Why the name typed can't be its name; typing clears it.
    problem: Option<SharedString>,
    /// Whether the channel is being made; another waits for it.
    making: bool,
    _name: Subscription,
}

impl EventEmitter<Closed> for NewChannelForm {}

impl NewChannelForm {
    /// A form that makes a channel in `workspace`, `first` its first member, if any; its field
    /// has the keyboard.
    pub fn new(
        workspace: WorkspaceId,
        first: Option<First>,
        api: Arc<dyn Api>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx));
        name.update(cx, |name, cx| name.focus(window, cx));
        let _name = cx.subscribe_in(&name, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => this.make(window, cx),
            InputEvent::Change => {
                this.problem = None;
                cx.notify();
            }
            InputEvent::Focus | InputEvent::Blur => {}
        });
        NewChannelForm {
            workspace,
            api,
            name,
            first,
            problem: None,
            making: false,
            _name,
        }
    }

    /// The name typed; `None` while it is blank.
    pub fn name(&self, cx: &App) -> Option<SharedString> {
        let typed = self.name.read(cx).value();
        let typed = typed.trim();
        (!typed.is_empty()).then(|| typed.to_owned().into())
    }

    /// The agent that joins it first, if one does.
    pub fn first(&self) -> Option<&First> {
        self.first.as_ref()
    }

    /// Why the name typed won't do.
    #[cfg(test)]
    pub fn problem(&self) -> Option<SharedString> {
        self.problem.clone()
    }

    fn join_as(&mut self, role: ChannelRole, cx: &mut Context<Self>) {
        if let Some(first) = &mut self.first {
            first.role = role;
        }
        cx.notify();
    }

    /// Makes the channel: what Create channel and Enter do.
    fn make(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.name(cx).filter(|_| !self.making) else {
            return;
        };
        if let Err(why) = check_channel_name(&name) {
            self.problem = Some(sentence(&why.to_string()).into());
            cx.notify();
            return;
        }
        self.making = true;
        cx.notify();
        let first = (self.first.as_ref()).map(|first| (first.pane, first.role));
        let making = (self.api).new_channel(self.workspace, name.to_string(), first, cx);
        cx.spawn_in(window, async move |this, cx| {
            let made = making.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.making = false;
                match made {
                    Ok(channel) => cx.emit(Closed(Some(channel))),
                    Err(err) => match refused_name(&err) {
                        Some(why) => this.problem = Some(why),
                        None => failed(format!("Couldn't make #{name}"), &err, window, cx),
                    },
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Penpot `Role`: what the agent it was dragged from joins as.
    fn role(&self, first: &First, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let item = |id: &'static str, label: &'static str, role: ChannelRole| {
            ToggleGroupItem::new(id)
                .label(label)
                .pressed(first.role == role)
                // One of the two is always on, so a press on the one that is changes nothing.
                .on_change(cx.processor(move |this, _, _, cx| this.join_as(role, cx)))
        };
        let items = [
            item("join-as-member", "Member", ChannelRole::Member),
            item("join-as-listener", "Listener", ChannelRole::Listener),
        ];
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(space::S2)
            .child(FieldLabel::new().child(format!("{} joins as", first.name)))
            .child(
                ToggleGroup::new("join-as")
                    .variant(ToggleVariant::Outline)
                    .spacing(ToggleGroupSpacing::Zero)
                    .items(items),
            )
    }
}

impl Render for NewChannelForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let problem = self.problem.clone();
        let name = self.name(cx);
        let can_make = name.is_some() && !self.making;
        let hint = match name {
            Some(name) => format!("Agents post with agentdeck send {name}"),
            None => "Agents post with agentdeck send <name>".to_owned(),
        };
        let mut header = PopoverHeader::new().title(PopoverTitle::new("New channel"));
        if let Some(first) = &self.first {
            let joins = format!("{} joins it first.", first.name);
            header = header.description(PopoverDescription::new(joins));
        }
        let role = (self.first.clone()).map(|first| self.role(&first, cx));
        div()
            .debug_selector(|| "new channel".into())
            .key_context(keymap::NEW_CHANNEL)
            .occlude()
            .on_action(cx.listener(|_, _: &Cancel, _, cx| cx.emit(Closed(None))))
            // The field hands Enter on once it has told of it, for a dialog to take. Untaken, it
            // comes back to the field as a second one, then as text.
            .on_action(|_: &Enter, _, _| {})
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                // One on its way stays, so what comes of it shows.
                if !this.making {
                    cx.emit(Closed(None));
                }
            }))
            .child(
                PopoverContent::new()
                    .header(header)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::S3)
                            .child(
                                Field::new()
                                    .child(FieldLabel::new().child("Name"))
                                    .child(
                                        div().debug_selector(|| "new channel name".into()).child(
                                            Input::new(&self.name).aria_invalid(problem.is_some()),
                                        ),
                                    )
                                    .child(FieldDescription::new(hint)),
                            )
                            .when_some(problem, |field, why| field.child(FieldError::new(why))),
                    )
                    .children(role)
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(space::S2)
                            .child(
                                Button::new("new-channel-cancel")
                                    .variant(ButtonVariant::Outline)
                                    .size(ButtonSize::Sm)
                                    .label("Cancel")
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Closed(None)))),
                            )
                            .child(
                                div().debug_selector(|| "create channel".into()).child(
                                    Button::new("new-channel-create")
                                        .size(ButtonSize::Sm)
                                        .label("Create channel")
                                        .disabled(!can_make)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.make(window, cx);
                                        })),
                                ),
                            ),
                    ),
            )
    }
}
