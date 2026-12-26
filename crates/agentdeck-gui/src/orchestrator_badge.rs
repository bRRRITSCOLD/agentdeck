//! The Penpot part `agentdeck / canvas/OrchestratorBadge`: a crown and "orchestrator", after the
//! name of an agent marked as one (spec §16).

use brrritscold_core_gpui::{ActiveTheme as _, Icon, IconName};
use brrritscold_core_gpui_tokens::primitive::{font_size, font_weight, line_height, space};
use gpui::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, Rems, RenderOnce, Styled as _,
    Window, div, relative,
};

/// The badge; tests find it as `orchestrator badge`.
#[derive(IntoElement)]
pub struct OrchestratorBadge {
    scale: f32,
}

impl OrchestratorBadge {
    /// It at its normal size.
    pub fn new() -> Self {
        OrchestratorBadge { scale: 1. }
    }

    /// It at `scale` of that, as the card it is on.
    pub fn scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }
}

impl RenderOnce for OrchestratorBadge {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let s = cx.theme().semantic();
        let scale = self.scale;
        div()
            .debug_selector(|| "orchestrator badge".into())
            .flex_none()
            .flex()
            .items_center()
            .gap(space::S1 * scale)
            .px(space::S2 * scale)
            .py(space::S0_5 * scale)
            .rounded(s.radius_md * scale)
            .bg(s.secondary)
            .text_size(Rems(font_size::XS.0 * scale))
            .font_weight(font_weight::MEDIUM)
            .line_height(relative(line_height::NORMAL))
            .whitespace_nowrap()
            .text_color(s.secondary_foreground)
            .child(
                Icon::new(IconName::Crown)
                    .size(space::S3 * scale)
                    .text_color(s.foreground),
            )
            .child("orchestrator")
    }
}
