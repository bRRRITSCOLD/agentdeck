//! The Penpot part `Rollup`: "3 working" and "1 blocked", each with its mark and left out at 0. The
//! top bar counts a Workspace's agents with it (spec §15), an orchestrator's card its workers
//! (§16).

use brrritscold_core_gpui::{ActiveTheme as _, StateDotState};
use brrritscold_core_gpui_tokens::primitive::{font_size, space};
use gpui::{App, InteractiveElement as _, IntoElement, ParentElement as _, Rems, Styled as _, div};

use crate::overview::AgentCounts;
use crate::state_dot;

/// `agents` at `scale` of its normal size; tests find each count by what it says.
pub fn rollup(agents: AgentCounts, scale: f32, cx: &App) -> impl IntoElement + use<> {
    let count = |name: &'static str, state: StateDotState, count: usize| {
        (count > 0).then(|| {
            div()
                .debug_selector(move || format!("{count} {name}"))
                .flex()
                .items_center()
                .gap(space::S1_5 * scale)
                .child(state_dot::scaled(state, scale, cx))
                .child(format!("{count} {name}"))
        })
    };
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(space::S3 * scale)
        .text_size(Rems(font_size::XS.0 * scale))
        .text_color(cx.theme().semantic().muted_foreground)
        .children(count("working", StateDotState::Working, agents.working))
        .children(count("blocked", StateDotState::Blocked, agents.blocked))
}
