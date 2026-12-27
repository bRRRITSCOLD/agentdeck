//! `agentdeck send` and `agentdeck channel …` (spec §14). Unlike the other commands they default
//! their workspace, and who posts, from the pane they run in: an agent's channels are its own
//! workspace's.

use agentdeck_client::types::{Channel, ChannelPatch, MemberRole, Message, NewChannel, NewMessage};
use agentdeck_client::{ApiError, Client, panes};
use agentdeck_core::{ChannelId, ChannelRole, PaneId, WorkspaceId};
use clap::CommandFactory;
use clap::error::ErrorKind;
use serde_json::json;

use crate::cli::{ChannelAt, ChannelCommand, Cli};
use crate::commands::{Output, listed_panes, pane_id, workspace_id};
use crate::render;

/// The most messages the daemon answers at once.
const PAGE: u32 = 200;

/// How many `channel log` prints without `--limit`.
const LOG: u32 = 50;

/// The pane this runs in, as its environment names it; nothing in any other shell.
struct Here {
    pane: Option<PaneId>,
    workspace: Option<String>,
}

impl Here {
    fn from_env() -> Here {
        let var = |name| std::env::var(name).ok();
        Here {
            pane: var("AGENTDECK_PANE").and_then(|id| id.parse().ok()),
            workspace: var("AGENTDECK_WORKSPACE").filter(|id| !id.is_empty()),
        }
    }

    /// The workspace `ws` names, else this pane's; `None` with neither.
    async fn workspace(
        &self,
        client: &Client,
        ws: Option<&str>,
    ) -> anyhow::Result<Option<WorkspaceId>> {
        match ws.or(self.workspace.as_deref()) {
            Some(ws) => Ok(Some(workspace_id(client, ws).await?)),
            None => Ok(None),
        }
    }

    /// The channel `at` names: by its id, or by its name in a workspace.
    async fn channel(&self, client: &Client, at: &ChannelAt) -> anyhow::Result<Channel> {
        if let Ok(id) = at.channel.parse::<ChannelId>() {
            let channel = client.channel_get().id(id).send().await;
            return Ok(channel.map_err(ApiError::from)?.into_inner());
        }
        let name = bare(&at.channel);
        let Some(workspace) = self.workspace(client, at.ws.as_deref()).await? else {
            return Err(needs_ws());
        };
        let channels = client.channel_list().workspace(workspace).send().await;
        (channels.map_err(ApiError::from)?.into_inner().into_iter())
            .find(|channel| channel.name == name)
            .ok_or_else(|| anyhow::anyhow!("no channel #{name} in that workspace (not_found)"))
    }

    /// This pane when an agent runs in it, so what is asked is asked by that agent; `None` for
    /// the user, at a plain shell inside a pane too.
    async fn agent(&self, client: &Client) -> anyhow::Result<Option<PaneId>> {
        let Some(id) = self.pane else {
            return Ok(None);
        };
        let pane = panes::pane_if_any(client, id).await?;
        Ok(pane
            .filter(|pane| pane.agent.or(pane.hosted_agent).is_some())
            .map(|pane| pane.id))
    }

    /// The pane `reference` names in `workspace`, by its agent's name or by an id, else this
    /// one.
    async fn member(
        &self,
        client: &Client,
        workspace: WorkspaceId,
        reference: Option<&str>,
    ) -> anyhow::Result<PaneId> {
        let Some(reference) = reference else {
            return self.pane.ok_or_else(|| {
                usage(
                    ErrorKind::MissingRequiredArgument,
                    "name the pane: only inside one does this mean the pane it runs in",
                )
            });
        };
        if let Ok(id) = reference.parse() {
            return Ok(id);
        }
        let listed = listed_panes(client, Some(workspace)).await?;
        let named = (listed.iter()).find(|listed| listed.pane.name.as_deref() == Some(reference));
        match named {
            Some(listed) => Ok(listed.pane.id),
            None => pane_id(client, reference).await.map_err(|err| {
                err.context(format!(
                    "no agent is called `{reference}` in that workspace"
                ))
            }),
        }
    }
}

/// `name` without the `#` it may be written with.
fn bare(name: &str) -> &str {
    name.strip_prefix('#').unwrap_or(name)
}

/// A mistake in how the command was written, which clap prints with its usage.
fn usage(kind: ErrorKind, message: &str) -> anyhow::Error {
    Cli::command().error(kind, message).into()
}

fn needs_ws() -> anyhow::Error {
    usage(
        ErrorKind::MissingRequiredArgument,
        "a channel's name belongs to a workspace: pass --ws <WS>",
    )
}

/// The pane whose agent runs this command; `None` for the user.
pub async fn calling_agent(client: &Client) -> anyhow::Result<Option<PaneId>> {
    Here::from_env().agent(client).await
}

/// `agentdeck send`: posts as the agent of the pane it runs in, else as the user.
pub async fn send(client: &Client, at: &ChannelAt, text: String) -> anyhow::Result<Output> {
    let here = Here::from_env();
    let channel = here.channel(client, at).await?;
    let pane = here.agent(client).await?;
    let posted = client
        .channel_post()
        .id(channel.id)
        .body(NewMessage { pane, text })
        .send()
        .await
        .map_err(ApiError::from)?;
    let human = if posted.held {
        format!(
            "held: #{} is paused until the user resumes it\n",
            channel.name
        )
    } else {
        format!("posted to #{}\n", channel.name)
    };
    Output::new(&*posted, human)
}

/// `agentdeck channel …`.
pub async fn run(client: &Client, command: ChannelCommand) -> anyhow::Result<Output> {
    let here = Here::from_env();
    match command {
        ChannelCommand::Ls { ws } => {
            let mut request = client.channel_list();
            if let Some(workspace) = here.workspace(client, ws.as_deref()).await? {
                request = request.workspace(workspace);
            }
            let channels = request.send().await.map_err(ApiError::from)?.into_inner();
            let workspaces = client.workspace_list().send().await;
            let workspaces = workspaces.map_err(ApiError::from)?;
            Output::new(&channels, render::channels(&channels, &workspaces))
        }
        ChannelCommand::New { name, ws } => {
            let Some(workspace) = here.workspace(client, ws.as_deref()).await? else {
                return Err(needs_ws());
            };
            let new = NewChannel {
                name: bare(&name).to_owned(),
                members: Vec::new(),
            };
            let made = client.channel_create().id(workspace).body(new);
            let channel = made.send().await.map_err(ApiError::from)?;
            Output::new(&*channel, format!("made #{}\n", channel.name))
        }
        ChannelCommand::Rename { at, name } => {
            let old = here.channel(client, &at).await?;
            let patch = ChannelPatch {
                name: bare(&name).to_owned(),
            };
            let renamed = client.channel_update().id(old.id).body(patch);
            let channel = renamed.send().await.map_err(ApiError::from)?;
            let human = format!("renamed #{} to #{}\n", old.name, channel.name);
            Output::new(&*channel, human)
        }
        ChannelCommand::Rm { at } => {
            let channel = here.channel(client, &at).await?;
            (client.channel_delete().id(channel.id).send().await).map_err(ApiError::from)?;
            Output::new(
                &json!({ "id": channel.id, "deleted": true }),
                format!("deleted #{}\n", channel.name),
            )
        }
        ChannelCommand::Join { at, pane, listen } => {
            let channel = here.channel(client, &at).await?;
            let workspace = channel.workspace_id;
            let pane = here.member(client, workspace, pane.as_deref()).await?;
            let role = match listen {
                true => ChannelRole::Listener,
                false => ChannelRole::Member,
            };
            let joining = client.channel_member_put().id(channel.id).pane(pane);
            let joined = joining.body(MemberRole { role }).send().await;
            let channel = joined.map_err(ApiError::from)?;
            let as_listener = if listen { ", listening" } else { "" };
            let human = format!(
                "{} joined #{}{as_listener}\n",
                member_name(&channel, pane),
                channel.name
            );
            Output::new(&*channel, human)
        }
        ChannelCommand::Leave { at, pane } => {
            let channel = here.channel(client, &at).await?;
            let workspace = channel.workspace_id;
            let pane = here.member(client, workspace, pane.as_deref()).await?;
            let leaving = client.channel_member_delete().id(channel.id).pane(pane);
            leaving.send().await.map_err(ApiError::from)?;
            let human = format!("{} left #{}\n", member_name(&channel, pane), channel.name);
            Output::new(
                &json!({ "channel_id": channel.id, "pane": pane, "left": true }),
                human,
            )
        }
        ChannelCommand::Log { at, limit } => {
            let channel = here.channel(client, &at).await?;
            let messages = newest(client, channel.id, limit.unwrap_or(LOG)).await?;
            Output::new(&messages, render::channel_log(&messages, &chrono::Local))
        }
        ChannelCommand::Pause { at } => {
            if here.agent(client).await?.is_some() {
                anyhow::bail!("only the user can pause a channel");
            }
            let was = here.channel(client, &at).await?;
            let paused = client.channel_pause().id(was.id).send().await;
            let channel = paused.map_err(ApiError::from)?;
            let human = match was.paused {
                true => format!("#{} is already paused\n", channel.name),
                false => format!("paused #{}\n", channel.name),
            };
            Output::new(&*channel, human)
        }
        ChannelCommand::Resume { at } => {
            if here.agent(client).await?.is_some() {
                anyhow::bail!("only the user can resume a paused channel");
            }
            let was = here.channel(client, &at).await?;
            let resumed = client.channel_resume().id(was.id).send().await;
            let channel = resumed.map_err(ApiError::from)?;
            let human = match was.paused {
                true => format!("resumed #{}\n", channel.name),
                false => format!("#{} isn't paused\n", channel.name),
            };
            Output::new(&*channel, human)
        }
    }
}

/// What `pane` is called in `channel`, else its id.
fn member_name(channel: &Channel, pane: PaneId) -> String {
    let member = channel.members.iter().find(|member| member.pane == pane);
    member.map_or_else(|| pane.to_string(), |member| member.name.clone())
}

/// The newest `limit` messages of channel `id`, oldest first.
async fn newest(client: &Client, id: ChannelId, limit: u32) -> anyhow::Result<Vec<Message>> {
    let mut messages: Vec<Message> = Vec::new();
    let mut left = limit;
    while left > 0 {
        let asked = left.min(PAGE);
        let mut request = client.channel_messages().id(id).limit(asked);
        if let Some(oldest) = messages.first() {
            request = request.before(oldest.id);
        }
        let page = request.send().await.map_err(ApiError::from)?.into_inner();
        let last = page.len() < asked as usize;
        messages.splice(..0, page);
        if last {
            break;
        }
        left -= asked;
    }
    Ok(messages)
}
