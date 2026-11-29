// SPDX-License-Identifier: CC0-1.0

//! The event stream as EVERY operation that reports a service projects it.
//!
//! The rule under test: **every operation that reports a `Service` reports that service's
//! `Service$events` from the one stored stream, so each of them presents it under the same
//! rule — strictly newest first, each entry with an id and an instant of its own.** The member
//! is the service's own event log ("The event stream for your service"), not something a call
//! composes, so a client that reads the latest event off the response to the write it just made
//! and a client that describes the service afterwards read the same history in the same order.
//!
//! The rows differ along what this suite generalises over: WHICH operation reports the stream —
//! the create that opens it, the update that writes to it, the describe that reports it on its
//! own, and the delete that is the last call to report it. The ordering invariant itself and
//! the table that drives a service through its rollouts live in the sibling suite
//! ([`crate::service_event_stream_order`]), whose assertion this one shares rather than keeping
//! a second copy of.
//!
//! Every value asserted is read back over the wire, through `CreateService`, `UpdateService`,
//! `DescribeServices` and `DeleteService`.

use serde_json::json;

use crate::ecs_wire::{list, ok, poll_until, register_capacity, register_definition, service};
use crate::service_event_stream_order::{assert_newest_first, describe, event_instants};

/// The cluster this suite's service is created in.
const CLUSTER: &str = "eventprojection";

/// The service's own name.
const SERVICE: &str = "projected";

#[tokio::test]
async fn every_operation_that_reports_a_service_reports_its_event_stream_alike() {
    let router = service();
    ok(
        &router,
        "CreateCluster",
        json!({ "clusterName": CLUSTER }),
        "setup",
    )
    .await;
    // "The EC2 launch type runs your tasks on Amazon EC2 instances registered to your cluster",
    // so the rollout needs capacity registered to place its tasks on — a settled rollout is
    // what puts more than one entry on the stream.
    register_capacity(&router, CLUSTER, "setup").await;
    let definition_arn = register_definition(&router, "eventprojectionfamily", "setup").await;

    let case = "the create that opens the stream";
    let created = ok(
        &router,
        "CreateService",
        json!({
            "cluster": CLUSTER,
            "serviceName": SERVICE,
            "taskDefinition": definition_arn,
            "desiredCount": 2,
            "launchType": "EC2",
        }),
        case,
    )
    .await;
    assert_newest_first(&created["service"], case);

    // The rollout settles on the CLOCK, so this waits for the CONDITION rather than for a
    // span: reaching a steady state is what writes several entries off one clock reading.
    let described = poll_until(
        case,
        "the service's rollout to reach its steady state",
        || describe(&router, CLUSTER, SERVICE, case),
        |view| {
            assert_newest_first(view, case);
            list(view, "deployments", case)
                .first()
                .is_some_and(|deployment| deployment["rolloutState"] == json!("COMPLETED"))
        },
    )
    .await;

    let case = "the update that writes to the stream";
    let updated = ok(
        &router,
        "UpdateService",
        json!({
            "cluster": CLUSTER,
            "service": SERVICE,
            "forceNewDeployment": true,
        }),
        case,
    )
    .await;

    let case = "the delete that is the last call to report the stream";
    let deleted = ok(
        &router,
        "DeleteService",
        json!({ "cluster": CLUSTER, "service": SERVICE, "force": true }),
        case,
    )
    .await;

    for (operation, view) in [
        ("CreateService", &created["service"]),
        ("DescribeServices", &described),
        ("UpdateService", &updated["service"]),
        ("DeleteService", &deleted["service"]),
    ] {
        let case = format!("the stream {operation} reports");
        assert_newest_first(view, &case);
    }

    // The projections that are reported AFTER the stream has entries report them: a settled
    // rollout wrote its own two entries beside the scheduler's entry per task it started, and
    // neither the describe nor the write that follows it reports a stream without them.
    for (operation, view) in [
        ("DescribeServices", &described),
        ("UpdateService", &updated["service"]),
        ("DeleteService", &deleted["service"]),
    ] {
        let case = format!("the stream {operation} reports");
        let instants = event_instants(view, &case);
        assert!(
            instants.len() >= 4,
            "case {case:?}: expected the settled rollout's own entries beside the scheduler's \
             entry per task it started, got {instants:?} from {view}"
        );
    }
}
