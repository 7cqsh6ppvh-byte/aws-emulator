// SPDX-License-Identifier: CC0-1.0

//! The elastic capacity a location reports as its `OnDemandCapacity`, as the capacity
//! settings of that location MOVE.
//!
//! THE RULE: `LocationState::OnDemandCapacity` is "the streaming capacity that Amazon
//! GameLift Streams can allocate in response to stream requests, and then de-allocate when
//! the session has terminated" (`smithy_query(query="shape", shape="LocationState")`), i.e.
//! everything a location may hold above the always-on capacity that "is allocated to you and
//! is never released back to the service": the `MaximumCapacity` bound ("this indicates the
//! maximum capacity that the service can allocate for you") less that floor, and never less
//! than the capacity the deprecated member of the same name asks for on top of the floor
//! (`LocationConfiguration::OnDemandCapacity` is `@deprecated` "in favor of explicit
//! MaximumCapacity values"). So BOTH spellings of that one elastic setting reach the member,
//! and a floor that reaches the bound over it leaves nothing elastic to report.
//!
//! `location_state_capacity_members` pins the rule over the configurations a CREATE may
//! carry. This suite adds the dimension no suite spans: the floor and the bound moving after
//! the location is already provisioned, one `UpdateStreamGroup` at a time, over a location
//! configured through each spelling — so a projection that answered from the create request,
//! or that stopped following one of the two settings, diverges here. Every assertion reads a
//! RESPONSE BODY, and every move is read back through `GetStreamGroup` as well, so a handler
//! that answered 200 without persisting fails here. Every wait polls for the CONDITION the
//! next call needs (the group `ACTIVE` again), never for a fixed time.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::application_read_projection::stream_group_fully_active;
use crate::location_state_capacity_members::named_state;
use crate::stream_group_capacity::group_with_locations;
use crate::stream_workflow::{call, emulator, ready_application, REGION};

/// One move of a location's capacity: the `LocationConfiguration` members one
/// `UpdateStreamGroup` sends for that location, and the three capacity members the
/// location must report afterwards — written out, so the row states the rule rather than
/// recomputing it.
struct Move {
    case: &'static str,
    sent: Value,
    always_on: i64,
    on_demand: i64,
    maximum: i64,
}

/// Assert the location named `location` reports exactly the three capacities `step`
/// expects, in `body`.
fn assert_capacities(body: &Value, location: &str, step: &Move, read: &str) {
    let state = named_state(&body["LocationStates"], location, step.case);
    for (member, wanted) in [
        ("AlwaysOnCapacity", step.always_on),
        ("OnDemandCapacity", step.on_demand),
        ("MaximumCapacity", step.maximum),
    ] {
        assert_eq!(
            state[member].as_i64(),
            Some(wanted),
            "case {:?} ({read}): expected {member} {wanted}, got {state}",
            step.case
        );
    }
}

/// Send one `UpdateStreamGroup` for `location`, asserting 200, and answer its body.
async fn update(
    router: &MultiServiceRouter,
    group_id: &str,
    location: &str,
    step: &Move,
) -> Value {
    let mut configuration = json!({"LocationName": location});
    for (member, value) in step.sent.as_object().expect("a row sends an object") {
        configuration[member] = value.clone();
    }
    let (status, body) = call(
        router,
        "PATCH",
        &format!("/streamgroups/{group_id}"),
        Some(json!({"LocationConfigurations": [configuration]})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {:?}: expected UpdateStreamGroup 200, got {status} {body}",
        step.case
    );
    body
}

/// Walk `moves` over `location` of the group, asserting the reported capacities on the
/// update's own reply and on a read afterwards.
async fn walk(router: &MultiServiceRouter, group_id: &str, location: &str, moves: &[Move]) {
    for step in moves {
        // "To update a stream group, it must be in ACTIVE status": the CONDITION the
        // next call needs, polled for rather than waited on.
        stream_group_fully_active(router, group_id, step.case).await;
        let updated = update(router, group_id, location, step).await;
        assert_capacities(&updated, location, step, "the update reply");

        let (status, read) = call(router, "GET", &format!("/streamgroups/{group_id}"), None).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected GetStreamGroup 200, got {status} {read}",
            step.case
        );
        assert_capacities(&read, location, step, "the read after it");
    }
}

/// A location configured through `MaximumCapacity`: the bound and the floor each move, and
/// the elastic capacity the location reports is the distance between them.
#[tokio::test]
async fn the_elastic_capacity_follows_the_maximum_and_the_always_on_floor() {
    let router = emulator();
    let (_, app_arn) = ready_application(&router, "headroom-max-app").await;
    // A floor that reaches the bound over it: nothing is elastic.
    let created_with = json!({
        "LocationName": REGION,
        "AlwaysOnCapacity": 2,
        "MaximumCapacity": 2,
    });
    let (group_id, _, created) = group_with_locations(
        &router,
        "headroom-maximum",
        &app_arn,
        std::slice::from_ref(&created_with),
    )
    .await;
    let at_creation = Move {
        case: "the floor reaches the maximum over it",
        sent: json!({}),
        always_on: 2,
        on_demand: 0,
        maximum: 2,
    };
    assert_capacities(&created, REGION, &at_creation, "the create reply");

    let moves = [
        Move {
            case: "the maximum raised over the floor",
            sent: json!({"MaximumCapacity": 6}),
            always_on: 2,
            on_demand: 4,
            maximum: 6,
        },
        Move {
            case: "the floor raised to the maximum",
            sent: json!({"AlwaysOnCapacity": 6}),
            always_on: 6,
            on_demand: 0,
            maximum: 6,
        },
        Move {
            case: "the floor dropped to the published lower bound",
            sent: json!({"AlwaysOnCapacity": 0}),
            always_on: 0,
            on_demand: 6,
            maximum: 6,
        },
        Move {
            case: "the floor raised past the maximum over it",
            sent: json!({"AlwaysOnCapacity": 9}),
            always_on: 9,
            on_demand: 0,
            maximum: 6,
        },
        Move {
            case: "the maximum dropped to the published lower bound",
            sent: json!({"MaximumCapacity": 0}),
            always_on: 9,
            on_demand: 0,
            maximum: 0,
        },
    ];
    walk(&router, &group_id, REGION, &moves).await;
}

/// A location added through the DEPRECATED spelling: the capacity it names is elastic on
/// top of whatever floor the location is left with.
#[tokio::test]
async fn the_elastic_capacity_follows_the_deprecated_member_over_the_floor() {
    let router = emulator();
    let (_, app_arn) = ready_application(&router, "headroom-deprecated-app").await;
    let (group_id, _, _) = group_with_locations(
        &router,
        "headroom-deprecated",
        &app_arn,
        &[json!({"LocationName": REGION, "AlwaysOnCapacity": 1})],
    )
    .await;

    // The second location joins the group through the member that deprecates nothing of
    // the first one's configuration: "To add a new location and specify its capacity,
    // call AddStreamGroupLocations."
    let joined = "us-east-1";
    stream_group_fully_active(&router, &group_id, "the group before the location joins").await;
    let (status, added) = call(
        &router,
        "POST",
        &format!("/streamgroups/{group_id}/locations"),
        Some(json!({
            "LocationConfigurations": [{"LocationName": joined, "OnDemandCapacity": 3}],
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the deprecated member on a joining location\": expected \
         AddStreamGroupLocations 200, got {status} {added}"
    );
    let at_joining = Move {
        case: "the deprecated member on a joining location",
        sent: json!({}),
        always_on: 3,
        on_demand: 3,
        maximum: 0,
    };
    let state = named_state(&added["Locations"], joined, at_joining.case);
    for (member, wanted) in [
        ("AlwaysOnCapacity", at_joining.always_on),
        ("OnDemandCapacity", at_joining.on_demand),
        ("MaximumCapacity", at_joining.maximum),
    ] {
        assert_eq!(
            state[member].as_i64(),
            Some(wanted),
            "case {:?} (the add reply): expected {member} {wanted}, got {state}",
            at_joining.case
        );
    }

    let moves = [
        Move {
            case: "the deprecated member raised",
            sent: json!({"OnDemandCapacity": 5}),
            always_on: 5,
            on_demand: 5,
            maximum: 0,
        },
        Move {
            case: "an always-on floor put under the deprecated member",
            sent: json!({"AlwaysOnCapacity": 2}),
            always_on: 2,
            on_demand: 5,
            maximum: 0,
        },
        Move {
            case: "the deprecated member dropped to the published lower bound",
            sent: json!({"OnDemandCapacity": 0}),
            always_on: 2,
            on_demand: 0,
            maximum: 0,
        },
    ];
    walk(&router, &group_id, joined, &moves).await;

    // The location the group was created with never named an elastic capacity, so it
    // reports none however the location beside it moves.
    let settled = stream_group_fully_active(&router, &group_id, "the untouched location").await;
    let untouched = Move {
        case: "the untouched location of the same group",
        sent: json!({}),
        always_on: 1,
        on_demand: 0,
        maximum: 0,
    };
    assert_capacities(&settled, REGION, &untouched, "a read of the whole group");
}
