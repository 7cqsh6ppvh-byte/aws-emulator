// SPDX-License-Identifier: CC0-1.0

//! Which capacity member of a reported `LocationState` carries which setting.
//!
//! THE RULE: `LocationState` declares `OnDemandCapacity` and `MaximumCapacity` as two
//! members (`smithy_query(query="shape", shape="LocationState")`), so a location reports
//! under each the setting of that name its configuration carried, and the service's default
//! of 0 for one it did not ("Default is 0 when creating a stream group or adding a
//! location", `LocationConfiguration::OnDemandCapacity`). The two name ONE elastic capacity
//! on the CONFIGURATION — `OnDemandCapacity` is `@deprecated` "in favor of explicit
//! MaximumCapacity values" and "cannot be used with `MaximumCapacity` ... in the same
//! location configuration" — but neither stands in for the other on the reported state: a
//! location configured through the deprecated member reports no maximum of its own, and one
//! configured through the maximum reports no on-demand capacity of its own.
//!
//! The rows span that class: each capacity setting alone, each of the pairs a configuration
//! may carry, the published lower bound of the `@range(min: 0)` on each member, and a value
//! far above it. Each row writes out the number every member must report, so the row pins
//! the rule rather than recomputing it.
//!
//! Every assertion reads a RESPONSE BODY, and the group is read back through
//! `GetStreamGroup` once the clock has provisioned its location, so a create that answered
//! 2xx without persisting the configuration fails here.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use super::application_read_projection::stream_group_fully_active;
use super::stream_group_capacity::group_with_locations;
use super::stream_workflow::{call, emulator, ready_application, REGION};

/// Every capacity member a reported `LocationState` carries a number in.
///
/// `pub(crate)` with the row shape and the readers below so a sibling suite checks the same
/// members through this one harness instead of growing a second copy of it.
pub(crate) const REPORTED_MEMBERS: [&str; 4] = [
    "AlwaysOnCapacity",
    "OnDemandCapacity",
    "TargetIdleCapacity",
    "MaximumCapacity",
];

/// One row: the location configuration the group is created with, and the number each
/// member of its reported state must carry.
pub(crate) struct Row {
    pub(crate) case: &'static str,
    pub(crate) configuration: Value,
    pub(crate) reported: BTreeMap<&'static str, i64>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the maximum alone: no on-demand capacity of its own",
            configuration: json!({"LocationName": REGION, "MaximumCapacity": 2}),
            reported: BTreeMap::from([("MaximumCapacity", 2), ("AlwaysOnCapacity", 2)]),
        },
        Row {
            case: "a maximum far above the recorded one",
            configuration: json!({"LocationName": REGION, "MaximumCapacity": 97}),
            reported: BTreeMap::from([("MaximumCapacity", 97), ("AlwaysOnCapacity", 97)]),
        },
        Row {
            case: "the deprecated member alone: no maximum of its own",
            configuration: json!({"LocationName": REGION, "OnDemandCapacity": 3}),
            reported: BTreeMap::from([("OnDemandCapacity", 3), ("AlwaysOnCapacity", 3)]),
        },
        Row {
            case: "always-on capacity alone: neither elastic member",
            configuration: json!({"LocationName": REGION, "AlwaysOnCapacity": 4}),
            reported: BTreeMap::from([("AlwaysOnCapacity", 4)]),
        },
        Row {
            case: "an always-on floor under a maximum",
            configuration: json!({
                "LocationName": REGION,
                "AlwaysOnCapacity": 1,
                "MaximumCapacity": 6,
            }),
            reported: BTreeMap::from([("AlwaysOnCapacity", 1), ("MaximumCapacity", 6)]),
        },
        Row {
            case: "an always-on floor under the deprecated member",
            configuration: json!({
                "LocationName": REGION,
                "AlwaysOnCapacity": 1,
                "OnDemandCapacity": 6,
            }),
            reported: BTreeMap::from([("AlwaysOnCapacity", 1), ("OnDemandCapacity", 6)]),
        },
        Row {
            case: "a maximum with a target idle level",
            configuration: json!({
                "LocationName": REGION,
                "MaximumCapacity": 5,
                "TargetIdleCapacity": 1,
            }),
            reported: BTreeMap::from([
                ("MaximumCapacity", 5),
                ("TargetIdleCapacity", 1),
                ("AlwaysOnCapacity", 5),
            ]),
        },
        Row {
            case: "the published lower bound on the maximum, over an always-on floor",
            configuration: json!({
                "LocationName": REGION,
                "AlwaysOnCapacity": 2,
                "MaximumCapacity": 0,
            }),
            reported: BTreeMap::from([("AlwaysOnCapacity", 2), ("MaximumCapacity", 0)]),
        },
        Row {
            case: "the published lower bound on the deprecated member, over an always-on floor",
            configuration: json!({
                "LocationName": REGION,
                "AlwaysOnCapacity": 2,
                "OnDemandCapacity": 0,
            }),
            reported: BTreeMap::from([("AlwaysOnCapacity", 2), ("OnDemandCapacity", 0)]),
        },
    ]
}

/// The entry named `name` of a `LocationState`-shaped list — `LocationStates` on a stream
/// group, `Locations` on the response of a call that adds some.
pub(crate) fn named_state(states: &Value, name: &str, case: &str) -> Value {
    states
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: not a list of location states: {states}"))
        .iter()
        .find(|state| state["LocationName"] == json!(name))
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: no state for {name} in {states}"))
}

/// The `LocationStates` entry for [`REGION`].
fn location_state(group: &Value, case: &str) -> Value {
    named_state(&group["LocationStates"], REGION, case)
}

/// Assert every capacity member of `state` carries the number the row expects, which is 0
/// for a member the row names no value for.
pub(crate) fn assert_members(state: &Value, row: &Row, read: &str) {
    for member in REPORTED_MEMBERS {
        let wanted = row.reported.get(member).copied().unwrap_or(0);
        assert_eq!(
            state[member].as_i64(),
            Some(wanted),
            "case {:?} ({read}): expected {member} {wanted}, got {state}",
            row.case
        );
    }
}

#[tokio::test]
async fn each_capacity_member_reports_the_setting_of_its_own_name() {
    let router = emulator();
    let (_, app_arn) = ready_application(&router, "member-capacity-app").await;

    for (index, row) in rows().iter().enumerate() {
        // `Description` is modelled `pattern ^[a-zA-Z0-9-_.!+@/][a-zA-Z0-9-_.!+@/ ]*$`, so
        // the row's index names the group rather than its prose label.
        let (group_id, _, created) = group_with_locations(
            &router,
            &format!("member-capacity-{index}"),
            &app_arn,
            std::slice::from_ref(&row.configuration),
        )
        .await;
        assert_members(&location_state(&created, row.case), row, "the create");

        // The clock provisions the location one transition later; the read then reports the
        // same members out of the store. Polled for that CONDITION, never for a span.
        let group = stream_group_fully_active(&router, &group_id, row.case).await;
        assert_members(&location_state(&group, row.case), row, "GetStreamGroup");

        // And one more read reports them unchanged: a read reports the configuration, it
        // does not consume it.
        let (status, again) = call(&router, "GET", &format!("/streamgroups/{group_id}"), None).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected GetStreamGroup 200, got {status} {again}",
            row.case
        );
        assert_members(&location_state(&again, row.case), row, "the second read");
    }
}
