//! The Pull requests view's table (spec §11), Penpot "Screens · Main" → "Pull requests": a
//! row per pull request and a header per Repository group. A row is Penpot's `PrRow`
//! (`wide`): the PR's state icon, its title, its reference, a draft badge, its checks and
//! review, and its `…` menu. Only the reference is a link, to the PR on GitHub. A group header
//! is Penpot's `GroupHeader` followed by who links the Repository: each Workspace by name, a
//! link to its Pull requests, or "Not in a workspace".
//!
//! A Finished row is drawn as any other: its state icon shows GitHub's state, merged, closed,
//! or open for one past the age cutoff (Penpot "Pull requests · show finished").
//!
//! In Select mode (spec §11, Pull requests view → Select mode) the columns, each group header
//! and each row start with their `Select` layer: a checkbox, or its space where there is
//! nothing to pick. A click anywhere on a row that can be picked, but on its reference and its
//! `…` menu, toggles it. A row whose PR failed to close is marked after its title, with why on
//! hover.
//!
//! The fixed column widths are [`Columns`]'. The table has no column to drop: the window's
//! least width is derived from it in Select mode, so it fits whole.

use std::rc::Rc;

use agentdeck_client::types::PullRequest;
use agentdeck_core::{PrState, ReviewState, WorkspaceId, Yours};
use brrritscold_core_gpui::{
    ActiveTheme as _, Badge, BadgeVariant, Icon, IconName, Tooltip, TooltipContent,
};
use brrritscold_core_gpui_tokens::primitive::{font_size, font_weight, space};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, ClickEvent, Div, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, px,
};

use crate::table::{self, Columns, ReviewCell, RowParts, SelectCell, UNREACHABLE};

/// What a click on a row does in Select mode: toggle it.
pub type OnToggle = Box<dyn Fn(&mut Window, &mut App) + 'static>;

/// What a Repository group's header says in place of the Workspaces linking it, while none
/// does (archived ones link nothing).
pub const NOT_IN_A_WORKSPACE: &str = "Not in a workspace";

/// What an Unreachable Repository's group header says in place of the Workspaces linking it
/// (spec §11; Penpot "Screens · Main" → "Pull requests · unreachable repository").
pub const UNREACHABLE_REPOSITORY: &str = "Unreachable: can't sync, PRs may be out of date";

/// The table's least width: every column, the title at its least, the `space.3` gaps and the
/// rows' `space.2` padding, and with `select` the `Select` layer's. Narrower than any window
/// the sidebar leaves room for.
pub fn min_width(select: bool) -> Pixels {
    let select = select.then_some(Columns::SELECT);
    let widths: Vec<Pixels> = select
        .into_iter()
        .chain([
            Columns::ICON,
            Columns::TITLE_MIN,
            Columns::PR,
            Columns::DRAFT,
            Columns::CHECKS,
            Columns::REVIEW,
            Columns::MENU,
        ])
        .collect();
    let sum = widths.iter().fold(px(0.), |sum, width| sum + *width);
    sum + space::S3 * (widths.len() as f32 - 1.) + space::S2 * 2.
}

/// Penpot `Columns` as the Pull requests view names them: `select` in Select mode (the
/// select-all), the icon's slot, Title, PR, the draft badge's slot, Checks and Review, then the
/// `Menu` layer's space. Tests find a named column as `pr column <name>`.
pub fn columns(select: SelectCell, cx: &App) -> Div {
    let s = cx.theme().semantic();
    let name = |width: Option<Pixels>, text: &'static str| {
        let cell = match width {
            Some(width) => table::cell(width),
            None => div().flex_1().min_w(Columns::TITLE_MIN),
        };
        cell.debug_selector(move || format!("pr column {text}"))
            .child(text)
    };
    div()
        .flex()
        .flex_none()
        .gap(space::S3)
        .px(space::S2)
        .text_size(font_size::XS)
        .font_weight(font_weight::MEDIUM)
        .text_color(s.muted_foreground)
        .children(select.slot())
        .child(name(Some(Columns::ICON), ""))
        .child(name(None, "Title"))
        .child(name(Some(Columns::PR), "PR"))
        .child(name(Some(Columns::DRAFT), ""))
        .child(name(Some(Columns::CHECKS), "Checks"))
        .child(name(Some(Columns::REVIEW), "Review"))
        .child(table::cell(Columns::MENU))
}

/// A Workspace linking a group's Repository, as its header names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Linker {
    /// The Workspace.
    pub id: WorkspaceId,
    /// Its name.
    pub name: SharedString,
}

/// What a click on a Workspace's name in a group header does: open that Workspace's Pull
/// requests.
pub type OnWorkspace = Rc<dyn Fn(WorkspaceId, &mut Window, &mut App) + 'static>;

/// A Repository group's header: Penpot's `GroupHeader` (its `select` in Select mode, a
/// chevron, `label` and a count badge of its PRs), which runs `on_toggle` when clicked but for
/// its checkbox, then, `space.2` after it in sm `muted-foreground`, who links the Repository:
/// each Workspace in `workspaces` by name, `·` apart, a link to its Pull requests that runs
/// `on_workspace` (underlined on hover, as a PR's reference), or [`NOT_IN_A_WORKSPACE`] with
/// none; [`UNREACHABLE_REPOSITORY`] instead of either while `unreachable`. Then, pushed right
/// into the rows' `Menu` column, its `menu`. `key` names it: tests find it as `group <key>`,
/// its workspaces as `group workspaces <key>`, each one's link as `workspace link <key>
/// <name>`, and the Unreachable words as `group unreachable <key>`.
#[allow(clippy::too_many_arguments)]
pub fn group_header(
    key: SharedString,
    label: SharedString,
    count: usize,
    collapsed: bool,
    select: SelectCell,
    workspaces: &[Linker],
    unreachable: bool,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_workspace: OnWorkspace,
    menu: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    let s = cx.theme().semantic();
    let selector = key.clone();
    let names = div()
        .debug_selector(move || format!("group workspaces {selector}"))
        .flex()
        .flex_1()
        .min_w_0()
        .text_size(font_size::SM)
        .text_color(s.muted_foreground);
    let names = match workspaces {
        _ if unreachable => {
            let selector = format!("group unreachable {key}");
            names.child(
                div()
                    .debug_selector(move || selector)
                    .min_w_0()
                    .truncate()
                    .child(UNREACHABLE_REPOSITORY),
            )
        }
        [] => names.child(NOT_IN_A_WORKSPACE),
        workspaces => names.children(workspaces.iter().enumerate().flat_map(|(ix, w)| {
            let id = w.id;
            let on_workspace = on_workspace.clone();
            let selector = format!("workspace link {key} {}", w.name);
            let link = div()
                .id(SharedString::from(format!("workspace-link-{key}-{id}")))
                .debug_selector(move || selector)
                .flex_none()
                .whitespace_nowrap()
                .cursor_pointer()
                .hover(|style| style.underline())
                .on_click(move |_, window, cx| on_workspace(id, window, cx))
                .child(w.name.clone())
                .into_any_element();
            let dot = (ix > 0).then(|| {
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .child("\u{a0}·\u{a0}")
                    .into_any_element()
            });
            dot.into_iter().chain([link])
        })),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(space::S2)
        .child(table::group_header(
            key, label, count, collapsed, select, on_toggle, cx,
        ))
        .child(names)
        // Penpot `Group`: its `Menu` sits where the rows' does, `space.2` in from the right.
        .children(menu.map(|menu| div().flex_none().pr(space::S2).child(menu)))
        .into_any_element()
}

/// The PR's state icon and its colour (spec §11, PR state):
/// open is `GitPullRequest` in `foreground`, or `GitPullRequestDraft` in `muted-foreground`
/// while a draft; merged is `GitMerge` in `merged`; closed is `GitPullRequestClosed` in
/// `destructive`.
fn state_icon(pr: &PullRequest, cx: &App) -> (IconName, Hsla) {
    let s = cx.theme().semantic();
    match (pr.state, pr.draft) {
        (PrState::Open, false) => (IconName::GitPullRequest, s.foreground),
        (PrState::Open, true) => (IconName::GitPullRequestDraft, s.muted_foreground),
        (PrState::Merged, _) => (IconName::GitMerge, s.merged),
        (PrState::Closed, _) => (IconName::GitPullRequestClosed, s.destructive),
    }
}

/// The row's title, sm `foreground`, wrapping. It is no link. A PR the GitHub sign-in can't
/// see shows [`UNREACHABLE`] above it on hover (Penpot "Pull requests · unreachable PR"). With
/// an `error`, why its PR didn't close, the close error mark follows it `space.1-5` after, and
/// hovering either shows the error above them (Penpot "Pull requests · partial failure"). Tests find
/// it as `pr title <reference>`, the mark as `pr close error <reference>`.
fn title(
    pr: &PullRequest,
    key: &SharedString,
    error: Option<SharedString>,
    cx: &App,
) -> AnyElement {
    let selector = key.clone();
    let title = div()
        .id(SharedString::from(format!("pr-title-{key}")))
        .debug_selector(move || format!("pr title {selector}"))
        .min_w_0()
        .text_size(font_size::SM)
        .text_color(cx.theme().semantic().foreground)
        .child(pr.title.clone());
    if let Some(error) = error {
        let marked = div()
            .flex()
            .items_center()
            .gap(space::S1_5)
            .min_w_0()
            .child(title)
            .child(table::close_error_mark(format!("pr close error {key}"), cx));
        // As a column, the tooltip's text takes the surface's `max-w-xs` and wraps inside it.
        return Tooltip::new(SharedString::from(format!("pr-close-error-{key}")))
            .trigger(div().min_w_0().child(marked))
            .content(TooltipContent::new(error).flex_col())
            .into_any_element();
    }
    if !pr.unreachable {
        return title.into_any_element();
    }
    Tooltip::new(SharedString::from(format!("pr-unreachable-{key}")))
        .trigger(div().min_w_0().child(title))
        .content(TooltipContent::new(UNREACHABLE).flex_col())
        .into_any_element()
}

/// The row's reference, `#<number>` in sm `muted-foreground`: the one link on the row,
/// underlined on hover, which runs `on_open` and never toggles the row. Tests find it as
/// `pr link <reference>`.
fn reference(
    pr: &PullRequest,
    key: &SharedString,
    on_open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let selector = key.clone();
    div()
        .id(SharedString::from(format!("pr-link-{key}")))
        .debug_selector(move || format!("pr link {selector}"))
        .min_w_0()
        .truncate()
        .cursor_pointer()
        .text_size(font_size::SM)
        .text_color(cx.theme().semantic().muted_foreground)
        .hover(|style| style.underline())
        .on_click(on_open)
        .child(format!("#{}", pr.number))
        .into_any_element()
}

/// `cell` with a press inside it kept from the row, so a click there doesn't toggle the row
/// in Select mode.
fn kept(cell: Div) -> Div {
    cell.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// Penpot `PrRow` (`wide`) as the Pull requests view draws a PR: its `Select` layer in
/// Select mode, state icon, title, reference, draft badge, checks, review and `Menu` layer
/// (`parts`), `space.3` apart, padded `space.2`, at half opacity while the GitHub sign-in can't
/// see it. A click on the reference runs `on_open`; with `on_toggle` (Select mode, a row that
/// can be picked) a click anywhere else but the menu runs it; otherwise nothing else on the
/// row reacts to a click but the menu. Tests find the row as `pr <reference>` and a cell as
/// `<column> <reference>`.
pub fn row(
    pr: &PullRequest,
    parts: RowParts,
    on_open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_toggle: Option<OnToggle>,
    cx: &App,
) -> AnyElement {
    let s = cx.theme().semantic();
    let key = SharedString::from(pr.reference.to_string());
    let (icon, icon_color) = state_icon(pr, cx);
    let selector = key.clone();
    let checks = key.clone();
    let review = key.clone();
    let RowParts {
        select,
        menu,
        error,
    } = parts;
    div()
        .id(SharedString::from(format!("pr-row-{key}")))
        .debug_selector(move || format!("pr {selector}"))
        .flex()
        .flex_none()
        .items_center()
        .gap(space::S3)
        .p(space::S2)
        .rounded(s.radius_md)
        .when(pr.unreachable, |row| row.opacity(0.5))
        .when_some(on_toggle, |row, toggle| {
            row.cursor_pointer()
                .on_click(move |_, window, cx| toggle(window, cx))
        })
        .children(select.slot())
        .child(
            table::cell(Columns::ICON)
                .justify_center()
                .child(Icon::new(icon).size(px(14.)).text_color(icon_color)),
        )
        .child(
            div()
                .flex_1()
                .min_w(Columns::TITLE_MIN)
                .flex()
                .items_center()
                .child(title(pr, &key, error, cx)),
        )
        .child(
            table::cell(Columns::PR)
                .child(kept(div().min_w_0()).child(reference(pr, &key, on_open, cx))),
        )
        .child(table::cell(Columns::DRAFT).when(pr.draft, |c| {
            c.child(Badge::new().variant(BadgeVariant::Outline).label("draft"))
        }))
        .child(
            table::cell(Columns::CHECKS)
                .debug_selector(move || format!("checks {checks}"))
                .when_some(pr.checks, |c, state| c.child(table::checks(state))),
        )
        .child(
            table::cell(Columns::REVIEW)
                .debug_selector(move || format!("review {review}"))
                .when_some(review_cell(pr), |c, cell| c.child(table::review(cell, cx))),
        )
        .child(kept(table::cell(Columns::MENU)).child(menu))
        .into_any_element()
}

/// What `pr`'s review cell shows (spec §11): **your review** while a review request names you
/// and GitHub has no decision, none or one still required (yours is the more specific); else
/// GitHub's review decision, if any. GitHub drops your request once you review, so the cell
/// then shows the decision, or nothing.
pub fn review_cell(pr: &PullRequest) -> Option<ReviewCell> {
    let asked = pr.yours.contains(&Yours::ReviewRequested);
    match pr.review {
        None | Some(ReviewState::ReviewRequired) if asked => Some(ReviewCell::YourReview),
        review => review.map(ReviewCell::Decision),
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::overview::fixtures::pull_request;

    #[gpui::test]
    fn should_show_githubs_state_on_finished_rows(cx: &mut TestAppContext) {
        cx.update(brrritscold_core_gpui::init);
        let finished = |state| PullRequest {
            state,
            finished: true,
            ..pull_request(1, "acme/widgets")
        };

        cx.update(|cx| {
            let s = cx.theme().semantic();
            assert_eq!(
                state_icon(&finished(PrState::Merged), cx),
                (IconName::GitMerge, s.merged)
            );
            assert_eq!(
                state_icon(&finished(PrState::Closed), cx),
                (IconName::GitPullRequestClosed, s.destructive)
            );
            assert_eq!(
                state_icon(&finished(PrState::Open), cx),
                (IconName::GitPullRequest, s.foreground)
            );
        });
    }

    mod review_cell {
        use agentdeck_core::{ReviewState, Yours};

        use super::*;
        use crate::table::ReviewCell;

        fn pr(review: Option<ReviewState>, yours: Vec<Yours>) -> PullRequest {
            PullRequest {
                review,
                yours,
                ..pull_request(1, "acme/widgets")
            }
        }

        #[test]
        fn should_read_your_review_while_github_has_no_decision() {
            let asked = pr(None, vec![Yours::ReviewRequested]);
            assert_eq!(review_cell(&asked), Some(ReviewCell::YourReview));
        }

        #[test]
        fn should_read_your_review_over_a_review_still_required() {
            let asked = pr(
                Some(ReviewState::ReviewRequired),
                vec![Yours::Assigned, Yours::ReviewRequested],
            );
            assert_eq!(review_cell(&asked), Some(ReviewCell::YourReview));
        }

        #[test]
        fn should_show_githubs_decision_once_there_is_one() {
            for decision in [ReviewState::Approved, ReviewState::ChangesRequested] {
                let decided = pr(Some(decision), vec![Yours::ReviewRequested]);
                assert_eq!(review_cell(&decided), Some(ReviewCell::Decision(decision)));
            }
        }

        #[test]
        fn should_show_githubs_review_alone_when_none_is_asked_of_you() {
            let required = pr(Some(ReviewState::ReviewRequired), vec![Yours::Authored]);
            assert_eq!(
                review_cell(&required),
                Some(ReviewCell::Decision(ReviewState::ReviewRequired))
            );
            assert_eq!(review_cell(&pr(None, vec![Yours::Authored])), None);
        }
    }

    #[test]
    fn should_fit_beside_the_sidebar_at_the_narrowest_window() {
        let (window, _) = crate::window_state::MIN_SIZE;
        // The sidebar and its separator, and the content's `space.6` padding either side.
        let room = px(window) - crate::sidebar::WIDTH - px(1.) - space::S6 * 2.;

        // In Select mode, its narrowest.
        assert!(min_width(true) <= room, "{:?} in {room:?}", min_width(true));
    }
}
