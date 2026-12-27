//! Letting Codex post without asking (spec §14, §15), Penpot "Canvas — Codex offer": Codex's
//! sandbox can't reach the daemon, so it asks the user before each `agentdeck send` until its
//! rules allow that command. The Canvas offers to add the rule while a Codex agent is a member
//! of a channel; [`CodexRuleDialog`] shows the rule and where it goes, and adds it.
//!
//! It changes what Codex may do, so Enter adds it only with the keyboard on its button, unlike
//! in New agent.

use std::sync::Arc;

use agentdeck_client::types::CodexRule;
use brrritscold_core_gpui::{
    ActiveTheme as _, Button, ButtonVariant, Dialog, DialogClose, DialogContent, DialogDescription,
    DialogFooter, DialogHandle, DialogHeader, DialogTitle,
};
use brrritscold_core_gpui_tokens::primitive::{font_family, font_size, space};
use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Window,
    div,
};

use crate::api::Api;
use crate::new_agent::shown_folder;
use crate::notice::Notice;
use crate::workspace::failed;

/// What the dialog says under the rule.
const NOTE: &str = "Codex can then run agentdeck send outside its sandbox, and nothing else. \
                    This is for every Codex on this computer; restart any that are running.";

/// The dialog, kept by the Workspace's view.
pub struct CodexRuleDialog {
    api: Arc<dyn Api>,
    handle: DialogHandle,
    rule: Option<CodexRule>,
    /// Whether the rule is being added; another click waits for it.
    adding: bool,
}

impl CodexRuleDialog {
    /// A closed dialog that adds the rule through `api`.
    pub fn new(api: Arc<dyn Api>) -> Self {
        CodexRuleDialog {
            api,
            handle: DialogHandle::new(false),
            rule: None,
            adding: false,
        }
    }

    /// Asks whether to add `rule`.
    pub fn open(&mut self, rule: CodexRule, window: &mut Window, cx: &mut Context<Self>) {
        self.rule = Some(rule);
        self.handle.open(window, cx);
        cx.notify();
    }

    /// Whether it is open.
    #[cfg(test)]
    pub fn is_open(&self) -> bool {
        self.handle.is_open()
    }

    /// Adds the rule: what Always allow does. The daemon then says it changed, which takes the
    /// offer away.
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.adding, true) {
            return;
        }
        cx.notify();
        let adding = self.api.add_codex_rule(cx);
        cx.spawn_in(window, async move |this, cx| {
            let added = adding.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.adding = false;
                match added {
                    Ok(()) => {
                        this.handle.close(window, cx);
                        Notice::new("Codex can post without asking")
                            .description("Restart any Codex that is running.")
                            .show(window, cx);
                    }
                    Err(err) => failed("Couldn't add the Codex rule", &err, window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for CodexRuleDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = cx.theme().semantic();
        let (path, line) = (self.rule.as_ref()).map_or_else(Default::default, |rule| {
            let path = shown_folder(&rule.path, std::env::home_dir().as_deref());
            (path, rule.line.clone())
        });
        // Penpot `CodexRuleBody`.
        let body = div()
            .flex()
            .flex_col()
            .gap(space::S4)
            .child(
                div()
                    .debug_selector(|| "codex rule".into())
                    .px(space::S3)
                    .py(space::S2)
                    .rounded(s.radius_md)
                    .bg(s.muted)
                    .font_family(font_family::MONO.family)
                    .text_size(font_size::XS)
                    .child(line),
            )
            .child(div().text_color(s.muted_foreground).child(NOTE));
        Dialog::new("codex-rule")
            .handle(self.handle.clone())
            .content(
                DialogContent::new()
                    .header(
                        DialogHeader::new()
                            .title(DialogTitle::new("Let Codex post without asking?"))
                            .description(DialogDescription::new(format!(
                                "agentdeck adds this line to {path}:"
                            ))),
                    )
                    .child(body)
                    .footer(
                        DialogFooter::new()
                            .child(DialogClose::new(
                                Button::new("codex-rule-cancel")
                                    .variant(ButtonVariant::Outline)
                                    .label("Cancel"),
                            ))
                            .child(
                                div().debug_selector(|| "codex rule add".into()).child(
                                    Button::new("codex-rule-add")
                                        .label("Always allow")
                                        .disabled(self.adding)
                                        .on_click(
                                            cx.listener(|this, _, window, cx| this.add(window, cx)),
                                        ),
                                ),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use brrritscold_core_gpui::Root;
    use gpui::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext};

    use super::*;
    use crate::api::fake::{FakeApi, codex_rule};
    use crate::notice;

    /// The dialog, open on the rule.
    fn open(
        cx: &mut TestAppContext,
    ) -> (
        Arc<FakeApi>,
        Entity<CodexRuleDialog>,
        &mut VisualTestContext,
    ) {
        cx.update(brrritscold_core_gpui::init);
        cx.update(crate::keymap::init);
        let api = Arc::new(FakeApi::default());
        let mut dialog = None;
        let window = cx.add_window(|window, cx| {
            let fake: Arc<dyn Api> = api.clone();
            let view = cx.new(|_| CodexRuleDialog::new(fake));
            dialog = Some(view.clone());
            Root::new(view, window, cx)
        });
        let cx = VisualTestContext::from_window(*window, cx).into_mut();
        let dialog = dialog.unwrap();
        cx.update(|window, cx| {
            window.activate_window();
            dialog.update(cx, |d, cx| d.open(codex_rule(false), window, cx));
        });
        settle(cx);
        (api, dialog, cx)
    }

    fn settle(cx: &mut VisualTestContext) {
        for _ in 0..2 {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
        cx.run_until_parked();
    }

    fn click_add(cx: &mut VisualTestContext) {
        let button = cx.debug_bounds("codex rule add").expect("Always allow");
        cx.simulate_click(button.center(), Modifiers::none());
        settle(cx);
    }

    fn is_open(dialog: &Entity<CodexRuleDialog>, cx: &mut VisualTestContext) -> bool {
        dialog.read_with(cx, |dialog, _| dialog.is_open())
    }

    fn toasts(cx: &mut VisualTestContext) -> Vec<String> {
        let shown = cx.update(|_, cx| notice::shown(cx));
        shown
            .iter()
            .map(|notice| notice.title.to_string())
            .collect()
    }

    #[gpui::test]
    fn should_add_the_rule_once_always_allow_is_clicked(cx: &mut TestAppContext) {
        let (api, dialog, cx) = open(cx);
        assert!(cx.debug_bounds("codex rule").is_some(), "it shows the rule");
        assert_eq!(api.codex_rules_added(), 0, "opening adds nothing");

        click_add(cx);

        assert_eq!(api.codex_rules_added(), 1);
        assert!(!is_open(&dialog, cx));
        assert_eq!(toasts(cx), ["Codex can post without asking"]);
    }

    #[gpui::test]
    fn should_add_nothing_on_enter_or_escape(cx: &mut TestAppContext) {
        let (api, dialog, cx) = open(cx);

        cx.simulate_keystrokes("enter");
        settle(cx);
        assert!(is_open(&dialog, cx));
        cx.simulate_keystrokes("escape");
        settle(cx);

        assert!(!is_open(&dialog, cx));
        assert_eq!(api.codex_rules_added(), 0);
    }

    #[gpui::test]
    fn should_stay_open_and_toast_why_when_it_cant(cx: &mut TestAppContext) {
        let (api, dialog, cx) = open(cx);
        api.fail_next("couldn't write the file");

        click_add(cx);

        assert!(is_open(&dialog, cx));
        assert_eq!(toasts(cx), ["Couldn't add the Codex rule"]);
        click_add(cx);
        assert_eq!(api.codex_rules_added(), 1, "it can be tried again");
    }
}
