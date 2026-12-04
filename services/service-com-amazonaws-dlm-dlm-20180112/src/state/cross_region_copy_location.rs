// SPDX-License-Identifier: CC0-1.0

//! Where a schedule that copies its snapshots across Regions may create them.
//!
//! `Schedule$CrossRegionCopyRules` documents a relation between the schedule's
//! creation DESTINATION and the copy rules beside it: "You can't specify
//! cross-Region copy rules for policies that create snapshots on an Outpost or
//! in a Local Zone. If the policy creates snapshots in a Region, then snapshots
//! can be copied to up to three Regions or Outposts."
//! (`smithy_query(query="doc", shape="Schedule",
//! member="CrossRegionCopyRules")`).
//!
//! The permission the second sentence grants is the whole of it: a schedule may
//! copy the snapshots it creates to another Region only when it creates them IN
//! a Region, which is the in-Region destination
//! [`CLOUD_LOCATION`](super::CLOUD_LOCATION) — "To create snapshots in the same
//! Region as the source resource, specify `CLOUD`", against the Local Zone and
//! Outpost destinations `LocationValues` offers beside it
//! (`smithy_query(query="doc", shape="CreateRule", member="Location")` and
//! `smithy_query(query="shape", shape="LocationValues")`). So the rule is read
//! off the creation destination rather than off a list of the two destinations
//! the first sentence names: every destination that is not the in-Region one
//! creates snapshots outside a Region, and none of those may be copied
//! cross-Region.
//!
//! Nothing in the model expresses it — it relates `CreateRule$Location` to the
//! `Schedule$CrossRegionCopyRules` list beside it — so it is enforced here, on
//! EVERY element of `Schedules` (`@length(min: 1, max: 4)`), per schedule: the
//! destination and the copy rules it is judged against are the ones of the SAME
//! schedule, so a policy whose other schedules create in a Region keeps them.
//!
//! The destination a request STATED is what is judged. A creation rule that
//! states none asks for the member's documented default, `CLOUD`
//! (`CreateRule$Location`: "Default: `CLOUD`"), which the service materializes
//! onto a stored snapshot policy
//! ([`materialized_policy_details`](super::materialized_policy_details)) and
//! every read of one reports: a schedule that creates in a Region, which the
//! sentence allows to copy.

use super::*;

/// Why a schedule may not copy across Regions the snapshots it creates where it
/// creates them, or `None` when every schedule of `details` either creates its
/// snapshots in a Region or specifies no cross-Region copy rule.
///
/// Both write paths run it, after the rules that judge WHICH configuration
/// members the policy they write may state at all
/// ([`WrittenConfiguration::policy_type_violation`]): `CreateRule$Location` is
/// "[Custom snapshot policies only]", so a policy that may not state the member
/// is refused for the member itself — the parameter the caller has to remove —
/// and only a policy that may state a creation destination has one for this
/// sentence to be asked about. It runs before the first write, so no stored
/// policy carries a configuration the sentence rules out and no read reports
/// one.
pub fn cross_region_copy_location_violation(
    details: Option<&PolicyDetails>,
) -> Option<InvalidRequestException> {
    details?
        .schedules
        .as_ref()?
        .iter()
        .enumerate()
        .find_map(|(position, schedule)| {
            let location = schedule.create_rule.as_ref()?.location.as_deref()?;
            if location == CLOUD_LOCATION {
                return None;
            }
            copies_cross_region(schedule).then(|| {
                let label = schedule_label(position, schedule);
                copy_rules_refused_for_location(&label, location)
            })
        })
}

/// Whether `schedule` SPECIFIES a cross-Region copy rule.
///
/// `Schedule$CrossRegionCopyRules` carries its rules as a list
/// (`@length(min: 0, max: 3)`), so a schedule specifies one by carrying a
/// NON-EMPTY list — the same reading of the member as
/// [`rules_requiring_retention`], where the rule's presence raises the
/// schedule's retention floor.
fn copies_cross_region(schedule: &Schedule) -> bool {
    schedule
        .cross_region_copy_rules
        .as_ref()
        .is_some_and(|rules| !rules.is_empty())
}

/// The `InvalidRequestException` for a schedule that copies cross-Region the
/// snapshots it creates outside a Region. The message is built from the request:
/// it names the member that states the destination, the schedule carrying it and
/// the destination itself, then the sentence that rules the combination out.
fn copy_rules_refused_for_location(label: &str, location: &str) -> InvalidRequestException {
    invalid_request(format!(
        "The parameter CreateRule.Location in schedule {{{label}}} was {location}. You can't \
         specify cross-Region copy rules for policies that create snapshots on an Outpost or in \
         a Local Zone."
    ))
}
