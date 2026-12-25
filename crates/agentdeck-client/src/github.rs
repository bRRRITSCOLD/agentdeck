//! The GitHub sign-in as Settings reads it (spec §4 `/v1/github/auth`, §11 Settings).

use crate::error::OLDER_DAEMON;
use crate::types::GithubAuthInfo;
use crate::{ApiError, Client};

/// Asks the daemon to read the token's sources again and check the token with GitHub, a
/// token check rather than a PR sync, and answers with the sign-in as `GET /v1/github/auth`
/// does. A daemon older than the route (before `API_VERSION` 33) can't, and answers `None`
/// rather than failing: the caller reads the sign-in as before while its banner offers the
/// restart.
pub async fn recheck(client: &Client) -> Result<Option<GithubAuthInfo>, ApiError> {
    match client.github_auth_refresh().send().await {
        Ok(auth) => Ok(Some(auth.into_inner())),
        Err(err) => match ApiError::from(err) {
            ApiError {
                message,
                code: None,
            } if message == OLDER_DAEMON => Ok(None),
            err => Err(err),
        },
    }
}
