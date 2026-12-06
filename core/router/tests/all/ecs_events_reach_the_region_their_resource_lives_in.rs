// SPDX-License-Identifier: CC0-1.0

//! The events Amazon ECS publishes about a service reach the rules of the REGION that service
//! lives in — however many Regions of this account hold services, and whichever of them was
//! called first.
//!
//! The RULE under test: **an event Amazon ECS publishes about one of its resources is
//! published onto the default event bus of the Region that RESOURCE lives in — the Region its
//! own ARN names — so the rules a client holds in that Region receive it and the rules it
//! holds in any other Region do not.** An event bus, and every rule on it, is a regional
//! resource (EventBridge's bus store is keyed by Region), so the Region a publication is made
//! in decides which rules can ever match it: a publication made in another Region is lost to
//! every client of the resource's own Region.
//!
//! Sources: `smithy_query(query="operation", operation="CreateService")` -> `serviceName`
//! @required, `taskDefinition`, `networkConfiguration`, `deploymentConfiguration` and the
//! returned `Service$serviceArn` (the ARN whose Region segment this suite reads);
//! `smithy_query(query="shape", shape="com.amazonaws.ecs#DeploymentRolloutState")` ->
//! COMPLETED | FAILED | IN_PROGRESS for the rollout the deployment events announce; the Amazon
//! ECS Developer Guide's service action and service deployment state change events for the
//! `detail-type`s and the `eventName`/`eventType` pairs; `PutRule`/`PutTargets` ("for Lambda
//! functions, Amazon SNS topics and Amazon SQS queues, EventBridge relies on resource-based
//! policies") for the rule and the grant its queue target needs. Nothing about the eventing is
//! modelled, so the envelope itself is documented and recorded behaviour.
//!
//! The rows span what the rule generalises over — WHICH Region the resource lives in, and in
//! which order that Region was first called: three Regions, each with its own network,
//! cluster, task-definition family, service and rule-plus-queue, brought up one after another.
//! Each one's events have to arrive on its OWN Region's queue, which is what a single
//! publishing pass pinned to the Region that happened to be called first cannot do: the
//! publication outlives the request that started it, so every Region after the first is the
//! interesting row.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// The account every emulator ARN carries.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// What the envelope says about itself, spelled out here rather than imported from the service
/// crate, so a wrong constant in the implementation cannot make this suite pass.
const EVENT_SOURCE: &str = "aws.ecs";
const SERVICE_ACTION: &str = "ECS Service Action";
const DEPLOYMENT_STATE_CHANGE: &str = "ECS Deployment State Change";
const STEADY_STATE: &str = "SERVICE_STEADY_STATE";
const DEPLOYMENT_IN_PROGRESS: &str = "SERVICE_DEPLOYMENT_IN_PROGRESS";
const DEPLOYMENT_COMPLETED: &str = "SERVICE_DEPLOYMENT_COMPLETED";
const INFO: &str = "INFO";

/// The service principal EventBridge delivers to a queue target as, which the queue's own
/// policy has to allow the send for.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";

/// Amazon EC2's form-wire API version and Amazon ECS's `awsJson1_1` target prefix.
const EC2_API_VERSION: &str = "2016-11-15";
const ECS_TARGET_PREFIX: &str = "AmazonEC2ContainerServiceV20141113";

/// A reference the public gallery this emulator serves publishes a release of, which every
/// service of this suite runs.
const PULLABLE_IMAGE: &str = "public.ecr.aws/docker/library/busybox:latest";

/// How long the suite keeps looking for one Region's deliveries, and how often it looks
/// meanwhile.
///
/// Generous on purpose: every wait is on a CONDITION, looked for again until it holds, so a
/// fast host never waits the whole span and a loaded one is given room — the chain settles in
/// a few seconds.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(45);
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// How many further looks the OTHER Regions' queues are judged silent over, once the Region
/// under test has received its events: a queue withholds an envelope for as long as the bus
/// keeps delivering, so the silence is read over several passes rather than at one instant.
const SETTLE_LOOKS: usize = 5;

/// One row: a Region of this account, with the resources it holds of its own.
struct Home {
    case: &'static str,
    /// The Region every call of this row is made against, and the Region its ARNs carry.
    region: &'static str,
    /// The zone this row's subnet sits in.
    zone: &'static str,
    /// The VPC and subnet this row's tasks are placed in.
    vpc_cidr: &'static str,
    subnet_cidr: &'static str,
    /// The cluster, family and service this row holds, and the rule and queue watching it.
    cluster: &'static str,
    family: &'static str,
    service: &'static str,
    rule: &'static str,
    queue: &'static str,
}

/// The Regions this suite brings up, in the order it brings them up. Three rather than two, so
/// the rule is judged on more than "the first Region and one other": every Region after the
/// first is a row the single publishing pass of the first could not serve.
const HOMES: [Home; 3] = [
    Home {
        case: "the Region called first",
        region: "us-west-2",
        zone: "us-west-2a",
        vpc_cidr: "10.81.0.0/16",
        subnet_cidr: "10.81.1.0/24",
        cluster: "westcluster",
        family: "westfamily",
        service: "westservice",
        rule: "west-service-events",
        queue: "west-service-events",
    },
    Home {
        case: "a second Region, brought up while the first is already publishing",
        region: "us-east-2",
        zone: "us-east-2b",
        vpc_cidr: "10.82.0.0/16",
        subnet_cidr: "10.82.1.0/24",
        cluster: "eastcluster",
        family: "eastfamily",
        service: "eastservice",
        rule: "east-service-events",
        queue: "east-service-events",
    },
    Home {
        case: "a third Region, in another partition's continent",
        region: "eu-west-1",
        zone: "eu-west-1c",
        vpc_cidr: "10.83.0.0/16",
        subnet_cidr: "10.83.1.0/24",
        cluster: "irelandcluster",
        family: "irelandfamily",
        service: "irelandservice",
        rule: "ireland-service-events",
        queue: "ireland-service-events",
    },
];

/// The four services this chain travels, over ONE shared engine, mounted the way the
/// production router mounts them: Amazon ECS publishes, EventBridge routes, Amazon SQS holds
/// what was delivered, and Amazon EC2 holds the networks the tasks are placed in.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        engine,
    ));
    router
}

/// One request the way a client makes it: `POST /` on the service's endpoint in `region`, with
/// a credential scope naming that Region and the signing name the router picks the service
/// from.
async fn call(
    router: &MultiServiceRouter,
    region: &str,
    signing_name: &str,
    content_type: &str,
    target: Option<&str>,
    body: Vec<u8>,
) -> (u16, String) {
    let host = format!("{signing_name}.{region}.amazonaws.com");
    let mut builder = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", &host)
        .header("content-type", content_type)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDECSTEST/20260101/{region}/{signing_name}\
                 /aws4_request, SignedHeaders=host, Signature=00"
            ),
        );
    if let Some(target) = target {
        builder = builder.header("x-amz-target", target);
    }
    let request = builder
        .body(bytes::Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (
        status,
        String::from_utf8_lossy(response.into_body().as_ref()).to_string(),
    )
}

/// One `X-Amz-Target` RPC call that must answer 200, with its body parsed.
async fn rpc(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    signing_name: &str,
    content_type: &str,
    target: &str,
    body: &Value,
) -> Value {
    let (status, text) = call(
        router,
        region,
        signing_name,
        content_type,
        Some(target),
        body.to_string().into_bytes(),
    )
    .await;
    let parsed: Value = if text.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&text).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {target} in {region}, got {status} with {parsed}"
    );
    parsed
}

/// One Amazon ECS call in `region`.
async fn ecs(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    operation: &str,
    body: &Value,
) -> Value {
    rpc(
        router,
        case,
        region,
        "ecs",
        "application/x-amz-json-1.1",
        &format!("{ECS_TARGET_PREFIX}.{operation}"),
        body,
    )
    .await
}

/// One EventBridge call in `region`.
async fn events(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    operation: &str,
    body: &Value,
) -> Value {
    rpc(
        router,
        case,
        region,
        "events",
        "application/x-amz-json-1.1",
        &format!("AWSEvents.{operation}"),
        body,
    )
    .await
}

/// One Amazon SQS call in `region`.
async fn sqs(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    operation: &str,
    body: &Value,
) -> Value {
    rpc(
        router,
        case,
        region,
        "sqs",
        "application/x-amz-json-1.0",
        &format!("AmazonSQS.{operation}"),
        body,
    )
    .await
}

/// One Amazon EC2 call in `region`, over its `ec2Query` form wire, answered with its XML body.
async fn ec2(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version={EC2_API_VERSION}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let (status, text) = call(
        router,
        region,
        "ec2",
        "application/x-www-form-urlencoded",
        None,
        body.into_bytes(),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from EC2 {action} in {region}, got {status} with {text}"
    );
    text
}

/// Where this row's tasks are placed: a VPC in its own Region with a PUBLIC subnet — an
/// internet gateway attached to the VPC and the subnet's route table carrying the default route
/// to it — which is the path a task given a public address fetches a public registry's image
/// over. Answers the subnet id.
async fn public_subnet(router: &MultiServiceRouter, home: &Home) -> String {
    let vpc = element(
        &ec2(
            router,
            home.case,
            home.region,
            "CreateVpc",
            &[("CidrBlock", home.vpc_cidr)],
        )
        .await,
        "vpcId",
    );
    let subnet = element(
        &ec2(
            router,
            home.case,
            home.region,
            "CreateSubnet",
            &[
                ("VpcId", &vpc),
                ("CidrBlock", home.subnet_cidr),
                ("AvailabilityZone", home.zone),
            ],
        )
        .await,
        "subnetId",
    );
    let gateway = element(
        &ec2(
            router,
            home.case,
            home.region,
            "CreateInternetGateway",
            &[],
        )
        .await,
        "internetGatewayId",
    );
    ec2(
        router,
        home.case,
        home.region,
        "AttachInternetGateway",
        &[("InternetGatewayId", &gateway), ("VpcId", &vpc)],
    )
    .await;
    let table = element(
        &ec2(
            router,
            home.case,
            home.region,
            "DescribeRouteTables",
            &[("Filter.1.Name", "vpc-id"), ("Filter.1.Value.1", &vpc)],
        )
        .await,
        "routeTableId",
    );
    ec2(
        router,
        home.case,
        home.region,
        "CreateRoute",
        &[
            ("RouteTableId", &table),
            ("DestinationCidrBlock", "0.0.0.0/0"),
            ("GatewayId", &gateway),
        ],
    )
    .await;
    subnet
}

/// The ARN Amazon ECS mints for this row's service, which its rule's `resources` clause scopes
/// to.
fn service_arn(home: &Home) -> String {
    format!(
        "arn:aws:ecs:{}:{ACCOUNT}:service/{}/{}",
        home.region, home.cluster, home.service
    )
}

/// The ARN EventBridge mints for this row's rule on its Region's default bus, which the queue's
/// scoped grant names.
fn rule_arn(home: &Home) -> String {
    format!("arn:aws:events:{}:{ACCOUNT}:rule/{}", home.region, home.rule)
}

/// This row's queue, behind this row's rule in this row's Region: the queue's own policy grants
/// the EventBridge principal the send on it for that rule alone, the rule matches the SERVICE
/// events of this row's service, and the rule is pointed at the queue. Answers the queue's url.
async fn given_rule_and_queue(router: &MultiServiceRouter, home: &Home) -> String {
    let created = sqs(
        router,
        home.case,
        home.region,
        "CreateQueue",
        &json!({"QueueName": home.queue}),
    )
    .await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {:?}: expected a QueueUrl in {created}", home.case))
        .to_string();
    let attributes = sqs(
        router,
        home.case,
        home.region,
        "GetQueueAttributes",
        &json!({"QueueUrl": &url, "AttributeNames": ["QueueArn"]}),
    )
    .await;
    let queue_arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {:?}: expected a QueueArn in {attributes}", home.case))
        .to_string();
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowEventBridgeDelivery",
            "Effect": "Allow",
            "Principal": {"Service": EVENTS_PRINCIPAL},
            "Action": "sqs:SendMessage",
            "Resource": &queue_arn,
            "Condition": {"ArnEquals": {"aws:SourceArn": rule_arn(home)}},
        }],
    })
    .to_string();
    sqs(
        router,
        home.case,
        home.region,
        "SetQueueAttributes",
        &json!({"QueueUrl": &url, "Attributes": {"Policy": policy}}),
    )
    .await;
    let pattern = json!({
        "source": [EVENT_SOURCE],
        "detail-type": [SERVICE_ACTION, DEPLOYMENT_STATE_CHANGE],
        "resources": [service_arn(home)],
    });
    let put = events(
        router,
        home.case,
        home.region,
        "PutRule",
        &json!({
            "Name": home.rule,
            "EventPattern": pattern.to_string(),
            "State": "ENABLED",
        }),
    )
    .await;
    assert_eq!(
        put["RuleArn"],
        json!(rule_arn(home)),
        "case {:?}: expected the rule ARN the queue's grant names, got {put}",
        home.case
    );
    let targeted = events(
        router,
        home.case,
        home.region,
        "PutTargets",
        &json!({"Rule": home.rule, "Targets": [{"Id": "q", "Arn": &queue_arn}]}),
    )
    .await;
    assert_eq!(
        targeted["FailedEntryCount"],
        json!(0),
        "case {:?}: the queue target must be accepted, got {targeted}",
        home.case
    );
    url
}

/// Receive everything waiting on this row's queue and delete it; answers the parsed envelopes.
async fn drain(router: &MultiServiceRouter, home: &Home, url: &str) -> Vec<Value> {
    let received = sqs(
        router,
        home.case,
        home.region,
        "ReceiveMessage",
        &json!({"QueueUrl": url, "MaxNumberOfMessages": 10}),
    )
    .await;
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut envelopes = Vec::new();
    for message in &messages {
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            sqs(
                router,
                home.case,
                home.region,
                "DeleteMessage",
                &json!({"QueueUrl": url, "ReceiptHandle": handle}),
            )
            .await;
        }
        envelopes.push(
            serde_json::from_str::<Value>(message["Body"].as_str().unwrap_or_default())
                .unwrap_or(Value::Null),
        );
    }
    envelopes
}

/// The envelopes of `held` whose `detail.eventName` is `event_name`.
fn named<'held>(held: &'held [Value], event_name: &str) -> Vec<&'held Value> {
    held.iter()
        .filter(|event| event.pointer("/detail/eventName") == Some(&json!(event_name)))
        .collect()
}

/// Bring this row's cluster, revision and service up: the cluster and a `FARGATE`-compatible
/// revision running the image the gallery publishes, then one service of desired count 1 placed
/// in `subnet` with the public address that image is fetched over.
async fn given_service(router: &MultiServiceRouter, home: &Home, subnet: &str) {
    ecs(
        router,
        home.case,
        home.region,
        "CreateCluster",
        &json!({"clusterName": home.cluster}),
    )
    .await;
    ecs(
        router,
        home.case,
        home.region,
        "RegisterTaskDefinition",
        &json!({
            "family": home.family,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            // A documented Fargate task size: 256 CPU units, 512 MiB.
            "cpu": "256",
            "memory": "512",
            "containerDefinitions": [{
                "name": "web",
                "image": PULLABLE_IMAGE,
                "essential": true,
            }],
        }),
    )
    .await;
    let created = ecs(
        router,
        home.case,
        home.region,
        "CreateService",
        &json!({
            "cluster": home.cluster,
            "serviceName": home.service,
            "taskDefinition": home.family,
            "launchType": "FARGATE",
            "desiredCount": 1,
            "networkConfiguration": {
                "awsvpcConfiguration": {
                    "subnets": [subnet],
                    "assignPublicIp": "ENABLED",
                },
            },
            "deploymentConfiguration": {
                "deploymentCircuitBreaker": {"enable": true, "rollback": true},
                "minimumHealthyPercent": 100,
                "maximumPercent": 200,
            },
        }),
    )
    .await;
    assert_eq!(
        created["service"]["serviceArn"],
        json!(service_arn(home)),
        "case {:?}: expected the service ARN its own Region's rule is scoped to, got {created}",
        home.case
    );
}

/// Look at EVERY Region's queue once, adding what each one held to that Region's own tally.
///
/// Every Region is looked at on every pass, whichever Region's service is under test: that is what
/// makes the silence of the other Regions' queues assertable — a queue is read exactly as often as
/// the one that is expected to deliver.
async fn look_at_every_queue(
    router: &MultiServiceRouter,
    urls: &[String],
    held: &mut [Vec<Value>],
) {
    for ((row, url), tally) in HOMES.iter().zip(urls).zip(held.iter_mut()) {
        tally.extend(drain(router, row, url).await);
    }
}

/// RULE: every SERVICE event Amazon ECS publishes about a service reaches the queue of the rule
/// its own Region holds — the rollout's start and completion as `ECS Deployment State Change`,
/// and the steady state the scheduler reaches as `ECS Service Action` — and reaches no other
/// Region's rule, for every Region of the account and whichever one was called first.
#[tokio::test]
async fn ecs_service_events_reach_the_rules_of_their_own_region() {
    let router = emulator();

    // Every Region's rule and queue is in place BEFORE any service exists, so no event can be
    // published before there is a rule in its Region to route it.
    let mut urls: Vec<String> = Vec::new();
    for home in &HOMES {
        urls.push(given_rule_and_queue(&router, home).await);
    }

    // What each Region's queue has received so far, kept across the rows: a queue is drained
    // by looking at it, so what the rows below judge is the whole of what was delivered to it.
    let mut held: Vec<Vec<Value>> = HOMES.iter().map(|_| Vec::new()).collect();

    for (index, home) in HOMES.iter().enumerate() {
        let subnet = public_subnet(&router, home).await;
        given_service(&router, home, &subnet).await;

        // ONLY the queues are polled: a client watching a service through EventBridge makes no
        // further Amazon ECS call, so every event has to arrive with nobody asking Amazon ECS.
        // The loop waits for the CONDITION — this Region's queue holding the rollout's two
        // states and the steady state — so a slow host only looks more often.
        let started = Instant::now();
        loop {
            look_at_every_queue(&router, &urls, &mut held).await;
            let arrived = [DEPLOYMENT_IN_PROGRESS, DEPLOYMENT_COMPLETED, STEADY_STATE]
                .iter()
                .all(|event_name| !named(&held[index], event_name).is_empty());
            if arrived || started.elapsed() >= DELIVERY_DEADLINE {
                break;
            }
            tokio::time::sleep(LOOK_INTERVAL).await;
        }

        // The three events this Region's rule admits, each naming this Region, this service and
        // nothing else.
        for event_name in [DEPLOYMENT_IN_PROGRESS, DEPLOYMENT_COMPLETED, STEADY_STATE] {
            let delivered = named(&held[index], event_name);
            assert!(
                !delivered.is_empty(),
                "case {:?}: expected {event_name} of {} on the queue of the rule in {}, got {:?}",
                home.case,
                service_arn(home),
                home.region,
                held[index]
            );
            for envelope in delivered {
                for (pointer, expected) in [
                    ("/source", json!(EVENT_SOURCE)),
                    ("/region", json!(home.region)),
                    ("/account", json!(ACCOUNT)),
                    ("/resources", json!([service_arn(home)])),
                    ("/detail/eventType", json!(INFO)),
                ] {
                    assert_eq!(
                        envelope.pointer(pointer),
                        Some(&expected),
                        "case {:?}: expected {pointer} to be {expected}, got {envelope}",
                        home.case
                    );
                }
            }
        }

        // And the negative half: no OTHER Region's queue holds an event about this service.
        // Read over several further looks, so the silence is judged while the bus is still
        // delivering rather than at one instant.
        for _ in 0..SETTLE_LOOKS {
            look_at_every_queue(&router, &urls, &mut held).await;
            tokio::time::sleep(LOOK_INTERVAL).await;
        }
        for (position, row) in HOMES.iter().enumerate() {
            if position == index {
                continue;
            }
            let foreign: Vec<&Value> = held[position]
                .iter()
                .filter(|envelope| {
                    envelope.pointer("/resources") == Some(&json!([service_arn(home)]))
                })
                .collect();
            assert!(
                foreign.is_empty(),
                "case {:?}: the rule in {} must hold no event of {}, got {foreign:?}",
                home.case,
                row.region,
                service_arn(home)
            );
        }
    }
}
