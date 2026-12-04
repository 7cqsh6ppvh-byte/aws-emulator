// SPDX-License-Identifier: CC0-1.0

//! What a service reports when the create that ESTABLISHED it was preceded by a create
//! Amazon ECS refused, and what a reused name reports after its predecessor is gone.
//!
//! The rule under test, one level above the recorded case:
//!
//! > A `CreateService` Amazon ECS refuses leaves no service behind, so the record a cluster
//! > holds under a service name is the one the SUCCESSFUL create wrote: every answer that
//! > carries it reports the `schedulingStrategy` that create asked for, the
//! > `deploymentConfiguration` members it supplied with the defaults of THAT strategy
//! > filling the ones it left out, and the service-revision and deployment identity minted
//! > for it — never a value carried over from an earlier request under the same name.
//!
//! The strategy-dependent defaults are the modelled ones: `DeploymentConfiguration$maximumPercent`
//! — "The default maximumPercent value for a service using the REPLICA service scheduler is
//! 200%" — and `DeploymentConfiguration$minimumHealthyPercent` — "The default value for a
//! replica service for minimumHealthyPercent is 100%. The default minimumHealthyPercent value
//! for a service using the DAEMON service schedule is 0% for the CLI, the Amazon Web Services
//! SDKs, and the APIs" (`smithy_query(query="shape", shape="DeploymentConfiguration")`); the
//! strategies are the two members of the `SchedulingStrategy` enum
//! (`smithy_query(query="shape", shape="SchedulingStrategy")`).
//!
//! The rows differ along what the rule generalises over: WHICH refusal class precedes the
//! surviving create (the daemon scheduler on Fargate, a placement member on Fargate, a platform
//! version beside the cluster's own capacity, and no refused create at all), the strategy the
//! surviving create asks for (stated, and left to the default), and whether it supplies the
//! deployment percentages itself or leaves them to be defaulted. The recorded fixture — a
//! daemon-on-Fargate create refused, then a replica create of the same name — is one row of it.
//!
//! Every case goes through the shared wire harness in [`crate::ecs_wire`], the same front door
//! a client uses, so a value not computed from the stored record cannot pass.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, count, create_cluster, list, ok, poll_until, refusal,
    register_capacity, register_definition, service, string, with_members,
};
use crate::task_lifecycle::container;

/// The cluster every service of this suite is created in.
const CLUSTER: &str = "survivingcreate";

/// A revision the `EC2` launch type places on the capacity registered to that cluster.
const EC2_FAMILY: &str = "survivingcreateec2";

/// A revision Amazon ECS places itself, at one of the published Fargate task sizes — what the
/// rows whose refused create names the Fargate launch type run.
const FARGATE_FAMILY: &str = "survivingcreatefargate";

/// The modelled error class every refusal below carries (`CreateService` errors include
/// `InvalidParameterException`, httpError 400).
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The create Amazon ECS refuses before the surviving one, where a row has one.
struct Refused {
    /// Whether it names the `FARGATE` launch type, and so the Fargate revision and the network
    /// configuration an `awsvpc` placement takes.
    fargate: bool,
    /// The members that earn the refusal.
    members: Value,
    /// The sentence the refusal must carry.
    message: &'static str,
}

/// One row: what is refused under a service name, and what the create that then succeeds under
/// that same name must report.
struct Row {
    case: &'static str,
    /// The name both creates of this row use.
    service_name: &'static str,
    /// The create that is refused first, or `None` for the row with no refused create before
    /// it — the control that shows the rule is about the SUCCESSFUL create and not about the
    /// refusal.
    refused: Option<Refused>,
    /// The members the surviving create adds beside the cluster, revision and launch type.
    members: Value,
    /// The `schedulingStrategy` every answer must report for it.
    scheduling_strategy: &'static str,
    /// The `deploymentConfiguration` percentages every answer must report: the row's own
    /// values where its create supplies them, else that strategy's documented defaults.
    maximum_percent: i64,
    /// See [`Row::maximum_percent`].
    minimum_healthy_percent: i64,
}

/// The identity the surviving create minted: the revision it rolls out and the deployment that
/// rolls it out, as the create's OWN answer reported them.
struct Identity {
    revision_arn: String,
    deployment_id: String,
}

/// A `placementStrategy` that orders the candidates by the host they are — a member whose
/// candidates Fargate does not hold.
fn spread_strategy() -> Value {
    json!([{ "type": "spread", "field": "instanceId" }])
}

/// Register the Fargate-compatible revision the Fargate rows name.
async fn register_fargate_definition(router: &MultiServiceRouter, case: &str) {
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": FARGATE_FAMILY,
            "requiresCompatibilities": ["FARGATE"],
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "containerDefinitions": [container("web", "public.ecr.aws/nginx/nginx:latest")],
        }),
        case,
    )
    .await;
}

/// The body of the create that is refused.
fn refused_request(row: &Row, refused: &Refused) -> Value {
    let mut request = json!({
        "cluster": CLUSTER,
        "serviceName": row.service_name,
        "taskDefinition": if refused.fargate { FARGATE_FAMILY } else { EC2_FAMILY },
        "launchType": if refused.fargate { "FARGATE" } else { "EC2" },
        "desiredCount": 1,
    });
    if refused.fargate {
        request["networkConfiguration"] = awsvpc_network_configuration();
    }
    with_members(&mut request, refused.members.clone());
    request
}

/// The body of the create that succeeds: every row's surviving service runs on the capacity
/// registered to the cluster, so the rows differ in the members under test rather than in
/// where their tasks go.
fn surviving_request(row: &Row) -> Value {
    let mut request = json!({
        "cluster": CLUSTER,
        "serviceName": row.service_name,
        "taskDefinition": EC2_FAMILY,
        "launchType": "EC2",
    });
    // "This is required if schedulingStrategy is REPLICA or isn't specified. If
    // schedulingStrategy is DAEMON then this isn't required" — a daemon's count is the capacity
    // its cluster holds.
    if row.scheduling_strategy == "REPLICA" {
        request["desiredCount"] = json!(1);
    }
    with_members(&mut request, row.members.clone());
    request
}

/// One service as `DescribeServices` reports it.
async fn describe(router: &MultiServiceRouter, service_name: &str, case: &str) -> Value {
    let body = ok(
        router,
        "DescribeServices",
        json!({ "cluster": CLUSTER, "services": [service_name] }),
        case,
    )
    .await;
    assert!(
        list(&body, "failures", case).is_empty(),
        "case {case:?}: a stored service is described, not failed, got {body}"
    );
    list(&body, "services", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the service back, got {body}"))
}

/// Hold one reported service record to the row's strategy and percentages.
fn assert_configuration(reported: &Value, row: &Row, where_from: &str) {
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
        "case {case:?} ({where_from}): expected maximumPercent {} and minimumHealthyPercent \
         {}, got {reported}",
        row.maximum_percent,
        row.minimum_healthy_percent
    );
}

/// The identity one reported service record carries: the one revision it reports as current
/// and the one deployment rolling it out.
fn identity_of(reported: &Value, case: &str) -> Identity {
    let revisions = list(reported, "currentServiceRevisions", case);
    assert_eq!(
        revisions.len(),
        1,
        "case {case:?}: expected exactly one current service revision, got {reported}"
    );
    let deployments = list(reported, "deployments", case);
    assert_eq!(
        deployments.len(),
        1,
        "case {case:?}: expected exactly one deployment, got {reported}"
    );
    Identity {
        revision_arn: string(&revisions[0], "arn", case),
        deployment_id: string(&deployments[0], "id", case),
    }
}

#[tokio::test]
async fn a_service_reports_the_create_that_established_it() {
    let router = service();
    let setup = "setup";
    create_cluster(&router, CLUSTER, setup).await;
    // "The EC2 launch type runs your tasks on Amazon EC2 instances registered to your cluster",
    // so every surviving service has a host to place its task on.
    register_capacity(&router, CLUSTER, setup).await;
    register_definition(&router, EC2_FAMILY, setup).await;
    register_fargate_definition(&router, setup).await;

    let rows = [
        Row {
            case: "a replica create after the daemon scheduler was refused on Fargate",
            service_name: "replicaafterdaemon",
            refused: Some(Refused {
                fargate: true,
                members: json!({ "schedulingStrategy": "DAEMON" }),
                message: "The daemon scheduling strategy does not support the FARGATE launch \
                          type. Change the launch type and try again",
            }),
            // The create that succeeds names no strategy at all: "The scheduling strategy to
            // use for the service" defaults to REPLICA.
            members: json!({}),
            scheduling_strategy: "REPLICA",
            maximum_percent: 200,
            minimum_healthy_percent: 100,
        },
        Row {
            case: "a replica create stating its own rollout arithmetic after the same refusal",
            service_name: "statedafterdaemon",
            refused: Some(Refused {
                fargate: true,
                members: json!({ "schedulingStrategy": "DAEMON" }),
                message: "The daemon scheduling strategy does not support the FARGATE launch \
                          type. Change the launch type and try again",
            }),
            // A default fills a member the request LEAVES OUT, so the percentages a create
            // supplies are the ones it is left with.
            members: json!({
                "schedulingStrategy": "REPLICA",
                "deploymentConfiguration": {
                    "maximumPercent": 150,
                    "minimumHealthyPercent": 50,
                },
            }),
            scheduling_strategy: "REPLICA",
            maximum_percent: 150,
            minimum_healthy_percent: 50,
        },
        Row {
            case: "a daemon create after a placement strategy was refused on Fargate",
            service_name: "daemonafterplacement",
            refused: Some(Refused {
                fargate: true,
                members: json!({ "placementStrategy": spread_strategy() }),
                message: "Placement strategies are not supported with FARGATE launch type.",
            }),
            members: json!({ "schedulingStrategy": "DAEMON" }),
            scheduling_strategy: "DAEMON",
            maximum_percent: 100,
            minimum_healthy_percent: 0,
        },
        Row {
            case: "a replica create after a platform version was refused on the cluster's own \
                   capacity",
            service_name: "replicaafterplatform",
            refused: Some(Refused {
                fargate: false,
                members: json!({ "platformVersion": "1.4.0" }),
                message: "The platform version must be null when specifying an EC2 launch type.",
            }),
            members: json!({ "schedulingStrategy": "REPLICA" }),
            scheduling_strategy: "REPLICA",
            maximum_percent: 200,
            minimum_healthy_percent: 100,
        },
        Row {
            case: "a replica create with no refused create before it",
            service_name: "replicaalone",
            refused: None,
            members: json!({}),
            scheduling_strategy: "REPLICA",
            maximum_percent: 200,
            minimum_healthy_percent: 100,
        },
    ];

    // Every row's surviving service is created up front, so the rollouts the clock owes run
    // together rather than one row's wait after another's.
    let mut minted: Vec<Identity> = Vec::new();
    for row in &rows {
        let case = row.case;
        if let Some(refused) = row.refused.as_ref() {
            let (code, message) =
                refusal(&router, "CreateService", refused_request(row, refused), case).await;
            assert_eq!(
                (code.as_str(), message.as_str()),
                (INVALID_PARAMETER, refused.message),
                "case {case:?}: unexpected refusal of {}",
                refused_request(row, refused)
            );
            // A refused create stores nothing, so the cluster holds no service under the name
            // it asked for.
            let described = ok(
                &router,
                "DescribeServices",
                json!({ "cluster": CLUSTER, "services": [row.service_name] }),
                case,
            )
            .await;
            assert!(
                list(&described, "services", case).is_empty(),
                "case {case:?}: expected the refused name to hold nothing, got {described}"
            );
        }

        let created = ok(&router, "CreateService", surviving_request(row), case).await;
        let created = &created["service"];
        assert_configuration(created, row, "the create");
        minted.push(identity_of(created, case));
    }

    for (row, minted) in rows.iter().zip(minted.iter()) {
        let case = row.case;
        // The rollout the create started settles on the CLOCK, so the suite waits for the
        // condition rather than for a span, and the events it writes are what name a
        // deployment id in prose.
        let settled = poll_until(
            case,
            "the service's rollout to reach its steady state",
            || describe(&router, row.service_name, case),
            |view| {
                list(view, "deployments", case)
                    .first()
                    .is_some_and(|deployment| deployment["rolloutState"] == json!("COMPLETED"))
            },
        )
        .await;

        // The read reports the record the create wrote, strategy, percentages and identity
        // alike: nothing of the refused request, and nothing re-derived by the read.
        assert_configuration(&settled, row, "the read");
        let read = identity_of(&settled, case);
        assert_eq!(
            (read.revision_arn.as_str(), read.deployment_id.as_str()),
            (
                minted.revision_arn.as_str(),
                minted.deployment_id.as_str()
            ),
            "case {case:?}: expected the revision and deployment the create minted, got {settled}"
        );

        // "(service <serviceName>) (deployment <deploymentId>) deployment completed." — the
        // scheduler's own entry for the rollout, naming the service of the request and the
        // deployment of the create that established it.
        let messages: Vec<String> = list(&settled, "events", case)
            .iter()
            .map(|event| string(event, "message", case))
            .collect();
        let expected = format!(
            "(service {}) (deployment {}) deployment completed.",
            row.service_name, minted.deployment_id
        );
        assert!(
            messages.contains(&expected),
            "case {case:?}: expected the event {expected:?}, got {messages:?}"
        );
        // And no entry of the stream names any OTHER deployment: a deployment of a create that
        // never happened cannot surface in the service's history.
        for message in &messages {
            assert!(
                !message.contains("(deployment ")
                    || message.contains(&format!("(deployment {})", minted.deployment_id)),
                "case {case:?}: expected every entry naming a deployment to name {:?}, got \
                 {message:?}",
                minted.deployment_id
            );
        }
    }
}

/// One row of the name-reuse table: the strategy a service is created with, and the strategy
/// the SAME name is created with once that service is gone.
struct ReuseRow {
    case: &'static str,
    service_name: &'static str,
    first_strategy: &'static str,
    second_strategy: &'static str,
    /// The percentages the second create's service must report — the defaults of its OWN
    /// strategy, not of the one the name used to hold.
    maximum_percent: i64,
    /// See [`ReuseRow::maximum_percent`].
    minimum_healthy_percent: i64,
}

/// The create of one reuse row, under the named strategy.
fn reuse_request(row: &ReuseRow, strategy: &str) -> Value {
    let mut request = json!({
        "cluster": CLUSTER,
        "serviceName": row.service_name,
        "taskDefinition": EC2_FAMILY,
        "launchType": "EC2",
        "schedulingStrategy": strategy,
    });
    if strategy == "REPLICA" {
        request["desiredCount"] = json!(0);
    }
    request
}

#[tokio::test]
async fn a_reused_service_name_reports_the_new_creates_own_strategy() {
    let router = service();
    let setup = "setup";
    create_cluster(&router, CLUSTER, setup).await;
    register_capacity(&router, CLUSTER, setup).await;
    register_definition(&router, EC2_FAMILY, setup).await;

    // Both directions, so neither strategy's defaults can be the ones that happen to be
    // written whatever the request asked for.
    let rows = [
        ReuseRow {
            case: "a daemon created under a name a replica held",
            service_name: "reusedbydaemon",
            first_strategy: "REPLICA",
            second_strategy: "DAEMON",
            maximum_percent: 100,
            minimum_healthy_percent: 0,
        },
        ReuseRow {
            case: "a replica created under a name a daemon held",
            service_name: "reusedbyreplica",
            first_strategy: "DAEMON",
            second_strategy: "REPLICA",
            maximum_percent: 200,
            minimum_healthy_percent: 100,
        },
    ];

    for row in &rows {
        let case = row.case;
        let first = ok(
            &router,
            "CreateService",
            reuse_request(row, row.first_strategy),
            case,
        )
        .await;
        assert_eq!(
            string(&first["service"], "schedulingStrategy", case),
            row.first_strategy,
            "case {case:?}: expected the strategy the first create asked for, got {first}"
        );
        let first_deployment = string(&list(&first["service"], "deployments", case)[0], "id", case);

        // "Services in the DRAINING or INACTIVE status can still be viewed with the
        // DescribeServices API operation", and the drain is the CLOCK's: the name is free once
        // the record it holds has finished draining.
        ok(
            &router,
            "DeleteService",
            json!({ "cluster": CLUSTER, "service": row.service_name, "force": true }),
            case,
        )
        .await;
        poll_until(
            case,
            "the deleted service to finish draining",
            || describe(&router, row.service_name, case),
            |view| view["status"] == json!("INACTIVE"),
        )
        .await;

        let second = ok(
            &router,
            "CreateService",
            reuse_request(row, row.second_strategy),
            case,
        )
        .await;
        let second = &second["service"];
        assert_eq!(
            string(second, "schedulingStrategy", case),
            row.second_strategy,
            "case {case:?}: expected the strategy the second create asked for, got {second}"
        );
        let configuration = &second["deploymentConfiguration"];
        assert_eq!(
            (
                count(configuration, "maximumPercent", case),
                count(configuration, "minimumHealthyPercent", case),
            ),
            (row.maximum_percent, row.minimum_healthy_percent),
            "case {case:?}: expected the {} defaults, got {second}",
            row.second_strategy
        );
        let second_deployment = string(&list(second, "deployments", case)[0], "id", case);
        assert_ne!(
            second_deployment, first_deployment,
            "case {case:?}: the new service rolls out under its own deployment, got {second}"
        );

        // Round trip: the read reports that same record rather than anything left of the
        // service the name used to hold.
        let read = describe(&router, row.service_name, case).await;
        assert_eq!(
            string(&read, "schedulingStrategy", case),
            row.second_strategy,
            "case {case:?}: expected the read to report the new strategy, got {read}"
        );
        let read_configuration = &read["deploymentConfiguration"];
        assert_eq!(
            (
                count(read_configuration, "maximumPercent", case),
                count(read_configuration, "minimumHealthyPercent", case),
            ),
            (row.maximum_percent, row.minimum_healthy_percent),
            "case {case:?}: expected the read to report the {} defaults, got {read}",
            row.second_strategy
        );
        assert_eq!(
            string(&list(&read, "deployments", case)[0], "id", case),
            second_deployment,
            "case {case:?}: expected the deployment the second create minted, got {read}"
        );
    }
}
