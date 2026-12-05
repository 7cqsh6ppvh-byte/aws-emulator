// SPDX-License-Identifier: CC0-1.0

//! Two locations of ONE stream group, each configured through a different spelling of the
//! elastic capacity.
//!
//! THE RULE, as `location_state_capacity_members` states it: `MaximumCapacity` and
//! `TargetIdleCapacity` report the setting of their own name, and `OnDemandCapacity` reports
//! the elastic capacity of the location — everything it may hold above the always-on floor
//! it never gives back — whichever spelling of that elastic setting its configuration
//! carried. This suite adds the one input dimension that suite does not span — a SECOND
//! location, in the same group, configured through the other spelling of the elastic
//! capacity, reported beside the first — and checks the rule on every response that carries
//! a location state (the create, the add, the update and the read), on both sides of the
//! status transition the clock owes a location it is still provisioning. A projection that
//! filled either member from the group's capacity roll-up, or that read one location's
//! settings for another, would agree with one of the two locations and diverge on the other.
//!
//! The row shape, the member list and the readers come from
//! [`crate::location_state_capacity_members`], so there is one harness for the rule rather
//! than a second copy of it.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::application_read_projection::stream_group_fully_active;
use crate::location_state_capacity_members::{assert_members, named_state, Row};
use crate::stream_group_capacity::group_with_locations;
use crate::stream_workflow::{call, emulator, ready_application, REGION};

/// The location a row configures.
fn name_of(row: &Row) -> &str {
    row.configuration["LocationName"]
        .as_str()
        .expect("every row names its location")
}

/// `GetStreamGroup`, asserted 200.
async fn read_group(router: &MultiServiceRouter, group_id: &str, case: &str) -> Value {
    let (status, body) = call(router, "GET", &format!("/streamgroups/{group_id}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected GetStreamGroup 200, got {status} {body}"
    );
    body
}

/// (the primary location the group is created with, the location added to it afterwards).
/// The pairs differ along which spelling configured each side, and include the published
/// lower bound of the `@range(min: 0)` on each elastic member.
fn pairs() -> Vec<(Row, Row)> {
    vec![
        (
            Row {
                case: "a maximum on the primary location",
                configuration: json!({
                    "LocationName": REGION,
                    "AlwaysOnCapacity": 1,
                    "MaximumCapacity": 6,
                }),
                reported: BTreeMap::from([
                    ("AlwaysOnCapacity", 1),
                    ("MaximumCapacity", 6),
                    ("OnDemandCapacity", 5),
                ]),
            },
            Row {
                case: "the deprecated member on the location added beside it",
                configuration: json!({"LocationName": "us-east-1", "OnDemandCapacity": 3}),
                reported: BTreeMap::from([("OnDemandCapacity", 3), ("AlwaysOnCapacity", 3)]),
            },
        ),
        (
            Row {
                case: "the deprecated member on the primary location",
                configuration: json!({"LocationName": REGION, "OnDemandCapacity": 2}),
                reported: BTreeMap::from([("OnDemandCapacity", 2), ("AlwaysOnCapacity", 2)]),
            },
            Row {
                case: "a maximum on the location added beside it",
                configuration: json!({
                    "LocationName": "eu-west-1",
                    "AlwaysOnCapacity": 1,
                    "MaximumCapacity": 9,
                }),
                reported: BTreeMap::from([
                    ("AlwaysOnCapacity", 1),
                    ("MaximumCapacity", 9),
                    ("OnDemandCapacity", 8),
                ]),
            },
        ),
        (
            Row {
                case: "a maximum at the published lower bound, over an always-on floor",
                configuration: json!({
                    "LocationName": REGION,
                    "AlwaysOnCapacity": 2,
                    "MaximumCapacity": 0,
                    "TargetIdleCapacity": 1,
                }),
                reported: BTreeMap::from([
                    ("AlwaysOnCapacity", 2),
                    ("TargetIdleCapacity", 1),
                    ("MaximumCapacity", 0),
                ]),
            },
            Row {
                case: "the deprecated member at the published lower bound, beside it",
                configuration: json!({"LocationName": "eu-central-1", "OnDemandCapacity": 0}),
                reported: BTreeMap::new(),
            },
        ),
    ]
}

#[tokio::test]
async fn each_location_of_a_group_reports_its_own_elastic_setting() {
    let router = emulator();
    let (_, app_arn) = ready_application(&router, "paired-capacity-app").await;

    for (index, (primary, added)) in pairs().iter().enumerate() {
        // `Description` is modelled `pattern ^[a-zA-Z0-9-_.!+@/][a-zA-Z0-9-_.!+@/ ]*$`, so
        // the row's index names the group rather than its prose label.
        let (group_id, _, created) = group_with_locations(
            &router,
            &format!("paired-capacity-{index}"),
            &app_arn,
            std::slice::from_ref(&primary.configuration),
        )
        .await;
        assert_members(
            &named_state(&created["LocationStates"], REGION, primary.case),
            primary,
            "the create",
        );

        // Before the clock has provisioned the location, and after: the echo is the stored
        // setting either way. Polled for the CONDITION, never for a span.
        let settling = read_group(&router, &group_id, primary.case).await;
        assert_members(
            &named_state(&settling["LocationStates"], REGION, primary.case),
            primary,
            "a read while the group settles",
        );
        let active = stream_group_fully_active(&router, &group_id, primary.case).await;
        assert_members(
            &named_state(&active["LocationStates"], REGION, primary.case),
            primary,
            "a read once the group is ACTIVE",
        );

        // The second location, configured through the other spelling.
        let (status, joined) = call(
            &router,
            "POST",
            &format!("/streamgroups/{group_id}/locations"),
            Some(json!({"LocationConfigurations": [added.configuration.clone()]})),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected AddStreamGroupLocations 200, got {status} {joined}",
            added.case
        );
        assert_members(
            &named_state(&joined["Locations"], name_of(added), added.case),
            added,
            "the add",
        );

        // Both locations reported together: the stored one does not move, and the new one
        // does not take the stored one's settings.
        let both = read_group(&router, &group_id, added.case).await;
        for row in [primary, added] {
            assert_members(
                &named_state(&both["LocationStates"], name_of(row), row.case),
                row,
                "a read with both locations",
            );
        }
        let both_active = stream_group_fully_active(&router, &group_id, added.case).await;
        for row in [primary, added] {
            assert_members(
                &named_state(&both_active["LocationStates"], name_of(row), row.case),
                row,
                "a read once both locations are ACTIVE",
            );
        }

        // "If the request is successful, Amazon GameLift Streams returns the complete updated
        // metadata for the stream group": an update that names no capacity reports the same
        // numbers the read does.
        let (status, updated) = call(
            &router,
            "PATCH",
            &format!("/streamgroups/{group_id}"),
            Some(json!({"Description": format!("paired-capacity-{index}-updated")})),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected UpdateStreamGroup 200, got {status} {updated}",
            primary.case
        );
        for row in [primary, added] {
            assert_members(
                &named_state(&updated["LocationStates"], name_of(row), row.case),
                row,
                "the update",
            );
        }
    }
}
