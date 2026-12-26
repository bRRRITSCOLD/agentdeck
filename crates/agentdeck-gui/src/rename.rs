//! The rename dialog (spec §15), Penpot "Canvas — menus and dialogs" → "Rename agent dialog" and
//! "Rename channel dialog": what channels, other agents and its card call an agent, or what a
//! channel is called.
//!
//! It opens holding the name, selected, from a card's or a hub's menu, or the pane's `…` menu.
//! Its button, and Enter in the field, go ahead once the name is another one. A name neither can
//! have, or the daemon's `invalid_name` or `name_taken`, shows under the field; any other
//! failure toasts.

use std::sync::Arc;

use agentdeck_client::ApiError;
use agentdeck_core::channel::{InvalidName, check_agent_name, check_channel_name};
use agentdeck_core::{ChannelId, PaneId};
use brrritscold_core_gpui::{
    Button, ButtonVariant, Dialog, DialogClose, DialogContent, DialogFooter, DialogHandle,
    DialogHeader, DialogTitle, Field, FieldDescription, FieldError, FieldLabel, Input, InputState,
};
use brrritscold_core_gpui_tokens::primitive::space;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, div,
};
use gpui_base::input::InputEvent;

use crate::api::Api;
use crate::workspace::failed;

/// What the dialog names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subject {
    /// The agent of this pane.
    Agent(PaneId),
    /// This channel.
    Channel(ChannelId),
}

impl Subject {
    /// The dialog's title and its button.
    fn title(self) -> &'static str {
        match self {
            Subject::Agent(_) => "Rename agent",
            Subject::Channel(_) => "Rename channel",
        }
    }

    /// What the field says under it.
    fn hint(self) -> &'static str {
        match self {
            Subject::Agent(_) => {
                "Shown on the canvas and in its channels. Its old posts keep the old name."
            }
            Subject::Channel(_) => {
                "Agents post with agentdeck send and this name, so tell them the new one."
            }
        }
    }

    /// Whether it can be called `name`.
    fn check(self, name: &str) -> Result<(), InvalidName> {
        match self {
            Subject::Agent(_) => check_agent_name(name),
            Subject::Channel(_) => check_channel_name(name),
        }
    }

    /// `name` as text says it: a channel's with its `#`.
    fn called(self, name: &str) -> String {
        match self {
            Subject::Agent(_) => name.to_owned(),
            Subject::Channel(_) => format!("#{name}"),
        }
    }
}

/// Why the daemon refuses a name, as a [`sentence`], when it is the name it refuses.
pub fn refused_name(err: &anyhow::Error) -> Option<SharedString> {
    let err = err.downcast_ref::<ApiError>()?;
    matches!(err.code.as_deref(), Some("invalid_name" | "name_taken"))
        .then(|| sentence(&err.message).into())
}

/// What the dialog names, and what it is called now.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    subject: Subject,
    name: SharedString,
}

/// The dialog, kept by the Workspace's view.
pub struct RenameDialog {
    api: Arc<dyn Api>,
    handle: DialogHandle,
    name: Entity<InputState>,
    target: Option<Target>,
    /// Why the name typed can't be its name; typing clears it.
    problem: Option<SharedString>,
    /// Whether a rename is out; another waits for it.
    saving: bool,
    /// Whether the field takes the keyboard once the dialog shows.
    focus_name: bool,
    _name: Subscription,
}

impl RenameDialog {
    /// A closed dialog that renames through `api`.
    pub fn new(api: Arc<dyn Api>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx));
        let _name = cx.subscribe_in(&name, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => this.save(window, cx),
            InputEvent::Change => {
                this.problem = None;
                cx.notify();
            }
            InputEvent::Focus | InputEvent::Blur => {}
        });
        RenameDialog {
            api,
            handle: DialogHandle::new(false),
            name,
            target: None,
            problem: None,
            saving: false,
            focus_name: false,
            _name,
        }
    }

    /// Opens it on `subject`, called `name` now.
    pub fn open(
        &mut self,
        subject: Subject,
        name: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.name.update(cx, |input, cx| {
            input.set_value(name.clone(), window, cx);
            input.select_all(window, cx);
        });
        self.target = Some(Target { subject, name });
        self.problem = None;
        self.focus_name = true;
        self.handle.open(window, cx);
        cx.notify();
    }

    /// What it names and the name typed, while it is open.
    #[cfg(test)]
    pub fn naming(&self, cx: &App) -> Option<(Subject, String)> {
        let target = self.target.as_ref().filter(|_| self.handle.is_open())?;
        Some((target.subject, self.name.read(cx).value().to_string()))
    }

    /// Whether the rename can go ahead: another name is typed and no rename is out.
    pub fn can_save(&self, cx: &App) -> bool {
        let typed = self.name.read(cx).value();
        let typed = typed.trim();
        !self.saving
            && !typed.is_empty()
            && (self.target.as_ref()).is_some_and(|target| target.name != typed)
    }

    /// Names it what is typed: what the button and Enter do.
    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.target.clone().filter(|_| self.can_save(cx)) else {
            return;
        };
        let typed = self.name.read(cx).value().trim().to_owned();
        if let Err(why) = target.subject.check(&typed) {
            self.problem = Some(sentence(&why.to_string()).into());
            cx.notify();
            return;
        }
        self.saving = true;
        cx.notify();
        let saving = match target.subject {
            Subject::Agent(pane) => self.api.rename_agent(pane, typed, cx),
            Subject::Channel(channel) => self.api.rename_channel(channel, typed, cx),
        };
        cx.spawn_in(window, async move |this, cx| {
            let saved = saving.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match saved {
                    Ok(()) => this.handle.close(window, cx),
                    Err(err) => match refused_name(&err) {
                        Some(why) => this.problem = Some(why),
                        None => {
                            let called = target.subject.called(&target.name);
                            failed(format!("Couldn't rename {called}"), &err, window, cx);
                        }
                    },
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// `why` as a sentence under a field: "A name is 1 to 32 of ….".
pub fn sentence(why: &str) -> String {
    let mut chars = why.chars();
    match chars.next() {
        Some(first) => format!("{}{}.", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

impl Render for RenameDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_name) {
            // The dialog focuses itself in an effect it queues while drawing, after this
            // render; queueing from inside an effect lands after that one.
            let name = self.name.clone();
            window.defer(cx, move |window, cx| {
                window.defer(cx, move |window, cx| {
                    name.update(cx, |name, cx| name.focus(window, cx));
                });
            });
        }
        let problem = self.problem.clone();
        let can_save = self.can_save(cx);
        let subject = self.target.as_ref().map(|target| target.subject);
        let title = subject.map_or("", Subject::title);
        let form = div()
            .flex()
            .flex_col()
            .gap(space::S3)
            .child(
                Field::new()
                    .child(FieldLabel::new().child("Name"))
                    .child(
                        div()
                            .debug_selector(|| "rename name".into())
                            .child(Input::new(&self.name).aria_invalid(problem.is_some())),
                    )
                    .child(FieldDescription::new(subject.map_or("", Subject::hint))),
            )
            .when_some(problem, |form, why| form.child(FieldError::new(why)));
        Dialog::new("rename").handle(self.handle.clone()).content(
            DialogContent::new()
                .header(DialogHeader::new().title(DialogTitle::new(title)))
                .child(form)
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new(
                            Button::new("rename-cancel")
                                .variant(ButtonVariant::Outline)
                                .label("Cancel"),
                        ))
                        .child(
                            Button::new("rename-save")
                                .label(title)
                                .disabled(!can_save)
                                .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use brrritscold_core_gpui::Root;
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::api::fake::FakeApi;
    use crate::notice;
    use crate::overview::fixtures::id;

    struct Harness {
        api: Arc<FakeApi>,
        dialog: Entity<RenameDialog>,
    }

    /// The dialog open on pane 7's agent, `claude`.
    fn open(cx: &mut TestAppContext) -> (Harness, &mut VisualTestContext) {
        open_on(Subject::Agent(id(7)), "claude", cx)
    }

    /// The dialog open on `subject`, called `name`.
    fn open_on<'a>(
        subject: Subject,
        name: &'static str,
        cx: &'a mut TestAppContext,
    ) -> (Harness, &'a mut VisualTestContext) {
        cx.update(brrritscold_core_gpui::init);
        cx.update(crate::keymap::init);
        let api = Arc::new(FakeApi::default());
        let mut dialog = None;
        let window = cx.add_window(|window, cx| {
            let fake: Arc<dyn Api> = api.clone();
            let view = cx.new(|cx| RenameDialog::new(fake, window, cx));
            dialog = Some(view.clone());
            Root::new(view, window, cx)
        });
        let cx = VisualTestContext::from_window(*window, cx).into_mut();
        let dialog = dialog.unwrap();
        cx.update(|window, cx| {
            window.activate_window();
            dialog.update(cx, |d, cx| d.open(subject, name.into(), window, cx));
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
        (Harness { api, dialog }, cx)
    }

    impl Harness {
        fn is_open(&self, cx: &mut VisualTestContext) -> bool {
            self.dialog.read_with(cx, |d, cx| d.naming(cx).is_some())
        }

        fn problem(&self, cx: &mut VisualTestContext) -> Option<String> {
            (self.dialog).read_with(cx, |d, _| d.problem.as_ref().map(|why| why.to_string()))
        }

        fn renamed(&self) -> Vec<(PaneId, String)> {
            self.api.renamed_agents.lock().unwrap().clone()
        }
    }

    /// Types `name` over the one it has: the field has the keyboard, its name selected.
    fn type_over(name: &str, cx: &mut VisualTestContext) {
        cx.simulate_input(name);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn should_name_the_agent_what_is_typed_over_its_name_on_enter(cx: &mut TestAppContext) {
        let (harness, cx) = open(cx);

        type_over("impl-tabs", cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();

        assert_eq!(harness.renamed(), [(id(7), "impl-tabs".to_owned())]);
        assert!(!harness.is_open(cx));
    }

    #[gpui::test]
    fn should_name_a_channel_by_a_channels_rules(cx: &mut TestAppContext) {
        let (harness, cx) = open_on(Subject::Channel(id(5)), "impl", cx);

        // No agent can be called that, but a channel can.
        type_over("user", cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();

        let renamed = harness.api.renamed_channels.lock().unwrap().clone();
        assert_eq!(renamed, [(id(5), "user".to_owned())]);
        assert!(harness.renamed().is_empty());
        assert!(!harness.is_open(cx));
    }

    #[gpui::test]
    fn should_name_a_channel_with_its_hash_when_it_cant(cx: &mut TestAppContext) {
        let (harness, cx) = open_on(Subject::Channel(id(5)), "impl", cx);
        harness.api.refuse_next("not_found", "no such channel");

        type_over("build", cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();

        let shown = cx.update(|_, cx| notice::shown(cx));
        assert_eq!(
            shown.last().expect("a toast").title,
            "Couldn't rename #impl"
        );
    }

    #[gpui::test]
    fn should_wait_for_another_name(cx: &mut TestAppContext) {
        let (harness, cx) = open(cx);
        let can_save =
            |cx: &mut VisualTestContext| cx.update(|_, cx| harness.dialog.read(cx).can_save(cx));

        assert!(!can_save(cx), "the name it has");
        type_over("impl-tabs", cx);
        assert!(can_save(cx));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(!harness.is_open(cx));
        assert!(harness.renamed().is_empty());
    }

    #[gpui::test]
    fn should_say_under_the_field_why_a_name_wont_do_until_it_changes(cx: &mut TestAppContext) {
        let (harness, cx) = open(cx);

        type_over("Impl tabs", cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let why = harness.problem(cx).expect("a problem");
        assert!(why.starts_with("A name is 1 to 32"), "{why}");
        assert!(harness.renamed().is_empty());

        cx.simulate_keystrokes("backspace");
        cx.run_until_parked();
        assert_eq!(harness.problem(cx), None);
    }

    #[gpui::test]
    fn should_say_under_the_field_that_a_name_is_taken(cx: &mut TestAppContext) {
        let (harness, cx) = open(cx);
        (harness.api).refuse_next("name_taken", "an agent here is already called review");

        type_over("review", cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();

        assert_eq!(
            harness.problem(cx).as_deref(),
            Some("An agent here is already called review.")
        );
        assert!(harness.is_open(cx));
        assert!(cx.update(|_, cx| notice::shown(cx)).is_empty());
    }

    #[gpui::test]
    fn should_toast_any_other_failure_and_stay_open(cx: &mut TestAppContext) {
        let (harness, cx) = open(cx);
        harness.api.refuse_next("not_found", "no such pane");

        type_over("review", cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();

        assert_eq!(harness.problem(cx), None);
        assert!(harness.is_open(cx));
        let shown = cx.update(|_, cx| notice::shown(cx));
        assert_eq!(
            shown.last().expect("a toast").title,
            "Couldn't rename claude"
        );
    }
}
