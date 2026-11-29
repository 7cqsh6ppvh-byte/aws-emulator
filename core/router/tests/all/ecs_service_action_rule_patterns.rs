// SPDX-License-Identifier: CC0-1.0

//! An `ECS Service Action` event reaches the queue of every rule whose `resources` clause
//! names the service the scheduler acted on, and the queue of no other rule — whatever else
//! that rule's pattern filters on, and however the service names the revision it runs.
//!
//! The RULE under test: **every action the Amazon ECS service scheduler takes is published
//! once onto the account's default EventBridge bus as `source` `aws.ecs` / `detail-type` `ECS
//! Service Action`, with the envelope's `resources` naming ONLY the service the action is
//! about, its `detail` carrying the action's `eventName`, the `eventType` that action is
//! reported with, the `clusterArn` the scheduler acted in and the instant it acted at, and —
//! for an action the scheduler took because it COULD NOT do what the service asks — the
//! `reason` the service's own records hold for that failure. EventBridge then routes each
//! envelope by its content, so a rule receives an action exactly when its whole pattern
//! matches that envelope: a `resources` clause naming one service admits that service's
//! actions and withholds a sibling's, and a `detail.eventName` clause beside it narrows
//! which of that service's actions arrive.**
//!
//! Sources: the Amazon ECS Developer Guide's service action events for the
//! `eventName`/`eventType` pairs and the `detail` members each envelope carries;
//! `smithy_query(query="operation", operation="CreateService")` -> `serviceName` @required,
//! `taskDefinition` ("The family and revision (family:revision) or full ARN of the task
//! definition to run in your service"), `networkConfiguration`, `deploymentConfiguration`,
//! errors ClientException / ClusterNotFoundException / InvalidParameterException /
//! ServerException, and the returned `Service$serviceArn`;
//! `smithy_query(query="shape", shape="com.amazonaws.ecs#TaskStopCode")` ->
//! EssentialContainerExited, InfrastructureHealth, ServiceSchedulerInitiated,
//! SpotInterruption, TaskFailedToStart, TerminationNotice, UserInitiated for the stop a
//! launch that was never made earns; `PutTargets` ("for Lambda functions, Amazon SNS topics
//! and Amazon SQS queues, EventBridge relies on resource-based policies") for the grant a
//! queue target needs. Nothing about the eventing is modelled, so the envelope is documented
//! and recorded behaviour.
//!
//! The rows span what the rule generalises over — HOW the rule is written over one published
//! action: a bare `resources` clause naming the acting service, one naming its sibling, one
//! naming BOTH, and each of those narrowed by a `detail.eventName` clause that lists the
//! action, lists it beside another, or lists only the OTHER service's action. Two rows expect
//! SILENCE, and what makes that silence assertable is the delivery of the rows that expect an
//! envelope: a rule that cannot match receives nothing from a bus that is demonstrably
//! publishing.
//!
//! What this suite adds to [`crate::ecs_service_events_reach_their_per_service_queues`] and
//! [`crate::ecs_service_events_on_a_started_emulator`], which pin the same family over a
//! signed router and over the started binary:
//!
//! * **The two services run two revisions of ONE task-definition family**, one named
//!   `family:revision` and one named by its full ARN — so a service's actions are published
//!   about the revision that service runs rather than about the family's latest.
//! * **The rule shapes are a table** rather than the three a client happens to write,
//!   including the `resources` clause that names two services and the `detail.eventName`
//!   clause that can never match the service it is scoped to.
//! * **The placement network is built the way a client builds a public subnet**: its own
//!   route table, associated with the subnet, carrying the default route to the attached
//!   internet gateway, plus the security group the tasks take — so the path the image fetch
//!   travels is decided against Amazon VPC's records of that network.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// The Region every call below is signed for, and the zone its subnet sits in.
const REGION: &str = "us-west-2";
const ZONE: &str = "us-west-2a";

/// The account every emulator ARN carries.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// What the envelope says about itself, spelled out here rather than imported from the
/// service crate, so a wrong constant in the implementation cannot make this suite pass.
const EVENT_SOURCE: &str = "aws.ecs";
const SERVICE_ACTION: &str = "ECS Service Action";
const TASK_CONFIGURATION_FAILURE: &str = "SERVICE_TASK_CONFIGURATION_FAILURE";
const STEADY_STATE: &str = "SERVICE_STEADY_STATE";
const INFO: &str = "INFO";
const ERROR: &str = "ERROR";

/// The error class a container runtime reports an image it could not fetch under, which is
/// the fixed text such a failure's `reason` begins with.
const CANNOT_PULL: &str = "CannotPullContainerError";

/// The service principal EventBridge delivers to a queue target as, which the queue's own
/// policy has to allow the send for.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";

/// Amazon EC2's form-wire API version and Amazon ECS's `awsJson1_1` target prefix.
const EC2_API_VERSION: &str = "2016-11-15";
const ECS_TARGET_PREFIX: &str = "AmazonEC2ContainerServiceV20141113";

/// The cluster both services run in, and the one task-definition family they run revisions
/// of.
const CLUSTER: &str = "actionrules";
const FAMILY: &str = "actionrulesfamily";

/// The two services: the one whose launches can never be made, and its healthy sibling.
const FAILING_SERVICE: &str = "unpullableservice";
const HEALTHY_SERVICE: &str = "healthyservice";

/// A reference the public gallery this emulator serves publishes a release of, and one into
/// the same repository naming a tag it publishes no release under.
const PULLABLE_IMAGE: &str = "public.ecr.aws/docker/library/busybox:latest";
const UNPULLABLE_IMAGE: &str = "public.ecr.aws/docker/library/busybox:no-such-release";

/// How long the suite keeps looking for a delivery, and how often it looks meanwhile.
///
/// Generous on purpose: every wait is on a CONDITION, looked for again until it holds, so a
/// fast host never waits the whole span and a loaded one is given room — and the whole chain
/// settles in a few seconds.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(50);
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// How many further looks the rows that admit NOTHING are judged over, once every row that
/// admits an action has received it: a rule withholds an action for as long as the bus keeps
/// delivering, so the silence is read over several passes rather than at one instant.
const SETTLE_LOOKS: usize = 5;

/// The four services this chain travels, over ONE shared engine, mounted the way the
/// production router mounts them: Amazon ECS publishes, EventBridge routes, Amazon SQS holds
/// what was delivered, and Amazon EC2 holds the network the tasks are placed in.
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

/// One request the way a client makes it: `POST /` on the service's regional endpoint, with a
/// credential scope naming the signing name the router picks the service from.
async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    content_type: &str,
    target: Option<&str>,
    body: Vec<u8>,
) -> (u16, String) {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let mut builder = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", &host)
        .header("content-type", content_type)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDECSTEST/20260101/{REGION}/{signing_name}\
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
    signing_name: &str,
    content_type: &str,
    target: &str,
    body: &Value,
) -> Value {
    let (status, text) = call(
        router,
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
        "case {case:?}: expected HTTP 200 from {target}, got {status} with {parsed}"
    );
    parsed
}

/// One Amazon ECS call.
async fn ecs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        router,
        case,
        "ecs",
        "application/x-amz-json-1.1",
        &format!("{ECS_TARGET_PREFIX}.{operation}"),
        body,
    )
    .await
}

/// One EventBridge call.
async fn events(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        router,
        case,
        "events",
        "application/x-amz-json-1.1",
        &format!("AWSEvents.{operation}"),
        body,
    )
    .await
}

/// One Amazon SQS call.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        router,
        case,
        "sqs",
        "application/x-amz-json-1.0",
        &format!("AmazonSQS.{operation}"),
        body,
    )
    .await
}

/// One Amazon EC2 call over its `ec2Query` form wire, answered with its XML body.
async fn ec2(
    router: &MultiServiceRouter,
    case: &str,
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
        "ec2",
        "application/x-www-form-urlencoded",
        None,
        body.into_bytes(),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from EC2 {action}, got {status} with {text}"
    );
    text
}

/// Where the tasks are placed: a VPC with a PUBLIC subnet built the way a client builds one —
/// an internet gateway attached to the VPC, the subnet's OWN route table carrying the default
/// route to that gateway and associated with the subnet — and the security group the tasks
/// take. Answers `(subnet id, security group id)`.
async fn public_network(router: &MultiServiceRouter, case: &str) -> (String, String) {
    let vpc = element(
        &ec2(router, case, "CreateVpc", &[("CidrBlock", "10.63.0.0/16")]).await,
        "vpcId",
    );
    let subnet = element(
        &ec2(
            router,
            case,
            "CreateSubnet",
            &[
                ("VpcId", &vpc),
                ("CidrBlock", "10.63.1.0/24"),
                ("AvailabilityZone", ZONE),
            ],
        )
        .await,
        "subnetId",
    );
    let gateway = element(
        &ec2(router, case, "CreateInternetGateway", &[]).await,
        "internetGatewayId",
    );
    ec2(
        router,
        case,
        "AttachInternetGateway",
        &[("InternetGatewayId", &gateway), ("VpcId", &vpc)],
    )
    .await;
    let table = element(
        &ec2(router, case, "CreateRouteTable", &[("VpcId", &vpc)]).await,
        "routeTableId",
    );
    ec2(
        router,
        case,
        "CreateRoute",
        &[
            ("RouteTableId", &table),
            ("DestinationCidrBlock", "0.0.0.0/0"),
            ("GatewayId", &gateway),
        ],
    )
    .await;
    ec2(
        router,
        case,
        "AssociateRouteTable",
        &[("RouteTableId", &table), ("SubnetId", &subnet)],
    )
    .await;
    let group = element(
        &ec2(
            router,
            case,
            "CreateSecurityGroup",
            &[
                ("VpcId", &vpc),
                ("GroupName", "action-rules"),
                ("GroupDescription", "the group the placed tasks take"),
            ],
        )
        .await,
        "groupId",
    );
    (subnet, group)
}

/// The ARN Amazon ECS mints for the service `name` of this suite's cluster, which a rule's
/// `resources` clause scopes to.
fn service_arn(name: &str) -> String {
    format!("arn:aws:ecs:{REGION}:{ACCOUNT}:service/{CLUSTER}/{name}")
}

/// The ARN of the cluster the scheduler acts in.
fn cluster_arn() -> String {
    format!("arn:aws:ecs:{REGION}:{ACCOUNT}:cluster/{CLUSTER}")
}

/// The ARN EventBridge mints for the rule `name` on the default bus, which the queue's scoped
/// grant names.
fn rule_arn(name: &str) -> String {
    format!("arn:aws:events:{REGION}:{ACCOUNT}:rule/{name}")
}

/// A queue behind the rule `rule`, whose pattern is `pattern`: the queue's own policy grants
/// the EventBridge principal the send on it for THAT rule alone, and the rule is pointed at
/// it. Answers the queue's url.
async fn given_rule_and_queue(
    router: &MultiServiceRouter,
    case: &str,
    rule: &str,
    queue: &str,
    pattern: &Value,
) -> String {
    let created = sqs(router, case, "CreateQueue", &json!({"QueueName": queue})).await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueUrl in {created}"))
        .to_string();
    let attributes = sqs(
        router,
        case,
        "GetQueueAttributes",
        &json!({"QueueUrl": &url, "AttributeNames": ["QueueArn"]}),
    )
    .await;
    let queue_arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueArn in {attributes}"))
        .to_string();
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowEventBridgeDelivery",
            "Effect": "Allow",
            "Principal": {"Service": EVENTS_PRINCIPAL},
            "Action": "sqs:SendMessage",
            "Resource": &queue_arn,
            "Condition": {"ArnEquals": {"aws:SourceArn": rule_arn(rule)}},
        }],
    })
    .to_string();
    sqs(
        router,
        case,
        "SetQueueAttributes",
        &json!({"QueueUrl": &url, "Attributes": {"Policy": policy}}),
    )
    .await;
    let put = events(
        router,
        case,
        "PutRule",
        &json!({"Name": rule, "EventPattern": pattern.to_string(), "State": "ENABLED"}),
    )
    .await;
    assert_eq!(
        put["RuleArn"],
        json!(rule_arn(rule)),
        "case {case:?}: expected the rule ARN the queue's grant names, got {put}"
    );
    let targeted = events(
        router,
        case,
        "PutTargets",
        &json!({"Rule": rule, "Targets": [{"Id": "q", "Arn": &queue_arn}]}),
    )
    .await;
    assert_eq!(
        targeted["FailedEntryCount"],
        json!(0),
        "case {case:?}: the queue target must be accepted, got {targeted}"
    );
    url
}

/// Receive everything waiting on the queue at `url` and delete it; answers the parsed
/// envelopes.
async fn drain(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let received = sqs(
        router,
        case,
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
                case,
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

/// Register one `FARGATE`-compatible revision of [`FAMILY`] running `image`; answers the ARN
/// Amazon ECS minted for it.
async fn register(router: &MultiServiceRouter, case: &str, image: &str) -> String {
    let registered = ecs(
        router,
        case,
        "RegisterTaskDefinition",
        &json!({
            "family": FAMILY,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            // A documented Fargate task size: 256 CPU units, 512 MiB.
            "cpu": "256",
            "memory": "512",
            "containerDefinitions": [{"name": "web", "image": image, "essential": true}],
        }),
    )
    .await;
    registered["taskDefinition"]["taskDefinitionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a taskDefinitionArn in {registered}"))
        .to_string()
}

/// Create one `FARGATE` service of [`CLUSTER`] named `name`, running the revision
/// `task_definition` names, in `subnet` with `group` and the public address a public
/// registry's image is fetched over, with the deployment circuit breaker off.
async fn create_service(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    task_definition: &str,
    subnet: &str,
    group: &str,
) {
    let created = ecs(
        router,
        case,
        "CreateService",
        &json!({
            "cluster": CLUSTER,
            "serviceName": name,
            "taskDefinition": task_definition,
            "launchType": "FARGATE",
            "desiredCount": 1,
            "networkConfiguration": {
                "awsvpcConfiguration": {
                    "subnets": [subnet],
                    "securityGroups": [group],
                    "assignPublicIp": "ENABLED",
                },
            },
            "deploymentConfiguration": {
                "deploymentCircuitBreaker": {"enable": false, "rollback": false},
                "minimumHealthyPercent": 100,
                "maximumPercent": 200,
            },
        }),
    )
    .await;
    assert_eq!(
        created["service"]["serviceArn"],
        json!(service_arn(name)),
        "case {case:?}: expected the service ARN a rule is scoped to, got {created}"
    );
    assert_eq!(
        created["service"]["taskDefinition"],
        json!(format!(
            "arn:aws:ecs:{REGION}:{ACCOUNT}:task-definition/{}",
            task_definition
                .rsplit_once("task-definition/")
                .map_or(task_definition, |(_, reference)| reference)
        )),
        "case {case:?}: expected the service to run the revision it named, got {created}"
    );
}

/// One row: a rule over the published actions of this suite's two services, and which of
/// those actions its pattern admits.
struct Row {
    case: &'static str,
    /// The rule's name, which is also its queue's.
    rule: &'static str,
    /// The `resources` ARNs its pattern names.
    resources: &'static [&'static str],
    /// The `detail.eventName` values its pattern lists, or none for a pattern that filters
    /// the `detail` not at all.
    event_names: &'static [&'static str],
    /// The action names that must arrive on its queue, each about the service the rule
    /// admits.
    admits: &'static [&'static str],
}

/// The rows span HOW a rule is written over one published action: which services its
/// `resources` clause names, and which action names a `detail.eventName` clause beside it
/// lists.
const ROWS: &[Row] = &[
    Row {
        case: "scoped to the failing service, filtering the detail not at all",
        rule: "failing-service-actions",
        resources: &[FAILING_SERVICE],
        event_names: &[],
        admits: &[TASK_CONFIGURATION_FAILURE],
    },
    Row {
        case: "scoped to the healthy service, filtering the detail not at all",
        rule: "healthy-service-actions",
        resources: &[HEALTHY_SERVICE],
        event_names: &[],
        admits: &[STEADY_STATE],
    },
    Row {
        case: "scoped to the healthy service, listing both actions",
        rule: "healthy-service-both-actions",
        resources: &[HEALTHY_SERVICE],
        event_names: &[TASK_CONFIGURATION_FAILURE, STEADY_STATE],
        admits: &[STEADY_STATE],
    },
    Row {
        case: "scoped to the healthy service, listing only the sibling's failure",
        rule: "healthy-service-failures-only",
        resources: &[HEALTHY_SERVICE],
        event_names: &[TASK_CONFIGURATION_FAILURE],
        admits: &[],
    },
    Row {
        case: "scoped to the failing service, listing only the steady state",
        rule: "failing-service-steady-only",
        resources: &[FAILING_SERVICE],
        event_names: &[STEADY_STATE],
        admits: &[],
    },
    Row {
        case: "scoped to both services",
        rule: "both-service-actions",
        resources: &[FAILING_SERVICE, HEALTHY_SERVICE],
        event_names: &[],
        admits: &[TASK_CONFIGURATION_FAILURE, STEADY_STATE],
    },
];

/// The pattern `row` carries.
fn pattern_of(row: &Row) -> Value {
    let resources: Vec<String> = row.resources.iter().map(|name| service_arn(name)).collect();
    let mut pattern = json!({
        "source": [EVENT_SOURCE],
        "detail-type": [SERVICE_ACTION],
        "resources": resources,
    });
    if !row.event_names.is_empty() {
        pattern["detail"] = json!({"eventName": row.event_names});
    }
    pattern
}

/// Which service each action is published about: the failure is the failing service's and the
/// steady state is the healthy one's, so an envelope's `resources` is decided by its action.
fn acting_service(event_name: &str) -> &'static str {
    if event_name == TASK_CONFIGURATION_FAILURE {
        FAILING_SERVICE
    } else {
        HEALTHY_SERVICE
    }
}

/// The `stoppedReason` Amazon ECS reports for the stopped tasks of `service`, as `ListTasks`
/// and `DescribeTasks` answer for them.
async fn stopped_reasons(router: &MultiServiceRouter, case: &str, service: &str) -> Vec<String> {
    let listed = ecs(
        router,
        case,
        "ListTasks",
        &json!({"cluster": CLUSTER, "serviceName": service, "desiredStatus": "STOPPED"}),
    )
    .await;
    let arns = listed["taskArns"].as_array().cloned().unwrap_or_default();
    if arns.is_empty() {
        return Vec::new();
    }
    let described = ecs(
        router,
        case,
        "DescribeTasks",
        &json!({"cluster": CLUSTER, "tasks": arns}),
    )
    .await;
    described["tasks"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|task| task["stoppedReason"].as_str().map(str::to_string))
        .collect()
}

/// The service `name` of this suite's cluster, as `DescribeServices` reports it.
async fn describe(router: &MultiServiceRouter, case: &str, name: &str) -> Value {
    let described = ecs(
        router,
        case,
        "DescribeServices",
        &json!({"cluster": CLUSTER, "services": [name]}),
    )
    .await;
    described["services"]
        .as_array()
        .and_then(|services| services.first())
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected the service back, got {described}"))
}

#[tokio::test]
async fn a_service_action_reaches_every_rule_whose_pattern_admits_it_and_no_other() {
    let case = "two revisions of one family, six rule shapes";
    let router = emulator();

    let (subnet, group) = public_network(&router, case).await;
    ecs(
        &router,
        case,
        "CreateCluster",
        &json!({"clusterName": CLUSTER}),
    )
    .await;
    // TWO revisions of ONE family: the first a release the gallery publishes, the second a
    // tag it publishes none of — so the family's LATEST revision is the one that cannot be
    // launched, and a service's actions have to follow the revision that service runs.
    let pullable_revision = register(&router, case, PULLABLE_IMAGE).await;
    let unpullable_revision = register(&router, case, UNPULLABLE_IMAGE).await;
    // The `family:revision` spelling of that second revision, read off the ARN Amazon ECS
    // minted for it rather than written out, so the row names the revision it registered
    // whatever number that registration was given.
    let unpullable_reference = unpullable_revision
        .rsplit_once("task-definition/")
        .map_or_else(|| unpullable_revision.clone(), |(_, named)| named.to_string());
    assert!(
        unpullable_reference.starts_with(&format!("{FAMILY}:")),
        "case {case:?}: expected a family:revision reference, got {unpullable_reference:?}"
    );

    // Every rule is in place BEFORE either service exists, so no action can be published
    // before there is a rule to route it.
    let mut urls: Vec<String> = Vec::new();
    for row in ROWS {
        urls.push(
            given_rule_and_queue(
                &router,
                row.case,
                row.rule,
                row.rule,
                &pattern_of(row),
            )
            .await,
        );
    }

    // The failing service names its revision as `family:revision`; the healthy one names its
    // own by the full ARN Amazon ECS minted for it.
    create_service(
        &router,
        case,
        FAILING_SERVICE,
        &unpullable_reference,
        &subnet,
        &group,
    )
    .await;
    create_service(
        &router,
        case,
        HEALTHY_SERVICE,
        &pullable_revision,
        &subnet,
        &group,
    )
    .await;

    // ONLY the queues are polled: a client watching a service through EventBridge makes no
    // further Amazon ECS call, so every action has to arrive with nobody asking Amazon ECS.
    // The loop waits for the CONDITION — every row that admits an action has it — so a slow
    // host only looks more often.
    let mut held: Vec<Vec<Value>> = ROWS.iter().map(|_| Vec::new()).collect();
    let started = Instant::now();
    loop {
        for (index, url) in urls.iter().enumerate() {
            let arrived = drain(&router, ROWS[index].case, url).await;
            held[index].extend(arrived);
        }
        let complete = ROWS.iter().enumerate().all(|(index, row)| {
            row.admits
                .iter()
                .all(|action| !named(&held[index], action).is_empty())
        });
        if complete || started.elapsed() >= DELIVERY_DEADLINE {
            break;
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
    // Both services have now acted, so the SILENT rows can be judged — but only after the bus
    // has been given further passes to deliver anything it still would: a leak that arrived
    // just behind the last admitted envelope has to be caught, so the negative half of the
    // rule is asserted over as many looks as the positive half, not over one instant.
    for _ in 0..SETTLE_LOOKS {
        tokio::time::sleep(LOOK_INTERVAL).await;
        for (index, url) in urls.iter().enumerate() {
            let arrived = drain(&router, ROWS[index].case, url).await;
            held[index].extend(arrived);
        }
    }

    // What the records hold about the launch the failing service lost, which the event that
    // reports it has to carry as its `reason`.
    let reported = stopped_reasons(&router, case, FAILING_SERVICE).await;

    for (index, row) in ROWS.iter().enumerate() {
        let delivered = &held[index];
        for action in row.admits {
            let envelopes = named(delivered, action);
            assert!(
                !envelopes.is_empty(),
                "case {:?}: expected the action {action} on this rule's queue, got {delivered:?}",
                row.case
            );
            let about = service_arn(acting_service(action));
            for envelope in envelopes {
                for (pointer, expected) in [
                    ("/source", json!(EVENT_SOURCE)),
                    ("/detail-type", json!(SERVICE_ACTION)),
                    ("/region", json!(REGION)),
                    ("/account", json!(ACCOUNT)),
                    ("/resources", json!([&about])),
                    ("/detail/clusterArn", json!(cluster_arn())),
                    (
                        "/detail/eventType",
                        json!(if *action == TASK_CONFIGURATION_FAILURE {
                            ERROR
                        } else {
                            INFO
                        }),
                    ),
                ] {
                    assert_eq!(
                        envelope.pointer(pointer),
                        Some(&expected),
                        "case {:?}: expected {pointer} to be {expected}, got {envelope}",
                        row.case
                    );
                }
                let created_at = envelope
                    .pointer("/detail/createdAt")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                assert!(
                    created_at.contains('T') && created_at.ends_with('Z'),
                    "case {:?}: expected a UTC date-time in detail.createdAt, got {envelope}",
                    row.case
                );
                let reason = envelope
                    .pointer("/detail/reason")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                if *action == TASK_CONFIGURATION_FAILURE {
                    // WHY the launch could not be made: the account the container runtime
                    // gives of the image it could not fetch, naming the reference the
                    // revision the FAILING service runs asked for — and the very sentence
                    // `DescribeTasks` reports for the task that launch earned a stop for.
                    let reason = reason.unwrap_or_default();
                    assert!(
                        reason.starts_with(CANNOT_PULL) && reason.contains(UNPULLABLE_IMAGE),
                        "case {:?}: expected detail.reason to begin {CANNOT_PULL:?} and name \
                         {UNPULLABLE_IMAGE:?}, got {reason:?}",
                        row.case
                    );
                    assert!(
                        reported.contains(&reason),
                        "case {:?}: expected detail.reason to be a stoppedReason DescribeTasks \
                         reports ({reported:?}), got {reason:?}",
                        row.case
                    );
                } else {
                    // An action that reports PROGRESS explains nothing.
                    assert_eq!(
                        reason, None,
                        "case {:?}: a steady state explains nothing, got {envelope}",
                        row.case
                    );
                }
            }
        }
        // And nothing its pattern does not admit: the actions this bus published that this
        // rule withheld. Assertable because every row that admits an action has received it
        // above — the bus is demonstrably publishing, so this silence is the rule's.
        for withheld in [TASK_CONFIGURATION_FAILURE, STEADY_STATE]
            .iter()
            .filter(|action| !row.admits.contains(action))
        {
            let leaked = named(delivered, withheld);
            assert!(
                leaked.is_empty(),
                "case {:?}: this rule must receive no {withheld}, got {leaked:?}",
                row.case
            );
        }
    }

    // ROUND TRIP: the actions the bus reported are the ones the control plane reports — the
    // healthy service running the revision it was created on and holding the scheduler's own
    // account of its steady state, and the failing one holding none while its launches are
    // lost.
    let healthy = describe(&router, case, HEALTHY_SERVICE).await;
    assert_eq!(
        healthy["taskDefinition"], json!(pullable_revision),
        "case {case:?}: expected the healthy service to run the revision it named, got {healthy}"
    );
    assert_eq!(
        healthy["runningCount"],
        json!(1),
        "case {case:?}: expected the healthy service to hold the task it wants, got {healthy}"
    );
    let messages: Vec<String> = healthy["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|event| event["message"].as_str().map(str::to_string))
        .collect();
    assert!(
        messages
            .iter()
            .any(|message| message.ends_with("has reached a steady state.")),
        "case {case:?}: expected the healthy service's own event stream to record the steady \
         state, got {messages:?}"
    );
    let failing = describe(&router, case, FAILING_SERVICE).await;
    assert_eq!(
        failing["runningCount"],
        json!(0),
        "case {case:?}: expected the failing service to hold no running task, got {failing}"
    );
    assert!(
        !reported.is_empty(),
        "case {case:?}: expected the failing service's lost launch to be reported on its task, \
         got {failing}"
    );
}
