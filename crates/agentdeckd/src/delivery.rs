//! Delivery of channel posts (spec §14): what waits for each member is typed into its pane as
//! one message, once its agent is idle or done.
//!
//! What waits is in the database (`channel_members.delivered` and the messages after it), so it
//! outlives the daemon. One task looks for it when a channel changes or an agent turns idle or
//! done, and again after a while when only time stands in the way ([`Gate::Wait`]); with
//! nothing waiting it sleeps. A member's place is saved before its message is typed, so a
//! daemon killed in between never types one twice.

use std::time::Duration;

use agentdeck_core::ws::{Entity, ServerMessage};
use agentdeck_core::{AgentState, PaneId};
use tokio::sync::broadcast::error::RecvError;
use tokio::time::Instant;

use crate::db::{self, Db, DbError};
use crate::events::Events;
use crate::terminal::Terminals;
use crate::terminal::pane::{BETWEEN_POSTS, Gate};

/// How long to leave it after the database fails.
const RETRY: Duration = Duration::from_secs(5);

/// Starts delivering, first what waited when the daemon last stopped.
pub fn start(db: Db, terminals: Terminals, events: &Events) {
    let mut events = events.subscribe();
    tokio::spawn(async move {
        let mut again = Some(Instant::now());
        loop {
            let time = async {
                match again {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                event = events.recv() => match event {
                    Ok(event) if !may_deliver(&event) => continue,
                    // Missed some: one of them may have been about a post.
                    Ok(_) | Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return,
                },
                () = time => {}
            }
            let wait = deliver_all(&db, &terminals).await.unwrap_or_else(|err| {
                tracing::warn!("delivering channel posts: {err}");
                Some(RETRY)
            });
            again = wait.map(|wait| Instant::now() + wait);
        }
    });
}

/// Whether `event` can mean that a post can go in now: something was posted or resumed, or an
/// agent is ready for more.
fn may_deliver(event: &ServerMessage) -> bool {
    matches!(
        event,
        ServerMessage::Changed {
            entity: Entity::Channel,
            ..
        } | ServerMessage::State {
            state: AgentState::Idle | AgentState::Done,
            ..
        }
    )
}

/// Types what waits for each pane that is ready for it. Returns how long until it is worth
/// looking again without an event; `None` when only an event can change anything.
async fn deliver_all(db: &Db, terminals: &Terminals) -> Result<Option<Duration>, DbError> {
    let mut soonest: Option<Duration> = None;
    for id in db.call(|c| db::channels::waiting_panes(c)).await? {
        let Some(pane) = terminals.get(id) else {
            continue;
        };
        let wait = match pane.post_gate() {
            Gate::Later => continue,
            Gate::Wait(wait) => wait,
            Gate::Ready => {
                deliver(db, terminals, id).await?;
                BETWEEN_POSTS
            }
        };
        soonest = Some(soonest.map_or(wait, |soonest| soonest.min(wait)));
    }
    Ok(soonest)
}

/// Types what waits for `pane` as one message, its place saved first. When the pane is no longer
/// ready by then, its place is put back.
async fn deliver(db: &Db, terminals: &Terminals, id: PaneId) -> Result<(), DbError> {
    let Some(waiting) = db.call(move |c| db::channels::take_waiting(c, id)).await? else {
        return Ok(());
    };
    let typed = terminals
        .get(id)
        .is_some_and(|pane| pane.post(waiting.text.as_bytes()));
    if typed {
        tracing::info!("typed {} channel posts into pane {id}", waiting.posts);
        return Ok(());
    }
    db.call(move |c| db::channels::put_back(c, id, &waiting.moved))
        .await
}
