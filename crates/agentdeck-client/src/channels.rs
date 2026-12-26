//! Channels as the GUI reads them (spec §14).

use crate::error::none_if_older;
use crate::types::Channel;
use crate::{ApiError, Client};

/// Every Workspace's channels, by Workspace, then name. A daemon older than the route has none
/// to give, and lists none rather than failing.
pub async fn list(client: &Client) -> Result<Vec<Channel>, ApiError> {
    none_if_older(client.channel_list().send().await)
}
