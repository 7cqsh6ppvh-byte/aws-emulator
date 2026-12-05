// SPDX-License-Identifier: CC0-1.0

//! The launch types a FireLens revision reports it was validated against, and the narrower
//! question a placement that NAMES a launch type puts — driven over the shared wire harness in
//! [`crate::ecs_wire`], so every value asserted is read back through `RegisterTaskDefinition`,
//! `DescribeTaskDefinition` and `RunTask`/`CreateService`.
//!
//! # The rule under test
//!
//! > `TaskDefinition$compatibilities` ("Amazon ECS validates the task definition parameters
//! > with those supported by the launch type") is DERIVED from the stored revision's OWN
//! > parameters, one predicate per member of the `Compatibility` enum
//! > (`smithy_query(query="shape", shape="com.amazonaws.ecs#Compatibility")` -> `EC2`,
//! > `FARGATE`, `EXTERNAL`, `MANAGED_INSTANCES`), and never from what the registration PINNED
//! > in `requiresCompatibilities`, which is reported back exactly as it was sent. The capacity
//! > Amazon ECS provisions and operates for a cluster is reported only for a revision whose
//! > task runs under `awsvpc` networking AND asks for no task-level ephemeral storage — that
//! > storage "is used to expand the total amount of ephemeral storage available, beyond the
//! > default amount, for tasks hosted on Fargate" — so a revision that asks for it reports the
//! > launch types its parameters do support and not that one.
//!
//! A log-routing revision is where this is easiest to read wrong: a two-container FireLens
//! pair (a non-essential router carrying `firelensConfiguration`, and an essential container
//! logging through the `awsfirelens` driver) asking for expanded task storage supports the
//! caller's own capacity and Fargate, and nothing about the instances Amazon ECS provisions
//! itself.
//!
//! # What the rows span
//!
//! The rows differ along what the rule generalises over: the task-level EPHEMERAL STORAGE
//! asked for (none; each published bound of `EphemeralStorage$sizeInGiB`, "the minimum
//! supported value is `21` GiB and the maximum supported value is `200` GiB"; and a size
//! between them), the NETWORK MODE the task runs in, what the registration PINNED, and whether
//! the revision carries the FireLens pair at all or one plain container — so a list derived
//! from the log configuration rather than from the parameters that decide it shows up as a
//! difference between rows. Each row is asserted on BOTH projections of the same stored
//! revision, the registration's echo and `DescribeTaskDefinition`, and the POSITION of every
//! launch type is asserted, not just its membership.
//!
//! A size one GiB outside each published bound is registered too
//! ([`a_size_outside_the_published_range_is_refused`]), so the rows at the bounds are the
//! extremes of what a revision can declare.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{create_cluster, list, ok, refusal, service, string};

/// A public image the containers below start from, which needs no principal to pull — so
/// nothing but the members under test moves the Fargate answer.
const ROUTER_IMAGE: &str = "public.ecr.aws/aws-observability/aws-for-fluent-bit:stable";
const APP_IMAGE: &str = "public.ecr.aws/docker/library/nginx:latest";

/// The task size the rows register, a legal cpu/memory pair from `RegisterTaskDefinition$
/// memory`'s documented pairs, split between the two containers of the FireLens pair.
const TASK_CPU: &str = "2048";
const TASK_MEMORY: &str = "4096";

/// The published bounds of `EphemeralStorage$sizeInGiB`: "The minimum supported value is `21`
/// GiB and the maximum supported value is `200` GiB."
const MIN_EPHEMERAL_STORAGE_GIB: i64 = 21;
const MAX_EPHEMERAL_STORAGE_GIB: i64 = 200;

/// A size between the two bounds, so the rule is read on more than its edges.
const MID_EPHEMERAL_STORAGE_GIB: i64 = 40;

/// The launch type the capacity Amazon ECS provisions and operates for a cluster is reported
/// as, and the one a placement may name instead.
const MANAGED_INSTANCES: &str = "MANAGED_INSTANCES";
const FARGATE: &str = "FARGATE";

/// The modelled refusal a placement naming a launch type the revision was not validated
/// against earns.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The two containers of a FireLens revision: a non-essential router that declares the log
/// router it runs (`ContainerDefinition$firelensConfiguration`, "the FireLens configuration
/// for the container ... used to specify and configure a log router"), and the essential
/// container that logs through it (`LogConfiguration$logDriver` `awsfirelens`).
fn firelens_pair() -> Value {
    json!([
        {
            "name": "log_router",
            "image": ROUTER_IMAGE,
            "essential": false,
            "cpu": 256,
            "memoryReservation": 512,
            "firelensConfiguration": {"type": "fluentbit"},
        },
        {
            "name": "app",
            "image": APP_IMAGE,
            "essential": true,
            "cpu": 1792,
            "memory": 4096,
            "portMappings": [{"containerPort": 8443}],
            "logConfiguration": {"logDriver": "awsfirelens"},
        },
    ])
}

/// One plain container, for the rows that carry no log router at all.
fn plain_container() -> Value {
    json!([{
        "name": "app",
        "image": APP_IMAGE,
        "essential": true,
        "memory": 128,
    }])
}

/// The `compatibilities` of one projection, in the order it reports them.
fn compatibilities(definition: &Value, case: &str) -> Vec<String> {
    list(definition, "compatibilities", case)
        .iter()
        .map(|value| {
            value
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected a string launch type, got {value}")
                })
                .to_string()
        })
        .collect()
}

/// Register `request` under `family` and read the revision back, answering what each
/// projection of the SAME stored revision reported.
async fn register_and_describe(
    router: &MultiServiceRouter,
    family: &str,
    mut request: Value,
    case: &str,
) -> Vec<(&'static str, Value)> {
    request["family"] = json!(family);
    let registered = ok(router, "RegisterTaskDefinition", request, case).await;
    let described = ok(
        router,
        "DescribeTaskDefinition",
        json!({ "taskDefinition": family }),
        case,
    )
    .await;
    vec![
        (
            "RegisterTaskDefinition",
            registered["taskDefinition"].clone(),
        ),
        ("DescribeTaskDefinition", described["taskDefinition"].clone()),
    ]
}

/// ONE row: the revision registered, the launch types it must report in order, and the pin it
/// must report back unchanged.
struct Row {
    case: &'static str,
    request: Value,
    reports: Vec<&'static str>,
    pinned: Value,
}

/// The table.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a FireLens pair in awsvpc networking asking for no ephemeral storage",
            request: json!({
                "networkMode": "awsvpc",
                "requiresCompatibilities": [FARGATE],
                "cpu": TASK_CPU,
                "memory": TASK_MEMORY,
                "containerDefinitions": firelens_pair(),
            }),
            reports: vec!["EC2", FARGATE, MANAGED_INSTANCES],
            pinned: json!([FARGATE]),
        },
        Row {
            case: "the same pair asking for ephemeral storage at the published minimum",
            request: json!({
                "networkMode": "awsvpc",
                "requiresCompatibilities": [FARGATE],
                "cpu": TASK_CPU,
                "memory": TASK_MEMORY,
                "ephemeralStorage": {"sizeInGiB": MIN_EPHEMERAL_STORAGE_GIB},
                "containerDefinitions": firelens_pair(),
            }),
            reports: vec!["EC2", FARGATE],
            pinned: json!([FARGATE]),
        },
        Row {
            case: "the same pair asking for ephemeral storage between the published bounds",
            request: json!({
                "networkMode": "awsvpc",
                "requiresCompatibilities": [FARGATE],
                "cpu": TASK_CPU,
                "memory": TASK_MEMORY,
                "ephemeralStorage": {"sizeInGiB": MID_EPHEMERAL_STORAGE_GIB},
                "containerDefinitions": firelens_pair(),
            }),
            reports: vec!["EC2", FARGATE],
            pinned: json!([FARGATE]),
        },
        Row {
            case: "the same pair asking for ephemeral storage at the published maximum",
            request: json!({
                "networkMode": "awsvpc",
                "requiresCompatibilities": [FARGATE],
                "cpu": TASK_CPU,
                "memory": TASK_MEMORY,
                "ephemeralStorage": {"sizeInGiB": MAX_EPHEMERAL_STORAGE_GIB},
                "containerDefinitions": firelens_pair(),
            }),
            reports: vec!["EC2", FARGATE],
            pinned: json!([FARGATE]),
        },
        // The pin is the validation the registration ASKED for, so naming the launch type
        // moves nothing: the parameters are what decide the derived list.
        Row {
            case: "the storage-expanding pair pinned to the capacity Amazon ECS operates",
            request: json!({
                "networkMode": "awsvpc",
                "requiresCompatibilities": [FARGATE, MANAGED_INSTANCES],
                "cpu": TASK_CPU,
                "memory": TASK_MEMORY,
                "ephemeralStorage": {"sizeInGiB": MID_EPHEMERAL_STORAGE_GIB},
                "containerDefinitions": firelens_pair(),
            }),
            reports: vec!["EC2", FARGATE],
            pinned: json!([FARGATE, MANAGED_INSTANCES]),
        },
        // The NETWORK MODE is the other condition: a pair sharing the host's networking is
        // validated against the caller's own capacity and the on-premises launch type.
        Row {
            case: "the same pair in bridge networking, asking for no ephemeral storage",
            request: json!({
                "networkMode": "bridge",
                "requiresCompatibilities": ["EC2"],
                "cpu": TASK_CPU,
                "memory": TASK_MEMORY,
                "containerDefinitions": firelens_pair(),
            }),
            reports: vec!["EXTERNAL", "EC2"],
            pinned: json!(["EC2"]),
        },
        // And the log routing is not what any of it turns on: one plain container answers the
        // same two lists as the pair does.
        Row {
            case: "one plain container in awsvpc networking, no ephemeral storage, no pin",
            request: json!({
                "networkMode": "awsvpc",
                "cpu": TASK_CPU,
                "memory": TASK_MEMORY,
                "containerDefinitions": plain_container(),
            }),
            reports: vec!["EC2", FARGATE, MANAGED_INSTANCES],
            pinned: Value::Null,
        },
        Row {
            case: "one plain container in awsvpc networking asking for ephemeral storage",
            request: json!({
                "networkMode": "awsvpc",
                "cpu": TASK_CPU,
                "memory": TASK_MEMORY,
                "ephemeralStorage": {"sizeInGiB": MID_EPHEMERAL_STORAGE_GIB},
                "containerDefinitions": plain_container(),
            }),
            reports: vec!["EC2", FARGATE],
            pinned: Value::Null,
        },
    ]
}

/// RULE: the launch types a revision reports follow its own network mode and the task-level
/// ephemeral storage it asks for, on both projections of the stored revision, with the pin
/// reported back unchanged.
#[tokio::test]
async fn the_reported_launch_types_follow_the_revisions_own_parameters() {
    let router = service();

    for (index, row) in rows().into_iter().enumerate() {
        let family = format!("firelenslaunch{index}");
        for (source, definition) in
            register_and_describe(&router, &family, row.request.clone(), row.case).await
        {
            let reported = compatibilities(&definition, row.case);
            assert_eq!(
                reported, row.reports,
                "case {:?}: {source} expected compatibilities {:?}, got {reported:?} in \
                 {definition}",
                row.case, row.reports
            );
            let pinned = definition
                .get("requiresCompatibilities")
                .cloned()
                .unwrap_or(Value::Null);
            assert_eq!(
                pinned, row.pinned,
                "case {:?}: {source} must report the pin the registration sent, {:?}, got \
                 {pinned}",
                row.case, row.pinned
            );
        }
    }
}

/// RULE, at the edges of the range the member admits: a size one GiB outside either published
/// bound names an amount Amazon ECS provisions for no task, so the registration is refused
/// with the bound it missed rather than stored with a derived list of its own.
#[tokio::test]
async fn a_size_outside_the_published_range_is_refused() {
    let router = service();

    for (case, size, message) in [
        (
            "one GiB under the published minimum",
            MIN_EPHEMERAL_STORAGE_GIB - 1,
            format!("EphemeralStorage size should be at least {MIN_EPHEMERAL_STORAGE_GIB}"),
        ),
        (
            "one GiB over the published maximum",
            MAX_EPHEMERAL_STORAGE_GIB + 1,
            format!("EphemeralStorage size should be at most {MAX_EPHEMERAL_STORAGE_GIB}"),
        ),
    ] {
        let (code, reported) = refusal(
            &router,
            "RegisterTaskDefinition",
            json!({
                "family": "firelensoutofrange",
                "networkMode": "awsvpc",
                "requiresCompatibilities": [FARGATE],
                "cpu": TASK_CPU,
                "memory": TASK_MEMORY,
                "ephemeralStorage": {"sizeInGiB": size},
                "containerDefinitions": firelens_pair(),
            }),
            case,
        )
        .await;
        assert_eq!(
            (code.as_str(), reported.as_str()),
            ("ClientException", message.as_str()),
            "case {case:?}: expected the bound the size missed to be reported, got {code:?} \
             with {reported:?}"
        );
    }
}

/// RULE, the narrower question a PLACEMENT puts: a launch type the revision was not validated
/// against cannot be NAMED, and the refusal names the launch type the request asked for. The
/// check is shared by every operation that takes a `launchType`, so `CreateService` refuses
/// what `RunTask` refuses.
#[tokio::test]
async fn naming_a_launch_type_the_revision_lacks_is_refused() {
    let router = service();
    let case = "setup";
    let cluster = "firelenslaunchcluster";
    create_cluster(&router, cluster, case).await;

    // Three revisions of the rows above: one reporting the managed-instances launch type, one
    // whose expanded storage drops it, and one in bridge networking that reports no Fargate.
    for row in [0usize, 2, 5] {
        let request = rows()
            .into_iter()
            .nth(row)
            .map(|row| row.request)
            .expect("the table holds the row");
        let family = format!("firelensplacement{row}");
        let mut request = request;
        request["family"] = json!(family);
        ok(&router, "RegisterTaskDefinition", request, case).await;
    }

    // (case, the revision, the launch type the placement names)
    let placements = [
        (
            "the launch type a compatible revision reports is still not nameable",
            "firelensplacement0",
            MANAGED_INSTANCES,
        ),
        (
            "a revision whose expanded storage drops that launch type",
            "firelensplacement2",
            MANAGED_INSTANCES,
        ),
        (
            "a revision sharing the host's networking, named with Fargate",
            "firelensplacement5",
            FARGATE,
        ),
    ];

    for (case, family, launch_type) in placements {
        let (code, message) = refusal(
            &router,
            "RunTask",
            json!({
                "cluster": cluster,
                "taskDefinition": family,
                "launchType": launch_type,
            }),
            case,
        )
        .await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (
                INVALID_PARAMETER,
                format!("Task definition does not support launch_type {launch_type}.").as_str()
            ),
            "case {case:?}: expected RunTask to refuse {launch_type} for {family}, got {code:?} \
             with {message:?}"
        );
    }

    // The same check through the sibling operation, on the revision that needs no network
    // configuration of its own.
    let (code, message) = refusal(
        &router,
        "CreateService",
        json!({
            "cluster": cluster,
            "serviceName": "firelenslaunchservice",
            "taskDefinition": "firelensplacement5",
            "desiredCount": 1,
            "launchType": FARGATE,
        }),
        "CreateService shares the launch-type check",
    )
    .await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        (
            INVALID_PARAMETER,
            format!("Task definition does not support launch_type {FARGATE}.").as_str()
        ),
        "case {:?}: expected CreateService to refuse {FARGATE} too, got {code:?} with \
         {message:?}",
        "CreateService shares the launch-type check"
    );
}

/// RULE, over time: the derived list is the validation the REGISTRATION performed, so reading
/// the revision back never rewrites it — a second read of the same revision, and the next
/// revision of the same family, report the same list.
#[tokio::test]
async fn reading_a_revision_back_does_not_rewrite_its_launch_types() {
    let router = service();
    let case = "a FireLens revision asking for expanded task storage";
    let family = "firelensstable";
    let request = json!({
        "networkMode": "awsvpc",
        "requiresCompatibilities": [FARGATE],
        "cpu": TASK_CPU,
        "memory": TASK_MEMORY,
        "ephemeralStorage": {"sizeInGiB": MID_EPHEMERAL_STORAGE_GIB},
        "containerDefinitions": firelens_pair(),
    });
    let expected = vec!["EC2".to_string(), FARGATE.to_string()];

    for (source, definition) in
        register_and_describe(&router, family, request.clone(), case).await
    {
        let reported = compatibilities(&definition, case);
        assert_eq!(
            reported, expected,
            "case {case:?}: {source} expected {expected:?}, got {reported:?}"
        );
    }

    // A second revision of the same family, so the family's later registrations are read too.
    let mut second = request.clone();
    second["family"] = json!(family);
    ok(&router, "RegisterTaskDefinition", second, case).await;

    // The first revision, read again by its own revision reference, and the second one: the
    // same list both times.
    for (source, reference) in [
        ("the first revision by reference", format!("{family}:1")),
        ("the second revision", format!("{family}:2")),
    ] {
        let described = ok(
            &router,
            "DescribeTaskDefinition",
            json!({ "taskDefinition": reference }),
            case,
        )
        .await;
        let definition = &described["taskDefinition"];
        let reported = compatibilities(definition, case);
        assert_eq!(
            reported, expected,
            "case {case:?}: {source} expected {expected:?}, got {reported:?} in {definition}"
        );
        let arn = string(definition, "taskDefinitionArn", case);
        assert!(
            arn.ends_with(&format!(":task-definition/{reference}")),
            "case {case:?}: {source} must name the revision it read, got {arn:?}"
        );
        let pinned = definition
            .get("requiresCompatibilities")
            .cloned()
            .unwrap_or(Value::Null);
        assert_eq!(
            pinned,
            json!([FARGATE]),
            "case {case:?}: {source} must report the pin unchanged, got {pinned}"
        );
    }
}
