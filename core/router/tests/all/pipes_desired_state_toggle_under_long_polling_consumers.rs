// SPDX-License-Identifier: CC0-1.0

//! The `UpdatePipe(DesiredState)` run/stop toggle as a LONG-POLLING client observes it.
//!
//! RULE: **a pipe consumes its Amazon SQS source only while its own record rests in `RUNNING`, so
//! `UpdatePipe`'s `DesiredState` is a hard gate on the data plane: while the record rests
//! `STOPPED` every record sent to the source is left WAITING on it (available and counted, never
//! consumed) and no target delivery is made, and the first moment the record rests `RUNNING` again
//! the whole backlog that accumulated is delivered, each payload as its producer sent it.** The
//! gate is the record's own state and not which call moved it, and a client that watches its
//! queues with LONG POLLS — "the duration (in seconds) for which the call waits for a message to
//! arrive in the queue before returning. If a message is available, the call returns sooner than
//! `WaitTimeSeconds`" (`ReceiveMessageRequest$WaitTimeSeconds`) — observes exactly that: a long
//! poll held over the stopped span answers nothing, and one held over the resume answers the
//! withheld payload.
//!
//! Three crates have to agree for that to hold — EventBridge Pipes runs the pipe, Amazon SQS holds
//! both queues and decides each long poll, IAM holds the role whose policies admit every stage's
//! call — so the suite lives here rather than in any one of them. The harness that stands those
//! three up and speaks their three wires is shared from here with the sibling suite that watches
//! the same toggle through repeated reads of the pipe's own record
//! (`core/router/tests/all/pipes_stopped_pipe_holds_its_state_under_repeated_reads.rs`), so one
//! client of these services is written once.
//!
//! What is new here is the CONSUMER: the suites that already span this toggle
//! (`services/service-com-amazonaws-pipes-pipes/tests/all/pipe_desired_state.rs`, and
//! `core/router/tests/all/pipes_desired_state_toggle_on_a_started_emulator.rs` on the emulator a
//! client starts) read their queues with receives that answer at once, so neither says what a
//! client whose every read is a long poll is told. That is what a client of this toggle actually
//! does — it waits on the queue rather than spinning on it — and it is the one observation that
//! distinguishes a pipe that withholds a record from a pipe whose delivery is merely late: a long
//! poll outstanding across the stopped span has to come back EMPTY while the source still counts
//! the record, and a long poll outstanding across the resume has to come back with it.
//!
//! The rows differ along what the rule generalises over: the `BatchSize` the poll runs under, how
//! many records the stop withholds, the spelling of the payload each carries, and how long the
//! client's own long polls wait. Every wait below is on a CONDITION with a generous deadline, and
//! nothing asserts on elapsed time.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{form_encode, opt_element};

/// The Region every call below is signed for, which is what each handler reads its Region from.
pub(crate) const REGION: &str = "us-east-1";

/// The `PipeState` the pipe rests in under each `DesiredState`, and the `RequestedPipeState`
/// values `UpdatePipe` asks for — `RUNNING` and `STOPPED`, the two values of that enum.
pub(crate) const RUNNING: &str = "RUNNING";
pub(crate) const STOPPED: &str = "STOPPED";

/// How long work the pipe does on its own is given before a case fails. Far above the data plane's
/// own poll interval and the span a pipe takes to settle, so a case fails only when the pipe did
/// not do the work at all. Nothing is asserted about how much of it is used.
pub(crate) const BUDGET: Duration = Duration::from_secs(60);

/// How long the pipe is left RESTING in `STOPPED` before it is resumed, and how long the target is
/// watched over that span. Long enough to cover a whole long poll of the client plus the span the
/// pipe's own state moves take, so a delivery that was going to be made would have been.
const REST: Duration = Duration::from_secs(3);

/// How often a pipe is looked at again while waiting for a state it is moving towards.
pub(crate) const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// `TargetParameters.InputTemplate`: the one placeholder that selects the record's payload as a
/// whole, so a delivery carries the producer's own text and can be attributed to its record.
pub(crate) const BODY_TEMPLATE: &str = "<$.body>";

/// The calls an Amazon SQS source's stage makes on the SOURCE, and the one a target's stage makes
/// on the TARGET. Source: AWS's documented required permissions for an Amazon SQS pipe source.
pub(crate) const RECEIVE: &str = "sqs:ReceiveMessage";
pub(crate) const DELETE: &str = "sqs:DeleteMessage";
pub(crate) const GET_ATTRIBUTES: &str = "sqs:GetQueueAttributes";
pub(crate) const SEND: &str = "sqs:SendMessage";

/// "ApproximateNumberOfMessages — the approximate number of messages available for retrieval from
/// the queue" (`GetQueueAttributes$AttributeNames`): what a record no consumer has taken is
/// counted in, which is where a record a stopped pipe withheld has to be.
pub(crate) const AVAILABLE: &str = "ApproximateNumberOfMessages";

/// "ApproximateNumberOfMessagesNotVisible — the approximate number of messages that are in
/// flight": the records a consumer has taken and not deleted. A stopped pipe takes none, so this
/// stays at zero over the whole stopped span.
pub(crate) const IN_FLIGHT: &str = "ApproximateNumberOfMessagesNotVisible";

/// One row of the toggle table.
struct Row {
    case: &'static str,
    /// `BatchSize` for the pipe's `SqsQueueParameters`, or `None` for a pipe whose source
    /// parameters name none and that polls with the value its source type supplies.
    batch_size: Option<i64>,
    /// `MaximumBatchingWindowInSeconds`, or `None` for a poll that waits for nothing.
    window_seconds: Option<i64>,
    /// How long each of this row's own receives waits for a message before returning. Inside
    /// `ReceiveMessageRequest$WaitTimeSeconds`' documented range ("an integer from 0 to 20"), and
    /// never longer than [`REST`], so a poll held over the stopped span closes inside it.
    long_poll_seconds: i64,
    /// The payloads this row withholds, as the producer's own text.
    withheld: &'static [&'static str],
}

/// RULE: see the module docs — the stop withholds every record sent while the pipe's record rests
/// `STOPPED`, leaving each one available and counted on the source with nothing in flight, and the
/// resume delivers the whole backlog, each payload byte for byte, to a client whose every read of
/// either queue is a long poll.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn update_pipe_desired_state_withholds_then_delivers_to_a_long_polling_consumer() {
    let rows = [
        Row {
            // One record per batch, one record withheld, and the shortest long poll: the case the
            // run/stop toggle is usually driven as.
            case: "batch-of-one-one-withheld-json-document",
            batch_size: Some(1),
            window_seconds: None,
            long_poll_seconds: 1,
            withheld: &[r#"{"marker": "withheld", "amount": 1.50}"#],
        },
        Row {
            // A backlog larger than one, a batch that collects several records and a window that
            // keeps a poll open: the resume has to move all of them.
            case: "batch-of-three-with-a-window-three-withheld-texts",
            batch_size: Some(3),
            window_seconds: Some(1),
            long_poll_seconds: 2,
            withheld: &["plain text, not a document", "second  held  body", "third"],
        },
        Row {
            // The parameters' own default batch size, and payloads whose text a round trip would
            // re-spell, so a delivery that carries the producer's bytes is told from one that
            // carries a re-serialisation.
            case: "default-batching-parameters-two-withheld-spellings",
            batch_size: None,
            window_seconds: None,
            long_poll_seconds: 1,
            withheld: &["{\n  \"marker\": \"withheld\",\n  \"amount\": 2.00\n}", "  "],
        },
    ];

    for row in &rows {
        run_row(row).await;
    }
}

/// Keep the table honest: every row is driven by this one body.
async fn run_row(row: &Row) {
    let case = row.case;
    let router = emulator();
    let (source_url, source_arn) = given_queue(&router, case, &format!("{case}-src")).await;
    let (target_url, target_arn) = given_queue(&router, case, &format!("{case}-tgt")).await;
    let role_arn = given_role(
        &router,
        case,
        &format!("{case}-role"),
        json!([
            {
                "Effect": "Allow",
                "Action": [RECEIVE, DELETE, GET_ATTRIBUTES],
                "Resource": source_arn,
            },
            { "Effect": "Allow", "Action": SEND, "Resource": target_arn },
        ]),
    )
    .await;
    given_pipe(&router, row, &source_arn, &target_arn, &role_arn).await;
    let state = wait_for_state(&router, case, RUNNING).await;
    assert_eq!(
        state, RUNNING,
        "case {case:?}: expected the pipe to come to rest in {RUNNING}, it reports {state:?}"
    );

    // The control: while its record rests RUNNING the pipe does move a record, and a long-polling
    // client is the one that receives it — so a row that sees nothing delivered later sees it
    // because the pipe was stopped and not because a long poll cannot be answered.
    let control = r#"{"marker": "control"}"#;
    send(&router, case, &source_url, control).await;
    let delivered = long_poll_at_least(&router, case, &target_url, row, 1).await;
    assert_eq!(
        delivered,
        BTreeSet::from([control.to_string()]),
        "case {case:?}: expected a long poll of the target to answer the running pipe's delivery \
         of {control:?}, it answered {delivered:?}"
    );

    // Stopped through UpdatePipe's own DesiredState, which is what a client that declares the
    // state rather than calling StopPipe sends.
    let stopped = update(&router, case, &role_arn, STOPPED).await;
    assert_eq!(
        stopped["DesiredState"].as_str(),
        Some(STOPPED),
        "case {case:?}: UpdatePipe must echo the DesiredState it was asked for, got {stopped}"
    );
    let state = wait_for_state(&router, case, STOPPED).await;
    assert_eq!(
        state, STOPPED,
        "case {case:?}: expected the pipe to come to rest in {STOPPED}, it reports {state:?}"
    );

    // The records sent while it rests there, watched over a whole span of long polls: nothing is
    // delivered, nothing is taken, and the pipe HOLDS the state it was put in.
    for body in row.withheld {
        send(&router, case, &source_url, body).await;
    }
    let (arrived, readings) = while_resting(&router, case, &target_url, &source_url, row).await;
    assert!(
        arrived.is_empty(),
        "case {case:?}: expected a pipe stopped through UpdatePipe to deliver nothing to a long \
         poll held over the stopped span, it delivered {arrived:?}"
    );
    // The withholding has to HOLD, not just be reached: a single reading saying the pipe took
    // one of those records out of the source fails the case, because a record taken is a record
    // the stop did not withhold even if nothing was delivered.
    let held = i64::try_from(row.withheld.len()).unwrap_or_default();
    for (available, in_flight) in &readings {
        assert_eq!(
            (*available, *in_flight),
            (held, 0),
            "case {case:?}: expected every withheld record to stay available and counted on the \
             source ({AVAILABLE} {held}, {IN_FLIGHT} 0), one reading said ({available}, \
             {in_flight}); every reading: {readings:?}"
        );
    }
    let described = describe(&router, case).await;
    assert_eq!(
        (
            described["CurrentState"].as_str(),
            described["DesiredState"].as_str()
        ),
        (Some(STOPPED), Some(STOPPED)),
        "case {case:?}: expected the stopped pipe to hold both states {STOPPED} over the span it \
         withheld those records, it reports {described}"
    );

    // And back: the same member resumes the pipe, and the long poll held across the resume is
    // answered with the whole backlog, each payload as its producer sent it.
    let resumed = update(&router, case, &role_arn, RUNNING).await;
    assert_eq!(
        resumed["DesiredState"].as_str(),
        Some(RUNNING),
        "case {case:?}: UpdatePipe must echo the DesiredState it was asked for, got {resumed}"
    );
    let state = wait_for_state(&router, case, RUNNING).await;
    assert_eq!(
        state, RUNNING,
        "case {case:?}: expected the resumed pipe to come to rest in {RUNNING}, it reports \
         {state:?}"
    );
    let wanted: BTreeSet<String> = row.withheld.iter().map(|body| body.to_string()).collect();
    let drained = long_poll_at_least(&router, case, &target_url, row, wanted.len()).await;
    assert_eq!(
        drained, wanted,
        "case {case:?}: expected the resumed pipe to deliver the whole withheld backlog \
         {wanted:?} byte for byte, a long poll of the target answered {drained:?}"
    );

    // What it delivered it consumed: the source is left holding nothing at all.
    let left = wait_for_held(&router, case, &source_url, 0).await;
    assert_eq!(
        left, 0,
        "case {case:?}: expected the delivered backlog to be deleted from the source, it still \
         holds {left}"
    );
}

/// Pipes, Amazon SQS and IAM on ONE engine, exactly as `core/router/src/lib.rs` mounts them.
pub(crate) fn emulator() -> MultiServiceRouter {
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
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in [`REGION`], which is
/// what routes the request. The signature is never checked: this router runs with request
/// authentication off.
pub(crate) fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// One Amazon SQS call over its `awsJson1.0` wire.
pub(crate) async fn sqs(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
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
    (status, parsed)
}

/// One EventBridge Pipes call over its `restJson1` wire, on the URI the operation's `@http`
/// binding declares for ONE pipe (`/v1/pipes/{Name}`).
pub(crate) async fn pipes(
    router: &MultiServiceRouter,
    method: &str,
    name: &str,
    body: Option<Value>,
) -> (u16, Value) {
    pipes_at(router, method, &format!("/v1/pipes/{name}"), body).await
}

/// [`pipes`] for an operation whose `@http` binding is not one pipe's path: the URI is passed
/// whole, so a suite reading the collection (`/v1/pipes`) can carry the `@httpQuery` members that
/// select what it lists.
pub(crate) async fn pipes_at(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body
        .map(|body| Bytes::from(body.to_string()))
        .unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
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

/// One IAM call: IAM speaks `awsQuery`, so its parameters travel as a form body and its answer
/// comes back as XML.
pub(crate) async fn iam(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(&str, &str)],
) -> (u16, String) {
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
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// A queue called `name`, answered with its url and the ARN a pipe and a policy statement name it
/// by.
pub(crate) async fn given_queue(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
) -> (String, String) {
    let (status, created) = sqs(router, "CreateQueue", &json!({ "QueueName": name })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateQueue {name:?} answered {status} {created}"
    );
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {created}"))
        .to_string();
    let (status, attributes) = sqs(
        router,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetQueueAttributes answered {status} {attributes}"
    );
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueArn in {attributes}"))
        .to_string();
    (url, arn)
}

/// A role trusting EventBridge Pipes — the service that acts as a pipe's `RoleArn` — carrying
/// `statements` as its one inline policy. Answered with the ARN IAM persisted.
pub(crate) async fn given_role(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    statements: Value,
) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "pipes.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let (status, created) = iam(
        router,
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateRole answered {status} {created}"
    );
    let arn =
        opt_element(&created, "Arn").unwrap_or_else(|| panic!("case {case:?}: no Arn in {created}"));
    let document = json!({ "Version": "2012-10-17", "Statement": statements }).to_string();
    let (status, written) = iam(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", name),
            ("PolicyName", "move-records"),
            ("PolicyDocument", &document),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutRolePolicy answered {status} {written}"
    );
    arn
}

/// The pipe of one row: from its source to its target under `role_arn`, polling with the row's own
/// batching parameters and delivering each record's own payload.
async fn given_pipe(
    router: &MultiServiceRouter,
    row: &Row,
    source_arn: &str,
    target_arn: &str,
    role_arn: &str,
) {
    let mut queue_parameters = serde_json::Map::new();
    if let Some(batch_size) = row.batch_size {
        queue_parameters.insert("BatchSize".to_string(), json!(batch_size));
    }
    if let Some(window_seconds) = row.window_seconds {
        queue_parameters.insert(
            "MaximumBatchingWindowInSeconds".to_string(),
            json!(window_seconds),
        );
    }
    let body = json!({
        "Source": source_arn,
        "Target": target_arn,
        "RoleArn": role_arn,
        "DesiredState": RUNNING,
        "SourceParameters": { "SqsQueueParameters": Value::Object(queue_parameters) },
        "TargetParameters": { "InputTemplate": BODY_TEMPLATE },
    });
    let (status, created) = pipes(router, "POST", row.case, Some(body)).await;
    assert_eq!(
        status, 200,
        "case {:?}: CreatePipe answered {status} {created}",
        row.case
    );
}

/// `UpdatePipe` carrying the state the caller wants the pipe in — and `RoleArn`, which the request
/// requires — which is how a client that declares `DesiredState` toggles a pipe.
pub(crate) async fn update(
    router: &MultiServiceRouter,
    case: &str,
    role_arn: &str,
    desired_state: &str,
) -> Value {
    let body = json!({ "RoleArn": role_arn, "DesiredState": desired_state });
    let (status, updated) = pipes(router, "PUT", case, Some(body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: UpdatePipe({desired_state}) answered {status} {updated}"
    );
    updated
}

/// What `DescribePipe` reports about the pipe of this case right now.
pub(crate) async fn describe(router: &MultiServiceRouter, case: &str) -> Value {
    let (status, described) = pipes(router, "GET", case, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribePipe answered {status} {described}"
    );
    described
}

/// The `CurrentState` the pipe of this case reports once it is `want`, or whatever it reported
/// last when [`BUDGET`] lapses first.
pub(crate) async fn wait_for_state(router: &MultiServiceRouter, case: &str, want: &str) -> String {
    let deadline = Instant::now() + BUDGET;
    loop {
        let described = describe(router, case).await;
        let state = described["CurrentState"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if state == want || Instant::now() >= deadline {
            return state;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// `SendMessage` of `body` to the queue at `url`.
pub(crate) async fn send(router: &MultiServiceRouter, case: &str, url: &str, body: &str) {
    let (status, sent) = sqs(
        router,
        "SendMessage",
        &json!({ "QueueUrl": url, "MessageBody": body }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: SendMessage answered {status} {sent}"
    );
}

/// ONE long poll of the queue at `url` — a receive that waits this row's own `WaitTimeSeconds` for
/// a message rather than answering at once — with every message it answers DELETED, so a later
/// poll does not count a delivery twice.
async fn long_poll(router: &MultiServiceRouter, case: &str, url: &str, row: &Row) -> Vec<String> {
    let (status, received) = sqs(
        router,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "WaitTimeSeconds": row.long_poll_seconds,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ReceiveMessage answered {status} {received}"
    );
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut bodies = Vec::new();
    for message in &messages {
        bodies.push(message["Body"].as_str().unwrap_or_default().to_string());
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            let (status, deleted) = sqs(
                router,
                "DeleteMessage",
                &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: DeleteMessage answered {status} {deleted}"
            );
        }
    }
    bodies
}

/// Everything long polls of the queue at `url` answer until there are at least `want` bodies, or
/// until [`BUDGET`] lapses.
async fn long_poll_at_least(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    row: &Row,
    want: usize,
) -> BTreeSet<String> {
    let deadline = Instant::now() + BUDGET;
    let mut collected: BTreeSet<String> = BTreeSet::new();
    loop {
        collected.extend(long_poll(router, case, url, row).await);
        if collected.len() >= want || Instant::now() >= deadline {
            return collected;
        }
    }
}

/// What a client watching BOTH queues sees over the whole of [`REST`]: everything back-to-back
/// long polls of the target answer — which is how it watches for a delivery it expects not to be
/// made — and every reading of the source's two counts taken between them.
async fn while_resting(
    router: &MultiServiceRouter,
    case: &str,
    target_url: &str,
    source_url: &str,
    row: &Row,
) -> (BTreeSet<String>, Vec<(i64, i64)>) {
    let until = Instant::now() + REST;
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut readings = Vec::new();
    while Instant::now() < until {
        seen.extend(long_poll(router, case, target_url, row).await);
        readings.push(counts(router, case, source_url).await);
    }
    (seen, readings)
}

/// One attribute of the queue at `url`, as the count `GetQueueAttributes` reports for it.
pub(crate) async fn count(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    attribute: &str,
) -> i64 {
    let (status, answered) = sqs(
        router,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": [attribute] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetQueueAttributes answered {status} {answered}"
    );
    answered["Attributes"][attribute]
        .as_str()
        .unwrap_or_default()
        .parse()
        .unwrap_or(-1)
}

/// The two counts of the queue at `url`: what is available on it and what is in flight with a
/// consumer.
pub(crate) async fn counts(router: &MultiServiceRouter, case: &str, url: &str) -> (i64, i64) {
    (
        count(router, case, url, AVAILABLE).await,
        count(router, case, url, IN_FLIGHT).await,
    )
}

/// Wait until the queue at `url` HOLDS `want` records — the ones waiting on it plus the ones in
/// flight with a consumer — answering what it held last.
pub(crate) async fn wait_for_held(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    want: i64,
) -> i64 {
    let deadline = Instant::now() + BUDGET;
    loop {
        let (available, in_flight) = counts(router, case, url).await;
        let held = available + in_flight;
        if held == want || Instant::now() >= deadline {
            return held;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}
