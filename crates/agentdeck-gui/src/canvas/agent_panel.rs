//! The detail panel on an agent (spec §15), Penpot "Canvas — selection": its state, name and
//! CLI, the folder and branch it works in, the channels it is in, which it can leave or join,
//! and the box that sends to it.

use std::sync::Arc;

use agentdeck_client::types::{Channel, Pane};
use agentdeck_core::{ChannelId, ChannelRole};
use brrritscold_core_gpui::{Button, ButtonSize, ButtonVariant, IconName};
use brrritscold_core_gpui_tokens::primitive::space;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div,
};
use gpui_base::input::Escape;

use super::card;
use super::message_box::MessageBox;
use super::panel::{self, ChannelChip, PanelEvent};
use super::view::toast_failure;
use crate::api::Api;
use crate::new_agent::{agent_name, home_folder};
use crate::orchestrator_badge::OrchestratorBadge;
use crate::state_dot;

/// The panel on one agent.
pub struct AgentPanel {
    api: Arc<dyn Api>,
    pane: Pane,
    /// Every channel of the Workspace, by name.
    channels: Vec<Channel>,
    message: Entity<MessageBox>,
}

impl EventEmitter<PanelEvent> for AgentPanel {}

/// What the panel calls `folder`: its own name, or `~` for the user's home.
fn folder_name(folder: &str, home: &str) -> SharedString {
    if folder == home {
        return "~".into();
    }
    let name = folder.rsplit('/').find(|part| !part.is_empty());
    name.unwrap_or(folder).to_owned().into()
}

impl AgentPanel {
    /// The panel on `pane`'s agent, in a Workspace with `channels`, over the box to send to it.
    pub fn new(
        pane: Pane,
        channels: Vec<Channel>,
        message: Entity<MessageBox>,
        api: Arc<dyn Api>,
    ) -> Self {
        AgentPanel {
            api,
            pane,
            channels,
            message,
        }
    }

    /// Takes the pane and the Workspace's channels as last heard of.
    pub fn set(&mut self, pane: &Pane, channels: &[Channel], cx: &mut Context<Self>) {
        if self.pane != *pane || self.channels != channels {
            self.pane = pane.clone();
            self.channels = channels.to_vec();
            cx.notify();
        }
    }

    /// What its agent is called.
    fn name(&self) -> SharedString {
        let agent = card::agent(&self.pane);
        agent.map_or_else(SharedString::default, |agent| card::name(&self.pane, agent))
    }

    fn leave(&mut self, id: ChannelId, channel: &str, window: &mut Window, cx: &mut Context<Self>) {
        let title = format!("Couldn't take {} out of #{channel}", self.name());
        let leaving = self.api.leave_channel(id, self.pane.id, cx);
        toast_failure(leaving, title, window, cx);
    }

    fn join(&mut self, id: ChannelId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channel) = self.channels.iter().find(|channel| channel.id == id) else {
            return;
        };
        let title = format!("Couldn't add {} to #{}", self.name(), channel.name);
        let joining = (self.api).join_channel(id, self.pane.id, ChannelRole::Member, cx);
        toast_failure(joining, title, window, cx);
    }

    /// Penpot `Channels`: each channel it is in, and `+` with the others.
    fn channels(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        let mut others = Vec::new();
        for channel in &self.channels {
            let member = (channel.members.iter()).find(|member| member.pane == self.pane.id);
            let (id, name) = (channel.id, SharedString::from(channel.name.clone()));
            let Some(member) = member else {
                others.push((SharedString::from(format!("#{name}")), id));
                continue;
            };
            let chip = ChannelChip {
                name: name.clone(),
                role: member.role,
            };
            rows.push(
                panel::row()
                    .child(chip)
                    .child(panel::note_text(panel::members(channel.members.len()), cx).flex_none())
                    .child(div().flex_1())
                    .child(panel::row_button(
                        format!("leave-{id}"),
                        "Leave",
                        format!("leave {name}"),
                        cx.listener(move |this, _, window, cx| this.leave(id, &name, window, cx)),
                    )),
            );
        }
        let this = cx.weak_entity();
        let add = panel::add_menu("join a channel", others, move |id, window, cx| {
            let _ = this.update(cx, |this, cx| this.join(id, window, cx));
        });
        let list = div()
            .id("agent-channels")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(space::S1)
            .map(|list| match rows.is_empty() {
                true => list.child(panel::nothing("Not in any channel yet.", cx)),
                false => list.children(rows),
            });
        vec![
            panel::section("Channels", Some(add), cx).into_any_element(),
            list.into_any_element(),
        ]
    }
}

impl Render for AgentPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane = &self.pane;
        let id = pane.id;
        let cli = panel::note_text(card::agent(pane).map_or("", agent_name), cx)
            .debug_selector(|| "panel cli".into())
            .flex_none();
        // Both don't fit beside a name: an orchestrator's badge has the CLI's place, which goes
        // before the folder.
        let (after, cli) = match pane.orchestrator {
            true => (
                div()
                    .debug_selector(|| "panel badge".into())
                    .child(OrchestratorBadge::new()),
                Some(cli),
            ),
            false => (cli, None),
        };
        let focus = div()
            .debug_selector(|| "focus agent".into())
            .flex_none()
            .child(
                Button::new("focus-agent")
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::IconSm)
                    .icon(IconName::Maximize2)
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(PanelEvent::Focus(id)))),
            );
        let header = panel::header(
            state_dot::mark(state_dot::of(pane.state, pane.exit_code)),
            self.name(),
            after,
            focus,
            cx.listener(|_, _, _, cx| cx.emit(PanelEvent::Close)),
        );
        // Penpot `Where`.
        let place = div()
            .debug_selector(|| "agent place".into())
            .flex_none()
            .px(space::S2)
            .flex()
            .items_center()
            .gap(space::S1_5)
            .children(cli)
            .child(panel::place(
                IconName::Folder,
                folder_name(&pane.folder, &home_folder()),
                cx,
            ))
            .children(
                (pane.branch.clone()).map(|branch| panel::place(IconName::GitBranch, branch, cx)),
            );
        panel::frame(cx)
            .on_action(cx.listener(|_, _: &Escape, _, cx| cx.emit(PanelEvent::Leave)))
            .child(header)
            .child(place)
            .child(panel::rule())
            .children(self.channels(cx))
            .child(panel::rule())
            .child(self.message.clone())
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::super::view::tests::{
        Harness, LISTENER, MEMBER, agent, channel, click, node, open_with, settle,
    };
    use super::*;
    use crate::notice;
    use crate::overview::fixtures::id;

    /// `impl`, in `review` as a listener but not in `plan`, and `fix`, with `impl` selected.
    fn open(cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
        let implementer = Pane {
            folder: "/home/me/code/ts-packages".into(),
            branch: Some("feat/tabs".into()),
            ..agent(1, "impl")
        };
        let channels = vec![
            channel(4, "plan", &[(2, MEMBER)]),
            channel(5, "review", &[(1, LISTENER), (2, MEMBER)]),
        ];
        let nodes = vec![node(1, 0., 0.), node(2, 0., 400.)];
        let (harness, cx) = open_with(vec![implementer, agent(2, "fix")], channels, nodes, cx);
        click("card impl", cx);
        (harness, cx)
    }

    #[gpui::test]
    fn should_show_where_its_agent_works_and_its_channels(cx: &mut TestAppContext) {
        let (_harness, cx) = open(cx);

        assert!(cx.debug_bounds("place ts-packages").is_some());
        assert!(cx.debug_bounds("place feat/tabs").is_some());
        assert!(cx.debug_bounds("chip review").is_some());
        assert!(cx.debug_bounds("chip plan").is_none());
        assert!(cx.debug_bounds("Typed in when impl is idle").is_some());
    }

    #[gpui::test]
    fn should_badge_an_orchestrator_after_its_whole_name(cx: &mut TestAppContext) {
        let plain = agent(1, "lead");
        let lead = Pane {
            orchestrator: true,
            ..plain.clone()
        };
        let (harness, cx) = open_with(vec![plain], vec![], vec![node(1, 0., 0.)], cx);
        click("card lead", cx);
        let bounds = |selector: &'static str, cx: &mut VisualTestContext| {
            cx.debug_bounds(selector).expect(selector)
        };
        let whole = bounds("panel title", cx).size.width;
        assert!(cx.debug_bounds("panel badge").is_none());

        harness.act(
            |canvas, window, cx| canvas.set_panes(vec![lead], window, cx),
            cx,
        );

        let name = bounds("panel title", cx);
        assert_eq!(name.size.width, whole);
        let badge = bounds("panel badge", cx);
        assert!(name.right() <= badge.left());
        assert!(badge.right() < bounds("focus agent", cx).left());
        // Its CLI makes way for the badge.
        let cli = bounds("panel cli", cx);
        assert!(bounds("agent place", cx).contains(&cli.origin));
    }

    #[gpui::test]
    fn should_leave_a_channel(cx: &mut TestAppContext) {
        let (harness, cx) = open(cx);

        click("leave review", cx);
        harness.read_channels(cx);

        let left = harness.api.left_channels.lock().unwrap().clone();
        assert_eq!(left, [(id(5), id(1))]);
        assert!(cx.debug_bounds("chip review").is_none());
    }

    #[gpui::test]
    fn should_join_another_as_a_member(cx: &mut TestAppContext) {
        let (harness, cx) = open(cx);

        click("join a channel", cx);
        cx.simulate_keystrokes("down enter");
        settle(cx);
        harness.read_channels(cx);

        let joined = harness.api.joined_channels.lock().unwrap().clone();
        assert_eq!(joined, [(id(4), id(1), MEMBER)]);
        assert!(cx.debug_bounds("chip plan").is_some());
    }

    #[gpui::test]
    fn should_toast_a_leave_that_fails(cx: &mut TestAppContext) {
        let (harness, cx) = open(cx);
        harness.api.fail_next("no daemon");

        click("leave review", cx);

        let shown = cx.update(|_, cx| notice::shown(cx));
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].title, "Couldn't take impl out of #review");
    }

    #[gpui::test]
    fn should_ask_to_focus_its_agent(cx: &mut TestAppContext) {
        use super::super::view::CanvasRequest;
        let (harness, cx) = open(cx);

        click("focus agent", cx);

        assert_eq!(harness.requests(), [CanvasRequest::Focus(vec![id(1)])]);
    }

    mod message {
        use super::*;

        fn sent(harness: &Harness) -> Vec<(agentdeck_core::PaneId, String)> {
            harness.api.sent.lock().unwrap().clone()
        }

        #[gpui::test]
        fn should_send_on_enter_and_break_the_line_on_shift_enter(cx: &mut TestAppContext) {
            let (harness, cx) = open(cx);

            click("message box", cx);
            cx.simulate_input("run the tests");
            cx.simulate_keystrokes("shift-enter");
            settle(cx);
            assert!(sent(&harness).is_empty());
            cx.simulate_input("then push");
            cx.simulate_keystrokes("enter");
            settle(cx);
            assert_eq!(sent(&harness), [(id(1), "run the tests\nthen push".into())]);

            // It is empty again, so there is nothing to send.
            cx.simulate_keystrokes("enter");
            click("send message", cx);
            assert_eq!(sent(&harness).len(), 1);
        }

        #[gpui::test]
        fn should_keep_what_was_refused(cx: &mut TestAppContext) {
            let (harness, cx) = open(cx);
            harness
                .api
                .refuse_next("exited", "the pane's process has exited");

            click("message box", cx);
            cx.simulate_input("hello");
            click("send message", cx);
            let shown = cx.update(|_, cx| notice::shown(cx));
            assert_eq!(shown[0].title, "Couldn't send to impl");
            assert!(sent(&harness).is_empty());

            click("send message", cx);
            assert_eq!(sent(&harness), [(id(1), "hello".into())]);
        }

        #[gpui::test]
        fn should_keep_what_is_typed_while_another_is_selected(cx: &mut TestAppContext) {
            let (harness, cx) = open(cx);

            click("message box", cx);
            cx.simulate_input("for impl");
            click("card fix", cx);
            click("message box", cx);
            cx.simulate_input("for fix");
            click("card impl", cx);
            click("send message", cx);

            assert_eq!(sent(&harness), [(id(1), "for impl".into())]);
        }
    }

    #[test]
    fn should_call_a_folder_by_its_last_part() {
        let name = |folder| folder_name(folder, "/home/me");

        assert_eq!(name("/home/me/code/agentdeck"), "agentdeck");
        assert_eq!(name("/srv/"), "srv");
        assert_eq!(name("/home/me"), "~");
        assert_eq!(name("/"), "/");
    }
}
