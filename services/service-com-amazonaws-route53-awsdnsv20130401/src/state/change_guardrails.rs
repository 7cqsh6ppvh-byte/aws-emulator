// SPDX-License-Identifier: CC0-1.0

//! The CHANGE GUARDRAILS a hosted zone has turned on, and how a request that names some of
//! them is applied to that set.
//!
//! `ChangeGuardrail`'s own documentation: "A Change Guardrail and its status. A Change
//! Guardrail checks each change to the records in a hosted zone, and rejects the change if
//! the check fails." Which guardrails exist is the SERVICE's catalog
//! ([`crate::state::CHANGE_GUARDRAILS`]); which of them are ON is per-zone state, and
//! `CreateHostedZone$ChangeGuardrails` and `UpdateHostedZoneFeatures$ChangeGuardrails` are
//! the two requests that set it.
//!
//! A request names SOME guardrails and a status for each, so it is applied to the set the
//! zone holds rather than replacing it: a guardrail the request does not name keeps the
//! status it had. The whole request is validated before anything is committed, so a request
//! naming one unusable entry leaves the zone exactly as it was.

use std::collections::BTreeSet;

use crate::ops::types::ChangeGuardrail;
use crate::state::{
    CHANGE_GUARDRAILS, CHANGE_GUARDRAIL_DISABLED, CHANGE_GUARDRAIL_ENABLED,
};

/// Apply the guardrail statuses `requested` asks for to the set of guardrails a zone has
/// turned on, or report why the request cannot be applied.
///
/// `Err` carries the refusal text for the caller's `InvalidInput`: a name outside the
/// service's catalog names no guardrail, a status outside the modelled pair is no status for
/// one, and naming the same guardrail twice asks for two statuses at once.
pub fn apply(enabled: &mut BTreeSet<String>, requested: &[ChangeGuardrail]) -> Result<(), String> {
    let mut updated = enabled.clone();
    let mut named: Vec<&str> = Vec::with_capacity(requested.len());
    for guardrail in requested {
        if !CHANGE_GUARDRAILS.contains(&guardrail.name.as_str()) {
            return Err(format!(
                "Invalid request: {} is not a change guardrail",
                guardrail.name
            ));
        }
        if named.contains(&guardrail.name.as_str()) {
            return Err(format!(
                "Invalid request: the change guardrail {} is named more than once",
                guardrail.name
            ));
        }
        named.push(guardrail.name.as_str());
        match guardrail.status.as_str() {
            CHANGE_GUARDRAIL_ENABLED => {
                updated.insert(guardrail.name.clone());
            }
            CHANGE_GUARDRAIL_DISABLED => {
                updated.remove(&guardrail.name);
            }
            other => {
                return Err(format!(
                    "Invalid request: {other} is not a status of the change guardrail {}",
                    guardrail.name
                ));
            }
        }
    }
    *enabled = updated;
    Ok(())
}
