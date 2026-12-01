// SPDX-License-Identifier: CC0-1.0

//! The service level objective (SLO) record, the rules an SLO definition and an
//! SLO-based alert rule are admitted under, and the projections the reporting
//! operations answer from.
//!
//! It lives beside the store because an SLO is the store's own resource: the create
//! that mints it, the read, the listing, the update and the delete all reach the same
//! record, and an alert built on an SLO reads it from here too.
//!
//! The model expresses the SHAPE of a definition and leaves its value rules to prose —
//! which sub-blocks may be combined, which lengths and windows are admitted, which
//! thresholds are ordered — so those rules live beside the record as ONE validator per
//! block ([`definition`], [`alert_rule`]), reached by every operation that takes that
//! block. The text names the member path and what was wrong with it, which is all a
//! caller has to fix the request from.

use std::collections::HashMap;

use crate::ops::types::{
    AlertRuleQuery, OmniSlo, OmniSloSummary, Sli, SloAlertCondition, SloFilterCriteria,
    SloObjective, SloRule, SloStateInfo, SloTimeWindow, QUERY_LANGUAGE_VALUES,
    SLO_CALENDAR_UNIT_VALUES, SLO_STATE_VALUES, SLO_WEEK_DAY_VALUES,
};

/// What an SLO's SLI and objective have to be, and the refusal a definition that is not
/// it renders.
mod definition;

/// What an alert rule built on an SLO has to be, and the refusal a rule that is not it
/// renders.
mod alert_rule;

pub use alert_rule::*;
pub use definition::*;

/// The resource type an SLO's ARN carries, in this service's ARN namespace.
///
/// The same form every other resource of this service uses — the resource type and the
/// id the backend minted, in the account and the Region the resource lives in — so an
/// SLO's ARN does not repeat its parent space: `OmniSlo.spaceId` reports that.
pub const SLO_ARN_RESOURCE_TYPE: &str = "slo";

/// The resource type a refusal about an SLO names, which is the modelled shape's own
/// name, as an access profile's is.
pub const SLO_RESOURCE_TYPE: &str = "OmniSlo";

/// `SloState`'s value for an SLO that cannot be measured.
pub const SLO_STATE_NODATA: &str = "NODATA";

/// The revision a freshly created SLO reports.
///
/// `OmniSlo.revision`'s model doc: it "Increments when the SLI changes", so the first
/// SLI an SLO is created with is its first revision.
pub const SLO_FIRST_REVISION: i32 = 1;

/// The page bound `ListOmniSlos` applies when the request names no `maxResults`.
///
/// Its `maxResults` model doc: "The maximum number of SLOs to return per page. Defaults
/// to 50."
pub const DEFAULT_SLO_PAGE_SIZE: i32 = 50;

/// The period lengths a time-slice SLI may ask for.
///
/// `SliPeriods.periodMinutes`'s model doc: "The length of each period in minutes,
/// aligned to the clock: 1 or 5. Defaults to 1." The default is NOT materialised into
/// the record: a read reports the SLI as it was written, so an SLI that named no period
/// length reports none.
pub const SLI_PERIOD_MINUTES: &[i32] = &[1, 5];

/// The window lengths a rolling SLO window may ask for.
///
/// `SloRollingWindow.days`'s model doc: "The length of the window in days: 1, 7, 28 or
/// 30."
pub const SLO_ROLLING_WINDOW_DAYS: &[i32] = &[1, 7, 28, 30];

/// The granularity a burn-rate window is expressed in.
///
/// `SloBurnRateCondition.windowMinutes`'s model doc: "The burn-rate window in multiples
/// of 5 minutes, from 5 through 10080 (7 days)."
pub const BURN_RATE_WINDOW_GRANULARITY_MINUTES: i32 = 5;

/// `ConflictException.conflictType`'s value for a resource something else still uses,
/// as `DeleteOmniSlo`'s own doc names it: an SLO "that alerts reference is refused with
/// a ConflictException (conflictType RESOURCE_IN_USE) unless force is true".
pub const CONFLICT_TYPE_RESOURCE_IN_USE: &str = "RESOURCE_IN_USE";

/// How many SLOs the store holds before `CreateOmniSlo` refuses with the modelled
/// `ServiceQuotaExceededException`.
///
/// The emulator's OWN bound, for the same reason as [`super::SPACE_QUOTA`]: it bounds
/// [`super::ComAmazonawsCloudwatchomniCloudwatchomnifrontendState::slos`] and, with it,
/// `create_slo_tokens` (one entry per live SLO, forgotten by `DeleteOmniSlo`), and
/// therefore the per-request work [`slos_in_space`] does under the store lock, which is
/// linear in the number of stored SLOs.
///
/// [`slos_in_space`]: super::ComAmazonawsCloudwatchomniCloudwatchomnifrontendState::slos_in_space
pub const SLO_QUOTA: usize = 10_000;

/// An SLO as persisted. The wire `OmniSlo` shape carries its own `spaceId`, so the
/// record needs no separate parent field.
///
/// `state` is left unset here: it is "Read-only and system-managed" live evaluation
/// state rather than a property of the record, so it is computed when the SLO is
/// reported ([`slo_view`]).
#[derive(Debug, Clone)]
pub struct StoredSlo {
    /// Creation order, so a listing of a space's SLOs is stable.
    pub seq: u64,
    /// The SLO as persisted, `state` apart.
    pub slo: OmniSlo,
    /// The request's `tags`; no modelled operation reads them back yet.
    pub tags: HashMap<String, String>,
}

/// A fresh `sloId`.
///
/// `SloId` is `@length(32..32)` over `^[0-9a-f]{32}$` — a canonical v4 UUID with its
/// hyphens removed is exactly that, which is how this service mints an `AlertId` of the
/// same form.
pub fn mint_slo_id() -> String {
    super::mint_alert_id()
}

/// The ARN of an SLO, in this service's ARN namespace.
pub fn slo_arn(region: &str, slo_id: &str) -> String {
    ::engine::emulator_arn(
        super::ARN_NAMESPACE,
        region,
        &format!("{SLO_ARN_RESOURCE_TYPE}/{slo_id}"),
    )
}

/// The message a delete of an SLO that alerts still reference earns.
///
/// `DeleteOmniSlo`'s own doc fixes what it may not carry: "The error does not name the
/// alerts; ListAlerts with filterCriteria.sloIds lists them" — so the text names the SLO
/// the request addressed and how many alerts hold it, and never which.
pub fn slo_in_use_message(slo_id: &str, alerts: usize) -> String {
    let plural = if alerts == 1 { "alert" } else { "alerts" };
    format!("SLO {slo_id} is referenced by {alerts} {plural}; delete them or pass force")
}

/// Project a stored SLO into the `OmniSlo` a reporting operation returns.
///
/// Every member but `state` is the persisted record verbatim. `state` is "Read-only and
/// system-managed", so it is NOT persisted: it is computed when the SLO is reported.
/// This store holds no telemetry for an SLI's query to read, so the SLO cannot be
/// measured and the state that yields is [`SLO_STATE_NODATA`] — the same decision
/// [`super::alert_view`] takes for an alert's live state. The SLO entered it when the
/// definition being measured last changed, which is the record's `updatedAt`.
///
/// `noDataReason` stays absent: the model enumerates no value for it, so inventing text
/// would report a reason the service never gave. `stateTransitionMeasurement` stays
/// absent too — it carries the measurement a transition was taken on, and nothing was
/// measured.
pub fn slo_view(stored: &StoredSlo) -> OmniSlo {
    OmniSlo {
        state: Some(SloStateInfo {
            value: SLO_STATE_NODATA.to_string(),
            no_data_reason: None,
            transitioned_at: Some(stored.slo.updated_at),
            state_transition_measurement: None,
        }),
        ..stored.slo.clone()
    }
}

/// Project an SLO into the `OmniSloSummary` `ListOmniSlos` returns.
///
/// Every `OmniSloSummary` member is a member of `OmniSlo` with the same name: the
/// summary's doc reads "It omits the definition; use GetOmniSlo for it", so the
/// projection is a copy without `sli`, `description`, `accountId` and `revision`, and a
/// summary never reports a value the full SLO does not.
pub fn slo_summary(slo: &OmniSlo) -> OmniSloSummary {
    OmniSloSummary {
        name: slo.name.clone(),
        slo_id: slo.slo_id.clone(),
        space_id: slo.space_id.clone(),
        service_attributes: slo.service_attributes.clone(),
        objective: Some(slo.objective.clone()),
        state: slo.state.clone(),
        updated_at: slo.updated_at,
        slo_arn: slo.slo_arn.clone(),
    }
}

/// Where a state ranks in the order `ListOmniSlos` sorts by it.
///
/// `SloSortField`'s STATE doc fixes the order: "Descending order is CRITICAL, WARNING,
/// NODATA, OK" — so ascending is OK, NODATA, WARNING, CRITICAL, and this is that
/// position. An SLO reporting no state at all ranks with OK, below every state a
/// measurement produced.
pub fn slo_state_rank(state: Option<&SloStateInfo>) -> u8 {
    match state.map(|state| state.value.as_str()) {
        Some("CRITICAL") => 3,
        Some("WARNING") => 2,
        Some(SLO_STATE_NODATA) => 1,
        _ => 0,
    }
}

/// Why `criteria` are not filters `ListOmniSlos` can apply, or `None` when they are.
///
/// `SloFilterCriteria`'s model doc: "At most one of names, namePrefix and ids may be
/// provided. The remaining members combine with AND" — and an enum member arrives as
/// text, so the values `stateValue` admits are checked here rather than at the boundary.
pub fn slo_filter_rejection(criteria: &SloFilterCriteria) -> Option<String> {
    let named = [
        ("namePrefix", criteria.name_prefix.is_some()),
        ("names", criteria.names.is_some()),
        ("ids", criteria.ids.is_some()),
    ];
    let supplied: Vec<&str> = named
        .iter()
        .filter(|(_, present)| *present)
        .map(|(member, _)| *member)
        .collect();
    if supplied.len() > 1 {
        return Some(format!(
            "filterCriteria: at most one of names, namePrefix and ids may be provided; \
             got [{}]",
            supplied.join(", ")
        ));
    }
    for state in criteria.state_value.iter().flatten() {
        if !SLO_STATE_VALUES.contains(&state.as_str()) {
            return Some(format!(
                "filterCriteria.stateValue: '{state}' is not a valid SloState; \
                 expected one of [{}]",
                SLO_STATE_VALUES.join(", ")
            ));
        }
    }
    None
}

/// Whether the SLO `slo` satisfies every filter `criteria` supplies.
///
/// Each omitted member is unconstrained, and the members supplied combine with AND —
/// exactly as `SloFilterCriteria`'s doc states.
pub fn slo_matches_filter(slo: &OmniSlo, criteria: &SloFilterCriteria) -> bool {
    let name_prefix = criteria
        .name_prefix
        .as_deref()
        .is_none_or(|prefix| slo.name.starts_with(prefix));
    let names = criteria
        .names
        .as_deref()
        .is_none_or(|names| names.contains(&slo.name));
    let ids = criteria
        .ids
        .as_deref()
        .is_none_or(|ids| ids.contains(&slo.slo_id));
    let states = criteria.state_value.as_deref().is_none_or(|wanted| {
        slo.state
            .as_ref()
            .is_some_and(|state| wanted.contains(&state.value))
    });
    name_prefix && names && ids && states
}

/// The prefix an SLO-list page token carries, so a token minted for one collection
/// cannot be replayed against another.
const SLO_PAGE_TOKEN_PREFIX: &str = "omni-slos:";

/// Mint the opaque `nextToken` that resumes an SLO listing after the first `returned`
/// matching SLOs.
///
/// `ListOmniSlos` SORTS its page, by name or by state, so the cursor is the number of
/// matches already reported rather than one of the store's sequence numbers: the next
/// page is the rest of the same sorted sequence, which the total order
/// [`slos_in_space`] is sorted into keeps stable. The filters and the sort come from the
/// request that asks for the page, as `nextToken`'s own model doc asks of the caller.
///
/// [`slos_in_space`]: super::ComAmazonawsCloudwatchomniCloudwatchomnifrontendState::slos_in_space
pub fn encode_slo_page_token(returned: u64) -> String {
    super::encode_page_token(SLO_PAGE_TOKEN_PREFIX, returned)
}

/// Read an SLO-list `nextToken` back, or `None` when it is not one this service minted
/// for an SLO listing.
pub fn decode_slo_page_token(token: &str) -> Option<u64> {
    super::decode_page_token(SLO_PAGE_TOKEN_PREFIX, token)
}

impl super::ComAmazonawsCloudwatchomniCloudwatchomnifrontendState {
    /// The SLO `space_id` holds under `slo_id`, if the store holds one.
    ///
    /// An SLO is addressed by its space AND its id, so an SLO of another space is not
    /// this request's SLO.
    #[must_use]
    pub fn slo_in_space(&self, space_id: &str, slo_id: &str) -> Option<&StoredSlo> {
        self.slos
            .get(slo_id)
            .filter(|stored| stored.slo.space_id == space_id)
    }

    /// Every stored SLO of one space in creation order.
    ///
    /// Linear in the number of stored SLOs, which [`SLO_QUOTA`] bounds.
    #[must_use]
    pub fn slos_in_space(&self, space_id: &str) -> Vec<&StoredSlo> {
        let mut selected: Vec<&StoredSlo> = self
            .slos
            .values()
            .filter(|stored| stored.slo.space_id == space_id)
            .collect();
        selected.sort_by_key(|stored| stored.seq);
        selected
    }

    /// The ids of the alerts whose rule is built on the SLO `slo_id`, in creation order.
    ///
    /// Read from the one collection of alerts every alert operation reads, so an alert
    /// just created references the SLO for the delete that follows it and an alert just
    /// deleted releases it.
    ///
    /// Linear in the number of stored alerts, which [`super::ALERT_QUOTA`] bounds.
    #[must_use]
    pub fn alerts_referencing_slo(&self, slo_id: &str) -> Vec<String> {
        let mut selected: Vec<(u64, String)> = self
            .alerts
            .values()
            .filter(|stored| super::alert_slo_id(&stored.alert.rule) == Some(slo_id))
            .map(|stored| {
                (
                    stored.seq,
                    stored.alert.alert_id.clone().unwrap_or_default(),
                )
            })
            .collect();
        selected.sort_by_key(|(seq, _)| *seq);
        selected.into_iter().map(|(_, id)| id).collect()
    }
}

#[cfg(test)]
/// Tables over the rules this module and its validators implement.
mod tests;
