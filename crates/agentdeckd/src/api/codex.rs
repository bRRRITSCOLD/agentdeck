//! The rule that lets Codex post without asking: `/v1/codex/rule` (spec §14).

use std::path::PathBuf;

use agentdeck_core::ws::Entity;
use dropshot::{ErrorStatusCode, HttpError, HttpResponseOk, RequestContext, endpoint};

use super::{ApiContext, Authorized, server_error};
use crate::agents::{codex, codex_rule};
use crate::model::CodexRule;

/// The id a [`Entity::CodexRule`] event names: there is one rule.
const RULE_ID: &str = "rule";

/// Codex's home as a pane gets it: `CODEX_HOME` and `HOME` are passed on to every pane.
fn home() -> Result<PathBuf, HttpError> {
    codex::home(&std::env::vars_os().collect()).ok_or_else(|| unwritable("$HOME isn't set"))
}

fn unwritable(why: impl std::fmt::Display) -> HttpError {
    server_error(
        ErrorStatusCode::INTERNAL_SERVER_ERROR,
        "codex_rule",
        why.to_string(),
    )
}

/// The rule that lets Codex run `agentdeck send` without asking, and whether Codex has it.
#[endpoint { method = GET, path = "/v1/codex/rule" }]
pub(crate) async fn codex_rule_get(
    _rqctx: RequestContext<ApiContext>,
    _auth: Authorized,
) -> Result<HttpResponseOk<CodexRule>, HttpError> {
    let home = home()?;
    let rule = tokio::task::spawn_blocking(move || codex_rule::read(&home)).await;
    rule.map(HttpResponseOk).map_err(unwritable)
}

/// Adds the rule to Codex's rules, keeping all they hold, and answers with it.
///
/// Changes nothing when Codex has it already. A Codex that is running reads it once it is
/// started again. A file that can't be written is 500 `codex_rule`, saying why.
#[endpoint { method = PUT, path = "/v1/codex/rule" }]
pub(crate) async fn codex_rule_put(
    rqctx: RequestContext<ApiContext>,
    _auth: Authorized,
) -> Result<HttpResponseOk<CodexRule>, HttpError> {
    let home = home()?;
    let path = home.join("rules").join(codex_rule::FILE);
    let rule = tokio::task::spawn_blocking(move || codex_rule::add(&home))
        .await
        .map_err(unwritable)?
        .map_err(|err| unwritable(format!("couldn't write {}: {err}", path.display())))?;
    rqctx.context().events.changed(Entity::CodexRule, RULE_ID);
    Ok(HttpResponseOk(rule))
}
