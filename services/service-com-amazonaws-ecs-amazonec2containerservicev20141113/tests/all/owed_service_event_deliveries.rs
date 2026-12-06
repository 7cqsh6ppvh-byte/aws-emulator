// SPDX-License-Identifier: CC0-1.0

//! What a task's, a rollout's and the scheduler's due moves owe the queue a consumer watches
//! is handed over by the service that serves that consumer — so the events arrive with no
//! Amazon ECS call after the create and no pump of this store's own.
//!
//! The RULE under test: **a task's move, a rollout's move and an action of the service
//! scheduler each fall due on the CLOCK, whether or not anybody asks, and so do the `ECS Task
//! State Change`, `ECS Deployment State Change` and `ECS Service Action` events that report
//! them. The client those events are FOR calls Amazon SQS and nothing else — that is what
//! watching a queue is — so what those moves owe cannot be left to a later Amazon ECS call:
//! every call that can leave this store owing a transition records this store's hand-over in
//! the engine's register of the deliveries one service owes another service's queue
//! ([`service_common::due_queue_deliveries`]), under the one owner this service is known by
//! across a hand-off, and the request that READS the queue asks the register for it — so every
//! event the clock had already made due at the instant of that read is on the queue that read
//! answers from. A hand-over materialises what was DUE and nothing else, so a service whose
//! launches can never be made reaches no steady state however often the consumer reads.**
//!
//! Sources: `service_common::due_queue_deliveries`'s own contract for the register, the Amazon
//! ECS Developer Guide's service action events for the `eventName`/`eventType` pairs, and
//! `smithy_query(query="shape", shape="com.amazonaws.ecs#DeploymentRolloutState")` ->
//! COMPLETED, FAILED, IN_PROGRESS for the states a rollout takes.
//!
//! The first case spans the calls that leave the record — a create, a read of the service, a
//! listing of the cluster's services — and that a second call leaves ONE record rather than a
//! copy per call. The second case is the delivery itself, with the pump that would otherwise
//! have made it taken away: the creates are driven on a runtime that is then DROPPED, so the
//! pump they started is gone before the services have converged, and from then on the only
//! requests made are Amazon SQS receives. An event that still arrives can only have been
//! handed over by the read that answered it.
//!
//! What the envelopes then carry is
//! [`crate::service_events_on_rules_scoped_before_the_service`]'s own suite; this one is about
//! the hand-over the consumer's own read performs.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_common::due_queue_deliveries::DueQueueDeliveries;
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{ec2, ec2_element, ok, string, SIGNED_REGION};
use crate::task_lifecycle::container;
use crate::task_state_change_events::{drain, given_queue, given_rule, grant_delivery};

/// The owner this service's hand-over is recorded under: the service principal it acts as,
/// spelled out here rather than imported from the implementation, so a wrong constant in the
/// service cannot make this suite pass.
const OWNER: &str = "ecs.amazonaws.com";

/// What the envelopes say about themselves, spelled out here for the same reason.
const EVENT_SOURCE: &str = "aws.ecs";
const SERVICE_ACTION: &str = "ECS Service Action";
const STEADY_STATE: &str = "SERVICE_STEADY_STATE";
const TASK_CONFIGURATION_FAILURE: &str = "SERVICE_TASK_CONFIGURATION_FAILURE";

/// A reference the public gallery this emulator serves publishes a release of, and one into the
/// same repository naming a tag it publishes none under.
const RELEASED_IMAGE: &str = "busybox:latest";
const UNRELEASED_IMAGE: &str = "busybox:no-such-release";

/// The cluster both cases run their services in.
const CLUSTER: &str = "owedhandover";

/// How long a case waits for the CONDITION it is about — the events delivered — before it gives
/// up, and how long one poll pauses before it looks again. Generous: a deadline for a machine
/// under load, not a span anything is expected to take.
const DEADLINE: Duration = Duration::from_secs(90);
const POLL_PAUSE: Duration = Duration::from_millis(50);

/// Amazon ECS, Amazon EC2, EventBridge and Amazon SQS over ONE shared engine, with the engine
/// handed back so a case can ask the register what is recorded in it.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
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
        Arc::clone(&engine),
    ));
    (router, engine)
}

/// A PUBLIC subnet and a security group for it, built through Amazon VPC's own API, so the path
/// a task given a public address fetches a public image over is decided against those records.
async fn public_placement(router: &MultiServiceRouter, case: &str) -> (String, String) {
    let vpc = ec2_element(
        &ec2(router, "CreateVpc", &[("CidrBlock", "10.73.0.0/16")], case).await,
        "vpcId",
        case,
    );
    let subnet = ec2_element(
        &ec2(
            router,
            "CreateSubnet",
            &[
                ("VpcId", &vpc),
                ("CidrBlock", "10.73.0.0/20"),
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
                ("GroupName", "ecs-owed-handover"),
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

/// One FARGATE service of desired count 1 on `task_definition`, placed in `subnet` with
/// `group`; answers the `serviceArn` it reports.
async fn create_service(
    router: &MultiServiceRouter,
    case: &str,
    service: &str,
    task_definition: &str,
    subnet: &str,
    group: &str,
) -> String {
    let body = ok(
        router,
        "CreateService",
        json!({
            "cluster": CLUSTER,
            "serviceName": service,
            "taskDefinition": task_definition,
            "desiredCount": 1,
            "launchType": "FARGATE",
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

/// Every envelope of `held` whose `detail.eventName` is `event_name` and whose `resources`
/// names `service_arn`.
fn actions_for<'held>(
    held: &'held [Value],
    service_arn: &str,
    event_name: &str,
) -> Vec<&'held Value> {
    held.iter()
        .filter(|envelope| {
            envelope["detail"]["eventName"] == json!(event_name)
                && envelope["resources"] == json!([service_arn])
        })
        .collect()
}

/// RULE: a call that can leave this store owing a transition records exactly ONE hand-over,
/// under the owner this service is known by — whichever call it is, and however many are
/// served.
#[tokio::test]
async fn a_call_that_can_move_a_task_records_one_hand_over() {
    let case = "the calls that record the hand-over";
    let (router, engine) = emulator();
    let register = DueQueueDeliveries::of(&*engine).expect("the shared engine vends the register");
    assert!(
        register.owners().is_empty(),
        "case {case:?}: expected no record before any call, got {:?}",
        register.owners()
    );

    ok(
        &router,
        "CreateCluster",
        json!({ "clusterName": CLUSTER }),
        case,
    )
    .await;
    assert_eq!(
        register.owners(),
        vec![OWNER],
        "case {case:?}: expected exactly one hand-over recorded, under {OWNER}, got {:?}",
        register.owners()
    );

    // Each row is another call a client makes that can leave this store owing a transition: it
    // records the hand-over, and the register still holds ONE record for this service.
    let rows: [(&str, &str, Value); 3] = [
        (
            "a call that reports the cluster",
            "DescribeClusters",
            json!({ "clusters": [CLUSTER] }),
        ),
        (
            "a call that lists the cluster's services",
            "ListServices",
            json!({ "cluster": CLUSTER }),
        ),
        (
            "the same cluster read a second time",
            "DescribeClusters",
            json!({ "clusters": [CLUSTER] }),
        ),
    ];
    for (row, operation, body) in rows {
        ok(&router, operation, body, row).await;
        assert_eq!(
            register.owners(),
            vec![OWNER],
            "case {row:?}: expected exactly one hand-over recorded, under {OWNER}, got {:?}",
            register.owners()
        );
    }
}

/// RULE: the request that READS the target queue hands over what this store's clock has already
/// made due, so a service's actions are announced with no Amazon ECS call after the create and
/// no pump of this store's own — and a service whose launches can never be made reaches no
/// steady state however often that queue is read.
#[test]
fn a_queue_read_hands_over_what_the_clock_made_due_with_no_pump() {
    let case = "an SQS read with the creating runtime gone";
    let (router, _engine) = emulator();

    let creating = tokio::runtime::Runtime::new().expect("a runtime to drive the creates on");
    let (url, healthy_arn, failing_arn) = creating.block_on(async {
        let (url, queue_arn) = given_queue(&router, case, "ecs-owed-service-actions").await;
        given_rule(
            &router,
            case,
            "ecs-owed-service-actions",
            json!({ "source": [EVENT_SOURCE], "detail-type": [SERVICE_ACTION] }),
            &queue_arn,
        )
        .await;
        grant_delivery(&router, case, &url, &queue_arn).await;
        ok(
            &router,
            "CreateCluster",
            json!({ "clusterName": CLUSTER }),
            case,
        )
        .await;
        let (subnet, group) = public_placement(&router, case).await;
        let released = register(&router, "owedfamily", RELEASED_IMAGE, case).await;
        let unreleased = register(&router, "owedfamily", UNRELEASED_IMAGE, case).await;
        // Both services are created LAST, so neither has converged while this runtime — and
        // the pump its calls started on it — is still alive.
        let healthy_arn =
            create_service(&router, case, "owedhealthy", &released, &subnet, &group).await;
        let failing_arn =
            create_service(&router, case, "owedfailing", &unreleased, &subnet, &group).await;
        (url, healthy_arn, failing_arn)
    });
    // And the pump goes with the runtime it was spawned on, before either service has settled.
    drop(creating);

    let reading = tokio::runtime::Runtime::new().expect("a runtime to read the queue on");
    reading.block_on(async {
        let started = Instant::now();
        let mut collected: Vec<Value> = Vec::new();
        loop {
            // Amazon SQS only: not one Amazon ECS request is made in here, and no pump is
            // running, so a read that answers an event is the call that handed it over.
            collected.extend(drain(&router, case, &url).await);
            if !actions_for(&collected, &healthy_arn, STEADY_STATE).is_empty()
                && !actions_for(&collected, &failing_arn, TASK_CONFIGURATION_FAILURE).is_empty()
            {
                break;
            }
            assert!(
                started.elapsed() < DEADLINE,
                "case {case:?}: expected {STEADY_STATE} for {healthy_arn} and \
                 {TASK_CONFIGURATION_FAILURE} for {failing_arn} delivered by the reads of the \
                 rule's target queue alone, got {collected:?}"
            );
            tokio::time::sleep(POLL_PAUSE).await;
        }

        // The negative half, read over the very window that delivered the two actions above: a
        // service whose launches can never be made reaches no steady state, so the reads that
        // handed its failure over hand no steady state of its own.
        assert!(
            actions_for(&collected, &failing_arn, STEADY_STATE).is_empty(),
            "case {case:?}: a service whose launches cannot be made reaches no steady state, \
             got {collected:?}"
        );
    });
}
