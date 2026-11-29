// SPDX-License-Identifier: CC0-1.0

//! WHICH container instance of a cluster a placement lands on: the candidates a `memberOf`
//! placement constraint leaves, and the order a `placementStrategy` puts them in.
//!
//! Driven end to end over the shared wire harness in [`crate::ecs_wire`]: every host is
//! registered through the agent's own `RegisterContainerInstance`, every placement is made
//! with `RunTask` or by a service's scheduler, and every value asserted is read back through
//! `RunTask`, `DescribeTasks`, `DescribeServices` and `ListTasks`.
//!
//! # The rules under test
//!
//! 1. > A placement held to a `memberOf` constraint is made only on a container instance the
//! >   constraint's cluster query language expression holds of
//! >   (`PlacementConstraintType`: "Use `memberOf` to restrict the selection to a group of
//! >   valid candidates"), and a placement whose expression holds of none of the cluster's
//! >   instances places NO task: it answers HTTP 200 with an empty `tasks` list and one
//! >   `failures` entry per instance it was rejected on, each carrying that host's ARN and the
//! >   fixed sentence `MemberOf placement constraint unsatisfied.`
//!
//! 2. > A `placementStrategy` orders those candidates: `binpack` "places tasks on available
//! >   candidates that have the least available amount of the resource that's specified with
//! >   the `field` parameter", so two tasks of one placement go on ONE host while `spread`
//! >   "spreads placement across available candidates evenly based on the `field` parameter",
//! >   which uses as many hosts as there are tasks.
//!
//! 3. > What a service REPORTS for that strategy names the resource a `binpack` entry packs
//! >   on — "for the `binpack` placement strategy, valid values are `cpu` and `memory`" — in
//! >   the spelling Amazon ECS registers that capacity under (`CPU`, `MEMORY`), whatever case
//! >   the request used, while a `spread` field (the host, or an attribute of the candidates)
//! >   is text of the caller's own and is reported as given.
//!
//! 4. > Both of those members are bounded at the maximum its own doc publishes — "you can
//! >   specify up to 10 constraints for each task" and "a maximum of five strategy rules for
//! >   each service" — so a placement stating more is refused `InvalidParameterException`
//! >   naming the list and the bound, while one stating exactly the maximum is accepted.
//!
//! # What the rows span
//!
//! Rule 1: the TEST the expression makes (`==`, `!=`, `in`, `not_in`, `exists`, `not_exists`,
//! the pattern test `=~`), the JOINS it is built with (`and`, `or`, `not`), the subject it is
//! written over (a custom attribute and one the agent reported), and whether the hosts it
//! selects are one, the other, or none. Rule 2: the strategy (`binpack` on memory, `binpack`
//! on cpu, `spread` over the host) and the placement path (one `RunTask` of two tasks, and a
//! service's scheduler at `desiredCount` 2). Rule 3: the strategy type and the case the field
//! was spelled in. Rule 4: which of the two members is past its maximum, and which operation
//! carries it (`RunTask`, `CreateService`, `UpdateService`).

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    list, ok, poll_until, service, string, ACCOUNT, SIGNED_REGION,
};

/// The image every revision below runs: the one the ECR Public gallery of this emulator
/// serves, so a placed task's launch is not refused for its image.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// What one task of these suites reserves, small enough that several fit on one host.
const TASK_MEMORY: i64 = 64;
const TASK_CPU: i64 = 64;

/// What each host below registers: enough for many of those tasks, so a placement is decided
/// by the policy under test rather than by the capacity running out.
const HOST_MEMORY: i64 = 2048;
const HOST_CPU: i64 = 2048;

/// The fixed sentence a `Failure` of a host a `memberOf` constraint rejected carries.
const MEMBER_OF_UNSATISFIED: &str = "MemberOf placement constraint unsatisfied.";

/// One registered host: the ARN the cluster reports it under, and the id a `Failure` about it
/// names it by.
#[derive(Debug, Clone)]
struct Host {
    arn: String,
    id: String,
}

impl Host {
    /// The ARN a `Failure` about this host carries: the container-instance id alone under the
    /// resource type, with no cluster segment.
    fn failure_arn(&self) -> String {
        format!("arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:container-instance/{}", self.id)
    }
}

/// Register ONE host into `cluster` through the agent's own operation, carrying `attributes`
/// and the capacity above, and answer what the cluster reports it as.
async fn host(
    router: &MultiServiceRouter,
    cluster: &str,
    instance_id: &str,
    attributes: Value,
    case: &str,
) -> Host {
    let body = ok(
        router,
        "RegisterContainerInstance",
        json!({
            "cluster": cluster,
            "instanceIdentityDocument": crate::ecs_wire::identity_document(instance_id),
            "instanceIdentityDocumentSignature": crate::ecs_wire::identity_document_signature(),
            "totalResources": [
                { "name": "CPU", "type": "INTEGER", "integerValue": HOST_CPU },
                { "name": "MEMORY", "type": "INTEGER", "integerValue": HOST_MEMORY },
            ],
            "attributes": attributes,
        }),
        case,
    )
    .await;
    let arn = string(&body["containerInstance"], "containerInstanceArn", case);
    let id = arn.rsplit('/').next().unwrap_or_default().to_string();
    Host { arn, id }
}

/// Register one revision whose container shares its host's networking, which is what an EC2
/// placement runs, reserving [`TASK_CPU`] and [`TASK_MEMORY`].
async fn definition(router: &MultiServiceRouter, family: &str, case: &str) -> String {
    let body = ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": family,
            "networkMode": "bridge",
            "requiresCompatibilities": ["EC2"],
            "containerDefinitions": [{
                "name": "app",
                "image": IMAGE,
                "essential": true,
                "cpu": TASK_CPU,
                "memory": TASK_MEMORY,
                "command": ["sh", "-c", "sleep infinity"],
            }],
        }),
        case,
    )
    .await;
    string(&body["taskDefinition"], "taskDefinitionArn", case)
}

/// The `containerInstanceArn` of every task of a placement's answer.
fn hosts_of(tasks: &[Value]) -> Vec<String> {
    tasks
        .iter()
        .map(|task| {
            task["containerInstanceArn"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// Which of the two hosts a row of rule 1 expects the placement on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// The host carrying the custom attributes.
    Alpha,
    /// The other one.
    Beta,
    /// Neither: the expression holds of no instance of the cluster.
    Neither,
}

/// Rule 1: a `memberOf` expression decides which hosts a run may be placed on, and a run
/// whose expression holds of none of them places nothing and says why.
#[tokio::test]
async fn a_member_of_constraint_narrows_the_candidate_hosts() {
    let router = service();
    let cluster = "memberoffleet";
    crate::ecs_wire::create_cluster(&router, cluster, "memberOf").await;
    let alpha = host(
        &router,
        cluster,
        "i-0aaaaaaaaaaaaaaa1",
        json!([
            { "name": "slot", "value": "alpha" },
            { "name": "tier", "value": "gpu" },
            { "name": "ecs.instance-type", "value": "t3.micro" },
        ]),
        "memberOf",
    )
    .await;
    let beta = host(
        &router,
        cluster,
        "i-0bbbbbbbbbbbbbbb2",
        json!([
            { "name": "slot", "value": "beta" },
            { "name": "ecs.instance-type", "value": "m5.large" },
        ]),
        "memberOf",
    )
    .await;
    let revision = definition(&router, "memberoffamily", "memberOf").await;

    // The rows differ along what the language generalises over: the test made on the subject,
    // the joins the expression is built with, and whether what it selects is one host, the
    // other, or none of them.
    let rows: [(&str, &str, Expected); 12] = [
        ("equality on a custom attribute", "attribute:slot == alpha", Expected::Alpha),
        ("equality selecting the other host", "attribute:slot == beta", Expected::Beta),
        ("equality matching no host", "attribute:slot == gamma", Expected::Neither),
        ("inequality", "attribute:slot != alpha", Expected::Beta),
        ("a value list", "attribute:slot in [beta, gamma]", Expected::Beta),
        ("a negated value list", "attribute:slot not_in [beta]", Expected::Alpha),
        ("presence of an attribute", "attribute:tier exists", Expected::Alpha),
        ("absence of an attribute", "attribute:tier not_exists", Expected::Beta),
        (
            "a pattern over an attribute the agent reported",
            "attribute:ecs.instance-type =~ t3.*",
            Expected::Alpha,
        ),
        (
            "a conjunction of two attributes",
            "attribute:slot == alpha and attribute:tier == gpu",
            Expected::Alpha,
        ),
        (
            "a disjunction one branch of which holds",
            "attribute:slot == gamma or attribute:slot == beta",
            Expected::Beta,
        ),
        ("a negation", "not attribute:slot == alpha", Expected::Beta),
        // A list the expression selects nothing from is covered by the "matching no host"
        // row above, which is the only row that must place no task at all.
    ];

    for (case, expression, expected) in rows {
        let body = ok(
            &router,
            "RunTask",
            json!({
                "cluster": cluster,
                "taskDefinition": revision,
                "launchType": "EC2",
                "count": 1,
                "group": case,
                "startedBy": case,
                "placementConstraints": [{ "type": "memberOf", "expression": expression }],
            }),
            case,
        )
        .await;
        let tasks = list(&body, "tasks", case);
        let placed = hosts_of(&tasks);
        let failures = list(&body, "failures", case);
        match expected {
            Expected::Neither => {
                assert!(
                    placed.is_empty(),
                    "case {case:?}: expected the expression {expression:?} to place no task, \
                     got {placed:?}"
                );
                let reported: BTreeSet<(String, String)> = failures
                    .iter()
                    .map(|failure| {
                        (
                            failure["arn"].as_str().unwrap_or_default().to_string(),
                            failure["reason"].as_str().unwrap_or_default().to_string(),
                        )
                    })
                    .collect();
                let wanted: BTreeSet<(String, String)> = [&alpha, &beta]
                    .into_iter()
                    .map(|candidate| {
                        (
                            candidate.failure_arn(),
                            MEMBER_OF_UNSATISFIED.to_string(),
                        )
                    })
                    .collect();
                assert_eq!(
                    reported, wanted,
                    "case {case:?}: expected one failure per rejected host carrying the \
                     constraint's sentence, got {failures:?}"
                );
            }
            Expected::Alpha | Expected::Beta => {
                let wanted = if expected == Expected::Alpha {
                    &alpha
                } else {
                    &beta
                };
                assert_eq!(
                    placed,
                    vec![wanted.arn.clone()],
                    "case {case:?}: expected the expression {expression:?} to place the task \
                     on {}, got {placed:?} (failures {failures:?})",
                    wanted.arn
                );
            }
        }
    }
}

/// Rule 2, over one `RunTask`: a `binpack` strategy puts both tasks of the run on one host,
/// and a `spread` strategy puts them on both.
#[tokio::test]
async fn a_runs_placement_strategy_packs_or_spreads_its_tasks() {
    // The rows differ along the strategy and the resource it is applied to; each row runs in
    // a cluster of its own, so the hosts every row is weighed against are untouched.
    let rows: [(&str, &str, Value, usize); 3] = [
        (
            "binpack on memory",
            "binpackmemory",
            json!([{ "type": "binpack", "field": "memory" }]),
            1,
        ),
        (
            "binpack on cpu",
            "binpackcpu",
            json!([{ "type": "binpack", "field": "cpu" }]),
            1,
        ),
        (
            "spread over the host",
            "spreadhost",
            json!([{ "type": "spread", "field": "instanceId" }]),
            2,
        ),
    ];

    for (case, cluster, strategy, hosts) in rows {
        let router = service();
        crate::ecs_wire::create_cluster(&router, cluster, case).await;
        let first = host(&router, cluster, "i-0ccccccccccccccc1", json!([]), case).await;
        let second = host(&router, cluster, "i-0ddddddddddddddd2", json!([]), case).await;
        let revision = definition(&router, "strategyfamily", case).await;
        let body = ok(
            &router,
            "RunTask",
            json!({
                "cluster": cluster,
                "taskDefinition": revision,
                "launchType": "EC2",
                "count": 2,
                "startedBy": case,
                "placementStrategy": strategy,
            }),
            case,
        )
        .await;
        let placed = hosts_of(&list(&body, "tasks", case));
        assert_eq!(
            placed.len(),
            2,
            "case {case:?}: expected both tasks of the run to be placed, got {placed:?}"
        );
        let taken: BTreeSet<&String> = placed.iter().collect();
        assert_eq!(
            taken.len(),
            hosts,
            "case {case:?}: expected the run's two tasks to take {hosts} host(s) out of \
             [{}, {}], got {placed:?}",
            first.arn,
            second.arn
        );
    }
}

/// Rule 2, over a SERVICE: the scheduler of a service that binpacks fills one host with both
/// its tasks, and one that spreads uses both — even when the other service's tasks already
/// sit on one of them, because a spread balances the service's OWN tasks.
#[tokio::test]
async fn a_services_placement_strategy_packs_or_spreads_its_tasks() {
    let router = service();
    let cluster = "servicestrategies";
    crate::ecs_wire::create_cluster(&router, cluster, "service strategies").await;
    let first = host(
        &router,
        cluster,
        "i-0eeeeeeeeeeeeeee1",
        json!([]),
        "service strategies",
    )
    .await;
    let second = host(
        &router,
        cluster,
        "i-0fffffffffffffff2",
        json!([]),
        "service strategies",
    )
    .await;
    let revision = definition(&router, "servicestrategyfamily", "service strategies").await;

    // The rows run in ORDER into one cluster: the binpack service packs its two tasks onto
    // one host, and the spread service that follows it still uses both — the second row is
    // the one that would be placed on the emptier host alone if a spread balanced every task
    // of the cluster instead of the service's own.
    let rows: [(&str, &str, Value, usize); 2] = [
        (
            "service binpack on memory",
            "packed",
            json!([{ "type": "binpack", "field": "memory" }]),
            1,
        ),
        (
            "service spread over the host",
            "separated",
            json!([{ "type": "spread", "field": "instanceId" }]),
            2,
        ),
    ];

    for (case, name, strategy, hosts) in rows {
        ok(
            &router,
            "CreateService",
            json!({
                "cluster": cluster,
                "serviceName": name,
                "taskDefinition": revision,
                "desiredCount": 2,
                "launchType": "EC2",
                "placementStrategy": strategy,
            }),
            case,
        )
        .await;
        // The scheduler's placements are the SERVICE's own work, so the suite waits for the
        // two tasks it owes rather than for a span.
        let listed = poll_until(
            case,
            "the service's two tasks to be placed",
            || {
                ok(
                    &router,
                    "ListTasks",
                    json!({ "cluster": cluster, "serviceName": name }),
                    case,
                )
            },
            |body| body["taskArns"].as_array().is_some_and(|arns| arns.len() == 2),
        )
        .await;
        let arns: Vec<Value> = list(&listed, "taskArns", case);
        let described = ok(
            &router,
            "DescribeTasks",
            json!({ "cluster": cluster, "tasks": arns }),
            case,
        )
        .await;
        let placed = hosts_of(&list(&described, "tasks", case));
        let taken: BTreeSet<&String> = placed.iter().collect();
        assert_eq!(
            taken.len(),
            hosts,
            "case {case:?}: expected the service's two tasks to take {hosts} host(s) out of \
             [{}, {}], got {placed:?}",
            first.arn,
            second.arn
        );
    }
}

/// Rule 4: the two members that say WHERE a placement may go are bounded at the maximums their
/// own docs publish — more constraints or more strategy rules than that is refused, and a list
/// AT the maximum is accepted.
#[tokio::test]
async fn a_placement_states_at_most_the_published_number_of_constraints_and_strategy_rules() {
    let router = service();
    let cluster = "policybounds";
    crate::ecs_wire::create_cluster(&router, cluster, "bounds").await;
    host(&router, cluster, "i-0999999999999999a", json!([]), "bounds").await;
    let revision = definition(&router, "policyboundsfamily", "bounds").await;

    // The documented maximums, and the sentence this API bounds a caller-sized list with.
    let max_constraints = 10;
    let max_strategies = 5;
    let constraint = json!({ "type": "memberOf", "expression": "attribute:slot == alpha" });
    let strategy = json!({ "type": "spread", "field": "instanceId" });
    let constraints = |count: usize| Value::Array(vec![constraint.clone(); count]);
    let strategies = |count: usize| Value::Array(vec![strategy.clone(); count]);

    // The rows differ along the member that is past its maximum and the operation that
    // carries it: a run, a create and an update all state the same two members.
    let rows: [(&str, Value, Value, &str); 2] = [
        (
            "one constraint too many",
            constraints(max_constraints + 1),
            strategies(1),
            "placement constraints can have at most 10 items.",
        ),
        (
            "one strategy rule too many",
            constraints(1),
            strategies(max_strategies + 1),
            "placement strategy rules can have at most 5 items.",
        ),
    ];

    for (case, stated_constraints, stated_strategies, expected) in rows {
        for (operation, request) in [
            (
                "RunTask",
                json!({
                    "cluster": cluster,
                    "taskDefinition": revision,
                    "launchType": "EC2",
                    "count": 1,
                    "placementConstraints": stated_constraints.clone(),
                    "placementStrategy": stated_strategies.clone(),
                }),
            ),
            (
                "CreateService",
                json!({
                    "cluster": cluster,
                    "serviceName": format!("bounded{case}").replace(' ', ""),
                    "taskDefinition": revision,
                    "desiredCount": 0,
                    "launchType": "EC2",
                    "placementConstraints": stated_constraints.clone(),
                    "placementStrategy": stated_strategies.clone(),
                }),
            ),
            (
                "UpdateService",
                json!({
                    "cluster": cluster,
                    "service": "bounded",
                    "placementConstraints": stated_constraints.clone(),
                    "placementStrategy": stated_strategies.clone(),
                }),
            ),
        ] {
            let (code, message) =
                crate::ecs_wire::refusal(&router, operation, request, case).await;
            assert_eq!(
                (code.as_str(), message.as_str()),
                ("InvalidParameterException", expected),
                "case {case:?}: expected {operation} to refuse the list past its maximum"
            );
        }
    }

    // And a placement stating exactly the maximum of each is accepted: the bound refuses the
    // count past it, not the lists themselves. The constraint selects no host here, so the run
    // places nothing and says so rather than being refused.
    let (status, body) = crate::ecs_wire::answered(
        &router,
        "RunTask",
        json!({
            "cluster": cluster,
            "taskDefinition": revision,
            "launchType": "EC2",
            "count": 1,
            "placementConstraints": constraints(max_constraints),
            "placementStrategy": strategies(max_strategies),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"at the maximums\": expected the run to be accepted, got {status} with {body}"
    );
    assert_eq!(
        body["tasks"],
        json!([]),
        "case \"at the maximums\": expected the constraint to place no task, got {body}"
    );

    // The maximum is over the constraints a placement is held to ALTOGETHER, so a revision
    // that carries some of them leaves room for fewer at runtime: six on the revision and
    // four in the request is accepted, and six and five is refused.
    let carried = ok(
        &router,
        "RegisterTaskDefinition",
        json!({
            "family": "policyboundscarried",
            "networkMode": "bridge",
            "requiresCompatibilities": ["EC2"],
            "placementConstraints": constraints(6),
            "containerDefinitions": [{
                "name": "app",
                "image": IMAGE,
                "essential": true,
                "cpu": TASK_CPU,
                "memory": TASK_MEMORY,
                "command": ["sh", "-c", "sleep infinity"],
            }],
        }),
        "carried",
    )
    .await;
    let carried = string(&carried["taskDefinition"], "taskDefinitionArn", "carried");
    let run_with = |stated: usize| {
        json!({
            "cluster": cluster,
            "taskDefinition": carried.clone(),
            "launchType": "EC2",
            "count": 1,
            "placementConstraints": constraints(stated),
        })
    };
    let (status, body) = crate::ecs_wire::answered(&router, "RunTask", run_with(4)).await;
    assert_eq!(
        status, 200,
        "case \"six carried and four stated\": expected the run to be accepted, got {status} \
         with {body}"
    );
    let (code, message) =
        crate::ecs_wire::refusal(&router, "RunTask", run_with(5), "six carried and five stated")
            .await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        (
            "InvalidParameterException",
            "placement constraints can have at most 10 items."
        ),
        "case \"six carried and five stated\": expected the combined list past the maximum to \
         be refused"
    );
}

/// Rule 3: what a service reports for the strategy it was given.
#[tokio::test]
async fn a_service_reports_the_resource_its_binpack_strategy_packs_on() {
    let router = service();
    let cluster = "strategyreports";
    crate::ecs_wire::create_cluster(&router, cluster, "reports").await;
    host(&router, cluster, "i-0123456789abcdef0", json!([]), "reports").await;
    let revision = definition(&router, "reportedstrategy", "reports").await;

    // The rows differ along the strategy type and the case the field was spelled in: the
    // binpack entries name a resource, and every other field is the caller's own text.
    let rows: [(&str, Value, Value); 6] = [
        (
            "binpack on memory in lower case",
            json!([{ "type": "binpack", "field": "memory" }]),
            json!([{ "type": "binpack", "field": "MEMORY" }]),
        ),
        (
            "binpack on memory in upper case",
            json!([{ "type": "binpack", "field": "MEMORY" }]),
            json!([{ "type": "binpack", "field": "MEMORY" }]),
        ),
        (
            "binpack on cpu",
            json!([{ "type": "binpack", "field": "cpu" }]),
            json!([{ "type": "binpack", "field": "CPU" }]),
        ),
        (
            "spread over the host",
            json!([{ "type": "spread", "field": "instanceId" }]),
            json!([{ "type": "spread", "field": "instanceId" }]),
        ),
        (
            "spread over an attribute",
            json!([{ "type": "spread", "field": "attribute:ecs.availability-zone" }]),
            json!([{ "type": "spread", "field": "attribute:ecs.availability-zone" }]),
        ),
        (
            "two entries walked in order",
            json!([
                { "type": "binpack", "field": "Memory" },
                { "type": "spread", "field": "host" },
            ]),
            json!([
                { "type": "binpack", "field": "MEMORY" },
                { "type": "spread", "field": "host" },
            ]),
        ),
    ];

    for (index, (case, given, expected)) in rows.into_iter().enumerate() {
        let name = format!("reported{index}");
        let created = ok(
            &router,
            "CreateService",
            json!({
                "cluster": cluster,
                "serviceName": name,
                "taskDefinition": revision,
                "desiredCount": 0,
                "launchType": "EC2",
                "placementStrategy": given.clone(),
            }),
            case,
        )
        .await;
        assert_eq!(
            created["service"]["placementStrategy"], expected,
            "case {case:?}: expected the create to report {expected} for {given}, got {}",
            created["service"]["placementStrategy"]
        );
        let described = ok(
            &router,
            "DescribeServices",
            json!({ "cluster": cluster, "services": [name.clone()] }),
            case,
        )
        .await;
        let service = list(&described, "services", case)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("case {case:?}: expected the service back, got {described}"));
        assert_eq!(
            service["placementStrategy"], expected,
            "case {case:?}: expected the read-back service to report {expected}, got {}",
            service["placementStrategy"]
        );
    }

    // And an UPDATE reports it the same way: the member is stored in one spelling, whichever
    // call wrote it.
    let updated = ok(
        &router,
        "UpdateService",
        json!({
            "cluster": cluster,
            "service": "reported0",
            "placementStrategy": [{ "type": "binpack", "field": "cpu" }],
        }),
        "update",
    )
    .await;
    assert_eq!(
        updated["service"]["placementStrategy"],
        json!([{ "type": "binpack", "field": "CPU" }]),
        "case \"update\": expected the update to report the resource it packs on, got {}",
        updated["service"]["placementStrategy"]
    );
}
