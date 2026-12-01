// SPDX-License-Identifier: CC0-1.0

//! What a RUNNING EventBridge Pipe whose SOURCE is an Amazon SQS queue and whose TARGET is an
//! Amazon SNS topic MOVES, end to end over the wire.
//!
//! Four crates have to agree for the rule to hold — EventBridge Pipes runs the pipe, IAM holds
//! the role its stages act as, Amazon SQS holds the source it polls with no client action, and
//! Amazon SNS holds the topic the payloads are published to and fans each one out to its
//! subscriptions — so the suite lives here rather than in any one of them. Every call goes
//! through `MultiServiceRouter::dispatch`, the one path a socket-served request takes.
//!
//! RULE: a RUNNING pipe whose `Target` names a standard Amazon SNS topic publishes EACH event
//! its target stage was handed to that topic as one message, under the pipe's execution role
//! (`sns:Publish`), whose `Message` is the payload the stage was handed — what the target's
//! `InputTemplate` rendered from the record, or the source record envelope when the pipe
//! configures no template — and the source record then leaves the queue; a record the pipe's
//! `FilterCriteria` do not admit is consumed and never published. The topic then carries each
//! published message to its subscriptions, so a `RawMessageDelivery` queue subscriber receives
//! exactly that payload and a subscription whose `FilterPolicyScope` is `MessageBody` matches
//! its policy against it.
//!
//! Nothing here publishes anything on the topic: the only data-plane call a case makes is the
//! `SendMessage` that puts one message on the source queue. Every body read back off a
//! subscribed queue got there because the pipe published it, so a pipe that reports `RUNNING`
//! and publishes nothing leaves those queues empty and the case fails.
//!
//! The rows differ along what the rule generalises over: whether the target renders an
//! `InputTemplate` or hands the record envelope on, whether the pipe filters the records it
//! admits, and how many records one poll covers.
//!
//! The member names are the pipes model's own
//! (`smithy_query(query="shape", shape="PipeTargetParameters,PipeSourceSqsQueueParameters")`)
//! and the subscription attribute names are Amazon SNS'
//! (`smithy_query(query="doc", shape="SubscribeInput", member="Attributes")`).
//!
//! Every observation is one a client makes: `ReceiveMessage` on a subscribed queue,
//! `GetQueueAttributes` on the source, and `DescribePipe` for the state the pipe rests in.
//! Each wait is on a CONDITION with a generous deadline, and nothing below asserts on elapsed
//! time.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// The Region every call below is signed for, which is what each handler reads its Region
/// from.
const REGION: &str = "us-east-1";

/// The `CurrentState` a pipe that is moving records rests in.
const RUNNING: &str = "RUNNING";

/// How long work the pipe owes — settling into `RUNNING`, polling the record, publishing it
/// and the topic carrying it to its subscriptions — is given before a case fails. Far above
/// the data plane's own poll interval and the span a pipe takes to settle, so a case fails
/// only when the work did not happen at all and a loaded host does not make a slow pass look
/// like a missing one.
const BUDGET: Duration = Duration::from_secs(60);

/// How long an assertion that NOTHING more arrives watches for. Many times the poller's own
/// interval, so a pipe that was going to publish would have.
const QUIET: Duration = Duration::from_secs(3);

/// How often a queue or a pipe is looked at again while waiting for a condition.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The queue attributes that together say how many records the source still HOLDS: the ones
/// waiting on it plus the ones a consumer has taken and not deleted.
const HELD_ATTRIBUTES: [&str; 2] = [
    "ApproximateNumberOfMessages",
    "ApproximateNumberOfMessagesNotVisible",
];

/// The subscription attribute that makes a queue subscriber receive the PUBLISHED payload
/// itself rather than an Amazon SNS notification envelope wrapping it.
const RAW_MESSAGE_DELIVERY: &str = "RawMessageDelivery";

/// The two attributes a filtered subscription carries: the policy, and the part of the
/// message it is matched against.
const FILTER_POLICY: &str = "FilterPolicy";
/// See [`FILTER_POLICY`].
const FILTER_POLICY_SCOPE: &str = "FilterPolicyScope";

/// The `FilterPolicyScope` whose filtering reads the published BODY.
const MESSAGE_BODY_SCOPE: &str = "MessageBody";

/// Pipes, IAM, Amazon SQS and Amazon SNS on ONE engine, exactly as `core/router/src/lib.rs`
/// mounts them. Request authentication is off, as in every other suite here; the calls the
/// pipe's own stages make are signed either way (the credential scope is what routes them).
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_pipes_pipes::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_sns_amazonsimplenotificationservice::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in [`REGION`], which
/// is what routes the request. The signature is never checked: this router runs with request
/// authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/\
         aws4_request, SignedHeaders=host, \
         Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// One Amazon SQS call over its `awsJson1.0` wire, which must answer 200.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sqs.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("AmazonSQS.{operation}"))
        .header("authorization", authorization("sqs"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice::<Value>(&payload).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "case {case:?}: Amazon SQS {operation} answered {status} {parsed}"
    );
    parsed
}

/// One Amazon SNS call, which must answer 200: SNS speaks `awsQuery`, so its parameters travel
/// as a form body and its answer comes back as XML.
async fn sns(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version=2010-03-31");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sns.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("sns"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: Amazon SNS {action} answered {status}: {payload}"
    );
    payload
}

/// One IAM call, which must answer 200: IAM speaks `awsQuery` too.
async fn iam(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version=2010-05-08");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("iam.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("iam"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: IAM {action} answered {status}: {payload}"
    );
    payload
}

/// One EventBridge Pipes call over its `restJson1` wire, on the URI the operation's `@http`
/// binding declares (`POST /v1/pipes/{Name}`, `GET /v1/pipes/{Name}`).
async fn pipes(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body
        .map(|body| Bytes::from(body.to_string()))
        .unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", format!("pipes.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("pipes"))
        .body(payload)
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// A queue called `name`; answers its url and the ARN a pipe and a policy statement name it
/// by.
async fn given_queue(router: &MultiServiceRouter, case: &str, name: &str) -> (String, String) {
    let created = sqs(router, case, "CreateQueue", &json!({ "QueueName": name })).await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {created}"))
        .to_string();
    let attributes = sqs(
        router,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueArn in {attributes}"))
        .to_string();
    (url, arn)
}

/// A topic called `name`; answers the ARN a pipe names it by.
async fn given_topic(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let created = sns(router, case, "CreateTopic", &[("Name", name)]).await;
    element(&created, "TopicArn")
}

/// A queue subscribed to `topic` with raw message delivery, and the filter policy `policy`
/// matched against the published body when the case configures one; answers its url.
///
/// The queue's own policy grants the Amazon SNS service principal the `sqs:SendMessage` a
/// notification to it performs — the document AWS documents for a queue subscribed to a topic,
/// and what the delivery is decided by.
async fn given_subscribed_queue(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    topic: &str,
    policy: Option<&Value>,
) -> String {
    let (url, arn) = given_queue(router, case, name).await;
    let grant = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowSnsDelivery",
            "Effect": "Allow",
            "Principal": { "Service": "sns.amazonaws.com" },
            "Action": "sqs:SendMessage",
            "Resource": arn,
        }],
    })
    .to_string();
    sqs(
        router,
        case,
        "SetQueueAttributes",
        &json!({ "QueueUrl": url, "Attributes": { "Policy": grant } }),
    )
    .await;
    let policy = policy.map(Value::to_string);
    let mut params: Vec<(&str, &str)> = vec![
        ("TopicArn", topic),
        ("Protocol", "sqs"),
        ("Endpoint", &arn),
        ("Attributes.entry.1.key", RAW_MESSAGE_DELIVERY),
        ("Attributes.entry.1.value", "true"),
    ];
    if let Some(policy) = policy.as_deref() {
        params.push(("Attributes.entry.2.key", FILTER_POLICY));
        params.push(("Attributes.entry.2.value", policy));
        params.push(("Attributes.entry.3.key", FILTER_POLICY_SCOPE));
        params.push(("Attributes.entry.3.value", MESSAGE_BODY_SCOPE));
    }
    sns(router, case, "Subscribe", &params).await;
    url
}

/// A role trusting EventBridge Pipes — the service that acts as a pipe's `RoleArn` — carrying
/// `statements` as its one inline policy; answers the ARN IAM persisted.
async fn given_role(router: &MultiServiceRouter, case: &str, name: &str, statements: Value) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "pipes.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let created = iam(
        router,
        case,
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
    )
    .await;
    let arn = element(&created, "Arn");
    let document = json!({ "Version": "2012-10-17", "Statement": statements }).to_string();
    iam(
        router,
        case,
        "PutRolePolicy",
        &[
            ("RoleName", name),
            ("PolicyName", "move-records"),
            ("PolicyDocument", &document),
        ],
    )
    .await;
    arn
}

/// The statements a pipe's role needs to read `source_arn` and publish on `topic_arn`: the
/// calls the source stage makes on the queue, and the one the target stage makes on the topic.
fn statements_for(source_arn: &str, topic_arn: Option<&str>) -> Value {
    let mut statements = vec![json!({
        "Effect": "Allow",
        "Action": ["sqs:ReceiveMessage", "sqs:DeleteMessage", "sqs:GetQueueAttributes"],
        "Resource": source_arn,
    })];
    if let Some(topic_arn) = topic_arn {
        statements.push(json!({
            "Effect": "Allow",
            "Action": "sns:Publish",
            "Resource": topic_arn,
        }));
    }
    Value::Array(statements)
}

/// Wait until the pipe `name` reports it RUNS, which is the state it moves records in.
async fn wait_until_running(router: &MultiServiceRouter, case: &str, name: &str) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let (status, described) = pipes(router, "GET", &format!("/v1/pipes/{name}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribePipe answered {status} {described}"
        );
        if described["CurrentState"].as_str() == Some(RUNNING) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the pipe to reach {RUNNING}, got {described}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// `SendMessage` of `body` to the queue at `url`; answers the message id Amazon SQS minted.
async fn send(router: &MultiServiceRouter, case: &str, url: &str, body: &str) -> String {
    let sent = sqs(
        router,
        case,
        "SendMessage",
        &json!({ "QueueUrl": url, "MessageBody": body }),
    )
    .await;
    sent["MessageId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no MessageId in {sent}"))
        .to_string()
}

/// One `ReceiveMessage` of up to ten messages at `url`, as bodies.
async fn receive_now(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<String> {
    let answered = sqs(
        router,
        case,
        "ReceiveMessage",
        &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
    )
    .await;
    answered["Messages"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|message| message["Body"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// Every body the queue at `url` hands over, collected until there are at least `want` of them
/// or [`BUDGET`] has lapsed — a LOOK AGAIN until the condition holds, never a fixed pause.
async fn waited_for_bodies(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    want: usize,
) -> Vec<String> {
    let deadline = Instant::now() + BUDGET;
    let mut collected: Vec<String> = Vec::new();
    loop {
        collected.extend(receive_now(router, case, url).await);
        if collected.len() >= want || Instant::now() >= deadline {
            return collected;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Every body that arrives at `url` over the whole of [`QUIET`]: what a case reads to show
/// that nothing MORE was published.
async fn bodies_while_quiet(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<String> {
    let until = Instant::now() + QUIET;
    let mut collected: Vec<String> = Vec::new();
    while Instant::now() < until {
        collected.extend(receive_now(router, case, url).await);
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    collected
}

/// How many records the queue at `url` still holds: the visible ones plus the ones a consumer
/// has taken and not deleted.
async fn held_by(router: &MultiServiceRouter, case: &str, url: &str) -> i64 {
    let answered = sqs(
        router,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": HELD_ATTRIBUTES }),
    )
    .await;
    HELD_ATTRIBUTES
        .iter()
        .map(|attribute| {
            answered["Attributes"][*attribute]
                .as_str()
                .and_then(|count| count.parse::<i64>().ok())
                .unwrap_or_default()
        })
        .sum()
}

/// Wait until the queue at `url` holds nothing, and answer what the last read said.
async fn waited_until_drained(router: &MultiServiceRouter, case: &str, url: &str) -> i64 {
    let deadline = Instant::now() + BUDGET;
    loop {
        let held = held_by(router, case, url).await;
        if held == 0 || Instant::now() >= deadline {
            return held;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// One payload in a form two of them can be compared by: the JSON it spells with every
/// object's members in name order, or the text it is when it spells no JSON. A render is
/// asserted on the VALUE it carries and not on the byte order a serializer chose for it.
fn canonical(payload: &str) -> String {
    match serde_json::from_str::<Value>(payload) {
        Ok(value) => ordered(&value).to_string(),
        Err(_) => payload.to_string(),
    }
}

/// `value` with the members of every object it holds in name order.
fn ordered(value: &Value) -> Value {
    match value {
        Value::Object(members) => {
            let mut names: Vec<&String> = members.keys().collect();
            names.sort();
            let mut rebuilt = serde_json::Map::new();
            for name in names {
                rebuilt.insert(
                    name.clone(),
                    ordered(members.get(name).unwrap_or(&Value::Null)),
                );
            }
            Value::Object(rebuilt)
        }
        Value::Array(items) => Value::Array(items.iter().map(ordered).collect()),
        other => other.clone(),
    }
}

/// The `InputTemplate` the rows below render with, written as a client writes one: the
/// placeholders stand where a JSON value stands, so the render carries the record's own values
/// and nothing of the envelope.
const TEMPLATE: &str = r#"{"tier": <$.body.tier>, "id": <$.body.id>}"#;

/// What a subscribed queue must receive for ONE source record.
enum Expect {
    /// The record envelope itself, for a pipe that configures no `InputTemplate`: asserted
    /// member by member rather than byte for byte, because the envelope carries values Amazon
    /// SQS minted.
    Envelope,
    /// Exactly this payload, as the target's `InputTemplate` rendered it.
    Rendered(&'static str),
    /// Nothing at all: the pipe's `FilterCriteria` do not admit the record, so it is consumed
    /// and never published.
    Nothing,
}

/// One source record a row sends, and what the topic's subscriber must receive for it.
struct Record {
    /// The `MessageBody` sent to the source queue.
    body: &'static str,
    /// A text that occurs in the payload the subscriber must receive for THIS record and in no
    /// other of the row, which is what tells the row's publications apart.
    marker: &'static str,
    expect: Expect,
}

/// One row of the table: the target parameters the pipe publishes under, the pattern it admits
/// records by, how many records one poll covers, and the records it moves.
struct Row {
    case: &'static str,
    /// `TargetParameters` as the pipe carries them, or `None` for a pipe that carries none.
    parameters: Option<&'static str>,
    /// The one `FilterCriteria` pattern, or `None` for a pipe that filters nothing.
    pattern: Option<&'static str>,
    /// `BatchSize`: how many records one poll takes.
    batch_size: usize,
    records: &'static [Record],
}

/// RULE: a RUNNING pipe whose `Target` names a standard Amazon SNS topic publishes each event
/// its target stage was handed as ONE message to that topic — the `InputTemplate`'s render, or
/// the record envelope when the pipe configures no template — a record its `FilterCriteria` do
/// not admit is consumed and never published, and the delivered records leave the source
/// queue. A `RawMessageDelivery` queue subscribed to the topic receives exactly the published
/// payload.
///
/// The rows differ along what the rule generalises over: whether the target renders a template
/// or hands the envelope on, whether the pipe filters, and how many records one poll covers.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_sqs_sourced_pipe_publishes_each_admitted_record_to_its_sns_topic_target() {
    let rows: &[Row] = &[
        Row {
            case: "a-rendered-input-template",
            parameters: Some(TEMPLATE),
            pattern: None,
            batch_size: 1,
            records: &[
                Record {
                    body: r#"{"tier": "gold", "id": "rendered-gold"}"#,
                    marker: "rendered-gold",
                    expect: Expect::Rendered(r#"{"tier": "gold", "id": "rendered-gold"}"#),
                },
                Record {
                    body: r#"{"tier": "silver", "id": "rendered-silver"}"#,
                    marker: "rendered-silver",
                    expect: Expect::Rendered(r#"{"tier": "silver", "id": "rendered-silver"}"#),
                },
            ],
        },
        Row {
            case: "no-input-template-at-all",
            parameters: None,
            pattern: None,
            batch_size: 1,
            records: &[Record {
                body: r#"{"tier": "gold", "id": "envelope-gold"}"#,
                marker: "envelope-gold",
                expect: Expect::Envelope,
            }],
        },
        Row {
            // The shape the recorded client drives: the filter decides which records are
            // published at all, and the template decides what each published message carries.
            case: "filter-criteria-admitting-one-record",
            parameters: Some(TEMPLATE),
            pattern: Some(r#"{"body": {"tier": ["gold"]}}"#),
            batch_size: 1,
            records: &[
                Record {
                    body: r#"{"tier": "gold", "id": "filtered-gold"}"#,
                    marker: "filtered-gold",
                    expect: Expect::Rendered(r#"{"tier": "gold", "id": "filtered-gold"}"#),
                },
                Record {
                    body: r#"{"tier": "silver", "id": "filtered-silver"}"#,
                    marker: "filtered-silver",
                    expect: Expect::Nothing,
                },
            ],
        },
        Row {
            // One poll covering both records: `Publish` takes one message per call, so the
            // batch becomes two publications and never one message holding an array.
            case: "a-batch-covering-two-records",
            parameters: Some(TEMPLATE),
            pattern: None,
            batch_size: 2,
            records: &[
                Record {
                    body: r#"{"tier": "gold", "id": "batched-gold"}"#,
                    marker: "batched-gold",
                    expect: Expect::Rendered(r#"{"tier": "gold", "id": "batched-gold"}"#),
                },
                Record {
                    body: r#"{"tier": "silver", "id": "batched-silver"}"#,
                    marker: "batched-silver",
                    expect: Expect::Rendered(r#"{"tier": "silver", "id": "batched-silver"}"#),
                },
            ],
        },
    ];

    for row in rows {
        let case = row.case;
        let router = emulator();
        let (source_url, source_arn) = given_queue(&router, case, &format!("{case}-src")).await;
        let topic_arn = given_topic(&router, case, &format!("{case}-topic")).await;
        let sink_url =
            given_subscribed_queue(&router, case, &format!("{case}-sink"), &topic_arn, None).await;
        let role = given_role(
            &router,
            case,
            &format!("{case}-role"),
            statements_for(&source_arn, Some(&topic_arn)),
        )
        .await;

        // `FilterCriteria` is a member of `PipeSourceParameters` itself, beside the per-source
        // parameters shape (`smithy_query(query="shape", shape="PipeSourceParameters")`).
        let mut source_parameters = json!({
            "SqsQueueParameters": { "BatchSize": row.batch_size },
        });
        if let Some(pattern) = row.pattern {
            source_parameters["FilterCriteria"] = json!({ "Filters": [{ "Pattern": pattern }] });
        }
        let mut body = json!({
            "Source": source_arn,
            "Target": topic_arn,
            "RoleArn": role,
            "DesiredState": RUNNING,
            "SourceParameters": source_parameters,
        });
        if let Some(template) = row.parameters {
            body["TargetParameters"] = json!({ "InputTemplate": template });
        }
        let (status, created) = pipes(&router, "POST", &format!("/v1/pipes/{case}"), Some(body)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreatePipe answered {status} {created}"
        );
        wait_until_running(&router, case, case).await;

        // The one data-plane call of the row: everything the subscriber holds, the pipe
        // published.
        let mut sent_ids: Vec<String> = Vec::new();
        for record in row.records {
            sent_ids.push(send(&router, case, &source_url, record.body).await);
        }

        let want = row
            .records
            .iter()
            .filter(|record| !matches!(record.expect, Expect::Nothing))
            .count();
        let mut published = waited_for_bodies(&router, case, &sink_url, want).await;
        // Nothing MORE: a record the filter dropped must not arrive late either.
        published.extend(bodies_while_quiet(&router, case, &sink_url).await);
        assert_eq!(
            published.len(),
            want,
            "case {case:?}: expected one published message per admitted record, got {published:?}"
        );

        for (record, sent_id) in row.records.iter().zip(&sent_ids) {
            let carried: Vec<&String> = published
                .iter()
                .filter(|body| body.contains(record.marker))
                .collect();
            match record.expect {
                Expect::Nothing => assert!(
                    carried.is_empty(),
                    "case {case:?}: expected nothing published for the record {:?} the filter \
                     does not admit, got {carried:?}",
                    record.marker
                ),
                Expect::Rendered(rendered) => {
                    assert_eq!(
                        carried.len(),
                        1,
                        "case {case:?}: expected exactly one publication carrying {:?}, got \
                         {carried:?}",
                        record.marker
                    );
                    assert_eq!(
                        canonical(carried[0]),
                        canonical(rendered),
                        "case {case:?}: expected the template's render as the published \
                         message, got {:?}",
                        carried[0]
                    );
                }
                Expect::Envelope => {
                    assert_eq!(
                        carried.len(),
                        1,
                        "case {case:?}: expected exactly one publication carrying {:?}, got \
                         {carried:?}",
                        record.marker
                    );
                    let envelope: Value =
                        serde_json::from_str(carried[0]).unwrap_or_else(|error| {
                            panic!(
                                "case {case:?}: a published message is not JSON ({error}): {:?}",
                                carried[0]
                            )
                        });
                    assert_eq!(
                        envelope["body"].as_str(),
                        Some(record.body),
                        "case {case:?}: expected the record's body as sent, got {envelope}"
                    );
                    assert_eq!(
                        envelope["messageId"].as_str(),
                        Some(sent_id.as_str()),
                        "case {case:?}: expected the record's own message id, got {envelope}"
                    );
                    assert_eq!(
                        envelope["eventSourceARN"].as_str(),
                        Some(source_arn.as_str()),
                        "case {case:?}: expected the source the record came off, got {envelope}"
                    );
                }
            }
        }

        let left = waited_until_drained(&router, case, &source_url).await;
        assert_eq!(
            left, 0,
            "case {case:?}: expected every record the pipe decided about to leave the source, \
             it holds {left}"
        );
    }
}

/// RULE: what a subscription whose `FilterPolicyScope` is `MessageBody` matches its policy
/// against is the payload the pipe PUBLISHED — the `InputTemplate`'s render — and not the
/// source record, so a policy naming a property of the rendering withholds the records that
/// render another value and admits the ones that render that one, while an unfiltered
/// subscription of the same topic receives every published message.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_body_filter_policy_matches_the_rendering_the_pipe_published() {
    let case = "a-body-filter-policy-over-the-rendering";
    let router = emulator();
    let (source_url, source_arn) = given_queue(&router, case, "body-policy-src").await;
    let topic_arn = given_topic(&router, case, "body-policy-topic").await;
    let every_url =
        given_subscribed_queue(&router, case, "body-policy-every", &topic_arn, None).await;
    let gold_url = given_subscribed_queue(
        &router,
        case,
        "body-policy-gold",
        &topic_arn,
        Some(&json!({ "tier": ["gold"] })),
    )
    .await;
    let role = given_role(
        &router,
        case,
        "body-policy-role",
        statements_for(&source_arn, Some(&topic_arn)),
    )
    .await;

    let (status, created) = pipes(
        &router,
        "POST",
        "/v1/pipes/body-policy-pipe",
        Some(json!({
            "Source": source_arn,
            "Target": topic_arn,
            "RoleArn": role,
            "DesiredState": RUNNING,
            "SourceParameters": { "SqsQueueParameters": { "BatchSize": 1 } },
            "TargetParameters": { "InputTemplate": TEMPLATE },
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreatePipe answered {status} {created}"
    );
    wait_until_running(&router, case, "body-policy-pipe").await;

    // (the record sent, the rendering it publishes, whether the filtered subscription takes it)
    let rows: [(&str, &str, bool); 3] = [
        (
            r#"{"tier": "gold", "id": "policy-gold"}"#,
            r#"{"tier": "gold", "id": "policy-gold"}"#,
            true,
        ),
        (
            r#"{"tier": "silver", "id": "policy-silver"}"#,
            r#"{"tier": "silver", "id": "policy-silver"}"#,
            false,
        ),
        (
            r#"{"tier": "gold", "id": "policy-gold-again"}"#,
            r#"{"tier": "gold", "id": "policy-gold-again"}"#,
            true,
        ),
    ];
    for (body, _, _) in rows {
        send(&router, case, &source_url, body).await;
    }

    // Every subscription of the topic receives every published message when it filters
    // nothing, which is what makes the filtered queue's contents the POLICY's doing.
    let mut everywhere = waited_for_bodies(&router, case, &every_url, rows.len()).await;
    everywhere.extend(bodies_while_quiet(&router, case, &every_url).await);
    let seen: Vec<String> = everywhere.iter().map(|body| canonical(body)).collect();
    for (_, rendered, _) in rows {
        assert!(
            seen.contains(&canonical(rendered)),
            "case {case:?}: expected the unfiltered subscription to receive {rendered:?}, got \
             {seen:?}"
        );
    }
    assert_eq!(
        seen.len(),
        rows.len(),
        "case {case:?}: expected one published message per record, got {seen:?}"
    );

    let admitted = rows.iter().filter(|(_, _, taken)| *taken).count();
    let mut filtered = waited_for_bodies(&router, case, &gold_url, admitted).await;
    filtered.extend(bodies_while_quiet(&router, case, &gold_url).await);
    let held: Vec<String> = filtered.iter().map(|body| canonical(body)).collect();
    assert_eq!(
        held.len(),
        admitted,
        "case {case:?}: expected only the renderings the policy matches, got {held:?}"
    );
    for (_, rendered, taken) in rows {
        assert_eq!(
            held.contains(&canonical(rendered)),
            taken,
            "case {case:?}: expected taken={taken} for {rendered:?}, got {held:?}"
        );
    }

    let left = waited_until_drained(&router, case, &source_url).await;
    assert_eq!(
        left, 0,
        "case {case:?}: expected every published record to leave the source, it holds {left}"
    );
}

/// RULE: the publication is made AS THE PIPE'S EXECUTION ROLE, so a role that may not call
/// `sns:Publish` on the configured topic is a message that is never published — and the record
/// stays on its source, to be handed over again once the grant is in force.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_role_without_sns_publish_publishes_nothing_and_leaves_the_record() {
    let case = "a-role-granted-the-source-reads-and-nothing-on-the-topic";
    let router = emulator();
    let (source_url, source_arn) = given_queue(&router, case, "withheld-src").await;
    let topic_arn = given_topic(&router, case, "withheld-topic").await;
    let sink_url = given_subscribed_queue(&router, case, "withheld-sink", &topic_arn, None).await;
    let role = given_role(
        &router,
        case,
        "withheld-role",
        statements_for(&source_arn, None),
    )
    .await;

    let (status, created) = pipes(
        &router,
        "POST",
        "/v1/pipes/withheld-pipe",
        Some(json!({
            "Source": source_arn,
            "Target": topic_arn,
            "RoleArn": role,
            "DesiredState": RUNNING,
            "SourceParameters": { "SqsQueueParameters": { "BatchSize": 1 } },
            "TargetParameters": { "InputTemplate": TEMPLATE },
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreatePipe answered {status} {created}"
    );
    wait_until_running(&router, case, "withheld-pipe").await;

    send(
        &router,
        case,
        &source_url,
        r#"{"tier": "gold", "id": "withheld"}"#,
    )
    .await;

    let published = bodies_while_quiet(&router, case, &sink_url).await;
    assert!(
        published.is_empty(),
        "case {case:?}: expected nothing published while the role may not publish, got \
         {published:?}"
    );
    let held = held_by(&router, case, &source_url).await;
    assert_eq!(
        held, 1,
        "case {case:?}: expected the withheld record left on the source, it holds {held}"
    );
}
