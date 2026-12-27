//! The rule that lets Codex post without asking (spec §14).

use crate::error::OLDER_DAEMON;
use crate::types::CodexRule;
use crate::{ApiError, Client};

/// The rule, and whether Codex has it; `None` from a daemon older than the route, which can't
/// add it.
pub async fn rule(client: &Client) -> Result<Option<CodexRule>, ApiError> {
    match client.codex_rule_get().send().await {
        Ok(rule) => Ok(Some(rule.into_inner())),
        Err(err) => match ApiError::from(err) {
            ApiError {
                message,
                code: None,
            } if message == OLDER_DAEMON => Ok(None),
            err => Err(err),
        },
    }
}
