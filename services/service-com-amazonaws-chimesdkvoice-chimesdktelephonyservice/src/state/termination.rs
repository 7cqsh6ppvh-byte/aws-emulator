// SPDX-License-Identifier: CC0-1.0

//! A Voice Connector's TERMINATION settings: the one configuration
//! `PutVoiceConnectorTermination` writes and `GetVoiceConnectorTermination` reports.
//!
//! Termination settings are a SUB-RESOURCE of a Voice Connector ("Termination settings
//! enable SIP hosts to make outbound calls using an Amazon Chime SDK Voice Connector",
//! `smithy_query(query="shape", shape="Termination")`), reached under that connector's own
//! path (`/voice-connectors/{VoiceConnectorId}/termination`). They are therefore held ON the
//! connector's record ([`super::VoiceConnectorRecord::termination`]) rather than in a second
//! map keyed by connector id: a map beside the connectors would outlive the connector a
//! delete removes, and a later connector minted under a recycled id would inherit settings
//! nobody wrote for it.
//!
//! The record below is what a write stores and a read projects, so the write's answer and
//! every later read of the same connector report one configuration. A connector that holds no
//! record holds no termination settings, which is a MISS for the read of that sub-resource
//! rather than an empty report — the two sentences below word the two ways that miss happens.

use crate::ops::types::{NotFoundException, Termination};

/// The calls-per-second ceiling a stored configuration carries when the write named none.
///
/// From the model: `Termination$CpsLimit` is "The limit on calls per second. Max value based
/// on account service quota. Default value of 1."
/// (`smithy_query(query="shape", shape="Termination")`).
pub const DEFAULT_CPS_LIMIT: i32 = 1;

/// Whether termination is switched OFF in a configuration whose write named no `Disabled`.
///
/// From the model: `Termination$Disabled` is "When termination is disabled, outbound calls
/// cannot be made" — the member that SWITCHES OFF a configuration, so a write that does not
/// ask for that leaves the settings it just wrote in force.
pub const DEFAULT_DISABLED: bool = false;

/// One Voice Connector's persisted termination settings.
///
/// Mirrors the model's `Termination` structure, with the members a stored configuration
/// always has held as non-optional: it always has a calls-per-second ceiling (the write's
/// value, or [`DEFAULT_CPS_LIMIT`]), an on/off state (the write's value, or
/// [`DEFAULT_DISABLED`]) and both allow lists — empty when the write named none, which is
/// what lets every read of a stored configuration report them. `default_phone_number` stays
/// optional because a configuration only has an outbound calling number when the write named
/// one.
#[derive(Debug, Clone, Default)]
pub struct TerminationRecord {
    pub cps_limit: i32,
    pub default_phone_number: Option<String>,
    pub calling_regions: Vec<String>,
    pub cidr_allowed_list: Vec<String>,
    pub disabled: bool,
}

/// `NotFoundException`'s payload for a READ of termination settings whose connector id names
/// no stored connector.
///
/// This read resolves TWO things — the connector and the termination configuration held on it
/// — and the wire reports a miss on either with ONE sentence naming both, which is NOT the
/// sentence a top-level connector read is refused with
/// ([`super::voice_connector_not_found`]): a not-found refusal of this service is worded for
/// the RESOURCE PATH the request addressed, so each path's sentence is stated once here
/// rather than one sentence being shared by every path. The fixed text below is the one
/// recorded for this path in the `chime-sdk-voice-voice-connector-not-found-and-list` and
/// `chime-sdk-voice-voice-connector-not-found-errors` traces of the `simparity-wire-aws-v1`
/// corpus; the only variable part is the id the request's URI label carried.
pub fn voice_connector_termination_not_found(voice_connector_id: &str) -> NotFoundException {
    super::not_found(format!(
        "Could not find VoiceConnector or Termination for voiceConnector '{voice_connector_id}'"
    ))
}

/// `NotFoundException`'s payload for a read of termination settings whose connector IS stored
/// but holds no configuration — one nothing ever wrote, or one a delete removed.
///
/// The read resolves two resources, and the wire names the one it could not resolve: the
/// connector was found, so this sentence states the missing TERMINATION and carries the
/// connector's id unquoted, which is neither the sentence stated when the connector itself is
/// the miss ([`voice_connector_termination_not_found`]) nor the top-level connector read's
/// ([`super::voice_connector_not_found`]). Each path, and each miss under it, is worded once
/// here rather than sharing one sentence.
pub fn termination_not_found(voice_connector_id: &str) -> NotFoundException {
    super::not_found(format!(
        "Could not find Termination for VoiceConnector {voice_connector_id}"
    ))
}

impl TerminationRecord {
    /// The record a `PutVoiceConnectorTermination` request asks for.
    ///
    /// The write REPLACES the connector's whole termination configuration — the operation
    /// carries one `Termination` structure and no member-wise patch — so every member of the
    /// stored record comes from THIS request: the value it named, or this service's default
    /// for a member it did not name.
    #[must_use]
    pub fn from_shape(requested: &Termination) -> Self {
        Self {
            cps_limit: requested.cps_limit.unwrap_or(DEFAULT_CPS_LIMIT),
            default_phone_number: requested.default_phone_number.clone(),
            calling_regions: requested.calling_regions.clone().unwrap_or_default(),
            cidr_allowed_list: requested.cidr_allowed_list.clone().unwrap_or_default(),
            disabled: requested.disabled.unwrap_or(DEFAULT_DISABLED),
        }
    }

    /// Project the stored record onto the model's `Termination` shape — the one conversion
    /// every operation that reports termination settings goes through, so the write's answer
    /// and a later read cannot report the same configuration differently.
    #[must_use]
    pub fn to_shape(&self) -> Termination {
        Termination {
            cps_limit: Some(self.cps_limit),
            default_phone_number: self.default_phone_number.clone(),
            calling_regions: Some(self.calling_regions.clone()),
            cidr_allowed_list: Some(self.cidr_allowed_list.clone()),
            disabled: Some(self.disabled),
        }
    }
}
