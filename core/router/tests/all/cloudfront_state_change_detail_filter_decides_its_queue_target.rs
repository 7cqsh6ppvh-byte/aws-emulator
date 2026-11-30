// SPDX-License-Identifier: CC0-1.0

//! A rule whose `EventPattern` filters on a NESTED member of `detail` delivers exactly the
//! entries whose detail carries that member's value to its Amazon SQS target, and nothing else.
//!
//! RULE: an accepted entry is matched independently against every enabled rule of the bus it
//! names, and a pattern member nested inside `detail` is satisfied only when the event's
//! document holds that same member at that same depth with a value the pattern's list holds
//! EXACTLY — same JSON type, same text, case included — so one `PutEvents` request carrying
//! several entries of one `Source` and `DetailType` is split between the rules by its details
//! alone; every entry a rule matched is handed to each of its targets, which for a queue target
//! is `sqs:SendMessage` of the whole event envelope under the rule's own identity, admitted by
//! that queue's resource policy — "for Lambda functions, Amazon SNS topics and Amazon SQS
//! queues, EventBridge relies on resource-based policies" (`PutTargets`) — and an entry no rule
//! matched is delivered nowhere, so the queue of a rule it missed holds no message for it.
//!
//! Two crates have to agree for that to hold (EventBridge matches the entry and makes the
//! handover, Amazon SQS holds the queue, its `aws:SourceArn`-scoped policy and the message), so
//! the suite lives here rather than in either. Every observation is one a client makes: what
//! `PutEvents` answered, and what `ReceiveMessage` hands back off each target queue.
//!
//! The rows differ along what the rule generalises over — the shape and the value of the
//! nested member the two patterns read: the filtered value itself, another value of the same
//! member, the same value in another case, the member absent altogether, the value as a longer
//! string that merely begins with it, a member nested one level deeper, and a boolean sibling
//! of that deeper member. The recorded case is ONE row: a `Deployed` entry beside an
//! `InProgress` one in a single publication.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// The `Source` and `DetailType` every entry of the one publication carries: a custom source
/// of the caller's own, and the detail type CloudFront's distribution state changes are
/// published under, which is what the client's two patterns match on before they read `detail`.
const SOURCE: &str = "sim2real.cloudfront.state-change";
const DETAIL_TYPE: &str = "CloudFront Distribution State Change";

/// The value both patterns filter their nested member on.
const DEPLOYED: &str = "Deployed";

/// The rules and the queues they deliver into. Both rules are on the DEFAULT bus, where a
/// client publishes without naming a bus at all, and carry the same `source`/`detail-type`
/// head, so what decides each delivery is the nested `detail` member alone.
const STATE_RULE: &str = "cloudfront-state-filter-rule";
const NESTED_RULE: &str = "cloudfront-nested-state-filter-rule";
const STATE_QUEUE: &str = "cloudfront-state-filter-queue";
const NESTED_QUEUE: &str = "cloudfront-nested-state-filter-queue";

/// How long a delivery is waited for before a case fails, and how often the queue is looked at
/// again. Generous: no case measures the deadline, only whether the handover was made at all.
const DELIVERY_BUDGET: Duration = Duration::from_secs(30);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// How many messages one `ReceiveMessage` asks for: the documented maximum, so a drain reads
/// everything the queue holds rather than one message per call.
const RECEIVE_BATCH: i64 = 10;

/// The long-poll window each receive is made with, as a consumer of a rule's target queue
/// polls it: "the call returns sooner than `WaitTimeSeconds`" once a message is there, so this
/// bounds only how long a look at an EMPTY queue takes.
const WAIT_TIME_SECONDS: i64 = 5;

/// One entry of the single `PutEvents` request: the `detail` it carries, and which of the two
/// rules must have matched it.
struct Row {
    case: &'static str,
    /// The marker this row's detail carries, which is how its envelope is told from the others.
    marker: &'static str,
    /// The document submitted as `Detail`, with this row's marker already in it.
    detail: Value,
    /// Whether the rule filtering on `detail.state` must have delivered this row.
    state_rule: bool,
    /// Whether the rule filtering on `detail.distribution.status` and `.enabled` must have
    /// delivered this row.
    nested_rule: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the filtered value at both patterns' members",
            marker: "both",
            detail: json!({
                "marker": "both",
                "state": DEPLOYED,
                "distribution": { "status": DEPLOYED, "enabled": true },
            }),
            state_rule: true,
            nested_rule: true,
        },
        Row {
            case: "another value of the same members",
            marker: "in-progress",
            detail: json!({
                "marker": "in-progress",
                "state": "InProgress",
                "distribution": { "status": "InProgress", "enabled": true },
            }),
            state_rule: false,
            nested_rule: false,
        },
        Row {
            case: "the filtered value at the shallow member only",
            marker: "shallow-only",
            detail: json!({
                "marker": "shallow-only",
                "state": DEPLOYED,
                "distribution": { "status": "InProgress", "enabled": true },
            }),
            state_rule: true,
            nested_rule: false,
        },
        Row {
            case: "the filtered value in another case",
            marker: "lowercased",
            detail: json!({
                "marker": "lowercased",
                "state": "deployed",
                "distribution": { "status": "deployed", "enabled": true },
            }),
            state_rule: false,
            nested_rule: false,
        },
        Row {
            case: "neither member present at all",
            marker: "absent",
            detail: json!({ "marker": "absent" }),
            state_rule: false,
            nested_rule: false,
        },
        Row {
            case: "a longer string that merely begins with the filtered value",
            marker: "prefixed",
            detail: json!({
                "marker": "prefixed",
                "state": "Deployed everywhere",
                "distribution": { "status": "Deployed everywhere", "enabled": true },
            }),
            state_rule: false,
            nested_rule: false,
        },
        Row {
            case: "the filtered value at the deeper member beside the other boolean",
            marker: "disabled",
            detail: json!({
                "marker": "disabled",
                "state": DEPLOYED,
                "distribution": { "status": DEPLOYED, "enabled": false },
            }),
            state_rule: true,
            nested_rule: false,
        },
    ]
}

/// The emulator as it is ASSEMBLED, on one engine: the handover EventBridge makes is served by
/// the same Amazon SQS this suite reads the queues of.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The suite exercises the services, not SigV4: every call carries a credential scope so
    // the router can name the service it belongs to.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` whose credential scope names `signing_name`, which is what routes
/// the request. The signature itself is never checked here.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One `X-Amz-Target` RPC call that must answer 200, as its parsed body.
async fn rpc(
    router: &MultiServiceRouter,
    case: &str,
    signing_name: &str,
    target: &str,
    json_version: &str,
    body: &Value,
) -> Value {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", host)
        .header("authorization", authorization(signing_name))
        .header(
            "content-type",
            format!("application/x-amz-json-{json_version}"),
        )
        .header("x-amz-target", target)
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: {target} must answer 200, got {status} {text}"
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// One EventBridge call (`awsJson1_1`) that must answer 200.
async fn events(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        router,
        case,
        "events",
        &format!("AWSEvents.{operation}"),
        "1.1",
        body,
    )
    .await
}

/// One Amazon SQS call (`awsJson1_0`) that must answer 200.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        router,
        case,
        "sqs",
        &format!("AmazonSQS.{operation}"),
        "1.0",
        body,
    )
    .await
}

/// The queue `name`, as the url a client addresses it by and the ARN Amazon SQS reports for it.
async fn given_queue(router: &MultiServiceRouter, name: &str) -> (String, String) {
    let created = sqs(router, "setup", "CreateQueue", &json!({ "QueueName": name })).await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: CreateQueue {name:?} reports no QueueUrl, got {created}"))
        .to_string();
    let read = sqs(
        router,
        "setup",
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let arn = read["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: the queue {name:?} reports no QueueArn, got {read}"))
        .to_string();
    (url, arn)
}

/// Admit `events.amazonaws.com` to send to the queue, scoped by `aws:SourceArn` to the ARN of
/// the rule whose deliveries it is for — the document a client puts on a rule's target queue.
async fn allow_the_rule_to_send(
    router: &MultiServiceRouter,
    url: &str,
    queue_arn: &str,
    rule_arn: &str,
) {
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowEventBridgeRule",
            "Effect": "Allow",
            "Principal": { "Service": "events.amazonaws.com" },
            "Action": "sqs:SendMessage",
            "Resource": queue_arn,
            "Condition": { "ArnEquals": { "aws:SourceArn": rule_arn } },
        }],
    });
    sqs(
        router,
        "setup",
        "SetQueueAttributes",
        &json!({ "QueueUrl": url, "Attributes": { "Policy": policy.to_string() } }),
    )
    .await;
}

/// The rule `name` on the DEFAULT bus, matching `source`/`detail-type` and the nested `detail`
/// members `nested` carries; answers the ARN EventBridge reports for it.
async fn given_rule(router: &MultiServiceRouter, name: &str, nested: Value) -> String {
    let pattern = json!({
        "source": [SOURCE],
        "detail-type": [DETAIL_TYPE],
        "detail": nested,
    });
    let put = events(
        router,
        "setup",
        "PutRule",
        &json!({
            "Name": name,
            "State": "ENABLED",
            "EventPattern": pattern.to_string(),
        }),
    )
    .await;
    put["RuleArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: PutRule {name:?} reports no RuleArn, got {put}"))
        .to_string()
}

/// One `ReceiveMessage` off the queue at `url`, appending the bodies it handed back to
/// `bodies` and deleting each message so a later look does not read it twice.
async fn receive_into(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    bodies: &mut Vec<String>,
) {
    let received = sqs(
        router,
        case,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": RECEIVE_BATCH,
            "WaitTimeSeconds": WAIT_TIME_SECONDS,
        }),
    )
    .await;
    let Some(messages) = received["Messages"].as_array() else {
        return;
    };
    for message in messages {
        if let Some(body) = message["Body"].as_str() {
            bodies.push(body.to_string());
        }
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            sqs(
                router,
                case,
                "DeleteMessage",
                &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
            )
            .await;
        }
    }
}

/// Everything the queue at `url` holds, as the message bodies a client receives: looked at
/// again until `expected` bodies have been read or [`DELIVERY_BUDGET`] has passed, and then
/// once more, so a queue holding MORE than the rows its rule matched is read as such rather
/// than cut short at the count the case owes.
async fn drain(router: &MultiServiceRouter, case: &str, url: &str, expected: usize) -> Vec<String> {
    let deadline = Instant::now() + DELIVERY_BUDGET;
    let mut bodies = Vec::new();
    while bodies.len() < expected && Instant::now() < deadline {
        receive_into(router, case, url, &mut bodies).await;
        if bodies.len() < expected {
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    }
    receive_into(router, case, url, &mut bodies).await;
    bodies
}

/// The `detail.marker` of every envelope in `bodies`, as the set of rows a queue received.
fn markers(case: &str, bodies: &[String]) -> Vec<String> {
    let mut seen: Vec<String> = bodies
        .iter()
        .map(|body| {
            let envelope: Value = serde_json::from_str(body).unwrap_or_else(|error| {
                panic!("case {case:?}: a delivered body must be an envelope, got {body:?}: {error}")
            });
            envelope["detail"]["marker"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the envelope carries no detail.marker, got {envelope}")
                })
                .to_string()
        })
        .collect();
    seen.sort();
    seen
}

#[tokio::test]
async fn a_nested_detail_pattern_delivers_exactly_its_matching_entries() {
    let router = emulator();
    let rows = rows();

    // Two rules of one source and detail type, differing only in the nested `detail` member
    // they read, each with its own queue admitting that rule's deliveries.
    let state_rule_arn = given_rule(&router, STATE_RULE, json!({ "state": [DEPLOYED] })).await;
    let nested_rule_arn = given_rule(
        &router,
        NESTED_RULE,
        json!({ "distribution": { "status": [DEPLOYED], "enabled": [true] } }),
    )
    .await;
    let (state_url, state_queue_arn) = given_queue(&router, STATE_QUEUE).await;
    let (nested_url, nested_queue_arn) = given_queue(&router, NESTED_QUEUE).await;
    allow_the_rule_to_send(&router, &state_url, &state_queue_arn, &state_rule_arn).await;
    allow_the_rule_to_send(&router, &nested_url, &nested_queue_arn, &nested_rule_arn).await;
    for (rule, queue) in [
        (STATE_RULE, &state_queue_arn),
        (NESTED_RULE, &nested_queue_arn),
    ] {
        let installed = events(
            &router,
            "setup",
            "PutTargets",
            &json!({
                "Rule": rule,
                "Targets": [{ "Id": "queue-target", "Arn": queue }],
            }),
        )
        .await;
        assert_eq!(
            installed["FailedEntryCount"],
            json!(0),
            "setup: the queue target of {rule:?} must be installed, got {installed}"
        );
    }

    // ONE publication carrying every row, so what splits them between the two queues is the
    // nested detail member alone.
    let entries: Vec<Value> = rows
        .iter()
        .map(|row| {
            json!({
                "Source": SOURCE,
                "DetailType": DETAIL_TYPE,
                "Detail": row.detail.to_string(),
            })
        })
        .collect();
    let published = events(
        &router,
        "publication",
        "PutEvents",
        &json!({ "Entries": entries }),
    )
    .await;
    assert_eq!(
        published["FailedEntryCount"],
        json!(0),
        "publication: every entry must be accepted, got {published}"
    );
    let answered: Vec<String> = published["Entries"]
        .as_array()
        .unwrap_or_else(|| panic!("publication: PutEvents reports no Entries, got {published}"))
        .iter()
        .map(|entry| {
            entry["EventId"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("publication: an accepted entry carries no EventId, got {entry}")
                })
                .to_string()
        })
        .collect();
    assert_eq!(
        answered.len(),
        rows.len(),
        "publication: one result entry per published entry, got {published}"
    );

    // What each queue holds: exactly the rows that rule matched, and no other.
    for (rule, url, matched) in [
        (
            STATE_RULE,
            &state_url,
            rows.iter().filter(|row| row.state_rule).collect::<Vec<_>>(),
        ),
        (
            NESTED_RULE,
            &nested_url,
            rows.iter().filter(|row| row.nested_rule).collect::<Vec<_>>(),
        ),
    ] {
        let mut owed: Vec<String> = matched
            .iter()
            .map(|row| row.marker.to_string())
            .collect::<Vec<_>>();
        owed.sort();
        let bodies = drain(&router, rule, url, owed.len()).await;
        let seen = markers(rule, &bodies);
        assert_eq!(
            seen, owed,
            "case {rule:?}: expected the queue to hold exactly the matched entries {owed:?}, got \
             {seen:?}"
        );
        // The envelope of every row that did arrive carries what was published for it, under
        // the id the publication answered.
        for body in &bodies {
            let envelope: Value = serde_json::from_str(body).expect("an envelope");
            let marker = envelope["detail"]["marker"].as_str().expect("a marker");
            let index = rows
                .iter()
                .position(|candidate| candidate.marker == marker)
                .unwrap_or_else(|| panic!("case {rule:?}: an unpublished marker {marker:?}"));
            let row = &rows[index];
            assert_eq!(
                envelope["source"],
                json!(SOURCE),
                "case {:?}: the envelope's source must be the published one, got {envelope}",
                row.case
            );
            assert_eq!(
                envelope["detail-type"],
                json!(DETAIL_TYPE),
                "case {:?}: the envelope's detail-type must be the published one, got {envelope}",
                row.case
            );
            assert_eq!(
                envelope["detail"], row.detail,
                "case {:?}: the envelope's detail must be the published document, got {envelope}",
                row.case
            );
            assert_eq!(
                envelope["id"],
                json!(answered[index]),
                "case {:?}: the envelope's id must be the EventId the publication answered, got \
                 {envelope}",
                row.case
            );
        }
    }
}
