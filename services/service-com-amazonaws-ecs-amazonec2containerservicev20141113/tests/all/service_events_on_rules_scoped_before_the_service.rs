// SPDX-License-Identifier: CC0-1.0

//! A service's own events reach rules written BEFORE that service exists, scoped by the ARN
//! the service will carry — and the rollout state those events mirror settles and stays
//! readable.
//!
//! The RULE under test: **every move of a service's DEPLOYMENT state machine
//! (`Deployment$rolloutState`: "When a service deployment is started, it begins in an
//! `IN_PROGRESS` state. When the service reaches a steady state, the deployment transitions
//! to a `COMPLETED` state. If the service fails to reach a steady state and circuit breaker
//! is turned on, the deployment transitions to a `FAILED` state") and every action its
//! SCHEDULER takes is published onto the account's default EventBridge bus under `source`
//! `aws.ecs`, as `detail-type` `ECS Deployment State Change` and `ECS Service Action`
//! respectively, with the envelope's `resources` naming exactly the service the move belongs
//! to; the ARN there is the one `CreateService` mints for a service of that name in that
//! cluster, so a rule scoped `resources: [<that ARN>]` and pointed at a queue BEFORE the
//! service is created receives those events from the first move onwards. Each state the API
//! reports for a rollout is reached off the CLOCK — one span of this store per step, none of
//! them a wait sized to how long AWS takes — and a rollout a monitor ENDED goes on being
//! reported with its terminal state and the reason it carries while the rollback that failure
//! started puts the previous revision back, so a client reading the service back at the
//! cadence AWS's own `services-stable` waiter uses finds that verdict rather than having to
//! catch the instant it was the service's current rollout.**
//!
//! Sources: the Amazon ECS Developer Guide's service deployment state change events and
//! service action events for the `eventName`/`eventType` pairs;
//! `smithy_query(query="shape", shape="com.amazonaws.ecs#DeploymentRolloutState")` ->
//! COMPLETED, FAILED, IN_PROGRESS; `smithy_query(query="operation",
//! operation="CreateService")` -> `deploymentConfiguration`, `networkConfiguration`,
//! `launchType` and the returned `Service$serviceArn`; `DeploymentCircuitBreaker$rollback`
//! ("if rollback is on, when a service deployment fails, the service is rolled back to the
//! last deployment that completed successfully"); `PutTargets` ("for Lambda functions, Amazon
//! SNS topics and Amazon SQS queues, EventBridge relies on resource-based policies") for the
//! grant a queue target needs.
//!
//! What this suite adds to [`crate::service_action_events`] and
//! [`crate::deployment_circuit_breaker`], which drive the same two families against rules
//! written once the service is there: the rules are written FIRST, against the ARN a client
//! predicts from the cluster and the service name, their queues admit the delivery only under
//! the condition that names the rule, the services are placed in a public subnet built through
//! Amazon VPC's own API, and the rollout the breaker failed is read back AFTER the rollback
//! has taken the service over — which is what a client whose reads are spaced out observes.
//!
//! Every wait here is on a CONDITION, looked for again until it holds; nothing asserts on how
//! long anything took.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{ec2, ec2_element, list, ok, string, ACCOUNT, SIGNED_REGION};
use crate::task_lifecycle::container;
use crate::task_state_change_events::{drain, given_queue, given_rule};

/// What the envelopes say about themselves, spelled out here rather than imported from the
/// crate under test, so a wrong constant in the implementation cannot make this suite pass.
const EVENT_SOURCE: &str = "aws.ecs";
const DEPLOYMENT_STATE_CHANGE: &str = "ECS Deployment State Change";
const SERVICE_ACTION: &str = "ECS Service Action";
const IN_PROGRESS_EVENT: &str = "SERVICE_DEPLOYMENT_IN_PROGRESS";
const COMPLETED_EVENT: &str = "SERVICE_DEPLOYMENT_COMPLETED";
const FAILED_EVENT: &str = "SERVICE_DEPLOYMENT_FAILED";
const STEADY_STATE: &str = "SERVICE_STEADY_STATE";
const TASK_CONFIGURATION_FAILURE: &str = "SERVICE_TASK_CONFIGURATION_FAILURE";
const INFO: &str = "INFO";
const ERROR: &str = "ERROR";

/// `Deployment$rolloutState` values a rollout reports.
const ROLLOUT_IN_PROGRESS: &str = "IN_PROGRESS";
const ROLLOUT_COMPLETED: &str = "COMPLETED";
const ROLLOUT_FAILED: &str = "FAILED";

/// The error class a container runtime reports an image it could not fetch under.
const CANNOT_PULL: &str = "CannotPullContainerError";

/// The service principal EventBridge delivers to a queue target as.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";

/// A reference the public gallery this emulator serves publishes a release of, and one into
/// the same repository naming a tag it publishes none under — spelled bare, the way a client
/// names a Docker Official Image.
const RELEASED_IMAGE: &str = "busybox:latest";
const UNRELEASED_IMAGE: &str = "busybox:no-such-release";

/// How often a poll looks again, and how long it keeps looking: generous, since every wait is
/// on a CONDITION and stops the instant it holds.
const LOOK_INTERVAL: Duration = Duration::from_millis(50);
const LOOK_BUDGET: Duration = Duration::from_secs(90);

/// Amazon ECS, Amazon EC2, EventBridge and Amazon SQS over ONE shared engine: the service
/// publishes through the in-process callback, EventBridge routes, Amazon SQS holds what
/// arrived, and the placement is decided against Amazon VPC's own records.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        engine,
    ));
    router
}

/// A PUBLIC subnet and a security group for it, built through Amazon VPC's own API: the
/// subnet's route table carries the default route to the internet gateway attached to its
/// VPC, which is the path a task given a public address fetches a public image over.
async fn public_placement(
    router: &MultiServiceRouter,
    case: &str,
    block: &str,
    group_name: &str,
) -> (String, String) {
    let vpc = ec2_element(
        &ec2(
            router,
            "CreateVpc",
            &[("CidrBlock", &format!("{block}/16"))],
            case,
        )
        .await,
        "vpcId",
        case,
    );
    let subnet = ec2_element(
        &ec2(
            router,
            "CreateSubnet",
            &[
                ("VpcId", &vpc),
                ("CidrBlock", &format!("{block}/20")),
                ("AvailabilityZone", &format!("{SIGNED_REGION}a")),
            ],
            case,
        )
        .await,
        "subnetId",
        case,
    );
    let gateway = ec2_element(
        &ec2(router, "CreateInternetGateway", &[], case).await,
        "internetGatewayId",
        case,
    );
    ec2(
        router,
        "AttachInternetGateway",
        &[("InternetGatewayId", &gateway), ("VpcId", &vpc)],
        case,
    )
    .await;
    let table = ec2_element(
        &ec2(router, "CreateRouteTable", &[("VpcId", &vpc)], case).await,
        "routeTableId",
        case,
    );
    ec2(
        router,
        "AssociateRouteTable",
        &[("RouteTableId", &table), ("SubnetId", &subnet)],
        case,
    )
    .await;
    ec2(
        router,
        "CreateRoute",
        &[
            ("RouteTableId", &table),
            ("DestinationCidrBlock", "0.0.0.0/0"),
            ("GatewayId", &gateway),
        ],
        case,
    )
    .await;
    let group = ec2_element(
        &ec2(
            router,
            "CreateSecurityGroup",
            &[
                ("VpcId", &vpc),
                ("GroupName", group_name),
                ("GroupDescription", "the+tasks+of+this+suite"),
            ],
            case,
        )
        .await,
        "groupId",
        case,
    );
    (subnet, group)
}

/// The ARN EventBridge names the rule `name` by, which a queue's policy conditions its grant
/// on.
fn rule_arn(name: &str) -> String {
    format!("arn:aws:events:{SIGNED_REGION}:{ACCOUNT}:rule/{name}")
}

/// The ARN a client PREDICTS for the service `service` of the cluster `cluster`:
/// `service/<cluster>/<name>`, the form `Service$serviceArn` carries.
fn predicted_service_arn(cluster: &str, service: &str) -> String {
    format!("arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:service/{cluster}/{service}")
}

/// Grant `events.amazonaws.com` the `sqs:SendMessage` the rule `rule` needs on the queue at
/// `url`, CONDITIONED on that rule: the grant a client writes names the rule it is for, so
/// nothing else may use the queue.
async fn grant_rule_delivery(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    queue_arn: &str,
    rule: &str,
) {
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": EVENTS_PRINCIPAL },
            "Action": "sqs:SendMessage",
            "Resource": queue_arn,
            "Condition": { "ArnEquals": { "aws:SourceArn": rule_arn(rule) } },
        }],
    })
    .to_string();
    let (status, body) = crate::task_state_change_events::sqs(
        router,
        "SetQueueAttributes",
        json!({ "QueueUrl": url, "Attributes": { "Policy": policy } }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: SetQueueAttributes answered {status} {body}"
    );
}

/// Register one FARGATE `awsvpc` revision of `family` running `image`, and answer its ARN.
async fn register(router: &MultiServiceRouter, family: &str, image: &str, case: &str) -> String {
    let body = ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": family,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            // A documented Fargate task size: 256 CPU units, 512 MiB.
            "cpu": "256",
            "memory": "512",
            "containerDefinitions": [container("app", image)],
        }),
        case,
    )
    .await;
    string(&body["taskDefinition"], "taskDefinitionArn", case)
}

/// One FARGATE service of desired count 1 in `cluster` on `task_definition`, placed in
/// `subnet` with `group`; answers the `serviceArn` it reports.
#[allow(clippy::too_many_arguments)]
async fn create_service(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    service: &str,
    task_definition: &str,
    subnet: &str,
    group: &str,
    circuit_breaker: bool,
) -> String {
    let body = ok(
        router,
        "CreateService",
        json!({
            "cluster": cluster,
            "serviceName": service,
            "taskDefinition": task_definition,
            "desiredCount": 1,
            "launchType": "FARGATE",
            "deploymentConfiguration": {
                "deploymentCircuitBreaker": {
                    "enable": circuit_breaker,
                    "rollback": circuit_breaker,
                },
                "minimumHealthyPercent": 100,
                "maximumPercent": 200,
            },
            "networkConfiguration": {
                "awsvpcConfiguration": {
                    "subnets": [subnet],
                    "securityGroups": [group],
                    "assignPublicIp": "ENABLED",
                }
            },
        }),
        case,
    )
    .await;
    string(&body["service"], "serviceArn", case)
}

/// The service `DescribeServices` reports for `name` in `cluster`.
async fn describe(router: &MultiServiceRouter, case: &str, cluster: &str, name: &str) -> Value {
    let body = ok(
        router,
        "DescribeServices",
        json!({ "cluster": cluster, "services": [name] }),
        case,
    )
    .await;
    list(&body, "services", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the service {name} back, got {body}"))
}

/// The service's PRIMARY deployment, as a service view reports it.
fn primary(case: &str, service: &Value) -> Value {
    deployments(service)
        .into_iter()
        .find(|deployment| deployment["status"] == json!("PRIMARY"))
        .unwrap_or_else(|| panic!("case {case:?}: expected a PRIMARY deployment, got {service}"))
}

/// Every deployment the service reports, the current one and the ones it is replacing.
fn deployments(service: &Value) -> Vec<Value> {
    service["deployments"].as_array().cloned().unwrap_or_default()
}

/// The deployment `id`, whether it is the current one or one being replaced, and `None` for
/// one the service no longer reports.
fn deployment_of(service: &Value, id: &str) -> Option<Value> {
    deployments(service)
        .into_iter()
        .find(|deployment| deployment["id"] == json!(id))
}

/// Poll the service in `cluster` until `settled` holds of it, and answer what it settled as.
async fn poll_service(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    name: &str,
    what: &str,
    settled: impl Fn(&Value) -> bool,
) -> Value {
    let deadline = Instant::now() + LOOK_BUDGET;
    loop {
        let service = describe(router, case, cluster, name).await;
        if settled(&service) {
            return service;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {what}, got {service}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// Poll the queue at `url` — and ONLY the queue — until `held` holds of everything it has
/// delivered, and answer all of it.
async fn collect_until(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    what: &str,
    held: impl Fn(&[Value]) -> bool,
) -> Vec<Value> {
    let deadline = Instant::now() + LOOK_BUDGET;
    let mut collected: Vec<Value> = Vec::new();
    loop {
        collected.extend(drain(router, case, url).await);
        if held(&collected) {
            return collected;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {what}, got {collected:?}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// Whether `envelopes` holds the transition `event_name` of the rollout `deployment_id`.
fn holds_deployment(envelopes: &[Value], deployment_id: &str, event_name: &str) -> bool {
    envelopes.iter().any(|envelope| {
        envelope["detail"]["deploymentId"] == json!(deployment_id)
            && envelope["detail"]["eventName"] == json!(event_name)
    })
}

/// Whether `envelopes` holds the action `event_name`.
fn holds_action(envelopes: &[Value], event_name: &str) -> bool {
    envelopes
        .iter()
        .any(|envelope| envelope["detail"]["eventName"] == json!(event_name))
}

/// The one envelope of `envelopes` naming `event_name`.
fn named<'held>(case: &str, envelopes: &'held [Value], event_name: &str) -> &'held Value {
    envelopes
        .iter()
        .find(|envelope| envelope["detail"]["eventName"] == json!(event_name))
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected an envelope naming {event_name}, got {envelopes:?}")
        })
}

/// Assert the envelope's own identity: the source and detail type it was published under, and
/// the one resource it is about.
fn assert_envelope(case: &str, envelope: &Value, detail_type: &str, service_arn: &str) {
    assert_eq!(
        envelope["source"],
        json!(EVENT_SOURCE),
        "case {case:?}: expected source {EVENT_SOURCE}, got {envelope}"
    );
    assert_eq!(
        envelope["detail-type"],
        json!(detail_type),
        "case {case:?}: expected detail-type {detail_type}, got {envelope}"
    );
    assert_eq!(
        envelope["resources"],
        json!([service_arn]),
        "case {case:?}: expected resources to name only {service_arn}, got {envelope}"
    );
}

/// RULE (the deployment half): a rule written before the service exists, scoped to the ARN
/// that service will carry, receives every move of that service's rollouts — the start and
/// the completion of the healthy one, and the failure of the one the circuit breaker kills,
/// each naming the rollout `DescribeServices` reports it for; the failed rollout is still
/// reported, with its terminal state and reason, once the rollback has taken the service over.
#[tokio::test]
async fn a_services_deployment_moves_reach_a_rule_scoped_to_it_before_it_exists() {
    let case = "a deployment-scoped rule written before the service";
    let cluster = "deploybefore";
    let service = "deploybeforeservice";
    let rule = "ecs-deployment-before-service";
    let router = emulator();

    let (url, queue_arn) = given_queue(&router, case, "ecs-deployment-before-service").await;
    let predicted = predicted_service_arn(cluster, service);
    given_rule(
        &router,
        case,
        rule,
        json!({
            "source": [EVENT_SOURCE],
            "detail-type": [DEPLOYMENT_STATE_CHANGE],
            "resources": [&predicted],
        }),
        &queue_arn,
    )
    .await;
    grant_rule_delivery(&router, case, &url, &queue_arn, rule).await;

    ok(
        &router,
        "CreateCluster",
        json!({ "clusterName": cluster }),
        case,
    )
    .await;
    let (subnet, group) = public_placement(&router, case, "10.70.0.0", "ecs-deploy-before").await;
    let family = "deploybeforefamily";
    let released = register(&router, family, RELEASED_IMAGE, case).await;
    let unreleased = register(&router, family, UNRELEASED_IMAGE, case).await;

    let service_arn = create_service(
        &router, case, cluster, service, &released, &subnet, &group, true,
    )
    .await;
    assert_eq!(
        service_arn, predicted,
        "case {case:?}: expected the minted ARN to be the one a client predicts"
    );

    // The healthy rollout: it settles, and both of its moves are delivered.
    let settled = poll_service(
        &router,
        case,
        cluster,
        service,
        "the rollout of the released revision to complete",
        |held| primary("completing", held)["rolloutState"] == json!(ROLLOUT_COMPLETED),
    )
    .await;
    let first_rollout = string(&primary(case, &settled), "id", case);
    let delivered = collect_until(
        &router,
        case,
        &url,
        &format!("{IN_PROGRESS_EVENT} and {COMPLETED_EVENT} for {first_rollout}"),
        |held| {
            holds_deployment(held, &first_rollout, IN_PROGRESS_EVENT)
                && holds_deployment(held, &first_rollout, COMPLETED_EVENT)
        },
    )
    .await;
    for event_name in [IN_PROGRESS_EVENT, COMPLETED_EVENT] {
        let envelope = named(case, &delivered, event_name);
        assert_envelope(case, envelope, DEPLOYMENT_STATE_CHANGE, &service_arn);
        assert_eq!(
            envelope["detail"]["eventType"],
            json!(INFO),
            "case {case:?}: expected eventType {INFO} on {event_name}, got {envelope}"
        );
    }

    // The rollout onto the revision whose tag names no release: the breaker fails it, that
    // failure is delivered naming the NEW rollout, and the rollback puts the service back.
    ok(
        &router,
        "UpdateService",
        json!({ "cluster": cluster, "service": service, "taskDefinition": &unreleased }),
        case,
    )
    .await;
    let failing = poll_service(
        &router,
        case,
        cluster,
        service,
        "the circuit breaker to fail the rollout onto the unreleased tag",
        |held| {
            let deployment = primary("failing", held);
            deployment["taskDefinition"] == json!(&unreleased)
                && deployment["rolloutState"] == json!(ROLLOUT_FAILED)
        },
    )
    .await;
    let failed_rollout = string(&primary(case, &failing), "id", case);
    assert_ne!(
        failed_rollout, first_rollout,
        "case {case:?}: expected the released revision's rollout to be a new one, got {failing}"
    );
    let reason = string(&primary(case, &failing), "rolloutStateReason", case);
    assert!(
        reason.to_lowercase().contains("circuit breaker"),
        "case {case:?}: expected the rolloutStateReason to name the circuit breaker, got \
         {reason:?}"
    );

    let failures = collect_until(
        &router,
        case,
        &url,
        &format!("{FAILED_EVENT} for {failed_rollout}"),
        |held| holds_deployment(held, &failed_rollout, FAILED_EVENT),
    )
    .await;
    let envelope = named(case, &failures, FAILED_EVENT);
    assert_envelope(case, envelope, DEPLOYMENT_STATE_CHANGE, &service_arn);
    assert_eq!(
        envelope["detail"]["eventType"],
        json!(ERROR),
        "case {case:?}: expected eventType {ERROR} on {FAILED_EVENT}, got {envelope}"
    );
    assert_eq!(
        envelope["detail"]["deploymentId"],
        json!(&failed_rollout),
        "case {case:?}: expected the failure to name the rollout that failed, got {envelope}"
    );
    assert_eq!(
        envelope["detail"]["reason"],
        json!(&reason),
        "case {case:?}: expected the event's reason to be the one the API reports, got {envelope}"
    );

    // The rollback: "if rollback is on, when a service deployment fails, the service is
    // rolled back to the last deployment that completed successfully".
    let rolled_back = poll_service(
        &router,
        case,
        cluster,
        service,
        "the rollback to put the released revision back at a completed rollout",
        |held| {
            let deployment = primary("rolled back", held);
            deployment["taskDefinition"] == json!(&released)
                && deployment["rolloutState"] == json!(ROLLOUT_COMPLETED)
        },
    )
    .await;
    assert_eq!(
        string(&rolled_back, "taskDefinition", case),
        released,
        "case {case:?}: expected the service to run the revision it was rolled back to, got \
         {rolled_back}"
    );
    // And the verdict that caused the rollback is still readable THERE — which is what a
    // client whose reads are spaced out finds when it looks after the rollback.
    let still_reported = deployment_of(&rolled_back, &failed_rollout).unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected the rollout the breaker failed to still be reported, got \
             {rolled_back}"
        )
    });
    assert_eq!(
        still_reported["rolloutState"],
        json!(ROLLOUT_FAILED),
        "case {case:?}: expected the failed rollout to keep its terminal state, got \
         {still_reported}"
    );
    assert_eq!(
        still_reported["rolloutStateReason"],
        json!(&reason),
        "case {case:?}: expected it to keep the reason it failed for, got {still_reported}"
    );
}

/// RULE (the service-action half): three rules written before either service exists — one
/// scoped to the failing service, one to its healthy sibling, and one to that sibling while
/// filtering on the failure's own `eventName` — receive exactly the actions of the service
/// their `resources` names, and nothing after CreateService calls Amazon ECS at all.
#[tokio::test]
async fn service_actions_reach_only_the_rule_scoped_to_the_service_that_acted() {
    let case = "three action rules written before the services";
    let cluster = "actionbefore";
    let failing_service = "unpullablebefore";
    let healthy_service = "healthybefore";
    let router = emulator();

    let failing_arn = predicted_service_arn(cluster, failing_service);
    let healthy_arn = predicted_service_arn(cluster, healthy_service);
    let rules = [
        ("ecs-action-failing", failing_arn.clone(), None),
        ("ecs-action-healthy", healthy_arn.clone(), None),
        (
            "ecs-action-healthy-filtered",
            healthy_arn.clone(),
            Some(vec![TASK_CONFIGURATION_FAILURE, STEADY_STATE]),
        ),
    ];
    let mut queues: Vec<String> = Vec::new();
    for (rule, scoped_to, event_names) in &rules {
        let (url, queue_arn) = given_queue(&router, case, rule).await;
        let mut pattern = json!({
            "source": [EVENT_SOURCE],
            "detail-type": [SERVICE_ACTION],
            "resources": [scoped_to],
        });
        if let Some(event_names) = event_names {
            pattern["detail"] = json!({ "eventName": event_names });
        }
        given_rule(&router, case, rule, pattern, &queue_arn).await;
        grant_rule_delivery(&router, case, &url, &queue_arn, rule).await;
        queues.push(url);
    }

    ok(
        &router,
        "CreateCluster",
        json!({ "clusterName": cluster }),
        case,
    )
    .await;
    let (subnet, group) = public_placement(&router, case, "10.71.0.0", "ecs-action-before").await;
    let family = "actionbeforefamily";
    let released = register(&router, family, RELEASED_IMAGE, case).await;
    let unreleased = register(&router, family, UNRELEASED_IMAGE, case).await;

    // The failing service FIRST, so the sibling's steady state cannot be what the failure was
    // mistaken for.
    let created_failing = create_service(
        &router,
        case,
        cluster,
        failing_service,
        &unreleased,
        &subnet,
        &group,
        false,
    )
    .await;
    let created_healthy = create_service(
        &router,
        case,
        cluster,
        healthy_service,
        &released,
        &subnet,
        &group,
        false,
    )
    .await;
    assert_eq!(
        (created_failing.as_str(), created_healthy.as_str()),
        (failing_arn.as_str(), healthy_arn.as_str()),
        "case {case:?}: expected both minted ARNs to be the ones a client predicts"
    );

    let cluster_arn = format!("arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:cluster/{cluster}");

    // The failing service's own rule: the scheduler's failure, with the reason the records
    // hold for the launch it lost.
    let failures = collect_until(
        &router,
        case,
        &queues[0],
        &format!("{TASK_CONFIGURATION_FAILURE} on the failing service's queue"),
        |held| holds_action(held, TASK_CONFIGURATION_FAILURE),
    )
    .await;
    let envelope = named(case, &failures, TASK_CONFIGURATION_FAILURE);
    assert_envelope(case, envelope, SERVICE_ACTION, &failing_arn);
    assert_eq!(
        envelope["detail"]["eventType"],
        json!(ERROR),
        "case {case:?}: expected eventType {ERROR}, got {envelope}"
    );
    assert_eq!(
        envelope["detail"]["clusterArn"],
        json!(&cluster_arn),
        "case {case:?}: expected the cluster the scheduler acted in, got {envelope}"
    );
    let reason = envelope["detail"]["reason"].as_str().unwrap_or_default();
    assert!(
        reason.starts_with(CANNOT_PULL),
        "case {case:?}: expected detail.reason to begin {CANNOT_PULL:?}, got {reason:?}"
    );
    assert!(
        reason.contains(UNRELEASED_IMAGE),
        "case {case:?}: expected detail.reason to name {UNRELEASED_IMAGE:?}, got {reason:?}"
    );

    // Both rules scoped to the HEALTHY service: its steady state, and never the sibling's
    // failure — not even on the rule whose filter asks for that failure by name.
    for url in &queues[1..] {
        let delivered = collect_until(
            &router,
            case,
            url,
            &format!("{STEADY_STATE} on a queue scoped to the healthy service"),
            |held| holds_action(held, STEADY_STATE),
        )
        .await;
        let envelope = named(case, &delivered, STEADY_STATE);
        assert_envelope(case, envelope, SERVICE_ACTION, &healthy_arn);
        assert_eq!(
            envelope["detail"]["eventType"],
            json!(INFO),
            "case {case:?}: expected eventType {INFO}, got {envelope}"
        );
        assert!(
            !holds_action(&delivered, TASK_CONFIGURATION_FAILURE),
            "case {case:?}: expected no sibling failure on a queue scoped to the healthy \
             service, got {delivered:?}"
        );
    }

    // And the service whose launches can never be made reaches no steady state: its rollout
    // is the one still in progress.
    let stuck = describe(&router, case, cluster, failing_service).await;
    assert_eq!(
        primary(case, &stuck)["rolloutState"],
        json!(ROLLOUT_IN_PROGRESS),
        "case {case:?}: expected the rollout of a service whose launches cannot be made to \
         stay {ROLLOUT_IN_PROGRESS}, got {stuck}"
    );
}
