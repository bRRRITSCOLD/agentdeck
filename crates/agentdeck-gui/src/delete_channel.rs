//! The Delete channel dialog (spec §15), Penpot "Canvas — menus and dialogs" → "Delete channel
//! dialog": it asks first, since the channel's posts go with it.

use std::sync::Arc;

use agentdeck_client::types::Channel;
use brrritscold_core_gpui::{
    AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
    AlertDialogFooter, AlertDialogHeader, AlertDialogTitle, ButtonVariant, DialogHandle,
};
use gpui::{Context, IntoElement, ParentElement as _, Render, Window};

use crate::api::Api;
use crate::workspace::failed;

/// The dialog, kept by the Workspace's view.
pub struct DeleteChannelDialog {
    api: Arc<dyn Api>,
    handle: DialogHandle,
    channel: Option<Channel>,
}

/// What deleting a channel with `members` does.
fn description(members: usize) -> String {
    let gone = "Its posts go with it, and this can't be undone.";
    match members {
        0 => gone.to_owned(),
        1 => format!("{gone} Its agent keeps running."),
        n => format!("{gone} Its {n} agents keep running."),
    }
}

impl DeleteChannelDialog {
    /// A closed dialog that deletes channels through `api`.
    pub fn new(api: Arc<dyn Api>) -> Self {
        DeleteChannelDialog {
            api,
            handle: DialogHandle::new(false),
            channel: None,
        }
    }

    /// Asks whether to delete `channel`.
    pub fn open(&mut self, channel: Channel, window: &mut Window, cx: &mut Context<Self>) {
        self.channel = Some(channel);
        self.handle.open(window, cx);
        cx.notify();
    }

    /// The channel it asks about, while it is open.
    #[cfg(test)]
    pub fn asking(&self) -> Option<agentdeck_core::ChannelId> {
        let channel = self.channel.as_ref().filter(|_| self.handle.is_open())?;
        Some(channel.id)
    }

    /// Deletes it: what Delete channel does, once each time it is asked.
    pub fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channel) = self.channel.take() else {
            return;
        };
        self.handle.close(window, cx);
        let deleting = self.api.delete_channel(channel.id, cx);
        cx.spawn_in(window, async move |this, cx| {
            let deleted = deleting.await;
            let _ = this.update_in(cx, |_, window, cx| {
                if let Err(err) = deleted {
                    let title = format!("Couldn't delete #{}", channel.name);
                    failed(title, &err, window, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for DeleteChannelDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (name, members) =
            (self.channel.as_ref()).map_or(("", 0), |c| (c.name.as_str(), c.members.len()));
        AlertDialog::new("delete-channel")
            .handle(self.handle.clone())
            .content(
                AlertDialogContent::new()
                    .header(
                        AlertDialogHeader::new()
                            .title(AlertDialogTitle::new(format!("Delete #{name}?")))
                            .description(AlertDialogDescription::new(description(members))),
                    )
                    .footer(
                        AlertDialogFooter::new()
                            .child(AlertDialogCancel::new("delete-channel-cancel", "Cancel"))
                            .child(
                                AlertDialogAction::new("delete-channel-confirm", "Delete channel")
                                    .variant(ButtonVariant::Destructive)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.delete(window, cx)),
                                    ),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod description {
        use super::*;

        #[test]
        fn should_count_the_agents_that_keep_running() {
            let ends = |members| {
                description(members)
                    .split_once("undone.")
                    .unwrap()
                    .1
                    .to_owned()
            };

            assert_eq!(ends(0), "");
            assert_eq!(ends(1), " Its agent keeps running.");
            assert_eq!(ends(4), " Its 4 agents keep running.");
        }
    }
}
