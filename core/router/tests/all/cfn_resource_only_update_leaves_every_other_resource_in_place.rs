// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack update whose only template difference is ONE resource added or
//! removed leaves every other resource of the stack exactly where it was — and the physical
//! resources it left behind go on serving in the services that own them.
//!
//! The rule pinned here: **an update acts only on the resources whose declaration changed. A
//! resource both templates declare identically is performed no action on: it keeps the
//! physical id the stack already published, so every stack output resolved from it reads back
//! unchanged, and the physical resource that id names is still live in its owning service.**
//! The resource whose declaration DID change is the only one the update touches, and the
//! change really happens: a grant the template no longer declares is gone, one it now declares
//! is in force.
//!
//! What a client loses when that does not hold is exactly what these cases observe: a queue
//! URL or a bus ARN captured from a stack output after the create is silently pointed at a
//! resource that no longer exists, so the first call made on it after an unrelated update is
//! refused and the messages the replaced queue held are lost. So each row addresses the
//! physical resources through the values the stack published BEFORE the update and makes the
//! same observations again afterwards: the queue serves `ReceiveMessage` on the same URL, and
//! an event published onto the same bus still reaches the same queue through the same rule.
//!
//! The rows differ along what the rule generalises over, and nothing else: WHICH resource the
//! one-resource difference is (an `AWS::Events::EventBusPolicy`, an `AWS::SQS::QueuePolicy` on
//! a second queue, a second `AWS::Events::Rule`), which DIRECTION the difference goes in (the
//! create declares it and the update drops it, or the create omits it and the update adds it),
//! and whether the update ALSO changes a property of another resource in place (the rule's
//! `State`), which is still not a replacement of anything. Each row is its own test, so no row
//! waits on another's deployments.
//!
//! Three crates have to agree for that to hold — CloudFormation plans the update and publishes
//! each physical id, EventBridge holds the bus, the rules and the targets, Amazon SQS holds the
//! queues and their documents — so the suite lives here rather than in any one of them.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::query_wire::{form_encode, outputs_of, physical_ids_of};
use crate::rds_docdb_neptune_signing_name_routing::authorization;

/// The Region every request here is signed for — the one `wait_for_stack_status` polls in.
const REGION: &str = "us-east-1";

/// The `source` the stack's rule matches on, and the one its second rule names instead.
const SOURCE: &str = "sim2real.events.cfn.resource-only-update";
const SPARE_SOURCE: &str = "sim2real.events.cfn.resource-only-update.spare";

/// The `detail-type` every event this suite publishes carries.
const DETAIL_TYPE: &str = "Resource Only Update Probe";

/// The service principal EventBridge hands an Amazon SQS target over as, and the action it
/// performs on the queue — so the queue's own document is what admits the delivery.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";
const SEND_MESSAGE: &str = "sqs:SendMessage";

/// The one action an event bus's resource policy grants
/// (`PutPermission$Action`: "the action that you are enabling the other account to perform").
const PUT_EVENTS_ACTION: &str = "events:PutEvents";

/// The principal the removable bus grant admits, and the `Sid` that identifies that grant.
/// IAM is global, so a role ARN carries no Region.
const ADMITTED_ROLE: &str = "arn:aws:iam::000000000000:role/a-publisher";
const GRANT_SID: &str = "admit-the-publisher";

/// The stack statuses this suite waits for.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";

/// The two `State` values an `AWS::Events::Rule` declares.
const RULE_ENABLED: &str = "ENABLED";
const RULE_DISABLED: &str = "DISABLED";

/// How long between two looks at a queue, and how many looks one wait makes: the wait is on
/// the CONDITION (a message is there), not on a span, and the count is generous enough that a
/// host running many suites at once reaches it rather than runs out.
const LOOK_INTERVAL: Duration = Duration::from_millis(50);
const LOOKS: usize = 2400;

/// How many looks a queue that must stay EMPTY is given before it is believed: a delivery
/// EventBridge made is enqueued by the `PutEvents` that decided it, which has already answered
/// before any look here, so what such a queue holds is settled at the first look and the rest
/// are margin.
const QUIET_LOOKS: usize = 4;

/// CloudFormation, EventBridge and Amazon SQS over ONE engine, as `core/router/src/lib.rs`
/// mounts them: the three services that have to agree for the rule above to hold, and the
/// three the deployment's own calls reach.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        engine,
    ));
    router
}

/// One CloudFormation `awsQuery` call that must answer 200.
async fn cloudformation(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (name, value) in members {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CloudFormation {action}, got {status} with {text}"
    );
    text
}

/// One `X-Amz-Target` RPC call, as its status and parsed body.
async fn rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    json_version: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("authorization", authorization(signing_name))
        .header(
            "content-type",
            format!("application/x-amz-json-{json_version}"),
        )
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One EventBridge call (`awsJson1_1`, `AWSEvents.<Operation>`) that must answer 200.
async fn events(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = rpc(router, "events", "AWSEvents", "1.1", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from EventBridge {operation}, got {status} with {parsed}"
    );
    parsed
}

/// One Amazon SQS call (`awsJson1_0`, `AmazonSQS.<Operation>`) that must answer 200 — which is
/// itself part of what these cases observe: a queue URL the stack published must go on being
/// served, rather than answering that service's not-found refusal.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = rpc(router, "sqs", "AmazonSQS", "1.0", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Amazon SQS {operation} on the URL the stack \
         published, got {status} with {parsed}"
    );
    parsed
}

/// Everything the queue at `url` holds right now, TAKEN off it — so a later look reports what
/// arrived after this one rather than the same messages again.
async fn drain(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let answered = sqs(
        router,
        case,
        "ReceiveMessage",
        &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
    )
    .await;
    let held: Vec<Value> = answered["Messages"].as_array().cloned().unwrap_or_default();
    for message in &held {
        let handle = message["ReceiptHandle"].as_str().unwrap_or_else(|| {
            panic!("case {case:?}: expected a received message to carry a ReceiptHandle, got {message:?}")
        });
        sqs(
            router,
            case,
            "DeleteMessage",
            &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
        )
        .await;
    }
    held
}

/// Look at the queue at `url` until it holds a message whose body carries `marker`, and answer
/// everything the looks handed over.
async fn wait_for_marker(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    marker: &str,
) -> Vec<Value> {
    let mut held: Vec<Value> = Vec::new();
    for _ in 0..LOOKS {
        held.extend(drain(router, case, url).await);
        if held.iter().any(|message| carries(message, marker)) {
            return held;
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
    held
}

/// Everything the queue at `url` held over a run of looks, for a queue that must hold nothing.
async fn stayed_quiet(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let mut held: Vec<Value> = Vec::new();
    for _ in 0..QUIET_LOOKS {
        held.extend(drain(router, case, url).await);
        if !held.is_empty() {
            return held;
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
    held
}

/// Whether one received message's body carries `marker`.
fn carries(message: &Value, marker: &str) -> bool {
    message["Body"]
        .as_str()
        .is_some_and(|body| body.contains(marker))
}

/// Publish one entry onto `bus` and answer the `EventId` EventBridge minted for it.
async fn publish(router: &MultiServiceRouter, case: &str, bus: &str, marker: &str) -> String {
    let answered = events(
        router,
        case,
        "PutEvents",
        &json!({
            "Entries": [{
                "Source": SOURCE,
                "DetailType": DETAIL_TYPE,
                "EventBusName": bus,
                "Detail": json!({ "probe": marker }).to_string(),
            }],
        }),
    )
    .await;
    assert_eq!(
        answered["FailedEntryCount"],
        json!(0),
        "case {case:?}: expected the entry to be accepted by the bus the stack published, got \
         {answered}"
    );
    answered["Entries"][0]["EventId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the accepted entry to carry an EventId, got {answered}")
        })
        .to_string()
}

/// The statements a bus's resource policy carries, keyed by the `Sid` identifying each grant,
/// as a client reads the document `DescribeEventBus` reports in `Policy`.
fn policy_sids(described: &Value) -> Vec<String> {
    let document: Value = described["Policy"]
        .as_str()
        .map(|text| serde_json::from_str(text).unwrap_or(Value::Null))
        .unwrap_or(Value::Null);
    let statements = match document.get("Statement") {
        Some(Value::Array(items)) => items.clone(),
        Some(statement @ Value::Object(_)) => vec![statement.clone()],
        _ => Vec::new(),
    };
    statements
        .iter()
        .filter_map(|statement| Some(statement["Sid"].as_str()?.to_string()))
        .collect()
}

/// WHICH one resource the two templates of a row differ by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Difference {
    /// An `AWS::Events::EventBusPolicy` admitting a named role on the stack's bus.
    BusPolicy,
    /// An `AWS::SQS::QueuePolicy` on the stack's SECOND queue, which nothing else refers to.
    SpareQueuePolicy,
    /// A second `AWS::Events::Rule` on the same bus, matching a source of its own.
    SpareRule,
}

impl Difference {
    /// The logical id the resource is declared under.
    fn logical_id(self) -> &'static str {
        match self {
            Self::BusPolicy => "BusPolicy",
            Self::SpareQueuePolicy => "SparePolicy",
            Self::SpareRule => "SpareRule",
        }
    }

    /// The declaration itself, in the stack `stack`.
    fn declaration(self, stack: &str) -> Value {
        match self {
            Self::BusPolicy => json!({
                "Type": "AWS::Events::EventBusPolicy",
                "Properties": {
                    "EventBusName": { "Ref": "Bus" },
                    "StatementId": GRANT_SID,
                    "Statement": {
                        "Effect": "Allow",
                        "Principal": { "AWS": ADMITTED_ROLE },
                        "Action": PUT_EVENTS_ACTION,
                        "Resource": { "Fn::GetAtt": ["Bus", "Arn"] },
                    },
                },
            }),
            Self::SpareQueuePolicy => json!({
                "Type": "AWS::SQS::QueuePolicy",
                "Properties": {
                    "Queues": [{ "Ref": "Spare" }],
                    "PolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Sid": GRANT_SID,
                            "Effect": "Allow",
                            "Principal": { "Service": EVENTS_PRINCIPAL },
                            "Action": SEND_MESSAGE,
                            "Resource": { "Fn::GetAtt": ["Spare", "Arn"] },
                        }],
                    },
                },
            }),
            Self::SpareRule => json!({
                "Type": "AWS::Events::Rule",
                "Properties": {
                    "Name": format!("{stack}-spare-rule"),
                    "EventBusName": { "Ref": "Bus" },
                    "EventPattern": { "source": [SPARE_SOURCE] },
                    "State": RULE_ENABLED,
                },
            }),
        }
    }
}

/// Whether the resource the row's two templates differ by is IN FORCE right now, read where a
/// client reads it: in the service that owns the resource it acts on, never from the stack.
async fn in_force(
    router: &MultiServiceRouter,
    case: &str,
    difference: Difference,
    bus: &str,
    spare_url: &str,
    spare_rule: &str,
) -> bool {
    match difference {
        Difference::BusPolicy => {
            let described = events(router, case, "DescribeEventBus", &json!({ "Name": bus })).await;
            policy_sids(&described).contains(&GRANT_SID.to_string())
        }
        Difference::SpareQueuePolicy => {
            let attributes = sqs(
                router,
                case,
                "GetQueueAttributes",
                &json!({ "QueueUrl": spare_url, "AttributeNames": ["Policy"] }),
            )
            .await;
            attributes["Attributes"]["Policy"]
                .as_str()
                .is_some_and(|document| document.contains(GRANT_SID))
        }
        Difference::SpareRule => {
            let listed = events(
                router,
                case,
                "ListRules",
                &json!({ "EventBusName": bus, "NamePrefix": spare_rule }),
            )
            .await;
            listed["Rules"]
                .as_array()
                .is_some_and(|rules| rules.iter().any(|rule| rule["Name"] == json!(spare_rule)))
        }
    }
}

/// One row of the table.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The one resource the row's two templates differ by.
    difference: Difference,
    /// `true` when the CREATE declares that resource and the update drops it; `false` when the
    /// create omits it and the update adds it.
    declared_first: bool,
    /// Whether the update ALSO changes the stack's rule from `ENABLED` to `DISABLED` — a
    /// property change applied in place, which replaces nothing either.
    disables_the_rule: bool,
}

/// The template one row deploys: a custom event bus, the queue the rule delivers into (declared
/// with no properties at all, so Amazon SQS names it and the stack publishes the URL it minted),
/// the document admitting the delivery, a second queue nothing refers to, and the rule — plus
/// the row's one removable resource when `present`.
fn template(row: &Row, present: bool) -> String {
    let stack = row.stack;
    // The template the UPDATE deploys is the one whose removable resource is declared the other
    // way round from the create's, and it is the only one a row may disable the rule in.
    let updating = present != row.declared_first;
    let state = if row.disables_the_rule && updating {
        RULE_DISABLED
    } else {
        RULE_ENABLED
    };
    let mut resources = json!({
        "Bus": {
            "Type": "AWS::Events::EventBus",
            "Properties": { "Name": format!("{stack}-bus") },
        },
        "Queue": { "Type": "AWS::SQS::Queue", "Properties": {} },
        "Spare": { "Type": "AWS::SQS::Queue", "Properties": {} },
        "QueuePolicy": {
            "Type": "AWS::SQS::QueuePolicy",
            "Properties": {
                "Queues": [{ "Ref": "Queue" }],
                "PolicyDocument": {
                    "Version": "2012-10-17",
                    "Statement": [{
                        "Effect": "Allow",
                        "Principal": { "Service": EVENTS_PRINCIPAL },
                        "Action": SEND_MESSAGE,
                        "Resource": { "Fn::GetAtt": ["Queue", "Arn"] },
                    }],
                },
            },
        },
        "Rule": {
            "Type": "AWS::Events::Rule",
            "Properties": {
                "Name": format!("{stack}-rule"),
                "EventBusName": { "Ref": "Bus" },
                "EventPattern": { "source": [SOURCE] },
                "State": state,
                "Targets": [{
                    "Id": "queue",
                    "Arn": { "Fn::GetAtt": ["Queue", "Arn"] },
                }],
            },
        },
    });
    if present {
        resources[row.difference.logical_id()] = row.difference.declaration(stack);
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": resources,
        "Outputs": {
            "BusName": { "Value": { "Ref": "Bus" } },
            "BusArn": { "Value": { "Fn::GetAtt": ["Bus", "Arn"] } },
            "QueueUrl": { "Value": { "Ref": "Queue" } },
            "QueueArn": { "Value": { "Fn::GetAtt": ["Queue", "Arn"] } },
            "SpareUrl": { "Value": { "Ref": "Spare" } },
            "RuleName": { "Value": { "Ref": "Rule" } },
            "RuleArn": { "Value": { "Fn::GetAtt": ["Rule", "Arn"] } },
        },
    })
    .to_string()
}

/// The physical ids the stack reports for the resources BOTH templates declare — the ones the
/// update must perform no action on.
fn shared_physical_ids(reported: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    ["Bus", "Queue", "Spare", "QueuePolicy", "Rule"]
        .into_iter()
        .filter_map(|logical| Some((logical.to_string(), reported.get(logical)?.clone())))
        .collect()
}

/// One row: deploy it, observe every resource the update must not touch, run the update, and
/// make the same observations again.
async fn one_resource_difference_touches_nothing_else(row: Row) {
    let case = row.case;
    let router = build_router();

    cloudformation(
        &router,
        case,
        "CreateStack",
        &[
            ("StackName", row.stack),
            ("TemplateBody", &template(&row, row.declared_first)),
        ],
    )
    .await;
    let (status, described) = wait_for_stack_status(&router, row.stack, CREATE_COMPLETE).await;
    assert_eq!(
        status, CREATE_COMPLETE,
        "case {case:?}: expected the stack to deploy, got {status} with {described}"
    );
    let created_outputs = outputs_of(&described);
    let published = |name: &str| {
        created_outputs.get(name).cloned().unwrap_or_else(|| {
            panic!("case {case:?}: expected the stack to publish {name}, got {described}")
        })
    };
    let bus = published("BusName");
    let queue_url = published("QueueUrl");
    let spare_url = published("SpareUrl");
    // `Ref` on an `AWS::Events::Rule` returns the rule's name, which this template declares —
    // so the value published for it is one computed here rather than read back.
    let rule = published("RuleName");
    assert_eq!(
        rule,
        format!("{}-rule", row.stack),
        "case {case:?}: expected the stack to publish the rule name the template declared, got \
         {rule:?}"
    );
    let spare_rule = format!("{}-spare-rule", row.stack);
    let created_ids = shared_physical_ids(&physical_ids_of(
        &cloudformation(
            &router,
            case,
            "DescribeStackResources",
            &[("StackName", row.stack)],
        )
        .await,
    ));

    // The resource the two templates differ by is in force exactly when the deployed template
    // declares it, so the update below really does add or remove something.
    let before = in_force(&router, case, row.difference, &bus, &spare_url, &spare_rule).await;
    assert_eq!(
        before, row.declared_first,
        "case {case:?}: expected the {:?} declared by the created template to be in force \
         ({}), got {before}",
        row.difference, row.declared_first
    );

    // The queue the stack published serves its own data plane, and the bus, the rule and the
    // target the stack published carry one delivery end to end.
    let standing = drain(&router, case, &queue_url).await;
    assert!(
        standing.is_empty(),
        "case {case:?}: expected the deployed queue to start empty, got {standing:?}"
    );
    let first = publish(&router, case, &bus, "before-the-update").await;
    let delivered = wait_for_marker(&router, case, &queue_url, &first).await;
    assert!(
        delivered.iter().any(|message| carries(message, &first)),
        "case {case:?}: expected the event published before the update to reach the deployed \
         queue, got {delivered:?}"
    );

    cloudformation(
        &router,
        case,
        "UpdateStack",
        &[
            ("StackName", row.stack),
            ("TemplateBody", &template(&row, !row.declared_first)),
        ],
    )
    .await;
    let (status, described) = wait_for_stack_status(&router, row.stack, UPDATE_COMPLETE).await;
    assert_eq!(
        status, UPDATE_COMPLETE,
        "case {case:?}: expected the update to settle, got {status} with {described}"
    );

    // Every output is the value the create published: the two templates resolve them from the
    // same resources, and the update performed no action on any of those resources.
    let updated_outputs = outputs_of(&described);
    assert_eq!(
        updated_outputs, created_outputs,
        "case {case:?}: expected the update to leave every output naming the resource the \
         create published, got {updated_outputs:?} after {created_outputs:?}"
    );
    let updated_ids = shared_physical_ids(&physical_ids_of(
        &cloudformation(
            &router,
            case,
            "DescribeStackResources",
            &[("StackName", row.stack)],
        )
        .await,
    ));
    assert_eq!(
        updated_ids, created_ids,
        "case {case:?}: expected every resource both templates declare to keep its physical \
         id, got {updated_ids:?} after {created_ids:?}"
    );

    // The one difference was carried out, and nothing else was.
    let after = in_force(&router, case, row.difference, &bus, &spare_url, &spare_rule).await;
    assert_eq!(
        after,
        !row.declared_first,
        "case {case:?}: expected the update to {} the {:?}, got in force: {after}",
        if row.declared_first { "remove" } else { "add" },
        row.difference
    );

    // The queue URL the create published is still served, which is the observation a client
    // polling that queue across the update makes.
    let standing = drain(&router, case, &queue_url).await;
    assert!(
        standing.is_empty(),
        "case {case:?}: expected the queue the create published to be empty and still served \
         after the update, got {standing:?}"
    );
    let second = publish(&router, case, &bus, "after-the-update").await;
    if row.disables_the_rule {
        // The rule's own `State` is the only thing that changed about it, and a disabled rule
        // matches nothing — while the queue it would have delivered to is plainly still there,
        // because the look that finds it empty was served.
        let held = stayed_quiet(&router, case, &queue_url).await;
        assert!(
            held.is_empty(),
            "case {case:?}: expected the disabled rule to deliver nothing, got {held:?}"
        );
    } else {
        let delivered = wait_for_marker(&router, case, &queue_url, &second).await;
        assert!(
            delivered.iter().any(|message| carries(message, &second)),
            "case {case:?}: expected the event published after the update to reach the same \
             queue through the same rule, got {delivered:?}"
        );
    }
}

/// An update that REMOVES an `AWS::Events::EventBusPolicy` revokes that grant and leaves the
/// bus, the two queues, the document and the rule where they are.
#[tokio::test]
async fn removing_a_bus_policy_leaves_every_other_resource_in_place() {
    one_resource_difference_touches_nothing_else(Row {
        case: "an event bus policy the update removes",
        stack: "cfn-only-difference-bus-policy-removed",
        difference: Difference::BusPolicy,
        declared_first: true,
        disables_the_rule: false,
    })
    .await;
}

/// The same difference in the other DIRECTION: an update that ADDS the bus policy installs that
/// grant and leaves everything else in place.
#[tokio::test]
async fn adding_a_bus_policy_leaves_every_other_resource_in_place() {
    one_resource_difference_touches_nothing_else(Row {
        case: "an event bus policy the update adds",
        stack: "cfn-only-difference-bus-policy-added",
        difference: Difference::BusPolicy,
        declared_first: false,
        disables_the_rule: false,
    })
    .await;
}

/// An update that removes an `AWS::SQS::QueuePolicy` from a queue nothing else in the stack
/// refers to clears that document and leaves both queues, the bus and the rule in place.
#[tokio::test]
async fn removing_a_queue_policy_leaves_every_other_resource_in_place() {
    one_resource_difference_touches_nothing_else(Row {
        case: "a queue policy on another queue the update removes",
        stack: "cfn-only-difference-queue-policy-removed",
        difference: Difference::SpareQueuePolicy,
        declared_first: true,
        disables_the_rule: false,
    })
    .await;
}

/// An update that removes a second `AWS::Events::Rule` deletes that rule alone: the bus it was
/// on, the other rule and both queues are left where they are.
#[tokio::test]
async fn removing_a_second_rule_leaves_every_other_resource_in_place() {
    one_resource_difference_touches_nothing_else(Row {
        case: "a second rule the update removes",
        stack: "cfn-only-difference-second-rule-removed",
        difference: Difference::SpareRule,
        declared_first: true,
        disables_the_rule: false,
    })
    .await;
}

/// A removal BESIDE an in-place property change: the update drops the bus policy and disables
/// the rule. The rule stops matching, and still nothing is replaced — the queue the rule was
/// delivering to is the same queue, served on the same URL.
#[tokio::test]
async fn removing_a_bus_policy_while_disabling_the_rule_replaces_nothing() {
    one_resource_difference_touches_nothing_else(Row {
        case: "an event bus policy the update removes while the rule's State changes in place",
        stack: "cfn-only-difference-bus-policy-and-rule-state",
        difference: Difference::BusPolicy,
        declared_first: true,
        disables_the_rule: true,
    })
    .await;
}
