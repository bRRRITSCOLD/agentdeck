//! What the detail panel's two forms are made of (spec §15), Penpot "Canvas" → `DetailPanel`:
//! an agent's ([`AgentPanel`](super::agent_panel::AgentPanel)) and a channel's
//! ([`ChannelPanel`](super::channel_panel::ChannelPanel)).

use agentdeck_client::types::Pane;
use agentdeck_core::{ChannelRole, PaneId};
use brrritscold_core_gpui::{
    ActiveTheme as _, Button, ButtonSize, ButtonVariant, DropdownMenu, DropdownMenuAlign,
    DropdownMenuContent, DropdownMenuItem, Icon, IconName, Separator, StateDotState,
};
use brrritscold_core_gpui_tokens::primitive::{font_size, font_weight, line_height, space};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, ClickEvent, Div, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, RenderOnce, SharedString, Styled as _, Window, div, px, relative,
};

use super::card;
use super::places::Node;
use super::view::ChannelAction;
use crate::state_dot;

/// How wide the panel is. Raw in Penpot too: no sizing token is 340px.
pub const WIDTH: Pixels = px(340.);

/// How tall a row of the panel is, a section's title with a button included.
const ROW: Pixels = space::S8;

/// The icons beside `xs` text.
const SMALL_ICON: Pixels = px(12.);

/// What a panel asks of the canvas it is beside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelEvent {
    /// Close the panel.
    Close,
    /// Give the canvas the keyboard: Escape in the box.
    Leave,
    /// Select this node instead.
    Select(Node),
    /// Show this agent's live terminal.
    Focus(PaneId),
    /// What the channel's menu picked.
    Channel(ChannelAction),
}

/// An agent of the Workspace, or a shell that hosted one, as a channel lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    /// Its pane.
    pub pane: PaneId,
    /// What it is called; `None` for a shell hosting no agent now, which has no card.
    pub agent: Option<SharedString>,
    /// Its state.
    pub state: StateDotState,
}

impl Listed {
    /// `pane` as it was last heard of.
    pub fn of(pane: &Pane) -> Listed {
        Listed {
            pane: pane.id,
            agent: card::agent(pane).map(|agent| card::name(pane, agent)),
            state: state_dot::of(pane.state, pane.exit_code),
        }
    }
}

/// The panel, empty: `card`, `space.1` apart, padded `space.3` above and below and `space.2`
/// at the sides.
pub fn frame(cx: &App) -> Div {
    let s = cx.theme().semantic();
    div()
        .debug_selector(|| "detail panel".into())
        .flex_none()
        .w(WIDTH)
        .h_full()
        .min_h_0()
        .flex()
        .flex_col()
        .gap(space::S1)
        .py(space::S3)
        .px(space::S2)
        .bg(s.card)
        .line_height(relative(line_height::NORMAL))
        .text_size(font_size::SM)
        .text_color(s.foreground)
}

/// Penpot `Header`: `mark`, `name` and what comes `after` it, then `buttons` and the one that
/// closes the panel, which runs `close`.
pub fn header(
    mark: impl IntoElement,
    name: SharedString,
    after: impl IntoElement,
    buttons: impl IntoElement,
    close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .flex_none()
        .h(space::S10)
        .px(space::S2)
        .flex()
        .items_center()
        .gap(space::S2)
        .child(div().flex_none().child(mark))
        .child(title(name).debug_selector(|| "panel title".into()))
        .child(div().flex_none().child(after))
        .child(div().flex_1())
        .child(buttons)
        .child(
            div()
                .debug_selector(|| "close panel".into())
                .flex_none()
                .child(
                    Button::new("close-panel")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::IconSm)
                        .icon(IconName::X)
                        .on_click(close),
                ),
        )
}

/// `text` in `sm`, medium, cut short when there is no room.
pub fn title(text: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .truncate()
        .text_size(font_size::SM)
        .font_weight(font_weight::MEDIUM)
        .child(text.into())
}

/// `text` in `xs`, `muted-foreground`.
pub fn note_text(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .whitespace_nowrap()
        .text_size(font_size::XS)
        .text_color(cx.theme().semantic().muted_foreground)
        .child(text.into())
}

/// What a section says when it lists nothing.
pub fn nothing(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .px(space::S2)
        .py(space::S1)
        .text_size(font_size::XS)
        .text_color(cx.theme().semantic().muted_foreground)
        .child(text.into())
}

/// A section's title, with the button that adds to what it lists, if it has one.
pub fn section(name: impl Into<SharedString>, add: Option<AnyElement>, cx: &App) -> Div {
    div()
        .flex_none()
        .px(space::S2)
        .flex()
        .items_center()
        .gap(space::S2)
        .text_color(cx.theme().semantic().foreground)
        .map(|section| match add.is_some() {
            true => section.h(ROW),
            false => section.py(space::S1),
        })
        .child(title(name).flex_1())
        .children(add)
}

/// The rule between two sections.
pub fn rule() -> Div {
    div().flex_none().child(Separator::new())
}

/// One line of a section.
pub fn row() -> Div {
    div()
        .flex_none()
        .h(ROW)
        .pl(space::S2)
        .flex()
        .items_center()
        .gap(space::S2)
}

/// A row's ghost xs button reading `label`; tests find it as `selector`.
pub fn row_button(
    id: String,
    label: &'static str,
    selector: String,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .debug_selector(move || selector.clone())
        .flex_none()
        .child(
            Button::new(SharedString::from(id))
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Xs)
                .label(label)
                .on_click(on_click),
        )
}

/// The `+` that lists `choices`, each telling `pick` its value; dimmed with none to pick.
pub fn add_menu<T: Copy + 'static>(
    id: &'static str,
    choices: Vec<(SharedString, T)>,
    pick: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let trigger = Button::new(SharedString::from(format!("{id}-trigger")))
        .variant(ButtonVariant::Ghost)
        .size(ButtonSize::IconXs)
        .icon(IconName::Plus)
        .disabled(choices.is_empty());
    let button = match choices.is_empty() {
        true => trigger.into_any_element(),
        false => {
            let content = (choices.into_iter()).fold(
                DropdownMenuContent::new(),
                |content, (label, value)| {
                    let pick = pick.clone();
                    let item = DropdownMenuItem::new(label);
                    content.item(item.on_click(move |_, window: &mut Window, cx: &mut App| {
                        pick(value, window, cx);
                    }))
                },
            );
            DropdownMenu::new(id)
                .align(DropdownMenuAlign::End)
                .trigger(trigger)
                .content(content)
                .into_any_element()
        }
    };
    div()
        .debug_selector(move || id.into())
        .flex_none()
        .child(button)
        .into_any_element()
}

/// `icon` beside `text`, where an agent works: its folder or its branch.
pub fn place(icon: IconName, text: impl Into<SharedString>, cx: &App) -> Div {
    let text = text.into();
    let selector = text.clone();
    div()
        .debug_selector(move || format!("place {selector}"))
        .min_w_0()
        .flex()
        .items_center()
        .gap(space::S1_5)
        .text_color(cx.theme().semantic().muted_foreground)
        .child(div().flex_none().child(Icon::new(icon).size(SMALL_ICON)))
        .child(note_text(text, cx).min_w_0().truncate())
}

/// "4 members", "1 member".
pub fn members(count: usize) -> SharedString {
    match count {
        1 => "1 member".into(),
        count => format!("{count} members").into(),
    }
}

/// A channel an agent is in, and what it is there: Penpot `agentdeck / canvas/ChannelChip`.
#[derive(IntoElement, Debug, Clone, PartialEq, Eq)]
pub struct ChannelChip {
    /// The channel's name.
    pub name: SharedString,
    /// The agent's role in it.
    pub role: ChannelRole,
}

impl RenderOnce for ChannelChip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let s = cx.theme().semantic();
        let name = self.name.clone();
        div()
            .debug_selector(move || format!("chip {name}"))
            .min_w_0()
            .flex()
            .items_center()
            .gap(space::S1)
            .px(space::S2)
            .py(space::S0_5)
            .rounded(s.radius_md)
            .bg(s.secondary)
            .line_height(relative(line_height::NORMAL))
            .text_size(font_size::XS)
            .text_color(s.secondary_foreground)
            .child(
                div()
                    .flex_none()
                    .child(Icon::new(IconName::Hash).size(SMALL_ICON)),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(font_weight::MEDIUM)
                    .child(self.name),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(s.muted_foreground)
                    .child(self.role.as_str()),
            )
    }
}
