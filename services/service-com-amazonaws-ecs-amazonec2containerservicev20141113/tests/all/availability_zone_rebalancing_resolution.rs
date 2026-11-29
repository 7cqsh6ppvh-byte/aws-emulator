// SPDX-License-Identifier: CC0-1.0

//! What `availabilityZoneRebalancing` an UPDATE that names none leaves a service with.
//!
//! RULE: `Service$availabilityZoneRebalancing`'s own documentation states the create and the
//! update cases apart (`smithy_query(query="doc", shape="Service",
//! member="availabilityZoneRebalancing")`):
//!
//! > "For create service requests, when no value is specified for
//! > AvailabilityZoneRebalancing, Amazon ECS defaults the value to ENABLED. For update service
//! > requests, when no value is specified for AvailabilityZoneRebalancing, Amazon ECS defaults
//! > to the existing service's AvailabilityZoneRebalancing value. If the service never had an
//! > AvailabilityZoneRebalancing value set, Amazon ECS treats this as DISABLED."
//!
//! So the value a REQUEST set is what an update that names none keeps, whichever request set
//! it, while a service no request ever named the member for — the one the create answered with
//! its own default — is the service that "never had an AvailabilityZoneRebalancing value set",
//! and such an update resolves it to `DISABLED`. The resolution is a WRITE: the value it
//! settles is the one every later read of that service reports, and a second update that names
//! none changes nothing further.
//!
//! The rows span what the rule generalises over: which call names the member (neither, the
//! create only, the update only, both), each value of the enum
//! (`smithy_query(query="shape", shape="AvailabilityZoneRebalancing")` = [ENABLED, DISABLED])
//! on each of those calls, and the member the update carries instead when it names no
//! rebalancing (an unrelated scaling member, and an update that carries nothing but the
//! service it addresses) — because what decides the resolution is whether the member was ever
//! SET, not what else the update asks for.
//!
//! Every case goes through the shared wire harness in [`crate::ecs_wire`], the same front door
//! a client uses, so a value not computed from the stored record cannot pass.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{create_cluster, ok, register_definition, service, string};

/// The two values `AvailabilityZoneRebalancing` declares
/// (`smithy_query(query="shape", shape="AvailabilityZoneRebalancing")`).
const ENABLED: &str = "ENABLED";
/// See [`ENABLED`].
const DISABLED: &str = "DISABLED";

/// The cluster every row's services are created on.
const CLUSTER: &str = "rebalanceresolution";

/// The task definition family every row's service is created from.
const FAMILY: &str = "rebalanceresolutionfamily";

/// One row: what the create names, what the update names, and what each call has to report.
struct Row {
    case: &'static str,
    /// The `availabilityZoneRebalancing` the CREATE names, or `None` when it names none.
    created_with: Option<&'static str>,
    /// The `availabilityZoneRebalancing` the UPDATE names, or `None` when it names none.
    updated_with: Option<&'static str>,
    /// What the update carries BESIDE the member under test, so no row is about an empty
    /// patch alone.
    update_also: Option<&'static str>,
    /// What the create, and a read taken before the update, must report.
    expect_created: &'static str,
    /// What the update, and every read after it, must report.
    expect_updated: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "neither call names the member: the create default, resolved off by the update",
        created_with: None,
        updated_with: None,
        update_also: None,
        expect_created: ENABLED,
        expect_updated: DISABLED,
    },
    Row {
        case: "neither call names the member, the update carrying a desired count",
        created_with: None,
        updated_with: None,
        update_also: Some("desiredCount"),
        expect_created: ENABLED,
        expect_updated: DISABLED,
    },
    Row {
        case: "the create SETS the create default, so the update keeps it",
        created_with: Some(ENABLED),
        updated_with: None,
        update_also: Some("desiredCount"),
        expect_created: ENABLED,
        expect_updated: ENABLED,
    },
    Row {
        case: "the create sets the off position, which the update keeps",
        created_with: Some(DISABLED),
        updated_with: None,
        update_also: None,
        expect_created: DISABLED,
        expect_updated: DISABLED,
    },
    Row {
        case: "the UPDATE sets it on, over a service that was never given a value",
        created_with: None,
        updated_with: Some(ENABLED),
        update_also: None,
        expect_created: ENABLED,
        expect_updated: ENABLED,
    },
    Row {
        case: "the update sets it off over a service the create set on",
        created_with: Some(ENABLED),
        updated_with: Some(DISABLED),
        update_also: Some("desiredCount"),
        expect_created: ENABLED,
        expect_updated: DISABLED,
    },
    Row {
        case: "the update sets it on over a service the create set off",
        created_with: Some(DISABLED),
        updated_with: Some(ENABLED),
        update_also: None,
        expect_created: DISABLED,
        expect_updated: ENABLED,
    },
];

/// `DescribeServices` for one service, answering the service record it reports.
async fn describe(router: &MultiServiceRouter, service_name: &str, case: &str) -> Value {
    let read = ok(
        router,
        "DescribeServices",
        json!({ "cluster": CLUSTER, "services": [service_name] }),
        case,
    )
    .await;
    read["services"][0].clone()
}

/// The `availabilityZoneRebalancing` one answer reports.
fn reported(document: &Value, case: &str) -> String {
    string(document, "availabilityZoneRebalancing", case)
}

/// RULE: an update that names no `availabilityZoneRebalancing` keeps the value a request SET
/// and resolves a service that never had one set to `DISABLED`; the value it settles is what
/// every later read reports.
#[tokio::test]
async fn an_update_that_names_no_rebalancing_resolves_a_service_that_never_had_one() {
    let router = service();
    create_cluster(&router, CLUSTER, "setup").await;
    register_definition(&router, FAMILY, "setup").await;

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let service_name = format!("rebalanceresolve{index}");
        let mut request = json!({
            "cluster": CLUSTER,
            "serviceName": service_name,
            "taskDefinition": FAMILY,
            // These rows are about the stored record, so no row asks for a task.
            "desiredCount": 0,
            "launchType": "EC2",
        });
        if let Some(requested) = row.created_with {
            request["availabilityZoneRebalancing"] = json!(requested);
        }
        let created = ok(&router, "CreateService", request, case).await;
        let on_create = reported(&created["service"], case);
        assert_eq!(
            on_create, row.expect_created,
            "case {case:?}: expected the create to report availabilityZoneRebalancing {:?}, \
             got {on_create:?} in {created}",
            row.expect_created
        );
        let before = reported(&describe(&router, &service_name, case).await, case);
        assert_eq!(
            before, row.expect_created,
            "case {case:?}: expected the read before the update to report {:?}, got \
             {before:?}",
            row.expect_created
        );

        let mut patch = json!({ "cluster": CLUSTER, "service": service_name });
        if let Some(requested) = row.updated_with {
            patch["availabilityZoneRebalancing"] = json!(requested);
        }
        if let Some(member) = row.update_also {
            patch[member] = json!(0);
        }
        let updated = ok(&router, "UpdateService", patch, case).await;
        let on_update = reported(&updated["service"], case);
        assert_eq!(
            on_update, row.expect_updated,
            "case {case:?}: expected the update to report availabilityZoneRebalancing {:?}, \
             got {on_update:?} in {updated}",
            row.expect_updated
        );

        // The resolution is a WRITE: the read after it reports what the update settled, and a
        // second update that names none settles nothing further.
        let after = reported(&describe(&router, &service_name, case).await, case);
        assert_eq!(
            after, row.expect_updated,
            "case {case:?}: expected the read after the update to report {:?}, got {after:?}",
            row.expect_updated
        );
        let again = ok(
            &router,
            "UpdateService",
            json!({ "cluster": CLUSTER, "service": service_name, "desiredCount": 0 }),
            case,
        )
        .await;
        let repeated = reported(&again["service"], case);
        assert_eq!(
            repeated, row.expect_updated,
            "case {case:?}: expected a repeated update to keep {:?}, got {repeated:?} in \
             {again}",
            row.expect_updated
        );
    }
}
