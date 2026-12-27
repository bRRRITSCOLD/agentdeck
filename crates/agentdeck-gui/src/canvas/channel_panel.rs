//! The detail panel on a channel (spec §15), Penpot "Canvas — channel", "Canvas — channel
//! paused" and "Canvas — channel paused by you": its members, its posts and the box that posts
//! to it as the user, with Resume while it is paused.
//!
//! It reads the newest posts when it opens and again on each `changed` of its channel, and the
//! ones before once the list is scrolled to its top. The list opens at its end, and stays there
//! as posts come unless it was scrolled away.

use std::sync::Arc;

use agentdeck_client::types::Channel;
use agentdeck_core::{ChannelId, ChannelRole, PaneId};
use brrritscold_core_gpui::{
    ActiveTheme as _, Button, ButtonSize, ButtonVariant, DropdownMenu, DropdownMenuAlign, Icon,
    IconName, StateDotState,
};
use brrritscold_core_gpui_tokens::primitive::{font_size, space};
use chrono::Local;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, CursorStyle, Div, Entity, EventEmitter, FollowMode,
    InteractiveElement as _, IntoElement, ListAlignment, ListState, ParentElement as _, Pixels,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, div, list,
    px, relative,
};
use gpui_base::input::Escape;

use super::menu::dropdown;
use super::message_box::MessageBox;
use super::panel::{self, Listed, PanelEvent};
use super::places::Node;
use super::posts::{self, Posts, Took};
use super::view::{hub_menu, toast_failure};
use crate::api::Api;
use crate::overview::agent_posts_in_a_row;
use crate::rereads::Rereads;
use crate::scrollbar;
use crate::state_dot;

/// How much of the panel's height its members take before they scroll.
const MEMBERS_SHARE: f32 = 0.35;

/// How far past what shows the list of posts lays them out.
const OVERDRAW: Pixels = px(200.);

/// The panel on one channel.
pub struct ChannelPanel {
    api: Arc<dyn Api>,
    channel: Channel,
    /// Every pane of the Workspace that has an agent or had one, in tab and layout order.
    listed: Vec<Listed>,
    /// Whether the daemon can pause a channel when asked.
    can_pause: bool,
    posts: Posts,
    /// Whether the posts were read yet, or why they couldn't be.
    read: Result<bool, SharedString>,
    list: ListState,
    rereads: Rereads,
    reading: Option<Task<()>>,
    /// The read of the posts before the oldest one.
    older: Option<Task<()>>,
    message: Entity<MessageBox>,
}

impl EventEmitter<PanelEvent> for ChannelPanel {}

/// How many posts a paused channel holds.
fn held_note(held: u32) -> String {
    match held {
        0 => "No posts held".to_owned(),
        1 => "1 post held".to_owned(),
        held => format!("{held} posts held"),
    }
}

impl ChannelPanel {
    /// The panel on `channel`, in a Workspace whose panes are `listed`, over the box to post
    /// to it, under a daemon that `can_pause` it or not. It starts reading its posts.
    pub fn new(
        channel: Channel,
        listed: Vec<Listed>,
        can_pause: bool,
        message: Entity<MessageBox>,
        api: Arc<dyn Api>,
        cx: &mut Context<Self>,
    ) -> Self {
        // All of them, or a scroll stops at the first post laid out so far.
        let list = ListState::new(0, ListAlignment::Top, OVERDRAW).measure_all();
        list.set_follow_mode(FollowMode::Tail);
        let mut panel = ChannelPanel {
            api,
            channel,
            listed,
            can_pause,
            posts: Posts::default(),
            read: Ok(false),
            list,
            rereads: Rereads::default(),
            reading: None,
            older: None,
            message,
        };
        panel.reread(cx);
        panel
    }

    /// Takes the channel and the Workspace's panes as last heard of.
    pub fn set(&mut self, channel: &Channel, listed: Vec<Listed>, cx: &mut Context<Self>) {
        if self.channel != *channel || self.listed != listed {
            self.channel = channel.clone();
            self.listed = listed;
            cx.notify();
        }
    }

    /// Reads the newest posts, or once more after the read in flight.
    pub fn reread(&mut self, cx: &mut Context<Self>) {
        if !self.rereads.ask() {
            return;
        }
        let reading = self.api.posts(self.channel.id, None, cx);
        self.reading = Some(cx.spawn(async move |this, cx| {
            let read = reading.await;
            let _ = this.update(cx, |this, cx| {
                match read {
                    Ok(page) => {
                        this.read = Ok(true);
                        // One in flight starts over; one that failed gets another try.
                        this.older = None;
                        let before = this.posts.read().len();
                        match this.posts.take_newest(page) {
                            Took::Added(added) => this.list.splice(before..before, added),
                            Took::Replaced => {
                                this.list.reset(this.posts.read().len());
                                this.list.set_follow_mode(FollowMode::Tail);
                            }
                        }
                    }
                    Err(err) => this.read = Err(format!("Couldn't read the posts: {err:#}").into()),
                }
                cx.notify();
                if this.rereads.landed() {
                    this.reread(cx);
                }
            });
        }));
    }

    /// Reads the posts before the oldest one once the list is scrolled to its top.
    fn read_older(&mut self, cx: &mut Context<Self>) {
        let at_top = !self.list.is_following_tail() && self.list.logical_scroll_top().item_ix == 0;
        let Some(before) = self
            .posts
            .before()
            .filter(|_| at_top && self.older.is_none())
        else {
            return;
        };
        let reading = self.api.posts(self.channel.id, Some(before), cx);
        self.older = Some(cx.spawn(async move |this, cx| {
            let read = reading.await;
            let _ = this.update(cx, |this, cx| {
                match read {
                    Ok(page) => {
                        let added = this.posts.take_older(page);
                        this.list.splice(0..0, added);
                        this.older = None;
                    }
                    // `older` stays, or every frame would ask again.
                    Err(err) => tracing::warn!("reading a channel's older posts: {err:#}"),
                }
                cx.notify();
            });
        }));
    }

    fn resume(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = format!("Couldn't resume #{}", self.channel.name);
        let resuming = self.api.resume_channel(self.channel.id, cx);
        toast_failure(resuming, title, window, cx);
    }

    fn join(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let agent = (self.listed.iter().find(|listed| listed.pane == pane))
            .and_then(|listed| listed.agent.clone())
            .unwrap_or_default();
        let title = format!("Couldn't add {agent} to #{}", self.channel.name);
        let joining = (self.api).join_channel(self.channel.id, pane, ChannelRole::Member, cx);
        toast_failure(joining, title, window, cx);
    }

    fn remove(&mut self, pane: PaneId, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let title = format!("Couldn't take {name} out of #{}", self.channel.name);
        let leaving = self.api.leave_channel(self.channel.id, pane, cx);
        toast_failure(leaving, title, window, cx);
    }

    fn header(&self, cx: &mut Context<Self>) -> Div {
        let this = cx.weak_entity();
        let items = hub_menu(&self.channel, self.can_pause);
        let content = dropdown(&items, move |item, _, cx| {
            let _ = this.update(cx, |_, cx| cx.emit(PanelEvent::Channel(item)));
        });
        let menu = div()
            .debug_selector(|| "channel menu".into())
            .flex_none()
            .child(
                DropdownMenu::new("channel-menu")
                    .align(DropdownMenuAlign::End)
                    .trigger(
                        Button::new("channel-menu-trigger")
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::IconSm)
                            .icon(IconName::Ellipsis),
                    )
                    .content(content),
            );
        panel::header(
            Icon::new(IconName::Hash).size(space::S4),
            self.channel.name.clone().into(),
            panel::note_text(panel::members(self.channel.members.len()), cx),
            menu,
            cx.listener(|_, _, _, cx| cx.emit(PanelEvent::Close)),
        )
    }

    /// Penpot `Paused`: why it is, how many posts wait, and Resume.
    fn paused(&self, cx: &mut Context<Self>) -> Div {
        let s = cx.theme().semantic();
        let why = match self.channel.paused_by_user {
            true => "Paused by you".to_owned(),
            false => format!("Paused after {}", agent_posts_in_a_row(&self.channel)),
        };
        div()
            .debug_selector(|| "channel paused".into())
            .flex_none()
            .flex()
            .flex_col()
            .gap(space::S1)
            .p(space::S2)
            .rounded(s.radius_md)
            .bg(s.warning_background)
            .child(panel::title(why.clone()).debug_selector(move || why))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(panel::note_text(held_note(self.channel.held), cx))
                    .child(
                        div()
                            .debug_selector(|| "resume channel".into())
                            .flex_none()
                            .child(
                                Button::new("resume-channel")
                                    .variant(ButtonVariant::Outline)
                                    .size(ButtonSize::Xs)
                                    .label("Resume")
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.resume(window, cx)),
                                    ),
                            ),
                    ),
            )
    }

    /// Penpot `Members`: each one with Remove, and `+` with the other agents.
    fn members(&self, cx: &mut Context<Self>) -> [AnyElement; 2] {
        let members = &self.channel.members;
        let others = (self.listed.iter())
            .filter(|listed| !members.iter().any(|member| member.pane == listed.pane))
            .filter_map(|listed| Some((listed.agent.clone()?, listed.pane)))
            .collect();
        let this = cx.weak_entity();
        let add = panel::add_menu("add an agent", others, move |pane, window, cx| {
            let _ = this.update(cx, |this, cx| this.join(pane, window, cx));
        });
        let rows: Vec<Div> = (members.iter())
            .map(|member| {
                let (pane, name) = (member.pane, SharedString::from(member.name.clone()));
                let listed = self.listed.iter().find(|listed| listed.pane == pane);
                let state = listed.map_or(StateDotState::Unknown, |listed| listed.state);
                let has_card = listed.is_some_and(|listed| listed.agent.is_some());
                let title = div()
                    .id(SharedString::from(format!("member-{pane}")))
                    .debug_selector({
                        let name = name.clone();
                        move || format!("member {name}")
                    })
                    .min_w_0()
                    .child(panel::title(name.clone()))
                    .when(has_card, |title| {
                        let select = PanelEvent::Select(Node::Agent(pane));
                        title
                            .cursor(CursorStyle::PointingHand)
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(select)))
                    });
                panel::row()
                    .child(div().flex_none().child(state_dot::mark(state)))
                    .child(title)
                    .child(panel::note_text(member.role.as_str(), cx).flex_none())
                    .child(div().flex_1())
                    .child(panel::row_button(
                        format!("remove-{pane}"),
                        "Remove",
                        format!("remove {name}"),
                        cx.listener(move |this, _, window, cx| {
                            this.remove(pane, &name, window, cx);
                        }),
                    ))
            })
            .collect();
        let list = div()
            .id("channel-members")
            .flex_none()
            .max_h(relative(MEMBERS_SHARE))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(space::S1)
            .map(|list| match rows.is_empty() {
                true => list.child(panel::nothing("No agents in it yet.", cx)),
                false => list.children(rows),
            });
        [
            panel::section("Members", Some(add), cx).into_any_element(),
            list.into_any_element(),
        ]
    }

    /// The post at `index`: who wrote it, when, whether it is held, and its whole text.
    fn post(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let s = cx.theme().semantic();
        let Some(post) = self.posts.read().get(index) else {
            return div().into_any_element();
        };
        let held = match self.channel.paused {
            true => self.channel.held as usize,
            false => 0,
        };
        let last = index + 1 == self.posts.read().len();
        let id = post.id;
        div()
            .debug_selector(move || format!("post {id}"))
            .pl(space::S2)
            .pr(scrollbar::GUTTER)
            .pb(if last { space::S2 } else { space::S3 })
            .flex()
            .flex_col()
            .gap(space::S0_5)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .child(panel::title(posts::author(post)))
                    .child(panel::note_text(posts::time(post, &Local::now()), cx).flex_none())
                    .when(self.posts.is_held(index, held), |head| {
                        head.child(
                            div()
                                .debug_selector(move || format!("held {id}"))
                                .flex_none()
                                .text_size(font_size::XS)
                                .text_color(s.warning)
                                .child("held"),
                        )
                    }),
            )
            .child(
                div()
                    .text_size(font_size::SM)
                    .child(SharedString::from(post.text.trim_end().to_owned())),
            )
            .into_any_element()
    }

    /// Penpot `Posts`: the ones read, or why there are none.
    fn posts(&self, cx: &mut Context<Self>) -> AnyElement {
        let area = div().flex_1().min_h_0();
        match &self.read {
            Err(why) => area.child(panel::nothing(why.clone(), cx)),
            Ok(true) if self.posts.read().is_empty() => {
                area.child(panel::nothing("No posts yet.", cx))
            }
            Ok(_) => {
                let post = cx.processor(|this, index, _, cx| this.post(index, cx));
                area.debug_selector(|| "posts".into())
                    .relative()
                    .child(list(self.list.clone(), post).size_full())
                    .child(scrollbar::vertical(&self.list, cx))
            }
        }
        .into_any_element()
    }

    /// The channel it is on.
    pub fn channel(&self) -> ChannelId {
        self.channel.id
    }
}

impl Render for ChannelPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Each scroll draws it again, by the wheel or by the scrollbar.
        self.read_older(cx);
        panel::frame(cx)
            .on_action(cx.listener(|_, _: &Escape, _, cx| cx.emit(PanelEvent::Leave)))
            .child(self.header(cx))
            .child(panel::rule())
            .when(self.channel.paused, |panel| panel.child(self.paused(cx)))
            .children(self.members(cx))
            .child(panel::rule())
            .child(panel::section("Posts", None, cx))
            .child(self.posts(cx))
            .child(panel::rule())
            .child(self.message.clone())
    }
}

#[cfg(test)]
mod tests {
    use agentdeck_core::ws::{Entity as Changed, ServerMessage};
    use gpui::{ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point};

    use super::super::view::tests::{
        Harness, LISTENER, MEMBER, agent, channel, click, hub, middle, node, open_with, settle,
    };
    use super::super::view::{CanvasRequest, ChannelAction};
    use super::*;
    use crate::overview::fixtures::id;
    use crate::pane::fixtures::shell_pane;

    /// `#review` with `lead`, `fix`, a listener, and pane 9, a shell whose agent left; `spare`
    /// is in no channel. `posts` posts are in it, the hub is selected and `f` changes it first.
    fn open_with_posts(
        posts: usize,
        f: impl FnOnce(&mut Channel),
        cx: &mut TestAppContext,
    ) -> (Harness, &mut VisualTestContext) {
        let panes = vec![
            agent(1, "agent-1"),
            agent(2, "agent-2"),
            agent(3, "spare"),
            shell_pane(9, id(1)),
        ];
        let members = [(1, MEMBER), (2, LISTENER), (9, MEMBER)];
        let mut review = channel(5, "review", &members);
        f(&mut review);
        let nodes = vec![
            node(1, 0., 0.),
            node(2, 0., 400.),
            node(3, 0., 800.),
            hub(5, 700., 200.),
        ];
        let (harness, cx) = open_with(panes, vec![review], nodes, cx);
        for n in 1..=posts {
            harness.api.add_post(id(5), "agent-1", &format!("post {n}"));
        }
        click("hub review", cx);
        (harness, cx)
    }

    fn open(cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
        open_with_posts(0, |_| {}, cx)
    }

    /// The daemon says the channel `n` changed.
    fn changed(harness: &Harness, n: u32, cx: &mut VisualTestContext) {
        let id: ChannelId = id(n);
        let message = ServerMessage::Changed {
            entity: Changed::Channel,
            id: id.to_string(),
        };
        harness.deliver(message, cx);
    }

    fn reads(harness: &Harness) -> Vec<Option<i64>> {
        let read = harness.api.posts_read.lock().unwrap();
        read.iter().map(|(_, before)| *before).collect()
    }

    fn scroll(by: f32, cx: &mut VisualTestContext) {
        let position = middle("posts", cx);
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(by))),
            ..Default::default()
        });
        settle(cx);
    }

    mod members {
        use super::*;

        #[gpui::test]
        fn should_list_each_one_and_take_one_out(cx: &mut TestAppContext) {
            let (harness, cx) = open(cx);
            for member in ["member agent-1", "member agent-2", "member agent-9"] {
                assert!(cx.debug_bounds(member).is_some(), "{member}");
            }

            click("remove agent-2", cx);
            harness.read_channels(cx);

            let left = harness.api.left_channels.lock().unwrap().clone();
            assert_eq!(left, [(id(5), id(2))]);
            assert!(cx.debug_bounds("member agent-2").is_none());
        }

        #[gpui::test]
        fn should_select_the_card_of_one_with_a_card(cx: &mut TestAppContext) {
            let (harness, cx) = open(cx);

            click("member agent-9", cx);
            assert_eq!(harness.selected(cx), Some(Node::Channel(id(5))));
            click("member agent-1", cx);
            assert_eq!(harness.selected(cx), Some(Node::Agent(id(1))));
        }

        #[gpui::test]
        fn should_add_an_agent_that_is_not_in_it(cx: &mut TestAppContext) {
            let (harness, cx) = open(cx);

            click("add an agent", cx);
            cx.simulate_keystrokes("down enter");
            settle(cx);

            let joined = harness.api.joined_channels.lock().unwrap().clone();
            assert_eq!(joined, [(id(5), id(3), MEMBER)]);
        }
    }

    mod posts {
        use super::*;

        #[gpui::test]
        fn should_open_at_the_end_and_stay_there_as_posts_come(cx: &mut TestAppContext) {
            let (harness, cx) = open_with_posts(60, |_| {}, cx);
            assert_eq!(reads(&harness), [None]);
            assert!(cx.debug_bounds("post 60").is_some());

            harness.api.add_post(id(5), "agent-1", "one more");
            changed(&harness, 6, cx);
            assert_eq!(reads(&harness).len(), 1, "another channel's");
            changed(&harness, 5, cx);

            let (posts, last) = (
                cx.debug_bounds("posts").expect("the list"),
                cx.debug_bounds("post 61").expect("the new post"),
            );
            assert!((last.bottom() - posts.bottom()).abs() <= px(1.), "{last:?}");
        }

        #[gpui::test]
        fn should_stay_where_it_was_scrolled_to_as_posts_come(cx: &mut TestAppContext) {
            let (harness, cx) = open_with_posts(30, |_| {}, cx);
            scroll(400., cx);
            let before = cx.debug_bounds("post 20").expect("a post further up");

            harness.api.add_post(id(5), "agent-1", "one more");
            changed(&harness, 5, cx);

            assert_eq!(cx.debug_bounds("post 20"), Some(before));
            assert!(cx.debug_bounds("post 31").is_none());
        }

        #[gpui::test]
        fn should_read_the_fifty_before_at_the_top(cx: &mut TestAppContext) {
            let (harness, cx) = open_with_posts(70, |_| {}, cx);

            scroll(100_000., cx);

            assert_eq!(reads(&harness), [None, Some(21)]);
            assert!(cx.debug_bounds("post 21").is_some(), "it stays in view");
            for _ in 0..40 {
                scroll(100., cx);
            }
            assert!(cx.debug_bounds("post 1").is_some());
            assert_eq!(reads(&harness).len(), 2, "none is left");
        }

        #[gpui::test]
        fn should_mark_the_newest_held_ones_while_it_is_paused(cx: &mut TestAppContext) {
            let paused = |channel: &mut Channel| {
                (channel.paused, channel.held, channel.agent_posts) = (true, 2, 22);
            };
            let (harness, cx) = open_with_posts(5, paused, cx);
            assert!(cx.debug_bounds("channel paused").is_some());
            let why = "Paused after 20 agent posts in a row";
            assert!(cx.debug_bounds(why).is_some());
            assert!(cx.debug_bounds("Posting resumes #review").is_some());
            assert!(cx.debug_bounds("held 3").is_none());
            assert!(cx.debug_bounds("held 4").is_some());
            assert!(cx.debug_bounds("held 5").is_some());

            click("resume channel", cx);
            harness.read_channels(cx);

            assert_eq!(*harness.api.resumed_channels.lock().unwrap(), [id(5)]);
            assert!(cx.debug_bounds("channel paused").is_none());
            assert!(cx.debug_bounds("held 5").is_none());
        }

        #[gpui::test]
        fn should_say_who_paused_it_from_its_menu(cx: &mut TestAppContext) {
            let (harness, cx) = open_with_posts(5, |_| {}, cx);

            click("channel menu", cx);
            cx.simulate_keystrokes("down down enter");
            settle(cx);
            harness.read_channels(cx);

            assert_eq!(*harness.api.paused_channels.lock().unwrap(), [id(5)]);
            assert!(cx.debug_bounds("Paused by you").is_some());
            assert!(cx.debug_bounds("Posting resumes #review").is_some());
            assert!(
                cx.debug_bounds("held 5").is_none(),
                "posted before the pause"
            );
        }

        #[gpui::test]
        fn should_say_why_they_could_not_be_read_then_recover(cx: &mut TestAppContext) {
            let (harness, cx) = open_with_posts(1, |_| {}, cx);

            harness.api.fail_next_read("no daemon");
            changed(&harness, 5, cx);
            assert!(cx.debug_bounds("posts").is_none());
            changed(&harness, 5, cx);

            assert!(cx.debug_bounds("post 1").is_some());
        }
    }

    #[gpui::test]
    fn should_ask_for_what_its_menu_picks(cx: &mut TestAppContext) {
        let (harness, cx) = open(cx);

        click("channel menu", cx);
        cx.simulate_keystrokes("down enter");
        settle(cx);

        let rename = CanvasRequest::Channel(id(5), ChannelAction::Rename);
        assert_eq!(harness.requests(), [rename]);
    }

    #[test]
    fn should_say_how_many_posts_are_held() {
        assert_eq!(held_note(0), "No posts held");
        assert_eq!(held_note(1), "1 post held");
        assert_eq!(held_note(3), "3 posts held");
    }
}
