// SPDX-License-Identifier: CC0-1.0

//! Which members of a placement the launch type it names can serve, and what a service that
//! states its own task placement reads back as.
//!
//! RULE: `launchType` is "The infrastructure that you run your service on", and a member that
//! only one infrastructure can serve is refused beside any other — before anything is created,
//! so the name the refused request asked for is still free:
//!
//! * `FARGATE` is capacity Amazon ECS owns, with no container instances of the caller's to
//!   deploy one task per ("The daemon scheduling strategy deploys exactly one task on each
//!   active container instance") or to choose between (`placementConstraints` narrow the
//!   candidates, `placementStrategy` orders them);
//! * a `platformVersion` is "specified only for tasks using the Fargate launch type", so it is
//!   refused beside a launch type whose tasks run on no Fargate platform;
//! * and a `binpack` entry is ranked by what the candidates have left of the resource its
//!   `field` names — "For the `binpack` placement strategy, valid values are `cpu` and
//!   `memory`" (`smithy_query(query="shape", shape="PlacementStrategy")`) — so an entry naming
//!   neither is refused whatever the launch type is.
//!
//! The rows differ along WHICH member the request pairs with the launch type and along the
//! launch type it pairs it with ([`smithy_query(query="shape", shape="LaunchType")`] is the
//! member's enum, of which `EC2`, `FARGATE` and `EXTERNAL` are the ones a placement may name),
//! and every refused row is followed by the corrected create of the SAME service name, which
//! must succeed: a refused create stores nothing.
//!
//! And what a created service then REPORTS, through the read as well as through the create:
//! the scheduling strategy it asked for with that strategy's own deployment-configuration
//! defaults, the placement strategy it stated and no other, and
//! `availabilityZoneRebalancing` — Amazon ECS moving its tasks between Availability Zones,
//! which is defaulted on for a service that leaves the placement to Amazon ECS and off for
//! one whose own request states where its tasks go.
//!
//! Every case goes through the shared wire harness in [`crate::ecs_wire`], the same front door
//! a client uses, so a value not computed from the stored record cannot pass.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, count, create_cluster, list, ok, refusal, register_definition,
    service, string, with_members,
};

/// The cluster every case of this suite acts in.
const CLUSTER: &str = "launchtypecompat";

/// A revision placed on the capacity registered to a cluster: the default `bridge` network
/// mode, which is compatible with the `EC2` launch type.
const EC2_FAMILY: &str = "launchtypecompatec2";

/// A revision Amazon ECS places itself: `awsvpc`, at one of the published Fargate task sizes.
const FARGATE_FAMILY: &str = "launchtypecompatfargate";

/// The modelled error class every refusal below carries (`CreateService`/`RunTask` errors
/// include `InvalidParameterException`, httpError 400).
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// One row: the members a request pairs with its launch type, and the refusal that pairing
/// earns — `None` where the launch type can serve them.
struct Row {
    case: &'static str,
    /// The `launchType` the request names.
    launch_type: &'static str,
    /// Whether the row's revision is the Fargate one, which decides the task definition the
    /// request names and whether it carries a network configuration.
    fargate_revision: bool,
    /// The members the request adds beside its launch type.
    members: Value,
    /// The message the refusal must carry, or `None` where the request must be served.
    refused_with: Option<&'static str>,
}

/// A `placementStrategy` that orders the candidates by the host they are.
fn spread_strategy() -> Value {
    json!([{ "type": "spread", "field": "instanceId" }])
}

/// A `placementConstraints` list that narrows the candidates to a group of them.
fn member_of_constraint() -> Value {
    json!([{ "type": "memberOf", "expression": "attribute:ecs.os-type == linux" }])
}

/// Register the two revisions every row below is created from.
async fn register_revisions(router: &MultiServiceRouter, case: &str) {
    register_definition(router, EC2_FAMILY, case).await;
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": FARGATE_FAMILY,
            "requiresCompatibilities": ["FARGATE"],
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "containerDefinitions": [{
                "name": "web",
                "image": "public.ecr.aws/nginx/nginx:latest",
                "cpu": 0,
                "memory": 128,
            }],
        }),
        case,
    )
    .await;
}

/// The `CreateService` body for one row, under `service_name`.
fn create_request(row: &Row, service_name: &str) -> Value {
    let mut request = json!({
        "cluster": CLUSTER,
        "serviceName": service_name,
        "taskDefinition": if row.fargate_revision { FARGATE_FAMILY } else { EC2_FAMILY },
        "launchType": row.launch_type,
        // These rows are about the request and the record, so no row asks for a task.
        "desiredCount": 0,
    });
    if row.fargate_revision {
        request["networkConfiguration"] = awsvpc_network_configuration();
    }
    with_members(&mut request, row.members.clone());
    request
}

#[tokio::test]
async fn a_create_is_refused_where_the_launch_type_cannot_serve_a_member_it_names() {
    let router = service();
    let setup = "setup";
    create_cluster(&router, CLUSTER, setup).await;
    register_revisions(&router, setup).await;

    let rows: [Row; 13] = [
        Row {
            case: "the daemon scheduler on Fargate",
            launch_type: "FARGATE",
            fargate_revision: true,
            members: json!({ "schedulingStrategy": "DAEMON" }),
            refused_with: Some(
                "The daemon scheduling strategy does not support the FARGATE launch type. \
                 Change the launch type and try again",
            ),
        },
        Row {
            case: "the daemon scheduler on the cluster's own capacity",
            launch_type: "EC2",
            fargate_revision: false,
            members: json!({ "schedulingStrategy": "DAEMON" }),
            refused_with: None,
        },
        Row {
            case: "a placement strategy on Fargate",
            launch_type: "FARGATE",
            fargate_revision: true,
            members: json!({ "placementStrategy": spread_strategy() }),
            refused_with: Some("Placement strategies are not supported with FARGATE launch type."),
        },
        Row {
            case: "placement constraints on Fargate",
            launch_type: "FARGATE",
            fargate_revision: true,
            members: json!({ "placementConstraints": member_of_constraint() }),
            refused_with: Some("Placement constraints are not supported with FARGATE launch type."),
        },
        Row {
            case: "both placement members on Fargate",
            launch_type: "FARGATE",
            fargate_revision: true,
            members: json!({
                "placementStrategy": spread_strategy(),
                "placementConstraints": member_of_constraint(),
            }),
            refused_with: Some("Placement strategies are not supported with FARGATE launch type."),
        },
        Row {
            case: "a placement strategy on the cluster's own capacity",
            launch_type: "EC2",
            fargate_revision: false,
            members: json!({ "placementStrategy": spread_strategy() }),
            refused_with: None,
        },
        Row {
            case: "placement constraints on the cluster's own capacity",
            launch_type: "EC2",
            fargate_revision: false,
            members: json!({ "placementConstraints": member_of_constraint() }),
            refused_with: None,
        },
        Row {
            case: "a platform version on the cluster's own capacity",
            launch_type: "EC2",
            fargate_revision: false,
            members: json!({ "platformVersion": "1.4.0" }),
            refused_with: Some(
                "The platform version must be null when specifying an EC2 launch type.",
            ),
        },
        Row {
            case: "the platform version alias on the cluster's own capacity",
            launch_type: "EC2",
            fargate_revision: false,
            members: json!({ "platformVersion": "LATEST" }),
            refused_with: Some(
                "The platform version must be null when specifying an EC2 launch type.",
            ),
        },
        Row {
            case: "a platform version on external capacity",
            launch_type: "EXTERNAL",
            fargate_revision: false,
            members: json!({ "platformVersion": "1.4.0" }),
            refused_with: Some(
                "The platform version must be null when specifying an EXTERNAL launch type.",
            ),
        },
        Row {
            case: "a platform version on Fargate",
            launch_type: "FARGATE",
            fargate_revision: true,
            members: json!({ "platformVersion": "1.4.0" }),
            refused_with: None,
        },
        Row {
            case: "a binpack strategy on a host attribute",
            launch_type: "EC2",
            fargate_revision: false,
            members: json!({
                "placementStrategy": [
                    { "type": "binpack", "field": "attribute:ecs.availability-zone" },
                ],
            }),
            refused_with: Some("binpack field 'attribute:ecs.availability-zone' is invalid."),
        },
        Row {
            case: "a binpack strategy on the host itself",
            launch_type: "EC2",
            fargate_revision: false,
            members: json!({
                "placementStrategy": [{ "type": "binpack", "field": "instanceId" }],
            }),
            refused_with: Some("binpack field 'instanceId' is invalid."),
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let service_name = format!("compat{index}");
        let Some(expected) = row.refused_with else {
            let created = ok(
                &router,
                "CreateService",
                create_request(row, &service_name),
                case,
            )
            .await;
            assert_eq!(
                string(&created["service"], "serviceName", case),
                service_name,
                "case {case:?}: expected the service to be created, got {created}"
            );
            continue;
        };
        let (code, message) = refusal(
            &router,
            "CreateService",
            create_request(row, &service_name),
            case,
        )
        .await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (INVALID_PARAMETER, expected),
            "case {case:?}: unexpected refusal of {}",
            create_request(row, &service_name)
        );

        // A refused create stores NOTHING, so the cluster holds no service under the name it
        // asked for and the corrected request under that same name is served.
        let described = ok(
            &router,
            "DescribeServices",
            json!({ "cluster": CLUSTER, "services": [service_name.clone()] }),
            case,
        )
        .await;
        assert!(
            list(&described, "services", case).is_empty(),
            "case {case:?}: expected the refused service name to hold nothing, got {described}"
        );
        let corrected = ok(
            &router,
            "CreateService",
            json!({
                "cluster": CLUSTER,
                "serviceName": service_name.clone(),
                "taskDefinition": EC2_FAMILY,
                "launchType": "EC2",
                "desiredCount": 0,
            }),
            case,
        )
        .await;
        assert_eq!(
            string(&corrected["service"], "serviceName", case),
            service_name,
            "case {case:?}: expected the corrected create under the same name to be served, \
             got {corrected}"
        );
    }
}

#[tokio::test]
async fn a_run_is_refused_by_the_same_rule() {
    // The same three questions are asked of a STANDALONE run, which names the same members:
    // `RunTask` carries no scheduling strategy, so the two placement members and the platform
    // version are what it can pair with a launch type.
    let router = service();
    let setup = "setup";
    create_cluster(&router, CLUSTER, setup).await;
    register_revisions(&router, setup).await;

    let rows: [Row; 5] = [
        Row {
            case: "a placement strategy on Fargate",
            launch_type: "FARGATE",
            fargate_revision: true,
            members: json!({ "placementStrategy": spread_strategy() }),
            refused_with: Some("Placement strategies are not supported with FARGATE launch type."),
        },
        Row {
            case: "placement constraints on Fargate",
            launch_type: "FARGATE",
            fargate_revision: true,
            members: json!({ "placementConstraints": member_of_constraint() }),
            refused_with: Some("Placement constraints are not supported with FARGATE launch type."),
        },
        Row {
            case: "a platform version on the cluster's own capacity",
            launch_type: "EC2",
            fargate_revision: false,
            members: json!({ "platformVersion": "1.4.0" }),
            refused_with: Some(
                "The platform version must be null when specifying an EC2 launch type.",
            ),
        },
        Row {
            case: "a binpack strategy on a host attribute",
            launch_type: "EC2",
            fargate_revision: false,
            members: json!({
                "placementStrategy": [
                    { "type": "binpack", "field": "attribute:ecs.availability-zone" },
                ],
            }),
            refused_with: Some("binpack field 'attribute:ecs.availability-zone' is invalid."),
        },
        Row {
            case: "a platform version on Fargate",
            launch_type: "FARGATE",
            fargate_revision: true,
            members: json!({ "platformVersion": "1.4.0" }),
            refused_with: None,
        },
    ];

    for row in rows.iter() {
        let case = row.case;
        let mut request = json!({
            "cluster": CLUSTER,
            "taskDefinition": if row.fargate_revision { FARGATE_FAMILY } else { EC2_FAMILY },
            "launchType": row.launch_type,
            "count": 1,
        });
        if row.fargate_revision {
            request["networkConfiguration"] = awsvpc_network_configuration();
        }
        with_members(&mut request, row.members.clone());
        let Some(expected) = row.refused_with else {
            let ran = ok(&router, "RunTask", request.clone(), case).await;
            assert_eq!(
                list(&ran, "tasks", case).len(),
                1,
                "case {case:?}: expected the run to place one task, got {ran}"
            );
            continue;
        };
        let (code, message) = refusal(&router, "RunTask", request.clone(), case).await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (INVALID_PARAMETER, expected),
            "case {case:?}: unexpected refusal of {request}"
        );
    }
}

/// What a created service REPORTS for the placement it stated, through the create's own answer
/// and through the read after it.
struct ReadBackRow {
    case: &'static str,
    /// The members the create adds beside the launch type.
    members: Value,
    /// The `schedulingStrategy` every answer must report.
    scheduling_strategy: &'static str,
    /// The `deploymentConfiguration` percentages that strategy's defaults are.
    maximum_percent: i64,
    /// See [`ReadBackRow::maximum_percent`].
    minimum_healthy_percent: i64,
    /// The `placementStrategy` entries every answer must report, exactly.
    placement_strategy: Value,
    /// The `availabilityZoneRebalancing` every answer must report.
    rebalancing: &'static str,
}

/// The two members of the `AvailabilityZoneRebalancing` enum
/// (`smithy_query(query="shape", shape="AvailabilityZoneRebalancing")`).
const ENABLED: &str = "ENABLED";
/// See [`ENABLED`].
const DISABLED: &str = "DISABLED";

/// Assert one row's four members on one reported service record.
fn assert_record(reported: &Value, row: &ReadBackRow, where_from: &str) {
    let case = row.case;
    assert_eq!(
        string(reported, "schedulingStrategy", case),
        row.scheduling_strategy,
        "case {case:?} ({where_from}): expected schedulingStrategy {:?}, got {reported}",
        row.scheduling_strategy
    );
    let configuration = &reported["deploymentConfiguration"];
    assert_eq!(
        (
            count(configuration, "maximumPercent", case),
            count(configuration, "minimumHealthyPercent", case),
        ),
        (row.maximum_percent, row.minimum_healthy_percent),
        "case {case:?} ({where_from}): expected the {} deployment defaults, got {reported}",
        row.scheduling_strategy
    );
    assert_eq!(
        Value::Array(list(reported, "placementStrategy", case)),
        row.placement_strategy,
        "case {case:?} ({where_from}): expected the placement strategy it stated and no \
         other, got {reported}"
    );
    assert_eq!(
        string(reported, "availabilityZoneRebalancing", case),
        row.rebalancing,
        "case {case:?} ({where_from}): expected availabilityZoneRebalancing {:?}, got \
         {reported}",
        row.rebalancing
    );
}

#[tokio::test]
async fn a_created_service_reports_the_placement_it_stated_and_nothing_else() {
    let router = service();
    let setup = "setup";
    create_cluster(&router, CLUSTER, setup).await;
    register_revisions(&router, setup).await;

    let rows: [ReadBackRow; 4] = [
        ReadBackRow {
            case: "a service that leaves the placement to Amazon ECS",
            members: json!({}),
            scheduling_strategy: "REPLICA",
            // `DeploymentConfiguration$maximumPercent`: "The default maximumPercent value for
            // a service using the REPLICA service scheduler is 200%", and the member below is
            // "The default value for a replica service for minimumHealthyPercent is 100%".
            maximum_percent: 200,
            minimum_healthy_percent: 100,
            placement_strategy: json!([]),
            rebalancing: ENABLED,
        },
        ReadBackRow {
            case: "a service that binpacks on memory, named in another case",
            members: json!({
                "placementStrategy": [{ "type": "binpack", "field": "Memory" }],
            }),
            scheduling_strategy: "REPLICA",
            maximum_percent: 200,
            minimum_healthy_percent: 100,
            // A `binpack` entry's field names the RESOURCE the strategy packs on, so what is
            // reported for it is the name that resource is registered under rather than the
            // spelling the request carried: the recorded create of a service that binpacks on
            // memory reports it so.
            placement_strategy: json!([{ "type": "binpack", "field": "MEMORY" }]),
            rebalancing: DISABLED,
        },
        ReadBackRow {
            case: "a service that spreads over an attribute of the candidates",
            members: json!({
                "placementStrategy": [
                    { "type": "spread", "field": "attribute:ecs.availability-zone" },
                ],
            }),
            scheduling_strategy: "REPLICA",
            maximum_percent: 200,
            minimum_healthy_percent: 100,
            // A `spread` field is text of the caller's own, so it is echoed as given.
            placement_strategy: json!([
                { "type": "spread", "field": "attribute:ecs.availability-zone" },
            ]),
            rebalancing: DISABLED,
        },
        ReadBackRow {
            case: "a daemon that narrows its candidates",
            members: json!({
                "schedulingStrategy": "DAEMON",
                "placementConstraints": member_of_constraint(),
            }),
            scheduling_strategy: "DAEMON",
            // The same member's doc for the other scheduler: a daemon runs one task per
            // container instance, so a deployment cannot exceed the desired count, and "the
            // default minimumHealthyPercent value for a service using the DAEMON service
            // schedule is 0%".
            maximum_percent: 100,
            minimum_healthy_percent: 0,
            placement_strategy: json!([]),
            rebalancing: DISABLED,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let service_name = format!("readback{index}");
        let mut request = json!({
            "cluster": CLUSTER,
            "serviceName": service_name.clone(),
            "taskDefinition": EC2_FAMILY,
            "launchType": "EC2",
        });
        // "This is required if schedulingStrategy is REPLICA or isn't specified. If
        // schedulingStrategy is DAEMON then this isn't required."
        if row.scheduling_strategy == "REPLICA" {
            request["desiredCount"] = json!(0);
        }
        with_members(&mut request, row.members.clone());
        let created = ok(&router, "CreateService", request, case).await;
        assert_record(&created["service"], row, "the create");

        // The value the create resolved is the one the STORED record carries, so the read
        // after it reports the same record.
        let described = ok(
            &router,
            "DescribeServices",
            json!({ "cluster": CLUSTER, "services": [service_name] }),
            case,
        )
        .await;
        let read = list(&described, "services", case)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("case {case:?}: expected the service back, got {described}"));
        assert_record(&read, row, "the read");
    }
}
