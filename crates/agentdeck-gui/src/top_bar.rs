//! Penpot `Centre / TopBar`: the selected workspace's name, above its tabs (spec §11). A
//! workspace has no folder, so the bar shows none. After the name, a switch between the
//! Workspace's sides, Canvas, Panes and "Pull requests · N" (Penpot `SideSwitch`, "· N" dropped
//! at 0), dispatching [`ShowCanvas`], [`ShowPanes`] or [`ShowPullRequests`]; an archived
//! workspace has none.
//!
//! On the Canvas it counts the Workspace's agents that work and that are blocked (Penpot
//! `Rollup`) in place of its New agent button, since the canvas has its own, and has a button
//! that opens or closes the detail panel (`TogglePanel`). While the Canvas focuses agents, it
//! has "Back to canvas" in place of both (`ExitFocus`), after the channels of one agent
//! focused alone (spec §15).
//!
//! Its New agent button opens the new agent dialog, its `…` menu opens the Edit workspace
//! dialog, mutes or unmutes the workspace's notifications, archives it or opens the Delete
//! workspace dialog, all as actions the window handles. An archived workspace's bar has Unarchive in place of New agent, and its menu only
//! Edit and Delete.

use brrritscold_core_gpui::{
    ActiveTheme as _, Button, ButtonSize, ButtonVariant, DropdownMenu, DropdownMenuAlign,
    DropdownMenuContent, DropdownMenuItem, DropdownMenuItemVariant, DropdownMenuSeparator,
    IconName, StateDotState, ToggleGroup, ToggleGroupItem, ToggleGroupSpacing,
};
use brrritscold_core_gpui_tokens::primitive::{font_size, font_weight, space};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Action, App, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    SharedString, Styled as _, Window, actions, div, px,
};

use crate::canvas::ChannelChip;
use crate::gui_state::Side;
use crate::new_agent::NewAgent;
use crate::overview::AgentCounts;
use crate::state_dot;

actions!(
    agentdeck,
    [
        /// Opens the Edit workspace dialog on the workspace shown.
        EditWorkspace,
        /// Opens the Edit workspace dialog on the workspace shown, its "Link a repository…"
        /// picker focused: the no-Repositories state's Link repository.
        LinkRepository,
        /// Archives the workspace shown.
        ArchiveWorkspace,
        /// Brings the archived workspace shown back.
        UnarchiveWorkspace,
        /// Opens the Delete workspace dialog on the workspace shown.
        DeleteWorkspace,
        /// Mutes the notifications of the workspace shown.
        MuteWorkspace,
        /// Unmutes the notifications of the workspace shown.
        UnmuteWorkspace,
        /// Shows the Canvas of the workspace shown.
        ShowCanvas,
        /// Shows the Panes side of the workspace shown.
        ShowPanes,
        /// Shows the Pull requests side of the workspace shown.
        ShowPullRequests,
        /// Opens or closes the detail panel of the Canvas shown.
        TogglePanel,
        /// Shows the canvas again in place of the agents it focuses.
        LeaveFocus,
    ]
);

/// What the switch's Pull requests side reads: "Pull requests · N", or "Pull requests" with
/// none open.
pub fn pull_requests_label(prs: usize) -> String {
    match prs {
        0 => "Pull requests".to_owned(),
        n => format!("Pull requests · {n}"),
    }
}

/// The bar's height. Raw in Penpot too: no sizing token is 52px.
const HEIGHT: f32 = 52.;

/// What the bar has of the Canvas while that is the side shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OnCanvas {
    /// The canvas, with its detail panel showing or not; `None` while there is nothing for the
    /// panel to show.
    Plane(Option<bool>),
    /// The agents it focuses, with the channels of one focused alone.
    Focus(Vec<ChannelChip>),
}

/// The workspace view's top bar.
#[derive(IntoElement, Clone, Debug, PartialEq)]
pub struct TopBar {
    name: SharedString,
    archived: bool,
    muted: bool,
    /// The workspace's open PRs, as its sidebar row counts them.
    prs: usize,
    /// Its agents that work or are blocked, counted on the Canvas.
    agents: AgentCounts,
    /// The side shown, which the switch presses; no switch without one.
    side: Option<Side>,
    /// What it has of the Canvas, shown on that side only.
    canvas: OnCanvas,
}

impl TopBar {
    /// The bar for the workspace named `name`.
    pub fn new(name: impl Into<SharedString>) -> Self {
        TopBar {
            name: name.into(),
            archived: false,
            muted: false,
            prs: 0,
            agents: AgentCounts::default(),
            side: None,
            canvas: OnCanvas::Plane(None),
        }
    }

    /// The bar of a workspace with `prs` open PRs in the Repositories it links.
    pub fn prs(mut self, prs: usize) -> Self {
        self.prs = prs;
        self
    }

    /// The bar of a workspace whose agents that work or are blocked are `agents`.
    pub fn agents(mut self, agents: AgentCounts) -> Self {
        self.agents = agents;
        self
    }

    /// The bar with its switch, `side` pressed; an archived workspace's shows none.
    pub fn side(mut self, side: Side) -> Self {
        self.side = Some(side);
        self
    }

    /// The bar with what it has of the Canvas while that is the side shown.
    pub fn canvas(mut self, canvas: OnCanvas) -> Self {
        self.canvas = canvas;
        self
    }

    /// The open PRs the switch counts.
    #[cfg(test)]
    pub fn open_prs(&self) -> usize {
        self.prs
    }

    /// The bar of an archived workspace, or of a live one.
    pub fn archived(mut self, archived: bool) -> Self {
        self.archived = archived;
        self
    }

    /// The bar of a workspace whose notifications are muted, or not.
    pub fn muted(mut self, muted: bool) -> Self {
        self.muted = muted;
        self
    }

    /// Whether it heads a muted workspace.
    #[cfg(test)]
    pub fn is_muted(&self) -> bool {
        self.muted
    }

    /// Whether it heads an archived workspace.
    pub fn is_archived(&self) -> bool {
        self.archived
    }

    /// The workspace's name.
    pub fn name(&self) -> &SharedString {
        &self.name
    }
}

impl RenderOnce for TopBar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let s = cx.theme().semantic();
        // Penpot `TopBar`: 52px high, px `space.4`, items centred, `space.3` apart.
        div()
            .debug_selector(|| "top bar".into())
            .flex_none()
            .h(px(HEIGHT))
            .flex()
            .items_center()
            .gap(space::S3)
            .px(space::S4)
            // Penpot `Name`: sm, medium, `foreground`; it truncates.
            .child(
                div()
                    .debug_selector(|| "workspace name".into())
                    .min_w_0()
                    .truncate()
                    .text_size(font_size::SM)
                    .font_weight(font_weight::MEDIUM)
                    .text_color(s.foreground)
                    .child(self.name),
            )
            // Penpot `SideSwitch`: a ToggleGroup (default, spacing 1) of Canvas, Panes
            // and Pull requests, the side shown pressed.
            .when_some(self.side.filter(|_| !self.archived), |bar, side| {
                bar.child(switch(side, self.prs))
            })
            // Penpot `Spacer`, `NewAgent` (outline, sm) or, archived, `Unarchive` (outline,
            // sm), then `WorkspaceMenu`.
            .child(div().flex_1())
            .map(|bar| match (self.archived, self.side) {
                (true, _) => bar.child(outline("unarchive", "Unarchive", UnarchiveWorkspace)),
                (false, Some(Side::Canvas)) => match self.canvas {
                    OnCanvas::Plane(panel) => {
                        (bar.child(rollup(self.agents, cx))).child(toggle_panel(panel))
                    }
                    OnCanvas::Focus(channels) => (bar.children(chips(channels, cx)))
                        .child(outline("back to canvas", "Back to canvas", LeaveFocus)),
                },
                (false, _) => bar.child(outline("new agent", "New agent", NewAgent)),
            })
            .child(menu(self.archived, self.muted))
    }
}

/// Penpot `Rollup`: "3 working" and "1 blocked", each with its mark and left out at 0.
fn rollup(agents: AgentCounts, cx: &App) -> impl IntoElement + use<> {
    let muted = cx.theme().semantic().muted_foreground;
    let count = |name: &'static str, state: StateDotState, count: usize| {
        (count > 0).then(|| {
            div()
                .debug_selector(move || format!("{count} {name}"))
                .flex()
                .items_center()
                .gap(space::S1_5)
                .child(state_dot::mark(state))
                .child(format!("{count} {name}"))
        })
    };
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(space::S3)
        .text_size(font_size::XS)
        .text_color(muted)
        .children(count("working", StateDotState::Working, agents.working))
        .children(count("blocked", StateDotState::Blocked, agents.blocked))
}

/// Penpot `TogglePanel`: opens or closes the detail panel, filled while it `shows`, dead while
/// there is nothing for it to show.
fn toggle_panel(shows: Option<bool>) -> impl IntoElement {
    div()
        .debug_selector(|| "toggle panel".into())
        .flex_none()
        .child(
            Button::new("toggle-panel")
                .variant(match shows {
                    Some(true) => ButtonVariant::Secondary,
                    Some(false) | None => ButtonVariant::Ghost,
                })
                .size(ButtonSize::IconSm)
                .icon(IconName::PanelRight)
                .disabled(shows.is_none())
                .on_click(|_, window, cx| window.dispatch_action(Box::new(TogglePanel), cx)),
        )
}

/// Penpot `Channels`: the channels of the agent focused; nothing without any.
fn chips(channels: Vec<ChannelChip>, cx: &App) -> Option<impl IntoElement + use<>> {
    (!channels.is_empty()).then(|| {
        div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(space::S2)
            .child(
                div()
                    .flex_none()
                    .text_size(font_size::XS)
                    .text_color(cx.theme().semantic().muted_foreground)
                    .child("Channels"),
            )
            .children(channels)
    })
}

/// The switch between the workspace's sides, `side` pressed, counting `prs`; tests find it as
/// `side switch`, Canvas at its left end and Pull requests at its right. A click on the side not shown dispatches its action.
fn switch(side: Side, prs: usize) -> impl IntoElement {
    let item = |id: &'static str, label: String, this: Side, action: Box<dyn Action>| {
        ToggleGroupItem::new(id)
            .label(label)
            .pressed(side == this)
            .on_change(move |pressed, window, cx| {
                if pressed {
                    window.dispatch_action(action.boxed_clone(), cx);
                }
            })
    };
    div()
        .flex_none()
        .debug_selector(|| "side switch".into())
        .child(
            ToggleGroup::new("side-switch")
                .spacing(ToggleGroupSpacing::One)
                .item(item(
                    "side-canvas",
                    "Canvas".to_owned(),
                    Side::Canvas,
                    Box::new(ShowCanvas),
                ))
                .item(item(
                    "side-panes",
                    "Panes".to_owned(),
                    Side::Panes,
                    Box::new(ShowPanes),
                ))
                .item(item(
                    "side-pull-requests",
                    pull_requests_label(prs),
                    Side::PullRequests,
                    Box::new(ShowPullRequests),
                )),
        )
}

/// An outline sm button reading `label` that dispatches `action`; tests find it as `name`.
fn outline(name: &'static str, label: &'static str, action: impl Action) -> impl IntoElement {
    div().debug_selector(move || name.into()).child(
        Button::new(name)
            .variant(ButtonVariant::Outline)
            .size(ButtonSize::Sm)
            .label(label)
            .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx)),
    )
}

/// Penpot `WorkspaceMenu`: a ghost icon-sm `Ellipsis` button opening the workspace's actions:
/// Edit workspace, Mute notifications (Unmute notifications once `muted`), Archive workspace,
/// a separator and the destructive Delete workspace; only Edit and Delete once the workspace
/// is `archived`.
fn menu(archived: bool, muted: bool) -> impl IntoElement {
    let item = |label: &'static str, action: Box<dyn Action>| {
        DropdownMenuItem::new(label)
            .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
    };
    let edit = item("Edit workspace", Box::new(EditWorkspace));
    let delete = item("Delete workspace", Box::new(DeleteWorkspace))
        .variant(DropdownMenuItemVariant::Destructive);
    let mute = match muted {
        false => item("Mute notifications", Box::new(MuteWorkspace)),
        true => item("Unmute notifications", Box::new(UnmuteWorkspace)),
    };
    let content = match archived {
        false => DropdownMenuContent::new()
            .item(edit)
            .item(mute)
            .item(item("Archive workspace", Box::new(ArchiveWorkspace)))
            .separator(DropdownMenuSeparator::new())
            .item(delete),
        true => DropdownMenuContent::new()
            .item(edit)
            .separator(DropdownMenuSeparator::new())
            .item(delete),
    };
    div().debug_selector(|| "workspace menu".into()).child(
        // Penpot "Screens · Main" → "Workspace menu": end-aligned, 4px below the trigger.
        DropdownMenu::new("workspace-menu")
            .align(DropdownMenuAlign::End)
            .trigger(
                Button::new("workspace-menu-trigger")
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::IconSm)
                    .icon(IconName::Ellipsis),
            )
            .content(content),
    )
}

#[cfg(test)]
mod tests {
    use gpui::{Context, Render, TestAppContext, VisualTestContext};

    use super::*;

    /// A view showing one bar.
    struct Shows(TopBar);

    impl Render for Shows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(1000.)).child(self.0.clone())
        }
    }

    mod top_bar {
        use super::*;

        #[gpui::test]
        fn should_show_the_name_alone_centred_in_the_bar(cx: &mut TestAppContext) {
            cx.update(brrritscold_core_gpui::init);
            let window = cx.add_window(|_, _| Shows(TopBar::new("agentdeck")));
            let cx = VisualTestContext::from_window(*window, cx).into_mut();
            cx.update(|window, cx| window.draw(cx).clear(cx));

            let bar = cx.debug_bounds("top bar").expect("the bar");
            let name = cx.debug_bounds("workspace name").expect("the name");
            assert_eq!(bar.size.height, px(HEIGHT));
            // Within half a pixel: the text's line box rounds.
            assert!(
                (name.center().y - bar.center().y).abs() <= px(0.5),
                "name {name:?} in bar {bar:?}"
            );
        }

        #[gpui::test]
        fn should_put_the_side_switch_after_the_name(cx: &mut TestAppContext) {
            cx.update(brrritscold_core_gpui::init);
            let bar = TopBar::new("agentdeck").prs(3).side(Side::PullRequests);
            let window = cx.add_window(|_, _| Shows(bar));
            let cx = VisualTestContext::from_window(*window, cx).into_mut();
            cx.update(|window, cx| window.draw(cx).clear(cx));

            let name = cx.debug_bounds("workspace name").expect("the name");
            let switch = cx.debug_bounds("side switch").expect("the switch");
            let new_agent = cx.debug_bounds("new agent").expect("New agent");
            assert!(name.right() < switch.left() && switch.right() < new_agent.left());
            assert!((switch.center().y - name.center().y).abs() <= px(0.5));
        }

        #[gpui::test]
        fn should_count_its_agents_on_the_canvas_in_place_of_new_agent(cx: &mut TestAppContext) {
            cx.update(brrritscold_core_gpui::init);
            let bar = |working, side| {
                let agents = AgentCounts {
                    working,
                    blocked: 0,
                };
                Shows(TopBar::new("agentdeck").agents(agents).side(side))
            };
            for (shows, count, new_agent) in [
                (bar(3, Side::Canvas), true, false),
                (bar(0, Side::Canvas), false, false),
                (bar(3, Side::Panes), false, true),
            ] {
                let window = cx.add_window(|_, _| shows);
                let cx = VisualTestContext::from_window(*window, cx).into_mut();
                cx.update(|window, cx| window.draw(cx).clear(cx));

                assert_eq!(cx.debug_bounds("3 working").is_some(), count);
                assert!(cx.debug_bounds("0 working").is_none());
                assert!(cx.debug_bounds("0 blocked").is_none());
                assert_eq!(cx.debug_bounds("new agent").is_some(), new_agent);
            }
        }

        #[gpui::test]
        fn should_have_the_panels_button_on_the_canvas_and_the_way_back_in_focus(
            cx: &mut TestAppContext,
        ) {
            cx.update(brrritscold_core_gpui::init);
            let chip = ChannelChip {
                name: "review".into(),
                role: agentdeck_core::ChannelRole::Member,
            };
            let agents = AgentCounts {
                working: 1,
                blocked: 0,
            };
            for (side, canvas, toggle, back) in [
                (Side::Canvas, OnCanvas::Plane(Some(true)), true, false),
                (Side::Canvas, OnCanvas::Plane(None), true, false),
                (Side::Canvas, OnCanvas::Focus(vec![chip]), false, true),
                (Side::Panes, OnCanvas::Plane(None), false, false),
            ] {
                let bar = TopBar::new("agentdeck").agents(agents);
                let bar = bar.side(side).canvas(canvas);
                let window = cx.add_window(|_, _| Shows(bar));
                let cx = VisualTestContext::from_window(*window, cx).into_mut();
                cx.update(|window, cx| window.draw(cx).clear(cx));

                assert_eq!(cx.debug_bounds("toggle panel").is_some(), toggle);
                assert_eq!(cx.debug_bounds("1 working").is_some(), toggle);
                assert_eq!(cx.debug_bounds("back to canvas").is_some(), back);
                assert_eq!(cx.debug_bounds("chip review").is_some(), back);
            }
        }

        #[gpui::test]
        fn should_show_no_switch_on_an_archived_workspace(cx: &mut TestAppContext) {
            cx.update(brrritscold_core_gpui::init);
            let bar = TopBar::new("old").archived(true).side(Side::Panes);
            let window = cx.add_window(|_, _| Shows(bar));
            let cx = VisualTestContext::from_window(*window, cx).into_mut();
            cx.update(|window, cx| window.draw(cx).clear(cx));

            assert!(cx.debug_bounds("side switch").is_none());
            assert!(cx.debug_bounds("unarchive").is_some());
        }
    }
}
