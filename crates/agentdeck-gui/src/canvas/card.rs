//! An agent's card on the canvas (spec §15), Penpot's `agentdeck / canvas/AgentCard`: its
//! state, name and buttons, the last line it wrote, then its CLI, open PRs and time.

use std::time::Duration;

use agentdeck_client::types::{Pane, PullRequest};
use agentdeck_core::{Agent, AgentState, PaneId, PaneKind, PrState};
use brrritscold_core_gpui::{ActiveTheme as _, IconName};
use brrritscold_core_gpui_tokens::primitive::{
    font_family, font_size, font_weight, line_height, space,
};
use chrono::{DateTime, TimeDelta, Utc};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Bounds, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    Rems, RenderOnce, SharedString, Size, Styled as _, Window, div, px, relative, size,
};

use super::camera::Camera;
use super::places::{AGENT_W, Place, Rect};
use super::workers::Workers;
use crate::count::Count;
use crate::new_agent::agent_name;
use crate::orchestrator_badge::OrchestratorBadge;
use crate::pane_header::{HEIGHT as HEADER, symbol_runs};
use crate::rollup::rollup;
use crate::state_dot;

/// A card's width at its normal size. Raw in Penpot too: no sizing token is 256px.
const WIDTH: f32 = 256.;

/// Its height: a 24px header, a 27px line and an 18px footer, `space.2` apart in `space.3`.
const HEIGHT: f32 = 109.;

/// An orchestrator's card's (spec §16), which has an 18px line more, its workers.
const ORCHESTRATOR: Size<Pixels> = size(px(320.), px(135.));

/// What a card says in place of a last line there isn't.
const NO_LINE: &str = "No output yet";

/// What a card shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    /// The agent's pane.
    pub pane: PaneId,
    /// The agent's name.
    pub name: SharedString,
    /// Its state.
    pub state: AgentState,
    /// Its exit code, once it has exited.
    pub exit_code: Option<i64>,
    /// Its CLI: "Claude Code".
    pub cli: &'static str,
    /// What it last wrote.
    pub line: Option<SharedString>,
    /// Its open PRs.
    pub prs: usize,
    /// How long it has been blocked, or since it last printed.
    pub time: Option<SharedString>,
    /// Its workers, when it is an orchestrator: its card is the larger one then.
    pub workers: Option<Workers>,
}

/// The agent `pane` has a card for: an agent pane's, exited or not, or the one a shell hosts
/// now. A plain shell has none.
pub fn agent(pane: &Pane) -> Option<Agent> {
    match pane.kind {
        PaneKind::Agent => pane.agent,
        PaneKind::Shell => pane.hosted_agent,
    }
}

/// What `pane`'s agent is called: the name it has, or its CLI's from a daemon older than names.
pub fn name(pane: &Pane, agent: Agent) -> SharedString {
    let name = pane.name.clone();
    name.unwrap_or_else(|| agent.as_str().to_owned()).into()
}

/// How many of `prs` are `pane`'s agent's: open ones (spec §8) of the repo its folder is in,
/// whose head is the branch checked out there. GitHub matches a repo's name ignoring case.
pub fn open_prs(pane: &Pane, prs: &[PullRequest]) -> usize {
    let (Some(repository), Some(branch)) = (&pane.repository, &pane.branch) else {
        return 0;
    };
    let repository = repository.to_string();
    (prs.iter())
        .filter(|pr| pr.state == PrState::Open && !pr.unreachable && !pr.finished)
        .filter(|pr| pr.head_ref == *branch)
        .filter(|pr| (pr.repository.name.to_string()).eq_ignore_ascii_case(&repository))
        .count()
}

/// How long ago `at`, an RFC 3339 time, was; never less than nothing, should the clock step.
fn since(at: Option<&str>, now: DateTime<Utc>) -> Option<TimeDelta> {
    let at = DateTime::parse_from_rfc3339(at?).ok()?;
    Some((now - at.to_utc()).max(TimeDelta::zero()))
}

/// The time `pane`'s card counts from: when it was blocked while it is, else when its agent
/// last printed.
fn counted(pane: &Pane, now: DateTime<Utc>) -> Option<TimeDelta> {
    match pane.state {
        AgentState::Blocked => since(pane.state_at.as_deref(), now),
        _ => since(pane.active_at.as_deref(), now),
    }
}

/// `2m`, `3h` or `4d`; `None` under a minute.
fn short(since: TimeDelta) -> Option<String> {
    match since.num_minutes() {
        ..1 => None,
        minutes @ 1..60 => Some(format!("{minutes}m")),
        minutes @ 60..1440 => Some(format!("{}h", minutes / 60)),
        minutes => Some(format!("{}d", minutes / 1440)),
    }
}

/// The card's time: "blocked 2m" while blocked, else "2m ago", or "now" under a minute.
fn time(pane: &Pane, now: DateTime<Utc>) -> Option<SharedString> {
    let since = counted(pane, now).map(short);
    match (pane.state, since) {
        (AgentState::Blocked, Some(Some(long))) => Some(format!("blocked {long}").into()),
        (AgentState::Blocked, _) => Some("blocked".into()),
        (_, Some(Some(long))) => Some(format!("{long} ago").into()),
        (_, Some(None)) => Some("now".into()),
        (_, None) => None,
    }
}

/// How long until `pane`'s card says another time: what the canvas sleeps between draws.
pub fn until_next_time(pane: &Pane, now: DateTime<Utc>) -> Option<Duration> {
    let since = counted(pane, now)?;
    let step = match since.num_minutes() {
        ..60 => 60,
        60..1440 => 60 * 60,
        _ => 24 * 60 * 60,
    };
    let left = TimeDelta::seconds((since.num_seconds() / step + 1) * step) - since;
    left.to_std().ok()
}

impl Card {
    /// `pane`'s card at `now`, its open PRs among `prs`, with its `workers` when it is an
    /// orchestrator; `None` for a plain shell.
    pub fn of(
        pane: &Pane,
        prs: &[PullRequest],
        workers: Option<Workers>,
        now: DateTime<Utc>,
    ) -> Option<Card> {
        let agent = agent(pane)?;
        Some(Card {
            pane: pane.id,
            name: name(pane, agent),
            state: pane.state,
            exit_code: pane.exit_code,
            cli: agent_name(agent),
            line: pane.last_line.clone().map(SharedString::from),
            prs: open_prs(pane, prs),
            time: time(pane, now),
            workers,
        })
    }
}

/// How big a card is at its normal size, an `orchestrator`'s or another's.
fn normal_size(orchestrator: bool) -> Size<Pixels> {
    match orchestrator {
        true => ORCHESTRATOR,
        false => size(px(WIDTH), px(HEIGHT)),
    }
}

/// Where a card, a live terminal or a hub draws, at its normal size or shrunk. Cards and hubs
/// shrink together, once a card would be wider than its node; an orchestrator's wider one does
/// a little sooner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    /// Its bounds, from the view's top left corner.
    pub bounds: Bounds<Pixels>,
    /// Its size against the normal one: 1, or less.
    pub scale: f32,
    /// The part of it an agent's ports are level with the middle of: all of a card, and a live
    /// terminal's header.
    pub ports: Bounds<Pixels>,
}

impl Frame {
    /// The frame of the card whose node is at `place`, an `orchestrator`'s or another's, as
    /// `camera` shows it: in the middle of its node.
    pub fn card(place: Place, orchestrator: bool, camera: Camera) -> Frame {
        let middle = Rect::agent(place).middle();
        let normal = normal_size(orchestrator);
        Frame::shrunk(middle, normal, normal.width, camera)
    }

    /// The frame of the live terminal whose node is at `place`, as `camera` shows it: all of
    /// its node, under a header of the normal size.
    pub fn live(place: Place, camera: Camera) -> Frame {
        let node = Rect::agent(place);
        let across = |units: f64| px((units * camera.zoom) as f32);
        let bounds = Bounds::new(camera.to_view(place), size(across(node.w), across(node.h)));
        Frame {
            bounds,
            scale: 1.,
            ports: Bounds::new(bounds.origin, size(bounds.size.width, HEADER)),
        }
    }

    /// The frame of what is `normal` big at its normal size, centred on `middle`, as `camera`
    /// shows it.
    pub fn centred(middle: Place, normal: Size<Pixels>, camera: Camera) -> Frame {
        Frame::shrunk(middle, normal, px(WIDTH), camera)
    }

    /// [`Frame::centred`], shrunk once a card `width` wide would be wider than its node.
    fn shrunk(middle: Place, normal: Size<Pixels>, width: Pixels, camera: Camera) -> Frame {
        let scale = (px((AGENT_W * camera.zoom) as f32) / width).min(1.);
        let size = size(normal.width * scale, normal.height * scale);
        let bounds = Bounds::centered_at(camera.to_view(middle), size);
        Frame {
            bounds,
            scale,
            ports: bounds,
        }
    }
}

/// A card as it draws at a [`Frame`]'s scale. Its buttons show only at its normal size: smaller, they
/// would be too small to press, and its context menu holds what they do.
#[derive(IntoElement)]
pub struct AgentCard {
    card: Card,
    scale: f32,
    selected: bool,
    actions: Vec<AnyElement>,
}

impl AgentCard {
    /// `card` at `scale` of its normal size.
    pub fn new(card: Card, scale: f32) -> Self {
        AgentCard {
            card,
            scale,
            selected: false,
            actions: Vec::new(),
        }
    }

    /// Ringed as the selected one, or not.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Its buttons, at the end of its header: the `Focus` and `Menu` parts.
    pub fn actions(mut self, actions: Vec<AnyElement>) -> Self {
        self.actions = actions;
        self
    }
}

impl RenderOnce for AgentCard {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let AgentCard {
            card,
            scale,
            selected,
            actions,
        } = self;
        let s = cx.theme().semantic();
        let blocked = card.state == AgentState::Blocked;
        let text = |size: Rems| Rems(size.0 * scale);
        // Penpot draws the stroke inside the card, so the padding gives up its width.
        let (ring, color) = match (blocked, selected) {
            (true, _) => (px(2.), s.destructive),
            (false, true) => (px(2.), s.ring),
            (false, false) => (px(1.), s.border),
        };
        let state = state_dot::of(card.state, card.exit_code);
        let size = normal_size(card.workers.is_some());
        let (line, line_color) = match &card.line {
            Some(line) if blocked => (line.clone(), s.destructive),
            Some(line) => (line.clone(), s.foreground),
            None => (NO_LINE.into(), s.muted_foreground),
        };
        div()
            .w(size.width * scale)
            .h(size.height * scale)
            .flex()
            .flex_col()
            .gap(space::S2 * scale)
            .p(space::S3 * scale - ring)
            .overflow_hidden()
            .rounded(s.radius_lg * scale)
            .border(ring)
            .border_color(color)
            .bg(s.card)
            .line_height(relative(line_height::NORMAL))
            // Penpot `Header`: State, Title, an orchestrator's Role, Spacer, Focus and Menu.
            .child(
                div()
                    .flex_none()
                    .h(space::S6 * scale)
                    .flex()
                    .items_center()
                    .gap(space::S2 * scale)
                    .child(state_dot::scaled(state, scale, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(space::S2 * scale)
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(text(font_size::SM))
                                    .font_weight(font_weight::MEDIUM)
                                    .text_color(s.foreground)
                                    .child(card.name),
                            )
                            .children(
                                (card.workers).map(|_| OrchestratorBadge::new().scale(scale)),
                            ),
                    )
                    .when(scale == 1., |header| header.children(actions)),
            )
            // Penpot `Rollup`: an orchestrator's workers.
            .children(card.workers.map(|workers| {
                let line = div()
                    .flex_none()
                    .h(px(18.) * scale)
                    .flex()
                    .items_center()
                    .text_size(text(font_size::XS))
                    .text_color(s.muted_foreground);
                match workers.note() {
                    Some(note) => {
                        let selector = note.clone();
                        line.debug_selector(move || selector.to_string())
                            .child(note)
                    }
                    None => line.child(rollup(workers.agents, scale, cx)),
                }
            }))
            // Penpot `Activity`: its last line, in mono on `muted`, cut off at its end.
            .child(
                div()
                    .flex_none()
                    .h(px(27.) * scale)
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .px(space::S2 * scale)
                    .rounded(s.radius_sm * scale)
                    .bg(s.muted)
                    .font_family(font_family::MONO.family)
                    .text_size(text(font_size::XS))
                    .text_color(line_color)
                    .children(symbol_runs(&line)),
            )
            // Penpot `Footer`: CLI, PRs, Spacer and Updated.
            .child(
                div()
                    .flex_none()
                    .h(px(18.) * scale)
                    .flex()
                    .items_center()
                    .gap(space::S3 * scale)
                    .text_size(text(font_size::XS))
                    .text_color(s.muted_foreground)
                    .child(div().flex_none().child(card.cli))
                    // Under its normal size the count goes: its icon has one size.
                    .when(card.prs > 0 && scale == 1., |footer| {
                        footer.child(
                            div()
                                .debug_selector(|| "card prs".into())
                                .flex_none()
                                .child(Count::new(IconName::GitPullRequest, card.prs)),
                        )
                    })
                    .child(div().flex_1())
                    .children(card.time.map(|time| {
                        div()
                            .flex_none()
                            .when(blocked, |time| time.text_color(s.destructive))
                            .child(time)
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overview::fixtures::{id, pull_request};
    use crate::pane::fixtures::shell_pane;

    fn at(rfc3339: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(rfc3339).unwrap().to_utc()
    }

    fn claude() -> Pane {
        Pane {
            kind: PaneKind::Agent,
            agent: Some(Agent::Claude),
            name: Some("impl-tabs".into()),
            ..shell_pane(7, id(1))
        }
    }

    const NOON: &str = "2026-12-25T12:00:00Z";

    mod agent {
        use super::*;

        #[test]
        fn should_give_every_agent_pane_a_card_exited_or_not() {
            let exited = Pane {
                state: AgentState::Exited,
                ..claude()
            };

            assert_eq!(agent(&claude()), Some(Agent::Claude));
            assert_eq!(agent(&exited), Some(Agent::Claude));
        }

        #[test]
        fn should_give_a_shell_one_only_while_it_hosts_an_agent() {
            let shell = shell_pane(7, id(1));
            let hosting = Pane {
                hosted_agent: Some(Agent::Codex),
                ..shell.clone()
            };

            assert_eq!(agent(&shell), None);
            assert_eq!(agent(&hosting), Some(Agent::Codex));
        }
    }

    mod open_prs {
        use super::*;

        fn on_branch(repository: &str, branch: &str) -> Pane {
            Pane {
                repository: Some(repository.parse().unwrap()),
                branch: Some(branch.into()),
                ..claude()
            }
        }

        #[test]
        fn should_count_the_open_ones_of_its_repo_and_branch() {
            let mut other_branch = pull_request(2, "acme/widgets");
            other_branch.head_ref = "feat/y".into();
            let mut merged = pull_request(3, "acme/widgets");
            merged.state = PrState::Merged;
            let mut finished = pull_request(4, "acme/widgets");
            finished.finished = true;
            let mut unreachable = pull_request(5, "acme/widgets");
            unreachable.unreachable = true;
            let prs = [
                pull_request(1, "acme/widgets"),
                other_branch,
                merged,
                finished,
                unreachable,
                pull_request(6, "acme/gadgets"),
            ];

            assert_eq!(open_prs(&on_branch("acme/widgets", "feat/x"), &prs), 1);
        }

        #[test]
        fn should_match_the_repo_ignoring_case() {
            let prs = [pull_request(1, "acme/widgets")];

            assert_eq!(open_prs(&on_branch("Acme/Widgets", "feat/x"), &prs), 1);
            assert_eq!(open_prs(&on_branch("acme/widgets", "Feat/X"), &prs), 0);
        }

        #[test]
        fn should_count_none_outside_a_repo() {
            let prs = [pull_request(1, "acme/widgets")];

            assert_eq!(open_prs(&claude(), &prs), 0);
        }
    }

    mod time {
        use super::*;

        fn said(state: AgentState, state_at: Option<&str>, active_at: Option<&str>) -> String {
            let pane = Pane {
                state,
                state_at: state_at.map(str::to_owned),
                active_at: active_at.map(str::to_owned),
                ..claude()
            };
            time(&pane, at(NOON)).unwrap_or_default().to_string()
        }

        #[test]
        fn should_say_how_long_since_it_printed() {
            let working = |active_at| said(AgentState::Working, None, Some(active_at));

            assert_eq!(working("2026-12-25T11:59:01Z"), "now");
            assert_eq!(working("2026-12-25T11:59:00Z"), "1m ago");
            assert_eq!(working("2026-12-25T11:00:01Z"), "59m ago");
            assert_eq!(working("2026-12-25T09:30:00Z"), "2h ago");
            assert_eq!(working("2026-12-22T12:00:00Z"), "3d ago");
        }

        #[test]
        fn should_say_how_long_it_has_been_blocked() {
            let blocked = |state_at| said(AgentState::Blocked, state_at, Some(NOON));

            assert_eq!(blocked(Some("2026-12-25T11:57:30Z")), "blocked 2m");
            assert_eq!(blocked(Some("2026-12-25T11:59:30Z")), "blocked");
            assert_eq!(blocked(None), "blocked");
        }

        #[test]
        fn should_say_nothing_before_it_prints() {
            assert_eq!(said(AgentState::Idle, None, None), "");
        }

        #[test]
        fn should_say_now_for_a_time_still_to_come() {
            let ahead = said(AgentState::Idle, None, Some("2026-12-25T12:00:30Z"));

            assert_eq!(ahead, "now");
        }
    }

    mod until_next_time {
        use super::*;

        fn left(active_at: &str) -> Option<Duration> {
            let pane = Pane {
                active_at: Some(active_at.into()),
                ..claude()
            };
            until_next_time(&pane, at(NOON))
        }

        #[test]
        fn should_wait_for_the_minute_then_the_hour_to_turn() {
            assert_eq!(left("2026-12-25T11:59:20Z"), Some(Duration::from_secs(20)));
            assert_eq!(left("2026-12-25T11:57:50Z"), Some(Duration::from_secs(50)));
            assert_eq!(
                left("2026-12-25T10:30:00Z"),
                Some(Duration::from_secs(30 * 60))
            );
        }

        #[test]
        fn should_not_wait_with_no_time_to_say() {
            assert_eq!(until_next_time(&claude(), at(NOON)), None);
        }
    }

    mod frame {
        use super::*;

        const PLACE: Place = Place { x: 100., y: 50. };

        fn frame(zoom: f64) -> Frame {
            Frame::card(PLACE, false, Camera { x: 0., y: 0., zoom })
        }

        #[test]
        fn should_draw_a_card_at_its_normal_size_in_the_middle_of_its_node() {
            // The node shows 360×235.2px at (60, 30).
            let frame = frame(0.6);

            assert_eq!(frame.scale, 1.);
            assert!(
                (frame.bounds.origin.x - px(112.)).abs() < px(0.01),
                "{frame:?}"
            );
            assert!(
                (frame.bounds.origin.y - px(93.1)).abs() < px(0.01),
                "{frame:?}"
            );
        }

        #[test]
        fn should_draw_a_live_terminal_over_all_of_its_node() {
            let frame = Frame::live(
                PLACE,
                Camera {
                    x: 0.,
                    y: 0.,
                    zoom: 1.5,
                },
            );

            assert_eq!(frame.bounds.origin, gpui::point(px(150.), px(75.)));
            assert_eq!(frame.bounds.size, size(px(900.), px(588.)));
            // Its ports are level with its header, which keeps its size.
            assert_eq!(frame.ports.center().y, px(75. + 18.));
        }

        #[test]
        fn should_draw_an_orchestrators_larger_and_never_wider_than_its_node() {
            let camera = |zoom| Camera { x: 0., y: 0., zoom };
            let frame = |zoom| Frame::card(PLACE, true, camera(zoom));

            assert_eq!(frame(0.6).bounds.size, size(px(320.), px(135.)));
            assert_eq!(frame(0.6).scale, 1.);
            // The node shows 300px wide: another agent's card still fits it.
            assert!((frame(0.5).bounds.size.width - px(300.)).abs() < px(0.01));
            assert!((frame(0.5).scale - 300. / 320.).abs() < 1e-4);
            assert_eq!(Frame::card(PLACE, false, camera(0.5)).scale, 1.);
        }

        #[test]
        fn should_shrink_a_card_to_its_nodes_width() {
            // The node shows 120×78.4px at (20, 10).
            let frame = frame(0.2);

            assert!((frame.scale - 120. / WIDTH).abs() < 1e-4);
            assert!(
                (frame.bounds.origin.x - px(20.)).abs() < px(0.01),
                "{frame:?}"
            );
        }
    }
}
