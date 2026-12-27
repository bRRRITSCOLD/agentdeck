//! What the GUI reads from and asks of the daemon over REST (spec §4), behind [`Api`] so a
//! view takes a fake in tests. The real one is the connected [`Daemon`]. A failed call reads
//! as the daemon's own message, through [`ApiError`].

use std::future::Future;
use std::time::Duration;

use agentdeck_client::channels;
use agentdeck_client::daemon::Daemon;
use agentdeck_client::panes::{self, pane_if_any};
use agentdeck_client::types::{
    Canvas, CanvasNode, Channel, ChannelPatch, DeviceSignIn, GithubAuthInfo, GithubClientIdBody,
    GithubRepositoryList, GithubTokenBody, InputWhen, MemberRole, Message, NewChannel, NewMember,
    Pane, PaneInput, PanePatch, PaneRun, PrClose, PrCloseResult, Repository, Settings,
    SettingsPatch, Tab,
};
pub use agentdeck_client::workspaces::Change;
use agentdeck_client::{ApiError, Client};
use agentdeck_core::{
    CLEAR_LINE, ChannelId, ChannelRole, PaneId, PrRef, RepositoryId, RepositoryName,
    SplitDirection, TabId, WorkspaceId,
};
use gpui::{App, Task};

use crate::new_agent::{Launch, Launched};
use crate::new_workspace::Request;
use crate::overview::{PaneState, Snapshot};
use crate::runtime;

/// The daemon's API, as the GUI uses it.
pub trait Api: Send + Sync {
    /// Everything the sidebar shows, read fresh, within [`READ_LIMIT`].
    fn snapshot(&self, cx: &App) -> Task<anyhow::Result<Snapshot>>;

    /// `workspace`'s tabs and the panes in their layouts, read within [`READ_LIMIT`].
    fn panes(&self, workspace: WorkspaceId, cx: &App) -> Task<anyhow::Result<WorkspacePanes>>;

    /// Adds a tab titled `shell` to `workspace`, running a shell in `dir` as its one pane;
    /// the new tab. A tab whose shell can't start is deleted again.
    fn new_shell_tab(
        &self,
        workspace: WorkspaceId,
        dir: String,
        cx: &App,
    ) -> Task<anyhow::Result<TabId>>;

    /// Splits a pane as `split` says: a shell takes the new side. The new pane; it is closed
    /// again if the layout can't take it.
    fn split_pane(&self, split: Split, cx: &App) -> Task<anyhow::Result<PaneId>>;

    /// Takes the pane out of its tab's layout, then kills its process and deletes it. The
    /// tab's last pane takes the tab with it: a layout can't be emptied again.
    fn close_pane(&self, pane: PaneAt, cx: &App) -> Task<anyhow::Result<()>>;

    /// Starts exited `pane` again in place, running `run`: its agent again, or a shell it
    /// becomes (spec §4). A refusal is an [`ApiError`], such as `running`.
    fn respawn_pane(&self, pane: PaneId, run: PaneRun, cx: &App) -> Task<anyhow::Result<()>>;

    /// Stops `pane`'s agent and keeps the pane (spec §4): an agent pane's process, which then
    /// reads as exited, or the agent a shell pane hosts, leaving the shell running.
    fn stop_pane(&self, pane: PaneId, cx: &App) -> Task<anyhow::Result<()>>;

    /// Runs `command` in shell `pane`, at its prompt, now: types [`CLEAR_LINE`], so a line
    /// the user half-typed doesn't run with it, then submits `command` (spec §4 `POST
    /// /v1/panes/{id}/input`, then again with `submit`). A refusal is an [`ApiError`], such
    /// as `exited`.
    fn run_in_shell(&self, pane: PaneId, command: String, cx: &App) -> Task<anyhow::Result<()>>;

    /// Makes a workspace as `request` says; its id. A refusal is an [`ApiError`];
    /// `invalid_name` means the name is blank.
    fn new_workspace(&self, request: Request, cx: &App) -> Task<anyhow::Result<WorkspaceId>>;

    /// Syncs PRs now, returning once the sync is done: a full sync when `full` (Sync now asks
    /// for one, spec §8), else the sync that is due.
    fn sync_prs(&self, full: bool, cx: &App) -> Task<anyhow::Result<()>>;

    /// Closes the pull requests `prs` names on GitHub (spec §8): one result per reference, in
    /// order, each saying whether it closed and why not. Only a request that fails as a whole
    /// is an error.
    fn close_prs(&self, prs: Vec<PrRef>, cx: &App) -> Task<anyhow::Result<Vec<PrCloseResult>>>;

    /// Starts an agent as `launch` says and places it in a tab (spec §6): the workspace's
    /// first empty tab, or a new one. A refusal is an [`ApiError`]; `invalid_argv` means the
    /// agent CLI couldn't start, and its message says why.
    fn launch_agent(&self, launch: Launch, cx: &App) -> Task<anyhow::Result<Launched>>;

    /// Names the agent of `pane` `name`; fails with `invalid_name` or `name_taken` when it
    /// can't be called that.
    fn rename_agent(&self, pane: PaneId, name: String, cx: &App) -> Task<anyhow::Result<()>>;

    /// Marks the agent of `pane` as an orchestrator (spec §16), or takes the mark off.
    fn mark_orchestrator(
        &self,
        pane: PaneId,
        orchestrator: bool,
        cx: &App,
    ) -> Task<anyhow::Result<()>>;

    /// Where the nodes of `workspace`'s Canvas are (spec §15).
    fn canvas(&self, workspace: WorkspaceId, cx: &App) -> Task<anyhow::Result<Vec<CanvasNode>>>;

    /// Puts `nodes` where they say on `workspace`'s Canvas, leaving the rest, and answers
    /// where every node is now.
    fn place(
        &self,
        workspace: WorkspaceId,
        nodes: Vec<CanvasNode>,
        cx: &App,
    ) -> Task<anyhow::Result<Vec<CanvasNode>>>;

    /// Makes a channel called `name` in `workspace`, with the agent of the pane `first` names in
    /// it, if any; fails with `invalid_name` or `name_taken` when it can't be called that.
    fn new_channel(
        &self,
        workspace: WorkspaceId,
        name: String,
        first: Option<(PaneId, ChannelRole)>,
        cx: &App,
    ) -> Task<anyhow::Result<Channel>>;

    /// Calls `channel` `name`; fails as [`Api::new_channel`] does.
    fn rename_channel(
        &self,
        channel: ChannelId,
        name: String,
        cx: &App,
    ) -> Task<anyhow::Result<()>>;

    /// Deletes `channel` with its history.
    fn delete_channel(&self, channel: ChannelId, cx: &App) -> Task<anyhow::Result<()>>;

    /// Has the agent of `pane` join `channel` as `role`, or change its role in it.
    fn join_channel(
        &self,
        channel: ChannelId,
        pane: PaneId,
        role: ChannelRole,
        cx: &App,
    ) -> Task<anyhow::Result<()>>;

    /// Takes the agent of `pane` out of `channel`.
    fn leave_channel(&self, channel: ChannelId, pane: PaneId, cx: &App)
    -> Task<anyhow::Result<()>>;

    /// The newest [`POSTS_PAGE`] posts of `channel`, or those just before the post `before`;
    /// oldest first. Fewer means there are no older ones.
    fn posts(
        &self,
        channel: ChannelId,
        before: Option<i64>,
        cx: &App,
    ) -> Task<anyhow::Result<Vec<Message>>>;

    /// Posts `text` to `channel` as the user, which resumes a paused one.
    fn post(&self, channel: ChannelId, text: String, cx: &App) -> Task<anyhow::Result<()>>;

    /// Submits `text` to the agent in `pane` once it is idle.
    fn send_to_agent(&self, pane: PaneId, text: String, cx: &App) -> Task<anyhow::Result<()>>;

    /// Pauses `channel`, which holds what agents post from then on; one that is paused stays as
    /// it is.
    fn pause_channel(&self, channel: ChannelId, cx: &App) -> Task<anyhow::Result<()>>;

    /// Resumes `channel`, which sends the posts it holds; one that isn't paused stays as it is.
    fn resume_channel(&self, channel: ChannelId, cx: &App) -> Task<anyhow::Result<()>>;

    /// Adds the rule that lets Codex post without asking to Codex's rules (spec §14).
    fn add_codex_rule(&self, cx: &App) -> Task<anyhow::Result<()>>;

    /// Archives `workspace`, keeping its panes and Links. A refusal is an [`ApiError`];
    /// `panes_running` means a pane of it still runs.
    fn archive_workspace(&self, workspace: WorkspaceId, cx: &App) -> Task<anyhow::Result<()>>;

    /// Brings the archived `workspace` back.
    fn unarchive_workspace(&self, workspace: WorkspaceId, cx: &App) -> Task<anyhow::Result<()>>;

    /// Applies Edit workspace's `change` to `workspace` in one request: a new name (its slug
    /// kept) and the Repositories to link and unlink, all or nothing. A refusal is an
    /// [`ApiError`]: `invalid_name` means the name is blank, `unknown_repository` that GitHub
    /// can't see a Repository to link.
    fn edit_workspace(
        &self,
        workspace: WorkspaceId,
        change: Change,
        cx: &App,
    ) -> Task<anyhow::Result<()>>;

    /// The Repository GitHub shows by `name` now: the picker's typed row. One GitHub can't
    /// see is an [`ApiError`] `unknown_repository` whose message says so; signed out it is
    /// `not_signed_in`.
    fn resolve_repository(
        &self,
        name: RepositoryName,
        cx: &App,
    ) -> Task<anyhow::Result<Repository>>;

    /// Every GitHub repository the sign-in can reach, as the daemon holds it now, with how far
    /// loading them has got (spec §8): the picker's All your repositories.
    fn github_repositories(&self, cx: &App) -> Task<anyhow::Result<GithubRepositoryList>>;

    /// Asks the daemon to load the GitHub repository list again, as a picker does when it
    /// opens and on Retry. Answers before GitHub does: the pages come with `changed
    /// github_repositories` events.
    fn refresh_github_repositories(&self, cx: &App) -> Task<anyhow::Result<()>>;

    /// Links `workspace` to `repository` by GitHub's id, as the view holds it (spec §4): the
    /// Repository the daemon keeps with that id, or, when an unlink took it meanwhile, one
    /// stored again from `repository` without asking GitHub, so Undo works signed out.
    fn link_repository(
        &self,
        workspace: WorkspaceId,
        repository: Repository,
        cx: &App,
    ) -> Task<anyhow::Result<()>>;

    /// Unlinks `workspace` from Repository `repository`; the daemon deletes the Repository once
    /// nothing names it (spec §3). A refusal is an [`ApiError`]; `not_found` means the
    /// Workspace doesn't link it.
    fn unlink_repository(
        &self,
        workspace: WorkspaceId,
        repository: RepositoryId,
        cx: &App,
    ) -> Task<anyhow::Result<()>>;

    /// Mutes `workspace`'s notifications, or unmutes them.
    fn set_muted(&self, workspace: WorkspaceId, muted: bool, cx: &App) -> Task<anyhow::Result<()>>;

    /// Deletes `workspace` with its panes, unlinking its Repositories (each one nothing else
    /// names goes, spec §3). No folder is touched.
    fn delete_workspace(&self, workspace: WorkspaceId, cx: &App) -> Task<anyhow::Result<()>>;

    /// Every setting in `config.toml`, as the daemon uses it (spec §2).
    fn settings(&self, cx: &App) -> Task<anyhow::Result<Settings>>;

    /// Changes the settings `patch` names and returns them all. A refusal is an [`ApiError`];
    /// `invalid_setting` names the key in its message.
    fn update_settings(&self, patch: SettingsPatch, cx: &App) -> Task<anyhow::Result<Settings>>;

    /// Where the GitHub token comes from, and whose it is (spec §8).
    fn github_auth(&self, cx: &App) -> Task<anyhow::Result<GithubAuthInfo>>;

    /// Asks the daemon to check the GitHub sign-in again, a token check rather than a PR
    /// sync, and answers with it as [`Api::github_auth`] does. `None` from a daemon older than
    /// the check, which reads it as before.
    fn recheck_github_auth(&self, cx: &App) -> Task<anyhow::Result<Option<GithubAuthInfo>>>;

    /// Checks a pasted token with GitHub and saves it in the keyring. A refusal is an
    /// [`ApiError`]: `invalid_token`, `no_keyring` or `github_error`.
    fn save_token(&self, token: String, cx: &App) -> Task<anyhow::Result<GithubAuthInfo>>;

    /// Deletes the saved token: Sign out.
    fn sign_out(&self, cx: &App) -> Task<anyhow::Result<GithubAuthInfo>>;

    /// Saves the OAuth client ID in the keyring. A refusal is an [`ApiError`]:
    /// `invalid_client_id` or `no_keyring`.
    fn save_client_id(&self, client_id: String, cx: &App) -> Task<anyhow::Result<GithubAuthInfo>>;

    /// Deletes the saved OAuth client ID.
    fn clear_client_id(&self, cx: &App) -> Task<anyhow::Result<GithubAuthInfo>>;

    /// Starts Sign in with GitHub; how it ends comes as a `github_auth` event. A refusal is
    /// an [`ApiError`]: `no_client_id`, `no_keyring` or `github_error`.
    fn start_sign_in(&self, cx: &App) -> Task<anyhow::Result<DeviceSignIn>>;

    /// Cancels the sign-in running, if any.
    fn cancel_sign_in(&self, cx: &App) -> Task<anyhow::Result<()>>;
}

pub use agentdeck_client::panes::PaneAt;

/// How many posts [`Api::posts`] reads at a time (spec §15).
pub const POSTS_PAGE: usize = 50;

/// A split of one pane, for [`Api::split_pane`].
#[derive(Debug, Clone, PartialEq)]
pub struct Split {
    /// The pane split; it keeps the first side.
    pub at: PaneAt,
    /// Side by side ([`SplitDirection::Horizontal`]) or stacked.
    pub direction: SplitDirection,
    /// Where the new shell starts.
    pub cwd: String,
}

/// What the workspace view shows, read in one go.
#[derive(Debug, Clone, Default)]
pub struct WorkspacePanes {
    /// The tabs, in `position` order.
    pub tabs: Vec<Tab>,
    /// Every pane in the tabs' layouts that still exists.
    pub panes: Vec<Pane>,
}

/// Changes what `patch` says of the agent of `pane`.
fn change_pane(
    daemon: &Daemon,
    pane: PaneId,
    patch: PanePatch,
    cx: &App,
) -> Task<anyhow::Result<()>> {
    let client = daemon.client.clone();
    runtime::spawn(cx, async move {
        let changed = client.pane_update().id(pane).body(patch).send().await;
        changed.map_err(ApiError::from)?;
        Ok(())
    })
}

impl Api for Daemon {
    fn snapshot(&self, cx: &App) -> Task<anyhow::Result<Snapshot>> {
        runtime::spawn(cx, within(READ_LIMIT, snapshot(self.client.clone())))
    }

    fn panes(&self, workspace: WorkspaceId, cx: &App) -> Task<anyhow::Result<WorkspacePanes>> {
        runtime::spawn(
            cx,
            within(READ_LIMIT, panes(self.client.clone(), workspace)),
        )
    }

    fn new_shell_tab(
        &self,
        workspace: WorkspaceId,
        dir: String,
        cx: &App,
    ) -> Task<anyhow::Result<TabId>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            Ok(panes::new_shell_tab(&client, workspace, dir).await?)
        })
    }

    fn split_pane(&self, split: Split, cx: &App) -> Task<anyhow::Result<PaneId>> {
        let client = self.client.clone();
        let Split { at, direction, cwd } = split;
        runtime::spawn(cx, async move {
            Ok(panes::split_pane(&client, at, direction, cwd).await?)
        })
    }

    fn close_pane(&self, pane: PaneAt, cx: &App) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(
            cx,
            async move { Ok(panes::close_pane(&client, pane).await?) },
        )
    }

    fn respawn_pane(&self, pane: PaneId, run: PaneRun, cx: &App) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            panes::respawn(&client, pane, run).await?;
            Ok(())
        })
    }

    fn stop_pane(&self, pane: PaneId, cx: &App) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move { Ok(panes::stop(&client, pane).await?) })
    }

    fn run_in_shell(&self, pane: PaneId, command: String, cx: &App) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            // One after the other: the daemon types each input before it answers, so the line
            // is empty before the command reaches it. Pasted, the keys would go in as text.
            let inputs = [(CLEAR_LINE.to_owned(), false), (command, true)];
            for (text, submit) in inputs {
                let input = PaneInput {
                    text,
                    when: InputWhen::Now,
                    submit,
                };
                client
                    .pane_input()
                    .id(pane)
                    .body(input)
                    .send()
                    .await
                    .map_err(ApiError::from)?;
            }
            Ok(())
        })
    }

    fn new_workspace(&self, request: Request, cx: &App) -> Task<anyhow::Result<WorkspaceId>> {
        let client = self.client.clone();
        let Request { name, link } = request;
        runtime::spawn(cx, async move {
            let made = agentdeck_client::workspaces::create(&client, name, link).await?;
            Ok(made.id)
        })
    }

    fn sync_prs(&self, full: bool, cx: &App) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            // An older daemon ignores `full` and runs the sync that is due.
            (client.prs_sync().full(full).send().await).map_err(ApiError::from)?;
            Ok(())
        })
    }

    fn close_prs(&self, prs: Vec<PrRef>, cx: &App) -> Task<anyhow::Result<Vec<PrCloseResult>>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            let closed =
                (client.prs_close().body(PrClose { prs }).send().await).map_err(ApiError::from)?;
            Ok(closed.into_inner().results)
        })
    }

    fn launch_agent(&self, launch: Launch, cx: &App) -> Task<anyhow::Result<Launched>> {
        let client = self.client.clone();
        let Launch {
            workspace,
            agent,
            cwd,
            name,
        } = launch;
        runtime::spawn(cx, async move {
            let pane = panes::launch_agent(&client, workspace, agent, cwd, name).await?;
            Ok(Launched {
                workspace,
                tab: pane.tab_id,
                pane: pane.id,
            })
        })
    }

    fn rename_agent(&self, pane: PaneId, name: String, cx: &App) -> Task<anyhow::Result<()>> {
        let patch = PanePatch {
            name: Some(name),
            orchestrator: None,
        };
        change_pane(self, pane, patch, cx)
    }

    fn mark_orchestrator(
        &self,
        pane: PaneId,
        orchestrator: bool,
        cx: &App,
    ) -> Task<anyhow::Result<()>> {
        let patch = PanePatch {
            name: None,
            orchestrator: Some(orchestrator),
        };
        change_pane(self, pane, patch, cx)
    }

    fn canvas(&self, workspace: WorkspaceId, cx: &App) -> Task<anyhow::Result<Vec<CanvasNode>>> {
        let client = self.client.clone();
        let read = async move {
            let canvas =
                (client.canvas_get().id(workspace).send().await).map_err(ApiError::from)?;
            Ok(canvas.into_inner().nodes)
        };
        runtime::spawn(cx, within(READ_LIMIT, read))
    }

    fn place(
        &self,
        workspace: WorkspaceId,
        nodes: Vec<CanvasNode>,
        cx: &App,
    ) -> Task<anyhow::Result<Vec<CanvasNode>>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            let canvas = (client.canvas_update().id(workspace))
                .body(Canvas { nodes })
                .send()
                .await
                .map_err(ApiError::from)?;
            Ok(canvas.into_inner().nodes)
        })
    }

    fn new_channel(
        &self,
        workspace: WorkspaceId,
        name: String,
        first: Option<(PaneId, ChannelRole)>,
        cx: &App,
    ) -> Task<anyhow::Result<Channel>> {
        let client = self.client.clone();
        let members = (first.into_iter())
            .map(|(pane, role)| NewMember { pane, role })
            .collect();
        runtime::spawn(cx, async move {
            let made = (client.channel_create().id(workspace))
                .body(NewChannel { name, members })
                .send()
                .await
                .map_err(ApiError::from)?;
            Ok(made.into_inner())
        })
    }

    fn rename_channel(
        &self,
        channel: ChannelId,
        name: String,
        cx: &App,
    ) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            (client.channel_update().id(channel))
                .body(ChannelPatch { name })
                .send()
                .await
                .map_err(ApiError::from)?;
            Ok(())
        })
    }

    fn delete_channel(&self, channel: ChannelId, cx: &App) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            (client.channel_delete().id(channel).send().await).map_err(ApiError::from)?;
            Ok(())
        })
    }

    fn join_channel(
        &self,
        channel: ChannelId,
        pane: PaneId,
        role: ChannelRole,
        cx: &App,
    ) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            (client.channel_member_put().id(channel).pane(pane))
                .body(MemberRole { role })
                .send()
                .await
                .map_err(ApiError::from)?;
            Ok(())
        })
    }

    fn leave_channel(
        &self,
        channel: ChannelId,
        pane: PaneId,
        cx: &App,
    ) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            Ok(channels::leave(&client, channel, pane).await?)
        })
    }

    fn posts(
        &self,
        channel: ChannelId,
        before: Option<i64>,
        cx: &App,
    ) -> Task<anyhow::Result<Vec<Message>>> {
        let client = self.client.clone();
        let read =
            async move { Ok(channels::posts(&client, channel, before, POSTS_PAGE as u32).await?) };
        runtime::spawn(cx, within(READ_LIMIT, read))
    }

    fn post(&self, channel: ChannelId, text: String, cx: &App) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            Ok(channels::post(&client, channel, text).await?)
        })
    }

    fn send_to_agent(&self, pane: PaneId, text: String, cx: &App) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            Ok(channels::send_to_agent(&client, pane, text).await?)
        })
    }

    fn pause_channel(&self, channel: ChannelId, cx: &App) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            (client.channel_pause().id(channel).send().await).map_err(ApiError::from)?;
            Ok(())
        })
    }

    fn resume_channel(&self, channel: ChannelId, cx: &App) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            (client.channel_resume().id(channel).send().await).map_err(ApiError::from)?;
            Ok(())
        })
    }

    fn add_codex_rule(&self, cx: &App) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            (client.codex_rule_put().send().await).map_err(ApiError::from)?;
            Ok(())
        })
    }

    fn archive_workspace(&self, workspace: WorkspaceId, cx: &App) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            (client.workspace_archive().id(workspace).send().await).map_err(ApiError::from)?;
            Ok(())
        })
    }

    fn unarchive_workspace(&self, workspace: WorkspaceId, cx: &App) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            (client.workspace_unarchive().id(workspace).send().await).map_err(ApiError::from)?;
            Ok(())
        })
    }

    fn edit_workspace(
        &self,
        workspace: WorkspaceId,
        change: Change,
        cx: &App,
    ) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            agentdeck_client::workspaces::update(&client, workspace, change).await?;
            Ok(())
        })
    }

    fn resolve_repository(
        &self,
        name: RepositoryName,
        cx: &App,
    ) -> Task<anyhow::Result<Repository>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            Ok(agentdeck_client::repositories::resolve(&client, &name).await?)
        })
    }

    fn github_repositories(&self, cx: &App) -> Task<anyhow::Result<GithubRepositoryList>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            Ok(agentdeck_client::repositories::github_list(&client).await?)
        })
    }

    fn refresh_github_repositories(&self, cx: &App) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            Ok(agentdeck_client::repositories::refresh_github_list(&client).await?)
        })
    }

    fn link_repository(
        &self,
        workspace: WorkspaceId,
        repository: Repository,
        cx: &App,
    ) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            agentdeck_client::repositories::link(&client, workspace, &repository).await?;
            Ok(())
        })
    }

    fn unlink_repository(
        &self,
        workspace: WorkspaceId,
        repository: RepositoryId,
        cx: &App,
    ) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            agentdeck_client::repositories::unlink(&client, workspace, repository).await?;
            Ok(())
        })
    }

    fn set_muted(&self, workspace: WorkspaceId, muted: bool, cx: &App) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            let patch = client.workspace_update().id(workspace);
            let patch = patch.body_map(|patch| patch.muted(Some(muted)));
            patch.send().await.map_err(ApiError::from)?;
            Ok(())
        })
    }

    fn delete_workspace(&self, workspace: WorkspaceId, cx: &App) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            let deleting = client.workspace_delete().id(workspace).send();
            deleting.await.map_err(ApiError::from)?;
            Ok(())
        })
    }

    fn settings(&self, cx: &App) -> Task<anyhow::Result<Settings>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            let settings = (client.settings_get().send().await).map_err(ApiError::from)?;
            Ok(settings.into_inner())
        })
    }

    fn update_settings(&self, patch: SettingsPatch, cx: &App) -> Task<anyhow::Result<Settings>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            let settings =
                (client.settings_update().body(patch).send().await).map_err(ApiError::from)?;
            Ok(settings.into_inner())
        })
    }

    fn github_auth(&self, cx: &App) -> Task<anyhow::Result<GithubAuthInfo>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            let auth = (client.github_auth_get().send().await).map_err(ApiError::from)?;
            Ok(auth.into_inner())
        })
    }

    fn recheck_github_auth(&self, cx: &App) -> Task<anyhow::Result<Option<GithubAuthInfo>>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            Ok(agentdeck_client::github::recheck(&client).await?)
        })
    }

    fn save_token(&self, token: String, cx: &App) -> Task<anyhow::Result<GithubAuthInfo>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            let body = GithubTokenBody { token };
            let auth =
                (client.github_token_put().body(body).send().await).map_err(ApiError::from)?;
            Ok(auth.into_inner())
        })
    }

    fn sign_out(&self, cx: &App) -> Task<anyhow::Result<GithubAuthInfo>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            let auth = (client.github_token_delete().send().await).map_err(ApiError::from)?;
            Ok(auth.into_inner())
        })
    }

    fn save_client_id(&self, client_id: String, cx: &App) -> Task<anyhow::Result<GithubAuthInfo>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            let body = GithubClientIdBody { client_id };
            let auth =
                (client.github_client_id_put().body(body).send().await).map_err(ApiError::from)?;
            Ok(auth.into_inner())
        })
    }

    fn clear_client_id(&self, cx: &App) -> Task<anyhow::Result<GithubAuthInfo>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            let auth = (client.github_client_id_delete().send().await).map_err(ApiError::from)?;
            Ok(auth.into_inner())
        })
    }

    fn start_sign_in(&self, cx: &App) -> Task<anyhow::Result<DeviceSignIn>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            let sign_in = (client.github_device_start().send().await).map_err(ApiError::from)?;
            Ok(sign_in.into_inner())
        })
    }

    fn cancel_sign_in(&self, cx: &App) -> Task<anyhow::Result<()>> {
        let client = self.client.clone();
        runtime::spawn(cx, async move {
            (client.github_device_cancel().send().await).map_err(ApiError::from)?;
            Ok(())
        })
    }
}

/// Reads a [`WorkspacePanes`]: the tabs, then each pane in their layouts.
/// How long a read of what a view shows ([`Api::snapshot`], [`Api::panes`]) may take before it
/// counts as failed (spec §11 Sidebar, #470). The client has no time limit of its own, so a
/// daemon that took the request but never answers, stuck on a lock say, would hold the read,
/// and every read asked for after it, forever, with nothing on screen to say so. The daemon is
/// on this machine: a read takes milliseconds, a busy one well under a second.
pub const READ_LIMIT: Duration = Duration::from_secs(10);

/// `read`, failing once it has taken longer than `limit`, the daemon's answer still to come.
async fn within<T>(
    limit: Duration,
    read: impl Future<Output = anyhow::Result<T>>,
) -> anyhow::Result<T> {
    match tokio::time::timeout(limit, read).await {
        Ok(read) => read,
        Err(_) => anyhow::bail!("it didn't answer within {limit:?}"),
    }
}

async fn panes(client: Client, workspace: WorkspaceId) -> anyhow::Result<WorkspacePanes> {
    let tabs = client
        .tab_list()
        .id(workspace)
        .send()
        .await
        .map_err(ApiError::from)?
        .into_inner();
    let mut panes = Vec::new();
    for pane in tabs
        .iter()
        .filter_map(|tab| tab.layout.as_ref())
        .flat_map(|l| l.panes())
    {
        panes.extend(pane_if_any(&client, pane).await?);
    }
    Ok(WorkspacePanes { tabs, panes })
}

/// Reads a [`Snapshot`]: the workspaces, then each live one's Suggestions, tabs and the panes
/// in their layouts, then PR sync status, the pull requests, the Repositories with the
/// Workspaces linking each, and the channels.
async fn snapshot(client: Client) -> anyhow::Result<Snapshot> {
    let workspaces = (client.workspace_list().send().await)
        .map_err(ApiError::from)?
        .into_inner();
    let mut panes = Vec::new();
    let mut suggestions = std::collections::HashMap::new();
    for workspace in workspaces.iter().filter(|w| w.archived_at.is_none()) {
        suggestions.insert(
            workspace.id,
            agentdeck_client::repositories::suggestions(&client, workspace.id).await?,
        );
        let tabs = client
            .tab_list()
            .id(workspace.id)
            .send()
            .await
            .map_err(ApiError::from)?
            .into_inner();
        let placed = (tabs.iter()).flat_map(|tab| {
            let panes = tab.layout.as_ref().map(|l| l.panes()).unwrap_or_default();
            panes.into_iter().map(move |pane| (tab, pane))
        });
        for (tab, pane) in placed {
            if let Some(pane) = pane_if_any(&client, pane).await? {
                panes.push(PaneState {
                    pane: pane.id,
                    workspace: workspace.id,
                    state: pane.state,
                    agent: crate::pane::running_agent(&pane),
                    tab: tab.title.clone(),
                });
            }
        }
    }
    Ok(Snapshot {
        workspaces,
        panes,
        pr_sync: Some(
            (client.prs_status().send().await)
                .map_err(ApiError::from)?
                .into_inner(),
        ),
        prs: agentdeck_client::prs::list(&client).await?,
        repositories: agentdeck_client::repositories::list(&client).await?,
        suggestions,
        channels: agentdeck_client::channels::list(&client).await?,
        // Only an offer hangs on it, so failing to read it fails nothing else.
        codex_rule: (agentdeck_client::codex::rule(&client).await).unwrap_or_else(|err| {
            tracing::warn!("reading the Codex rule: {err}");
            None
        }),
    })
}

/// A scripted [`Api`] for tests.
#[cfg(test)]
pub(crate) mod fake {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use agentdeck_client::types::{ChannelMember, CodexRule, RepositoryLinks};
    use agentdeck_core::{AgentState, Layout, PaneId, PaneKind};

    use super::*;

    /// The daemon's defaults: the system theme, a 90-day PR cutoff, `xdg-open`, asking before
    /// quitting and channels pausing after 20 agent posts, nothing overridden.
    pub fn default_settings() -> Settings {
        use agentdeck_client::types::{
            AppearanceSettings, ChannelsSettings, GuiSettings, PrSyncSettings, TerminalSettings,
            ThemePreference,
        };

        Settings {
            appearance: AppearanceSettings {
                theme: ThemePreference::System,
            },
            pr_sync: PrSyncSettings { max_age_days: 90 },
            terminal: TerminalSettings {
                file_opener: agentdeck_core::opener::DEFAULT.into(),
            },
            gui: GuiSettings { confirm_quit: true },
            channels: ChannelsSettings { pause_after: 20 },
            overridden_by_env: Vec::new(),
        }
    }

    /// The rule that lets Codex post without asking, which Codex has once `added`.
    pub fn codex_rule(added: bool) -> CodexRule {
        CodexRule {
            path: "/home/me/.codex/rules/agentdeck.rules".into(),
            line: r#"prefix_rule(pattern = ["agentdeck", "send"], decision = "allow")"#.into(),
            added,
        }
    }

    /// No token from any source and no client ID.
    pub fn signed_out() -> GithubAuthInfo {
        GithubAuthInfo {
            source: agentdeck_client::types::TokenSource::None,
            env_var: None,
            login: None,
            scopes: None,
            rejected: false,
            client_id_set: false,
        }
    }

    /// The daemon's `not_found` refusal, saying `message`.
    fn not_found(message: &str) -> anyhow::Error {
        ApiError {
            message: message.to_owned(),
            code: Some("not_found".into()),
        }
        .into()
    }

    /// A channel asked for: its name, and the pane and role of who joins it first.
    pub type MadeChannel = (String, Option<(PaneId, ChannelRole)>);

    /// Answers every read with what it holds now, and counts the snapshot reads. Writes
    /// change what it holds, as the daemon would, but broadcast nothing.
    #[derive(Default)]
    pub struct FakeApi {
        snapshot: Mutex<Snapshot>,
        reads: Mutex<usize>,
        /// How many times a workspace's tabs and panes were read.
        pane_reads: Mutex<usize>,
        tabs: Mutex<HashMap<WorkspaceId, Vec<Tab>>>,
        panes: Mutex<Vec<Pane>>,
        /// The last id handed to a tab or pane it made.
        made: Mutex<u32>,
        /// Why the next write fails, if it should.
        failure: Mutex<Option<anyhow::Error>>,
        /// Why the next snapshot read fails, if it should.
        read_failure: Mutex<Option<anyhow::Error>>,
        /// The workspaces asked for, in order.
        pub made_workspaces: Mutex<Vec<Request>>,
        /// The PR syncs asked for, in order: whether each was full.
        pub syncs: Mutex<Vec<bool>>,
        /// The agents started.
        pub launched: Mutex<Vec<Launch>>,
        /// The agents renamed: the pane and its new name, in order.
        pub renamed_agents: Mutex<Vec<(PaneId, String)>>,
        /// Each agent marked as an orchestrator, or no longer one, in order.
        pub marked_agents: Mutex<Vec<(PaneId, bool)>>,
        /// Where each Workspace's Canvas has its nodes.
        canvases: Mutex<HashMap<WorkspaceId, Vec<CanvasNode>>>,
        /// Each time nodes were placed, in order.
        pub placed: Mutex<Vec<Vec<CanvasNode>>>,
        /// The channels made: each one's name and who joined it first, in order.
        pub made_channels: Mutex<Vec<MadeChannel>>,
        /// The channels renamed: each one and its new name, in order.
        pub renamed_channels: Mutex<Vec<(ChannelId, String)>>,
        /// The channels deleted, in order.
        pub deleted_channels: Mutex<Vec<ChannelId>>,
        /// The channels joined: each one, the pane and its role, in order.
        pub joined_channels: Mutex<Vec<(ChannelId, PaneId, ChannelRole)>>,
        /// The channels left: each one and the pane, in order.
        pub left_channels: Mutex<Vec<(ChannelId, PaneId)>>,
        /// The channels paused, in order.
        pub paused_channels: Mutex<Vec<ChannelId>>,
        /// The channels resumed, in order.
        pub resumed_channels: Mutex<Vec<ChannelId>>,
        /// How often the Codex rule was added.
        codex_rules_added: Mutex<usize>,
        /// Every channel's posts, oldest first.
        posts: Mutex<HashMap<ChannelId, Vec<Message>>>,
        /// The pages of posts read, in order: the channel, and the post they are before.
        pub posts_read: Mutex<Vec<(ChannelId, Option<i64>)>>,
        /// The user's posts, in order.
        pub posted: Mutex<Vec<(ChannelId, String)>>,
        /// What was sent to agents, in order.
        pub sent: Mutex<Vec<(PaneId, String)>>,
        /// The panes closed, in order.
        pub closed: Mutex<Vec<PaneId>>,
        /// The respawns asked for: the pane and what it runs, in order.
        pub respawned: Mutex<Vec<(PaneId, PaneRun)>>,
        /// The panes whose agents were stopped, in order.
        pub stopped: Mutex<Vec<PaneId>>,
        /// Holds the next stop's answer until its sender sends or drops.
        held_stop: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
        /// The commands run in shells: the pane and the command, in order.
        pub commands: Mutex<Vec<(PaneId, String)>>,
        /// The workspaces archived, in order.
        pub archived: Mutex<Vec<WorkspaceId>>,
        /// The workspaces unarchived, in order.
        pub unarchived: Mutex<Vec<WorkspaceId>>,
        /// The mutes and unmutes asked for: the workspace and whether to mute it, in order.
        pub muted: Mutex<Vec<(WorkspaceId, bool)>>,
        /// The edits asked for: the workspace and what to change, in order.
        pub edits: Mutex<Vec<(WorkspaceId, Change)>>,
        /// The links asked for by GitHub's id: the workspace and the Repository, in order.
        pub links: Mutex<Vec<(WorkspaceId, Repository)>>,
        /// The unlinks asked for: the workspace and the Repository, in order.
        pub unlinks: Mutex<Vec<(WorkspaceId, agentdeck_core::RepositoryId)>>,
        /// The Repositories GitHub shows, by `owner/name` in lower case: what a typed name
        /// resolves to and what linking a Repository the snapshot doesn't hold finds.
        github_repositories: Mutex<HashMap<String, Repository>>,
        /// The names looked up on GitHub, in order.
        pub resolved: Mutex<Vec<RepositoryName>>,
        /// The GitHub repository list as the daemon holds it; loaded, and empty, when unset.
        github_list: Mutex<Option<GithubRepositoryList>>,
        /// Why reading the GitHub repository list fails, while it does.
        github_list_failure: Mutex<Option<String>>,
        /// How many times the GitHub repository list was asked to load again.
        pub github_list_refreshes: Mutex<usize>,
        /// The workspaces deleted, in order.
        pub deleted: Mutex<Vec<WorkspaceId>>,
        /// The settings; the daemon's defaults when unset.
        settings: Mutex<Option<Settings>>,
        /// How many times the settings were read.
        settings_reads: Mutex<usize>,
        /// Holds the next settings read's answer until its sender sends or drops.
        held_settings_read: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
        /// The settings patches sent, in order.
        pub settings_patches: Mutex<Vec<SettingsPatch>>,
        /// Each close asked for: the pull requests, in order.
        pub closes: Mutex<Vec<Vec<PrRef>>>,
        /// The PRs GitHub refuses to close, by their references in lower case, with its
        /// message.
        refused_prs: Mutex<HashMap<String, String>>,
        /// Holds the next close's answer until its sender sends or drops.
        held_close: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
        /// Where the GitHub token comes from; none and no client ID when unset.
        github: Mutex<Option<GithubAuthInfo>>,
        /// How many times the GitHub sign-in was asked to be checked again.
        github_rechecks: Mutex<usize>,
        /// Whether it is a daemon older than the GitHub sign-in check, which has none.
        predates_github_recheck: Mutex<bool>,
        /// The login a pasted token belongs to, and its scopes.
        pub token_login: Mutex<(String, Option<Vec<String>>)>,
        /// The tokens pasted, in order.
        pub saved_tokens: Mutex<Vec<String>>,
        /// The client IDs saved, in order.
        pub saved_client_ids: Mutex<Vec<String>>,
        /// How many sign-ins were started.
        pub sign_ins: Mutex<usize>,
        /// How many sign-ins were cancelled.
        pub cancelled_sign_ins: Mutex<usize>,
    }

    impl FakeApi {
        /// A fake that answers with `snapshot`.
        pub fn with(snapshot: Snapshot) -> Self {
            FakeApi {
                snapshot: Mutex::new(snapshot),
                ..FakeApi::default()
            }
        }

        /// Answers later reads with `snapshot`.
        pub fn set(&self, snapshot: Snapshot) {
            *self.snapshot.lock().unwrap() = snapshot;
        }

        /// What it holds now.
        /// How often the Codex rule was added.
        pub fn codex_rules_added(&self) -> usize {
            *self.codex_rules_added.lock().unwrap()
        }

        pub fn snapshot_now(&self) -> Snapshot {
            self.snapshot.lock().unwrap().clone()
        }

        /// Answers later reads of `workspace`'s tabs with `tabs`.
        pub fn set_tabs(&self, workspace: WorkspaceId, tabs: Vec<Tab>) {
            self.tabs.lock().unwrap().insert(workspace, tabs);
        }

        /// Answers later reads of `workspace`'s Canvas with `nodes`.
        pub fn set_canvas(&self, workspace: WorkspaceId, nodes: Vec<CanvasNode>) {
            self.canvases.lock().unwrap().insert(workspace, nodes);
        }

        /// Answers later reads with `panes`, those in the workspace's layouts.
        pub fn set_panes(&self, panes: Vec<Pane>) {
            *self.panes.lock().unwrap() = panes;
        }

        /// How many snapshots were read.
        pub fn reads(&self) -> usize {
            *self.reads.lock().unwrap()
        }

        /// How many times a workspace's tabs and panes were read.
        pub fn pane_reads(&self) -> usize {
            *self.pane_reads.lock().unwrap()
        }

        /// Fails the next write with `reason`, changing nothing.
        pub fn fail_next(&self, reason: &str) {
            *self.failure.lock().unwrap() = Some(anyhow::Error::msg(reason.to_owned()));
        }

        /// Fails the next snapshot read with `reason`.
        pub fn fail_next_read(&self, reason: &str) {
            *self.read_failure.lock().unwrap() = Some(anyhow::Error::msg(reason.to_owned()));
        }

        /// Fails the next write as the daemon refuses one: `message`, with `code`.
        pub fn refuse_next(&self, code: &str, message: &str) {
            let refusal = ApiError {
                message: message.to_owned(),
                code: Some(code.to_owned()),
            };
            *self.failure.lock().unwrap() = Some(refusal.into());
        }

        /// Posts `text` in `channel` as `author`, an agent whose pane is gone.
        pub fn add_post(&self, channel: ChannelId, author: &str, text: &str) {
            let mut posts = self.posts.lock().unwrap();
            let id = 1 + posts.values().map(Vec::len).sum::<usize>() as i64;
            posts.entry(channel).or_default().push(Message {
                author: author.to_owned(),
                channel_id: channel,
                created_at: "2026-11-12T00:00:00Z".into(),
                id,
                pane: None,
                text: text.to_owned(),
            });
        }

        /// The layout of `workspace`'s tab `tab`.
        pub fn layout(&self, workspace: WorkspaceId, tab: TabId) -> Option<Layout> {
            let tabs = self.tabs.lock().unwrap();
            let tab = tabs.get(&workspace)?.iter().find(|t| t.id == tab)?;
            tab.layout.clone()
        }

        /// The settings it holds now.
        pub fn settings_now(&self) -> Settings {
            (self.settings.lock().unwrap().clone()).unwrap_or_else(default_settings)
        }

        /// Answers later reads with `settings`, as if another client had changed them.
        pub fn set_settings(&self, settings: Settings) {
            *self.settings.lock().unwrap() = Some(settings);
        }

        /// Makes GitHub refuse to close pull request `pr` with `message`.
        pub fn refuse_close_pr(&self, pr: &PrRef, message: &str) {
            (self.refused_prs.lock().unwrap())
                .insert(pr.to_string().to_lowercase(), message.into());
        }

        /// Answers later reads with `prs` as the pull requests PR sync keeps.
        pub fn set_prs(&self, prs: Vec<agentdeck_client::types::PullRequest>) {
            self.snapshot.lock().unwrap().prs = prs;
        }

        /// Holds the next close's answer, as a daemon waiting on GitHub does, until the sender
        /// it returns sends or drops. What the close changes, it changes at once.
        pub fn hold_close(&self) -> tokio::sync::oneshot::Sender<()> {
            let (release, held) = tokio::sync::oneshot::channel();
            *self.held_close.lock().unwrap() = Some(held);
            release
        }

        /// Holds the next stop's answer, as a daemon slow to answer does, until the sender it
        /// returns sends or drops. The stop is recorded at once.
        pub fn hold_stop(&self) -> tokio::sync::oneshot::Sender<()> {
            let (release, held) = tokio::sync::oneshot::channel();
            *self.held_stop.lock().unwrap() = Some(held);
            release
        }

        /// Holds the next settings read's answer, as a slow daemon does, until the sender it
        /// returns sends or drops. The read answers with the settings held when it was asked.
        pub fn hold_settings_read(&self) -> tokio::sync::oneshot::Sender<()> {
            let (release, held) = tokio::sync::oneshot::channel();
            *self.held_settings_read.lock().unwrap() = Some(held);
            release
        }

        /// How many times the settings were read.
        pub fn settings_reads(&self) -> usize {
            *self.settings_reads.lock().unwrap()
        }

        /// The GitHub auth it holds now.
        pub fn github_now(&self) -> GithubAuthInfo {
            (self.github.lock().unwrap().clone()).unwrap_or_else(signed_out)
        }

        /// Answers later reads of the GitHub auth with `auth`.
        pub fn set_github(&self, auth: GithubAuthInfo) {
            *self.github.lock().unwrap() = Some(auth);
        }

        /// How many times the GitHub sign-in was asked to be checked again.
        pub fn github_rechecks(&self) -> usize {
            *self.github_rechecks.lock().unwrap()
        }

        /// Answers as a daemon older than the GitHub sign-in check does from now on.
        pub fn predate_github_recheck(&self) {
            *self.predates_github_recheck.lock().unwrap() = true;
        }

        /// Answers later reads of the GitHub repository list with `list`.
        pub fn set_github_list(&self, list: GithubRepositoryList) {
            *self.github_list.lock().unwrap() = Some(list);
        }

        /// Fails every read of the GitHub repository list with `reason`, or (with `None`)
        /// stops failing them.
        pub fn fail_github_list(&self, reason: Option<&str>) {
            *self.github_list_failure.lock().unwrap() = reason.map(str::to_owned);
        }

        /// How many times the GitHub repository list was asked to load again.
        pub fn github_list_refreshes(&self) -> usize {
            *self.github_list_refreshes.lock().unwrap()
        }

        /// Makes GitHub show `repository`: a typed name resolves to it, and linking it by
        /// name stores it.
        pub fn on_github(&self, repository: Repository) {
            let key = repository.name.to_string().to_lowercase();
            self.github_repositories
                .lock()
                .unwrap()
                .insert(key, repository);
        }

        /// The renames asked for: the workspace and its new name, in order.
        pub fn renames(&self) -> Vec<(WorkspaceId, String)> {
            let edits = self.edits.lock().unwrap();
            (edits.iter())
                .filter_map(|(w, change)| Some((*w, change.name.clone()?)))
                .collect()
        }

        /// The Repository GitHub shows by `name`, or the daemon's `unknown_repository`.
        fn github(&self, name: &RepositoryName) -> anyhow::Result<Repository> {
            let key = name.to_string().to_lowercase();
            let found = self.github_repositories.lock().unwrap().get(&key).cloned();
            found.ok_or_else(|| {
                ApiError {
                    message: format!(
                        "GitHub can't see {name}. Check the name or your token's access."
                    ),
                    code: Some("unknown_repository".into()),
                }
                .into()
            })
        }

        /// Links `workspace` to each of `link` and unlinks it from each of `unlink`, as the
        /// daemon does: a Repository the snapshot doesn't hold by name is found on GitHub, and
        /// one nothing names any more goes. Nothing changes when one can't be found.
        fn relink(
            &self,
            workspace: WorkspaceId,
            link: &[RepositoryName],
            unlink: &[agentdeck_core::RepositoryId],
        ) -> anyhow::Result<()> {
            let mut found = Vec::new();
            for name in link {
                let known = (self.snapshot.lock().unwrap().repositories.iter())
                    .any(|r| r.name.to_string().eq_ignore_ascii_case(&name.to_string()));
                if !known {
                    found.push(self.github(name)?);
                }
            }
            let mut snapshot = self.snapshot.lock().unwrap();
            for repository in found {
                snapshot.repositories.push(RepositoryLinks {
                    id: repository.id,
                    name: repository.name,
                    url: repository.url,
                    private: repository.private,
                    archived: repository.archived,
                    unreachable: false,
                    workspaces: Vec::new(),
                });
            }
            for repository in &mut snapshot.repositories {
                let named = link.iter().any(|n| {
                    n.to_string()
                        .eq_ignore_ascii_case(&repository.name.to_string())
                });
                if named && !repository.workspaces.contains(&workspace) {
                    repository.workspaces.push(workspace);
                }
                if unlink.contains(&repository.id) {
                    repository.workspaces.retain(|w| *w != workspace);
                }
            }
            if let Some(suggested) = snapshot.suggestions.get_mut(&workspace) {
                suggested.retain(|r| {
                    !(link.iter()).any(|n| n.to_string().eq_ignore_ascii_case(&r.name.to_string()))
                });
            }
            let prs = snapshot.prs.clone();
            snapshot.repositories.retain(|repository| {
                !repository.workspaces.is_empty()
                    || prs.iter().any(|pr| pr.repository.id == repository.id)
            });
            snapshot
                .repositories
                .sort_by_key(|r| r.name.to_string().to_lowercase());
            Ok(())
        }

        /// Stamps or clears `workspace`'s `archived_at`, as the daemon does.
        fn set_archived(&self, workspace: WorkspaceId, archived: bool) {
            let mut snapshot = self.snapshot.lock().unwrap();
            if let Some(w) = snapshot.workspaces.iter_mut().find(|w| w.id == workspace) {
                w.archived_at = archived.then(|| "2026-11-14T00:00:00Z".to_owned());
            }
        }

        /// The scripted failure, if any, taking it.
        fn failure(&self) -> Option<anyhow::Error> {
            self.failure.lock().unwrap().take()
        }

        /// A fresh id, from 101 up, so it can't clash with a fixture's.
        fn make_id<T: std::str::FromStr<Err: std::fmt::Debug>>(&self) -> T {
            let mut made = self.made.lock().unwrap();
            *made += 1;
            crate::overview::fixtures::id(100 + *made)
        }

        /// The agent of `pane` as a channel's member.
        fn member(&self, pane: PaneId, role: ChannelRole) -> ChannelMember {
            let panes = self.panes.lock().unwrap();
            let name = panes.iter().find(|held| held.id == pane);
            ChannelMember {
                pane,
                role,
                name: name.and_then(|held| held.name.clone()).unwrap_or_default(),
            }
        }

        /// Changes the channel `id` with `f` and notes `asked` in `list`, unless a failure is
        /// scripted.
        fn change_channel<T>(
            &self,
            id: ChannelId,
            list: &Mutex<Vec<T>>,
            asked: T,
            f: impl FnOnce(&mut Channel),
        ) -> Task<anyhow::Result<()>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            let mut snapshot = self.snapshot.lock().unwrap();
            if let Some(held) = snapshot.channels.iter_mut().find(|held| held.id == id) {
                f(held);
            }
            list.lock().unwrap().push(asked);
            Task::ready(Ok(()))
        }

        /// Adds a shell pane in `tab`, unplaced, in `cwd`.
        fn spawn_shell(&self, tab: TabId, cwd: String) -> PaneId {
            let pane = Pane {
                folder: cwd.clone(),
                cwd,
                ..crate::pane::fixtures::shell_pane(0, tab)
            };
            let pane = Pane {
                id: self.make_id(),
                ..pane
            };
            let id = pane.id;
            self.panes.lock().unwrap().push(pane);
            id
        }
    }

    impl Api for FakeApi {
        fn snapshot(&self, _cx: &App) -> Task<anyhow::Result<Snapshot>> {
            *self.reads.lock().unwrap() += 1;
            if let Some(err) = self.read_failure.lock().unwrap().take() {
                return Task::ready(Err(err));
            }
            Task::ready(Ok(self.snapshot.lock().unwrap().clone()))
        }

        fn panes(&self, workspace: WorkspaceId, _cx: &App) -> Task<anyhow::Result<WorkspacePanes>> {
            *self.pane_reads.lock().unwrap() += 1;
            let mut tabs = self
                .tabs
                .lock()
                .unwrap()
                .get(&workspace)
                .cloned()
                .unwrap_or_default();
            tabs.sort_by_key(|tab| tab.position);
            let shown = |pane: &PaneId| {
                tabs.iter()
                    .filter_map(|tab| tab.layout.as_ref())
                    .any(|layout| layout.contains(*pane))
            };
            let panes: Vec<Pane> = (self.panes.lock().unwrap().iter())
                .filter(|pane| shown(&pane.id))
                .cloned()
                .collect();
            Task::ready(Ok(WorkspacePanes { tabs, panes }))
        }

        fn new_shell_tab(
            &self,
            workspace: WorkspaceId,
            dir: String,
            _cx: &App,
        ) -> Task<anyhow::Result<TabId>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            let tab: TabId = self.make_id();
            let pane = self.spawn_shell(tab, dir);
            let mut tabs = self.tabs.lock().unwrap();
            let tabs = tabs.entry(workspace).or_default();
            let position = tabs.iter().map(|t| t.position + 1).max().unwrap_or(0);
            tabs.push(Tab {
                id: tab,
                layout: Some(Layout::single(pane)),
                position,
                title: "shell".into(),
                workspace_id: workspace,
            });
            Task::ready(Ok(tab))
        }

        fn split_pane(&self, split: Split, _cx: &App) -> Task<anyhow::Result<PaneId>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            let Split { at, direction, cwd } = split;
            let pane = self.spawn_shell(at.tab, cwd);
            let mut tabs = self.tabs.lock().unwrap();
            let layout = (tabs.get_mut(&at.workspace))
                .and_then(|tabs| tabs.iter_mut().find(|t| t.id == at.tab))
                .and_then(|tab| tab.layout.as_mut())
                .expect("the split's tab has a layout");
            layout
                .split(at.pane, direction, pane)
                .expect("the split's pane is in the layout");
            Task::ready(Ok(pane))
        }

        fn close_pane(&self, at: PaneAt, _cx: &App) -> Task<anyhow::Result<()>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            let mut tabs = self.tabs.lock().unwrap();
            let tabs = tabs.entry(at.workspace).or_default();
            // Closing a pane already gone is done, as with the daemon.
            let holder = tabs
                .iter_mut()
                .find(|t| t.id == at.tab && t.layout.as_ref().is_some_and(|l| l.contains(at.pane)));
            if let Some(tab) = holder {
                let layout = tab.layout.take().expect("it holds the pane");
                match layout.remove(at.pane).expect("it holds the pane") {
                    Some(rest) => tab.layout = Some(rest),
                    None => tabs.retain(|t| t.id != at.tab),
                }
            }
            self.panes.lock().unwrap().retain(|p| p.id != at.pane);
            self.closed.lock().unwrap().push(at.pane);
            Task::ready(Ok(()))
        }

        fn respawn_pane(&self, pane: PaneId, run: PaneRun, _cx: &App) -> Task<anyhow::Result<()>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            if let Some(held) = self.panes.lock().unwrap().iter_mut().find(|p| p.id == pane) {
                held.state = AgentState::Unknown;
                held.exit_code = None;
                if run == PaneRun::Shell {
                    held.kind = PaneKind::Shell;
                    held.agent = None;
                    held.session_id = None;
                    held.argv = vec!["/bin/sh".into()];
                }
            }
            self.respawned.lock().unwrap().push((pane, run));
            Task::ready(Ok(()))
        }

        fn stop_pane(&self, pane: PaneId, cx: &App) -> Task<anyhow::Result<()>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            self.stopped.lock().unwrap().push(pane);
            match self.held_stop.lock().unwrap().take() {
                Some(held) => cx.background_executor().spawn(async move {
                    let _ = held.await;
                    Ok(())
                }),
                None => Task::ready(Ok(())),
            }
        }

        fn run_in_shell(
            &self,
            pane: PaneId,
            command: String,
            _cx: &App,
        ) -> Task<anyhow::Result<()>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            self.commands.lock().unwrap().push((pane, command));
            Task::ready(Ok(()))
        }

        fn new_workspace(&self, request: Request, _cx: &App) -> Task<anyhow::Result<WorkspaceId>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            let id: WorkspaceId = self.make_id();
            let made = agentdeck_client::types::Workspace {
                id,
                ..crate::overview::fixtures::workspace(0, &request.name)
            };
            self.snapshot.lock().unwrap().workspaces.push(made);
            if let Err(err) = self.relink(id, &request.link, &[]) {
                self.snapshot
                    .lock()
                    .unwrap()
                    .workspaces
                    .retain(|w| w.id != id);
                return Task::ready(Err(err));
            }
            self.made_workspaces.lock().unwrap().push(request);
            Task::ready(Ok(id))
        }

        fn sync_prs(&self, full: bool, _cx: &App) -> Task<anyhow::Result<()>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            self.syncs.lock().unwrap().push(full);
            Task::ready(Ok(()))
        }

        fn close_prs(&self, prs: Vec<PrRef>, cx: &App) -> Task<anyhow::Result<Vec<PrCloseResult>>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            self.closes.lock().unwrap().push(prs.clone());
            let refused_prs = self.refused_prs.lock().unwrap();
            let mut snapshot = self.snapshot.lock().unwrap();
            let results = (prs.into_iter())
                .map(|pr| {
                    let failed = |error: &str| PrCloseResult {
                        pr: pr.clone(),
                        ok: false,
                        error: Some(error.to_owned()),
                    };
                    // The daemon finds the PR by its Repository's name, ignoring case, and closes
                    // only one stored open and reachable.
                    let named = |repo: &str, number: i64| {
                        repo.eq_ignore_ascii_case(&pr.repository().to_string())
                            && number == i64::from(pr.number())
                    };
                    let stored = snapshot.prs.iter_mut().find(|stored| {
                        named(&stored.repository.name.to_string(), stored.number.into())
                            && stored.state == agentdeck_core::PrState::Open
                            && !stored.unreachable
                    });
                    let Some(stored) = stored else {
                        return failed("Not an open PR");
                    };
                    if let Some(message) = refused_prs.get(&pr.to_string().to_lowercase()) {
                        return failed(message);
                    }
                    // GitHub closed it: the daemon stores it closed and Finished.
                    stored.state = agentdeck_core::PrState::Closed;
                    stored.finished = true;
                    PrCloseResult {
                        pr,
                        ok: true,
                        error: None,
                    }
                })
                .collect();
            match self.held_close.lock().unwrap().take() {
                Some(held) => cx.background_executor().spawn(async move {
                    let _ = held.await;
                    Ok(results)
                }),
                None => Task::ready(Ok(results)),
            }
        }

        fn launch_agent(&self, launch: Launch, _cx: &App) -> Task<anyhow::Result<Launched>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            let tab: TabId = self.make_id();
            let pane: PaneId = self.make_id();
            let workspace = launch.workspace;
            self.launched.lock().unwrap().push(launch);
            Task::ready(Ok(Launched {
                workspace,
                tab,
                pane,
            }))
        }

        fn rename_agent(&self, pane: PaneId, name: String, _cx: &App) -> Task<anyhow::Result<()>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            if let Some(held) = self.panes.lock().unwrap().iter_mut().find(|p| p.id == pane) {
                held.name = Some(name.clone());
            }
            self.renamed_agents.lock().unwrap().push((pane, name));
            Task::ready(Ok(()))
        }

        fn mark_orchestrator(
            &self,
            pane: PaneId,
            orchestrator: bool,
            _cx: &App,
        ) -> Task<anyhow::Result<()>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            if let Some(held) = self.panes.lock().unwrap().iter_mut().find(|p| p.id == pane) {
                held.orchestrator = orchestrator;
            }
            let mut marked = self.marked_agents.lock().unwrap();
            marked.push((pane, orchestrator));
            Task::ready(Ok(()))
        }

        fn canvas(
            &self,
            workspace: WorkspaceId,
            _cx: &App,
        ) -> Task<anyhow::Result<Vec<CanvasNode>>> {
            if let Some(err) = self.read_failure.lock().unwrap().take() {
                return Task::ready(Err(err));
            }
            let canvases = self.canvases.lock().unwrap();
            Task::ready(Ok(canvases.get(&workspace).cloned().unwrap_or_default()))
        }

        fn place(
            &self,
            workspace: WorkspaceId,
            nodes: Vec<CanvasNode>,
            _cx: &App,
        ) -> Task<anyhow::Result<Vec<CanvasNode>>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            let mut canvases = self.canvases.lock().unwrap();
            let canvas = canvases.entry(workspace).or_default();
            canvas.retain(|held| {
                !(nodes.iter()).any(|n| (n.pane, n.channel) == (held.pane, held.channel))
            });
            canvas.extend(nodes.iter().cloned());
            self.placed.lock().unwrap().push(nodes);
            Task::ready(Ok(canvas.clone()))
        }

        fn new_channel(
            &self,
            workspace: WorkspaceId,
            name: String,
            first: Option<(PaneId, ChannelRole)>,
            _cx: &App,
        ) -> Task<anyhow::Result<Channel>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            let channel = Channel {
                id: self.make_id(),
                members: (first.into_iter())
                    .map(|(pane, role)| self.member(pane, role))
                    .collect(),
                ..crate::overview::fixtures::channel(0, workspace, &name, false)
            };
            (self.snapshot.lock().unwrap().channels).push(channel.clone());
            self.made_channels.lock().unwrap().push((name, first));
            Task::ready(Ok(channel))
        }

        fn rename_channel(
            &self,
            channel: ChannelId,
            name: String,
            _cx: &App,
        ) -> Task<anyhow::Result<()>> {
            let (list, to) = (&self.renamed_channels, name.clone());
            self.change_channel(channel, list, (channel, name), |held| held.name = to)
        }

        fn delete_channel(&self, channel: ChannelId, _cx: &App) -> Task<anyhow::Result<()>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            (self.snapshot.lock().unwrap().channels).retain(|held| held.id != channel);
            self.deleted_channels.lock().unwrap().push(channel);
            Task::ready(Ok(()))
        }

        fn join_channel(
            &self,
            channel: ChannelId,
            pane: PaneId,
            role: ChannelRole,
            _cx: &App,
        ) -> Task<anyhow::Result<()>> {
            let member = self.member(pane, role);
            let (list, joined) = (&self.joined_channels, (channel, pane, role));
            self.change_channel(channel, list, joined, |held| {
                held.members.retain(|member| member.pane != pane);
                held.members.push(member);
            })
        }

        fn leave_channel(
            &self,
            channel: ChannelId,
            pane: PaneId,
            _cx: &App,
        ) -> Task<anyhow::Result<()>> {
            self.change_channel(channel, &self.left_channels, (channel, pane), |held| {
                held.members.retain(|member| member.pane != pane);
            })
        }

        fn posts(
            &self,
            channel: ChannelId,
            before: Option<i64>,
            _cx: &App,
        ) -> Task<anyhow::Result<Vec<Message>>> {
            if let Some(err) = self.read_failure.lock().unwrap().take() {
                return Task::ready(Err(err));
            }
            self.posts_read.lock().unwrap().push((channel, before));
            let posts = self.posts.lock().unwrap();
            let posts = posts.get(&channel).map(Vec::as_slice).unwrap_or_default();
            let end = before.map_or(posts.len(), |id| {
                posts.iter().take_while(|post| post.id < id).count()
            });
            let start = end.saturating_sub(POSTS_PAGE);
            Task::ready(Ok(posts[start..end].to_vec()))
        }

        fn post(&self, channel: ChannelId, text: String, _cx: &App) -> Task<anyhow::Result<()>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            self.add_post(channel, "user", &text);
            // The user's post resumes it (spec §14).
            self.change_channel(channel, &self.posted, (channel, text), |held| {
                (held.paused, held.held, held.agent_posts) = (false, 0, 0);
                held.paused_by_user = false;
            })
        }

        fn send_to_agent(&self, pane: PaneId, text: String, _cx: &App) -> Task<anyhow::Result<()>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            self.sent.lock().unwrap().push((pane, text));
            Task::ready(Ok(()))
        }

        fn add_codex_rule(&self, _cx: &App) -> Task<anyhow::Result<()>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            self.snapshot.lock().unwrap().codex_rule = Some(codex_rule(true));
            *self.codex_rules_added.lock().unwrap() += 1;
            Task::ready(Ok(()))
        }

        fn pause_channel(&self, channel: ChannelId, _cx: &App) -> Task<anyhow::Result<()>> {
            self.change_channel(channel, &self.paused_channels, channel, |held| {
                (held.paused, held.paused_by_user) = (true, true);
            })
        }

        fn resume_channel(&self, channel: ChannelId, _cx: &App) -> Task<anyhow::Result<()>> {
            self.change_channel(channel, &self.resumed_channels, channel, |held| {
                (held.paused, held.held, held.agent_posts) = (false, 0, 0);
                held.paused_by_user = false;
            })
        }

        fn archive_workspace(&self, workspace: WorkspaceId, _cx: &App) -> Task<anyhow::Result<()>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            self.set_archived(workspace, true);
            self.archived.lock().unwrap().push(workspace);
            Task::ready(Ok(()))
        }

        fn unarchive_workspace(
            &self,
            workspace: WorkspaceId,
            _cx: &App,
        ) -> Task<anyhow::Result<()>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            self.set_archived(workspace, false);
            self.unarchived.lock().unwrap().push(workspace);
            Task::ready(Ok(()))
        }

        fn edit_workspace(
            &self,
            workspace: WorkspaceId,
            change: Change,
            _cx: &App,
        ) -> Task<anyhow::Result<()>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            if let Err(err) = self.relink(workspace, &change.link, &change.unlink) {
                return Task::ready(Err(err));
            }
            if let Some(name) = &change.name {
                let mut snapshot = self.snapshot.lock().unwrap();
                if let Some(w) = snapshot.workspaces.iter_mut().find(|w| w.id == workspace) {
                    w.name = name.clone();
                }
            }
            self.edits.lock().unwrap().push((workspace, change));
            Task::ready(Ok(()))
        }

        fn resolve_repository(
            &self,
            name: RepositoryName,
            _cx: &App,
        ) -> Task<anyhow::Result<Repository>> {
            self.resolved.lock().unwrap().push(name.clone());
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            Task::ready(self.github(&name))
        }

        fn github_repositories(&self, _cx: &App) -> Task<anyhow::Result<GithubRepositoryList>> {
            if let Some(reason) = self.github_list_failure.lock().unwrap().clone() {
                return Task::ready(Err(anyhow::Error::msg(reason)));
            }
            let list = self.github_list.lock().unwrap().clone();
            Task::ready(Ok(list.unwrap_or_else(|| GithubRepositoryList {
                status: agentdeck_client::types::GithubListStatus::Loaded,
                loaded: 0,
                total: None,
                error: None,
                repositories: Vec::new(),
            })))
        }

        fn refresh_github_repositories(&self, _cx: &App) -> Task<anyhow::Result<()>> {
            *self.github_list_refreshes.lock().unwrap() += 1;
            Task::ready(Ok(()))
        }

        fn link_repository(
            &self,
            workspace: WorkspaceId,
            repository: Repository,
            _cx: &App,
        ) -> Task<anyhow::Result<()>> {
            self.links
                .lock()
                .unwrap()
                .push((workspace, repository.clone()));
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            let mut snapshot = self.snapshot.lock().unwrap();
            if !snapshot.workspaces.iter().any(|w| w.id == workspace) {
                return Task::ready(Err(not_found("workspace not found")));
            }
            if !(snapshot.repositories.iter()).any(|r| r.id == repository.id) {
                snapshot.repositories.push(RepositoryLinks {
                    id: repository.id,
                    name: repository.name,
                    url: repository.url,
                    private: repository.private,
                    archived: repository.archived,
                    unreachable: false,
                    workspaces: Vec::new(),
                });
                (snapshot.repositories).sort_by_key(|r| r.name.to_string().to_lowercase());
            }
            let held = (snapshot.repositories.iter_mut()).find(|r| r.id == repository.id);
            if let Some(held) = held.filter(|r| !r.workspaces.contains(&workspace)) {
                held.workspaces.push(workspace);
            }
            if let Some(suggested) = snapshot.suggestions.get_mut(&workspace) {
                suggested.retain(|r| r.id != repository.id);
            }
            Task::ready(Ok(()))
        }

        fn unlink_repository(
            &self,
            workspace: WorkspaceId,
            repository: agentdeck_core::RepositoryId,
            _cx: &App,
        ) -> Task<anyhow::Result<()>> {
            self.unlinks.lock().unwrap().push((workspace, repository));
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            let linked = (self.snapshot.lock().unwrap().repositories.iter())
                .any(|r| r.id == repository && r.workspaces.contains(&workspace));
            if !linked {
                return Task::ready(Err(not_found("link not found")));
            }
            Task::ready(self.relink(workspace, &[], &[repository]))
        }

        fn set_muted(
            &self,
            workspace: WorkspaceId,
            muted: bool,
            _cx: &App,
        ) -> Task<anyhow::Result<()>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            let mut snapshot = self.snapshot.lock().unwrap();
            if let Some(w) = snapshot.workspaces.iter_mut().find(|w| w.id == workspace) {
                w.muted = muted;
            }
            self.muted.lock().unwrap().push((workspace, muted));
            Task::ready(Ok(()))
        }

        fn delete_workspace(&self, workspace: WorkspaceId, _cx: &App) -> Task<anyhow::Result<()>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            let mut snapshot = self.snapshot.lock().unwrap();
            snapshot.workspaces.retain(|w| w.id != workspace);
            // Its Links go, and each Repository no Link and no kept PR names any more.
            for repository in &mut snapshot.repositories {
                repository.workspaces.retain(|w| *w != workspace);
            }
            let prs = std::mem::take(&mut snapshot.prs);
            snapshot.repositories.retain(|repository| {
                !repository.workspaces.is_empty()
                    || prs.iter().any(|pr| pr.repository.id == repository.id)
            });
            snapshot.prs = prs;
            self.deleted.lock().unwrap().push(workspace);
            Task::ready(Ok(()))
        }

        fn settings(&self, cx: &App) -> Task<anyhow::Result<Settings>> {
            *self.settings_reads.lock().unwrap() += 1;
            let settings = self.settings_now();
            match self.held_settings_read.lock().unwrap().take() {
                Some(held) => cx.background_executor().spawn(async move {
                    let _ = held.await;
                    Ok(settings)
                }),
                None => Task::ready(Ok(settings)),
            }
        }

        fn update_settings(
            &self,
            patch: SettingsPatch,
            _cx: &App,
        ) -> Task<anyhow::Result<Settings>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            let mut settings = self.settings_now();
            if let Some(theme) = patch.appearance.as_ref().and_then(|a| a.theme) {
                settings.appearance.theme = theme;
            }
            if let Some(days) = patch.pr_sync.as_ref().and_then(|p| p.max_age_days) {
                settings.pr_sync.max_age_days = days;
            }
            if let Some(opener) = patch.terminal.as_ref().and_then(|t| t.file_opener.clone()) {
                settings.terminal.file_opener = opener;
            }
            if let Some(confirm) = patch.gui.as_ref().and_then(|g| g.confirm_quit) {
                settings.gui.confirm_quit = confirm;
            }
            if let Some(posts) = patch.channels.as_ref().and_then(|c| c.pause_after) {
                settings.channels.pause_after = posts;
            }
            self.set_settings(settings.clone());
            self.settings_patches.lock().unwrap().push(patch);
            Task::ready(Ok(settings))
        }

        fn github_auth(&self, _cx: &App) -> Task<anyhow::Result<GithubAuthInfo>> {
            Task::ready(Ok(self.github_now()))
        }

        fn recheck_github_auth(&self, _cx: &App) -> Task<anyhow::Result<Option<GithubAuthInfo>>> {
            *self.github_rechecks.lock().unwrap() += 1;
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            let older = *self.predates_github_recheck.lock().unwrap();
            Task::ready(Ok((!older).then(|| self.github_now())))
        }

        fn save_token(&self, token: String, _cx: &App) -> Task<anyhow::Result<GithubAuthInfo>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            let (login, scopes) = self.token_login.lock().unwrap().clone();
            let auth = GithubAuthInfo {
                source: agentdeck_client::types::TokenSource::Keyring,
                login: Some(login),
                scopes,
                rejected: false,
                ..self.github_now()
            };
            self.set_github(auth.clone());
            self.saved_tokens.lock().unwrap().push(token);
            Task::ready(Ok(auth))
        }

        fn sign_out(&self, _cx: &App) -> Task<anyhow::Result<GithubAuthInfo>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            let auth = GithubAuthInfo {
                source: agentdeck_client::types::TokenSource::None,
                login: None,
                scopes: None,
                rejected: false,
                ..self.github_now()
            };
            self.set_github(auth.clone());
            Task::ready(Ok(auth))
        }

        fn save_client_id(
            &self,
            client_id: String,
            _cx: &App,
        ) -> Task<anyhow::Result<GithubAuthInfo>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            let auth = GithubAuthInfo {
                client_id_set: true,
                ..self.github_now()
            };
            self.set_github(auth.clone());
            self.saved_client_ids.lock().unwrap().push(client_id);
            Task::ready(Ok(auth))
        }

        fn clear_client_id(&self, _cx: &App) -> Task<anyhow::Result<GithubAuthInfo>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            let auth = GithubAuthInfo {
                client_id_set: false,
                ..self.github_now()
            };
            self.set_github(auth.clone());
            Task::ready(Ok(auth))
        }

        fn start_sign_in(&self, _cx: &App) -> Task<anyhow::Result<DeviceSignIn>> {
            if let Some(err) = self.failure() {
                return Task::ready(Err(err));
            }
            *self.sign_ins.lock().unwrap() += 1;
            Task::ready(Ok(DeviceSignIn {
                user_code: "WDJB-MJHT".into(),
                verification_uri: "https://github.com/login/device".into(),
                expires_at: (chrono::Utc::now() + chrono::TimeDelta::seconds(872))
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            }))
        }

        fn cancel_sign_in(&self, _cx: &App) -> Task<anyhow::Result<()>> {
            *self.cancelled_sign_ins.lock().unwrap() += 1;
            Task::ready(Ok(()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod within {
        use super::*;

        #[tokio::test]
        async fn should_give_a_read_that_answers_in_time() {
            let read = within(Duration::from_secs(5), async { Ok(7) }).await;

            assert_eq!(read.unwrap(), 7);
        }

        /// A daemon that takes the connection and never answers: the listener's backlog
        /// accepts it, and nobody reads the request.
        #[tokio::test]
        async fn should_fail_a_read_of_a_daemon_that_never_answers() {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let client = agentdeck_client::authenticated(&url, "token").unwrap();

            let read = within(Duration::from_millis(200), snapshot(client)).await;

            let err = read.expect_err("no answer");
            assert_eq!(err.to_string(), "it didn't answer within 200ms");
            drop(listener);
        }
    }
}
