//! A channel's hub on the canvas (spec §15), Penpot's `agentdeck / canvas/ChannelHub`: `#`, its
//! name and how many members it has. A paused one says so below, with Resume.

use agentdeck_client::types::Channel;
use agentdeck_core::ChannelRole;
use brrritscold_core_gpui::{ActiveTheme as _, Icon, IconName};
use brrritscold_core_gpui_tokens::primitive::{
    font_family, font_size, font_weight, line_height, space,
};
use gpui::{
    App, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Rems,
    RenderOnce, SharedString, Size, Styled as _, TextRun, Window, div, font, px, relative, size,
};

/// The `#`'s size. Raw in Penpot too: an icon beside `sm` text.
const HASH: Pixels = px(14.);

/// A hub's height: a line of `sm` text with `space.1-5` above and below.
const HEIGHT: Pixels = px(33.);

/// What rings a hub.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Ring {
    /// Nothing but its border.
    #[default]
    Plain,
    /// It is selected, or an edge being drawn would join it.
    Selected,
    /// It is paused.
    Paused,
}

/// A hub as it draws.
#[derive(IntoElement)]
pub struct HubPill {
    name: SharedString,
    members: usize,
    size: Size<Pixels>,
    scale: f32,
    ring: Ring,
}

/// The size the hub of a channel called `name` with `members` has at its normal size.
pub fn normal_size(name: &str, members: usize, window: &Window) -> Size<Pixels> {
    let wide = |text: String, text_size: Rems, weight: FontWeight| {
        let mut font = font(font_family::SANS.family);
        font.weight = weight;
        font.fallbacks = Some(font_family::SANS.font_fallbacks());
        let run = TextRun {
            len: text.len(),
            font,
            color: Default::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let text_size = text_size.to_pixels(window.rem_size());
        let line = (window.text_system()).shape_line(text.into(), text_size, &[run], None);
        line.width()
    };
    let text = wide(name.to_owned(), font_size::SM, font_weight::MEDIUM)
        + wide(members.to_string(), font_size::XS, font_weight::NORMAL);
    let width = space::S3 * 2. + HASH + space::S1_5 * 2. + text;
    size(width.ceil(), HEIGHT)
}

impl HubPill {
    /// The hub of a channel called `name` with `members`, `size` big, which is `scale` of its
    /// normal size.
    pub fn new(
        name: impl Into<SharedString>,
        members: usize,
        size: Size<Pixels>,
        scale: f32,
    ) -> Self {
        HubPill {
            name: name.into(),
            members,
            size,
            scale,
            ring: Ring::default(),
        }
    }

    /// Ringed as `ring` says.
    pub fn ring(mut self, ring: Ring) -> Self {
        self.ring = ring;
        self
    }
}

impl RenderOnce for HubPill {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let s = cx.theme().semantic();
        let scale = self.scale;
        let text = |size: Rems| Rems(size.0 * scale);
        let (ring, color) = match self.ring {
            Ring::Plain => (px(1.), s.border),
            Ring::Selected => (px(2.), s.foreground),
            Ring::Paused => (px(2.), s.warning),
        };
        div()
            .w(self.size.width)
            .h(self.size.height)
            .flex()
            .items_center()
            .justify_center()
            .gap(space::S1_5 * scale)
            .rounded(s.radius_xl * scale)
            .border(ring)
            .border_color(color)
            .bg(s.secondary)
            .line_height(relative(line_height::NORMAL))
            .whitespace_nowrap()
            .text_color(s.foreground)
            .child(
                div()
                    .flex_none()
                    .child(Icon::new(IconName::Hash).size(HASH * scale)),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(text(font_size::SM))
                    .font_weight(font_weight::MEDIUM)
                    .child(self.name),
            )
            .child(
                div()
                    .debug_selector({
                        let members = self.members;
                        move || format!("hub members {members}")
                    })
                    .flex_none()
                    .text_size(text(font_size::XS))
                    .text_color(s.muted_foreground)
                    .child(self.members.to_string()),
            )
    }
}

/// What a paused `channel`'s hub says below it: "Paused · 3 held".
pub fn paused_note(channel: &Channel) -> String {
    match channel.held {
        0 => "Paused".to_owned(),
        held => format!("Paused · {held} held"),
    }
}

/// What dropping the agent, which has `role` in `channel` now, on its hub does, as its tooltip
/// says: "Join #review as member".
pub fn join_hint(channel: &str, role: Option<ChannelRole>, joins: ChannelRole) -> String {
    match role == Some(joins) {
        true => format!("Already in #{channel} as {joins}"),
        false => format!("Join #{channel} as {joins}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overview::fixtures::{channel, id};

    mod paused_note {
        use super::*;

        #[test]
        fn should_count_the_posts_held_once_there_are_any() {
            let held = |held| Channel {
                held,
                ..channel(5, id(1), "impl", true)
            };

            assert_eq!(paused_note(&held(0)), "Paused");
            assert_eq!(paused_note(&held(3)), "Paused · 3 held");
        }
    }

    mod join_hint {
        use super::*;

        #[test]
        fn should_say_what_a_drop_makes_the_agent() {
            let (member, listener) = (ChannelRole::Member, ChannelRole::Listener);

            assert_eq!(join_hint("review", None, member), "Join #review as member");
            assert_eq!(
                join_hint("review", Some(member), listener),
                "Join #review as listener"
            );
            assert_eq!(
                join_hint("review", Some(member), member),
                "Already in #review as member"
            );
        }
    }
}
