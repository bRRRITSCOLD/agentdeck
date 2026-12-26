//! A context menu: a dropdown menu's rows opened at the pointer by a right-click (spec §15).
//! core-gpui has only the dropdown menu, which opens from its button, so this stays here until
//! one is promoted through core-react.

use brrritscold_core_gpui::{
    ActiveTheme as _, DropdownMenuContent, DropdownMenuItem, DropdownMenuItemVariant,
    DropdownMenuSeparator,
};
use brrritscold_core_gpui_tokens::primitive::{shadow, space};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, BoxShadow, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Pixels, Point, Render, Styled as _, Window,
    anchored, deferred, div, point, px,
};
use gpui_base::actions::{Cancel, Confirm, SelectDown, SelectUp};

use crate::keymap;

/// One item of a menu, doing `A`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item<A> {
    /// What it reads.
    pub label: &'static str,
    /// What it does.
    pub action: A,
    /// Whether it is the destructive one, below a separator.
    pub destructive: bool,
    /// Whether it can't be picked now.
    pub disabled: bool,
}

impl<A> Item<A> {
    /// An item reading `label`.
    pub const fn new(label: &'static str, action: A) -> Self {
        Item {
            label,
            action,
            destructive: false,
            disabled: false,
        }
    }

    /// An item reading `label` that ends something, below a separator.
    pub const fn destructive(label: &'static str, action: A) -> Self {
        Item {
            label,
            action,
            destructive: true,
            disabled: false,
        }
    }

    /// The item, dimmed and dead while `disabled`.
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    fn row(&self) -> DropdownMenuItem {
        DropdownMenuItem::new(self.label)
            .variant(match self.destructive {
                true => DropdownMenuItemVariant::Destructive,
                false => DropdownMenuItemVariant::Default,
            })
            .disabled(self.disabled)
    }
}

/// `items` as a dropdown menu's content, each telling `pick` its action.
pub fn dropdown<A: Copy + 'static>(
    items: &[Item<A>],
    pick: impl Fn(A, &mut Window, &mut App) + Clone + 'static,
) -> DropdownMenuContent {
    (items.iter()).fold(DropdownMenuContent::new(), |content, item| {
        let (pick, action) = (pick.clone(), item.action);
        let content = match item.destructive {
            true => content.separator(DropdownMenuSeparator::new()),
            false => content,
        };
        content.item(
            (item.row()).on_click(move |_, window: &mut Window, cx: &mut App| {
                pick(action, window, cx);
            }),
        )
    })
}

/// The menu closed, having picked an action or none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Closed<A>(pub Option<A>);

/// An open context menu. It takes the keyboard; whoever opened it takes it back on [`Closed`].
pub struct ContextMenu<A: Copy + 'static> {
    items: Vec<Item<A>>,
    at: Point<Pixels>,
    highlighted: Option<usize>,
    focus: FocusHandle,
}

impl<A: Copy + 'static> EventEmitter<Closed<A>> for ContextMenu<A> {}

impl<A: Copy + 'static> ContextMenu<A> {
    /// A menu of `items` with its corner at `at`, in the window.
    pub fn new(items: Vec<Item<A>>, at: Point<Pixels>, cx: &mut Context<Self>) -> Self {
        ContextMenu {
            items,
            at,
            highlighted: None,
            focus: cx.focus_handle(),
        }
    }

    fn highlight(&mut self, item: usize, cx: &mut Context<Self>) {
        if self.items[item].disabled {
            return;
        }
        if self.highlighted != Some(item) {
            self.highlighted = Some(item);
            cx.notify();
        }
    }

    /// Highlights the item that can be picked `step` along from the one highlighted, wrapping
    /// around.
    fn step(&mut self, step: isize, cx: &mut Context<Self>) {
        let can: Vec<usize> = (0..self.items.len())
            .filter(|item| !self.items[*item].disabled)
            .collect();
        if can.is_empty() {
            return;
        }
        let at = (self.highlighted).and_then(|item| can.iter().position(|other| *other == item));
        let to = match at {
            Some(at) => (at as isize + step).rem_euclid(can.len() as isize) as usize,
            None if step > 0 => 0,
            None => can.len() - 1,
        };
        self.highlight(can[to], cx);
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if let Some(item) = self.highlighted {
            cx.emit(Closed(Some(self.items[item].action)));
        }
    }
}

impl<A: Copy + 'static> Focusable for ContextMenu<A> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl<A: Copy + 'static> Render for ContextMenu<A> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = cx.theme().semantic();
        // The dropdown menu's surface: `rounded-md bg-popover p-1 shadow-md ring-1
        // ring-foreground/10`, and its `min-w-32`.
        let mut shadows = vec![BoxShadow {
            color: s.foreground.opacity(0.1),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.),
            inset: false,
        }];
        shadows.extend_from_slice(shadow::MD);
        let rows = self.items.iter().enumerate().map(|(at, item)| {
            let fill = match item.destructive {
                true => s.destructive_background,
                false => s.accent,
            };
            let label = item.label;
            let row = div()
                .debug_selector(move || format!("menu {label}"))
                .rounded(s.radius_sm)
                .when(self.highlighted == Some(at), |row| row.bg(fill))
                .on_mouse_move(cx.listener(move |menu, _, _, cx| menu.highlight(at, cx)))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |menu, _, _, cx| {
                        if !menu.items[at].disabled {
                            menu.highlight(at, cx);
                            menu.confirm(cx);
                        }
                    }),
                )
                .child(item.row());
            div()
                .when(item.destructive, |row| {
                    row.child(DropdownMenuSeparator::new())
                })
                .child(row)
        });
        deferred(
            anchored()
                .position(self.at)
                .snap_to_window_with_margin(space::S1)
                .child(
                    div()
                        .debug_selector(|| "context menu".into())
                        .key_context(keymap::CONTEXT_MENU)
                        .track_focus(&self.focus)
                        .occlude()
                        .on_action(cx.listener(|menu, _: &SelectDown, _, cx| menu.step(1, cx)))
                        .on_action(cx.listener(|menu, _: &SelectUp, _, cx| menu.step(-1, cx)))
                        .on_action(cx.listener(|menu, _: &Confirm, _, cx| menu.confirm(cx)))
                        .on_action(cx.listener(|_, _: &Cancel, _, cx| cx.emit(Closed(None))))
                        .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(Closed(None))))
                        .flex()
                        .flex_col()
                        .min_w(space::S32)
                        .rounded(s.radius_md)
                        .bg(s.popover)
                        .p(space::S1)
                        .text_color(s.popover_foreground)
                        .shadow(shadows)
                        .children(rows),
                ),
        )
        .with_priority(1)
    }
}
