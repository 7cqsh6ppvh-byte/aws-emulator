// SPDX-License-Identifier: CC0-1.0

//! A status change the default bus did not take is still OWED: it reaches the SQS target of
//! a matching rule once the bus can take it, rather than passing unannounced.
//!
//! The RULE the rows assert, one level above the recorded case:
//!
//! > Every status an execution of a STANDARD state machine moves into owes exactly ONE
//! > event published onto the account's default EventBridge bus. Publication being
//! > best-effort says WHEN that event goes out, not whether the transition still owes it:
//! > an event the bus did not place — an entry it answered an error code for, because the
//! > customer managed key the bus is encrypted under may make no cryptographic operation
//! > while it is out of use — is owed exactly as it was before the attempt, so it is
//! > published once the way is clear, and exactly once.
//!
//! The rows span what the rule generalises over: WHAT put the bus's key out of use and HOW
//! it comes back — a key disabled and enabled again, a key scheduled for deletion whose
//! deletion is then cancelled — against a row whose key is usable the whole way through,
//! which is the same scenario with nothing in the way. Each row drives the scenario the
//! recorded client drives (a role trusted by Step Functions, a single-`Pass` machine, a
//! queue granting EventBridge the send, and two default-bus rules filtered on this
//! machine's ARN and on a status) and asserts the envelope that arrives: the status the
//! execution reached, in the execution's own name, once — and nothing at all on the rule
//! watching a status it never entered.
//!
//! Every wait is on a CONDITION, never on a span of the clock: the absence legs look again
//! a bounded number of times, and each look is a REPORT of the execution, which is itself a
//! call that publishes what the store owes — so an envelope that has not arrived after them
//! is one the bus refused rather than one nobody has got round to.
//!
//! Assembling the router costs stack, so it runs on an explicitly sized thread for the same
//! reason `boot_serve.rs` does.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;
const REGION: &str = "us-east-1";

/// The `source` and `detail-type` Step Functions publishes an execution's status changes
/// under, spelled out here rather than imported so a wrong constant in the implementation
/// cannot make this suite pass.
const SFN_SOURCE: &str = "aws.states";
const EXECUTION_STATUS_CHANGE: &str = "Step Functions Execution Status Change";

/// The bus an AWS service's own events go to.
const DEFAULT_BUS: &str = "default";

/// The principal EventBridge delivers to an SQS target as — and uses an encrypted bus's
/// key as — and the one a state machine's execution role is trusted by.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";
const STATES_PRINCIPAL: &str = "states.amazonaws.com";

/// The API version IAM's form wire carries.
const IAM_API_VERSION: &str = "2010-05-08";

/// The terminal status a `Pass`-only definition reaches, and one it can never reach.
const REACHED: &str = "SUCCEEDED";
const NEVER_REACHED: &str = "FAILED";

/// The definition every row runs: one `Pass` state, which succeeds without reaching
/// anything.
const DEFINITION: &str = r#"{"StartAt":"Passthrough","States":{"Passthrough":{"Type":"Pass","Result":{"ok":true,"n":7},"End":true}}}"#;

/// How long a row waits for what it watches for — the execution reaching its terminal
/// status, the envelope arriving — and how long it leaves between looks. Generous: every
/// wait is on a CONDITION, so a loaded host spends the span instead of failing on it.
const DEADLINE: Duration = Duration::from_secs(120);
const LOOK_INTERVAL: Duration = Duration::from_millis(25);

/// How many times an absence leg looks again before it calls the queue empty.
///
/// Each look REPORTS the execution and then reads the queue, and a report is a call that
/// publishes what the store owes, so this many looks is this many chances for a publication
/// the bus took to arrive. It is about what the emulator was ASKED, never about how long
/// anything took.
const LOOKS_FOR_AN_ABSENCE: usize = 20;

/// The deletion window a row's `ScheduleKeyDeletion` asks for, in days: the shortest the
/// member admits ("PendingWindowInDays … Valid values: 7 to 30"), because what the row is
/// about is the key's STATE while the window runs and never the window itself.
const PENDING_WINDOW_IN_DAYS: i32 = 7;

fn router() -> MultiServiceRouter {
    let engine = aws_emulator_router::new_engine();
    let mut router = aws_emulator_router::build_router(Arc::clone(&engine));
    router.set_request_authentication(false);
    router
}

fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// One RPC call over the assembled router, answered as its status and parsed body.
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
        .expect("the suite's request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

async fn sfn(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    rpc(router, "states", "AWSStepFunctions", "1.0", operation, body).await
}

async fn events(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    rpc(router, "events", "AWSEvents", "1.1", operation, body).await
}

async fn sqs(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    rpc(router, "sqs", "AmazonSQS", "1.0", operation, body).await
}

async fn kms(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    rpc(router, "kms", "TrentService", "1.1", operation, body).await
}

async fn iam(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> String {
    let mut body = format!("Action={action}&Version={IAM_API_VERSION}");
    for (name, value) in members {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let host = format!("iam.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", host)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("iam"))
        .body(Bytes::from(body))
        .expect("the suite's request is well formed");
    let response = router.dispatch(request).await;
    String::from_utf8_lossy(response.body()).to_string()
}

/// A string member of a response, or the empty string when it carries none.
fn text(body: &Value, pointer: &str) -> String {
    body.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// A role `name` that Step Functions may assume, answered by its ARN.
async fn role(router: &MultiServiceRouter, name: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": STATES_PRINCIPAL},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let created = iam(
        router,
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
    )
    .await;
    element(&created, "Arn")
}

/// A customer managed key EventBridge may encrypt an event bus under, answered by its ARN.
///
/// The key carries the account root's own authority over it — which is what the lockout
/// safety check of a replacement policy requires — and the use EventBridge makes of it as
/// its own service principal, without which the bus could not be configured on the key at
/// all. What the rows vary is the key's STATE, so nothing about its policy withholds
/// anything.
async fn bus_key(router: &MultiServiceRouter, case: &str, account: &str) -> String {
    let (status, created) = kms(router, "CreateKey", &json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateKey must answer 200, got {status} {created}"
    );
    let arn = text(&created, "/KeyMetadata/Arn");
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Sid": "Enable IAM policies",
                "Effect": "Allow",
                "Principal": {"AWS": format!("arn:aws:iam::{account}:root")},
                "Action": "kms:*",
                "Resource": "*",
            },
            {
                "Sid": "Allow EventBridge to use the key for this account's buses",
                "Effect": "Allow",
                "Principal": {"Service": EVENTS_PRINCIPAL},
                "Action": ["kms:DescribeKey", "kms:GenerateDataKey", "kms:Decrypt"],
                "Resource": "*",
            },
        ],
    })
    .to_string();
    let (status, written) = kms(
        router,
        "PutKeyPolicy",
        &json!({"KeyId": &arn, "PolicyName": "default", "Policy": policy}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutKeyPolicy must answer 200, got {status} {written}"
    );
    arn
}

/// An SQS queue called `name`, granting EventBridge the send, answered by its url and the
/// ARN a rule names it by.
async fn queue(router: &MultiServiceRouter, name: &str) -> (String, String) {
    let (_, created) = sqs(router, "CreateQueue", &json!({"QueueName": name})).await;
    let url = text(&created, "/QueueUrl");
    let (_, attributes) = sqs(
        router,
        "GetQueueAttributes",
        &json!({"QueueUrl": &url, "AttributeNames": ["QueueArn"]}),
    )
    .await;
    let arn = text(&attributes, "/Attributes/QueueArn");
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowEventBridge",
            "Effect": "Allow",
            "Principal": {"Service": EVENTS_PRINCIPAL},
            "Action": "sqs:SendMessage",
            "Resource": &arn,
        }],
    })
    .to_string();
    sqs(
        router,
        "SetQueueAttributes",
        &json!({"QueueUrl": &url, "Attributes": {"Policy": policy}}),
    )
    .await;
    (url, arn)
}

/// An ENABLED rule `name` on the default bus selecting `machine_arn`'s executions that
/// reached `status`, delivering to `queue_arn`.
async fn watching(
    router: &MultiServiceRouter,
    name: &str,
    machine_arn: &str,
    status: &str,
    queue_arn: &str,
) -> Value {
    let pattern = json!({
        "source": [SFN_SOURCE],
        "detail-type": [EXECUTION_STATUS_CHANGE],
        "detail": {"stateMachineArn": [machine_arn], "status": [status]},
    })
    .to_string();
    events(
        router,
        "PutRule",
        &json!({
            "Name": name,
            "EventBusName": DEFAULT_BUS,
            "EventPattern": pattern,
            "State": "ENABLED",
        }),
    )
    .await;
    let (_, targeted) = events(
        router,
        "PutTargets",
        &json!({
            "Rule": name,
            "EventBusName": DEFAULT_BUS,
            "Targets": [{"Id": "t1", "Arn": queue_arn}],
        }),
    )
    .await;
    targeted
}

/// Everything waiting on the queue at `url`, deleted as it is read, as the envelopes its
/// message bodies carried.
async fn drain(router: &MultiServiceRouter, url: &str) -> Vec<Value> {
    let (_, received) = sqs(
        router,
        "ReceiveMessage",
        &json!({"QueueUrl": url, "MaxNumberOfMessages": 10}),
    )
    .await;
    let mut envelopes = Vec::new();
    for message in received["Messages"].as_array().cloned().unwrap_or_default() {
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            sqs(
                router,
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

/// Report the execution and then read the queue, which is the one look every leg below
/// takes: a report is a call that publishes what the store owes, so a look that finds
/// nothing has asked for the publication as well as for the message.
async fn look(router: &MultiServiceRouter, execution_arn: &str, url: &str) -> Vec<Value> {
    sfn(
        router,
        "DescribeExecution",
        &json!({"executionArn": execution_arn}),
    )
    .await;
    drain(router, url).await
}

/// Look until something arrives on `url` or [`DEADLINE`] passes.
async fn until_delivered(
    router: &MultiServiceRouter,
    execution_arn: &str,
    url: &str,
) -> Vec<Value> {
    let giving_up_at = Instant::now() + DEADLINE;
    let mut arrived: Vec<Value> = Vec::new();
    while arrived.is_empty() && Instant::now() < giving_up_at {
        arrived.extend(look(router, execution_arn, url).await);
        if arrived.is_empty() {
            tokio::time::sleep(LOOK_INTERVAL).await;
        }
    }
    arrived
}

/// Look [`LOOKS_FOR_AN_ABSENCE`] times and answer everything that arrived meanwhile.
async fn over_the_absence_window(
    router: &MultiServiceRouter,
    execution_arn: &str,
    url: &str,
) -> Vec<Value> {
    let mut arrived: Vec<Value> = Vec::new();
    for _ in 0..LOOKS_FOR_AN_ABSENCE {
        arrived.extend(look(router, execution_arn, url).await);
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
    arrived
}

/// Poll `DescribeExecution` until it reports something other than `RUNNING`, or
/// [`DEADLINE`] passes; answers what it last reported.
async fn await_terminal(router: &MultiServiceRouter, execution_arn: &str) -> Value {
    let giving_up_at = Instant::now() + DEADLINE;
    let mut last = Value::Null;
    while Instant::now() < giving_up_at {
        let (_, described) = sfn(
            router,
            "DescribeExecution",
            &json!({"executionArn": execution_arn}),
        )
        .await;
        last = described;
        if last["status"].as_str() != Some("RUNNING") {
            break;
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
    last
}

/// How a row puts the bus's key out of use, and how it puts it back.
#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyState {
    /// Nothing is in the way: the key is usable throughout.
    Usable,
    /// `DisableKey`, undone by `EnableKey`.
    Disabled,
    /// `ScheduleKeyDeletion`, undone by `CancelKeyDeletion` (which leaves the key
    /// disabled, so it is enabled after).
    AwaitingDeletion,
}

/// One row: what stood between the transition and the bus.
struct Row {
    case: &'static str,
    key_state: KeyState,
}

/// Put the row's key out of use before the execution runs.
async fn withhold(router: &MultiServiceRouter, case: &str, key: &str, state: KeyState) {
    let (status, answered) = match state {
        KeyState::Usable => return,
        KeyState::Disabled => kms(router, "DisableKey", &json!({"KeyId": key})).await,
        KeyState::AwaitingDeletion => {
            kms(
                router,
                "ScheduleKeyDeletion",
                &json!({"KeyId": key, "PendingWindowInDays": PENDING_WINDOW_IN_DAYS}),
            )
            .await
        }
    };
    assert_eq!(
        status, 200,
        "case {case:?}: putting the bus's key out of use must answer 200, got {status} \
         {answered}"
    );
}

/// Put the row's key back into service.
async fn restore(router: &MultiServiceRouter, case: &str, key: &str, state: KeyState) {
    if state == KeyState::Usable {
        return;
    }
    if state == KeyState::AwaitingDeletion {
        let (status, cancelled) = kms(router, "CancelKeyDeletion", &json!({"KeyId": key})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CancelKeyDeletion must answer 200, got {status} {cancelled}"
        );
    }
    let (status, enabled) = kms(router, "EnableKey", &json!({"KeyId": key})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: EnableKey must answer 200, got {status} {enabled}"
    );
}

/// RULE: a status change the default bus did not take is owed still, and reaches the SQS
/// target of the rule selecting it once the bus can take it — once, and never on the rule
/// watching a status the execution never entered.
#[test]
fn a_status_change_the_bus_refused_is_published_once_it_can_be_taken() {
    std::thread::Builder::new()
        .name("sfn-status-change-owed".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .expect("build a current-thread runtime");
            runtime.block_on(drive());
        })
        .expect("spawn the sized thread")
        .join()
        .expect("the suite thread runs to completion");
}

async fn drive() {
    let router = router();
    let execution_role = role(&router, "StatesOwedStatusChangeRole").await;
    // The account every resource this suite writes belongs to, read off the role's own ARN
    // (`arn:<partition>:iam::<account>:role/<name>`).
    let account = execution_role
        .split(':')
        .nth(4)
        .unwrap_or_default()
        .to_string();

    let rows = [
        Row {
            case: "a bus key that is usable throughout",
            key_state: KeyState::Usable,
        },
        Row {
            case: "a bus key disabled while the execution runs, then enabled",
            key_state: KeyState::Disabled,
        },
        Row {
            case: "a bus key awaiting deletion while the execution runs, then restored",
            key_state: KeyState::AwaitingDeletion,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let mut notes: Vec<String> = Vec::new();

        // The bus every AWS service's own events go to, encrypted under this row's key:
        // that key is what decides whether a publication onto the bus is placed at all.
        let key = bus_key(&router, case, &account).await;
        let (status, encrypted) = events(
            &router,
            "UpdateEventBus",
            &json!({"Name": DEFAULT_BUS, "KmsKeyIdentifier": &key}),
        )
        .await;
        notes.push(format!("UpdateEventBus {status} -> {encrypted}"));
        assert_eq!(
            status, 200,
            "case {case:?}: the default bus must take this row's key, got {status} \
             {encrypted}"
        );
        withhold(&router, case, &key, row.key_state).await;

        // The workflow this row watches, with a state machine of its own so a rule scoped
        // to it selects this row's execution and no other's.
        let (_, created) = sfn(
            &router,
            "CreateStateMachine",
            &json!({
                "name": format!("owed-status-change-{index}"),
                "definition": DEFINITION,
                "roleArn": &execution_role,
                "type": "STANDARD",
            }),
        )
        .await;
        notes.push(format!("CreateStateMachine -> {created}"));
        let machine_arn = text(&created, "/stateMachineArn");
        assert!(
            !machine_arn.is_empty(),
            "case {case:?}: the state machine must be created, got {created}"
        );

        // The consumer of the status the execution reaches, and the one watching a status
        // it never reaches.
        let (reached_url, reached_arn) = queue(&router, &format!("owed-reached-{index}")).await;
        let (missed_url, missed_arn) = queue(&router, &format!("owed-missed-{index}")).await;
        for (name, queue_arn, status) in [
            (format!("owed-reached-{index}"), &reached_arn, REACHED),
            (format!("owed-missed-{index}"), &missed_arn, NEVER_REACHED),
        ] {
            let targeted = watching(&router, &name, &machine_arn, status, queue_arn).await;
            assert_eq!(
                targeted["FailedEntryCount"],
                json!(0),
                "case {case:?}: every target must be accepted, got {targeted}"
            );
        }

        // The run the rows are about. Its terminal status falls due while the bus's key is
        // whatever this row made it.
        let (started_status, started) = sfn(
            &router,
            "StartExecution",
            &json!({
                "stateMachineArn": &machine_arn,
                "name": format!("run-{index}"),
                "input": r#"{"who":"world"}"#,
            }),
        )
        .await;
        notes.push(format!("StartExecution {started_status} -> {started}"));
        let execution_arn = text(&started, "/executionArn");
        let described = await_terminal(&router, &execution_arn).await;
        notes.push(format!("DescribeExecution -> {described}"));
        assert_eq!(
            described["status"],
            json!(REACHED),
            "case {case:?}: the execution must reach {REACHED}, got {described}\n\ncalls:\n{}",
            notes.join("\n")
        );

        // While the key is out of use the bus places nothing, however many times the
        // execution is reported — and once it is back, the transition's own event arrives.
        if row.key_state != KeyState::Usable {
            let withheld = over_the_absence_window(&router, &execution_arn, &reached_url).await;
            assert!(
                withheld.is_empty(),
                "case {case:?}: a bus whose key may make no cryptographic operation places \
                 nothing, so nothing can be delivered, got {withheld:?}\n\ncalls:\n{}",
                notes.join("\n")
            );
            restore(&router, case, &key, row.key_state).await;
        }

        let arrived = until_delivered(&router, &execution_arn, &reached_url).await;
        assert_eq!(
            arrived.len(),
            1,
            "case {case:?}: expected exactly one envelope on the queue of the rule matching \
             {REACHED}, got {arrived:?}\n\ncalls:\n{}",
            notes.join("\n")
        );
        let envelope = &arrived[0];
        assert_eq!(
            envelope["source"],
            json!(SFN_SOURCE),
            "case {case:?}: expected the source {SFN_SOURCE}, got {envelope}"
        );
        assert_eq!(
            envelope["detail-type"],
            json!(EXECUTION_STATUS_CHANGE),
            "case {case:?}: expected the detail-type {EXECUTION_STATUS_CHANGE}, got {envelope}"
        );
        assert_eq!(
            envelope["resources"],
            json!([&execution_arn]),
            "case {case:?}: expected the execution's ARN in resources, got {envelope}"
        );
        assert_eq!(
            envelope["detail"]["executionArn"],
            json!(&execution_arn),
            "case {case:?}: expected the execution's ARN in the detail, got {envelope}"
        );
        assert_eq!(
            envelope["detail"]["status"],
            json!(REACHED),
            "case {case:?}: expected the status {REACHED} in the detail, got {envelope}"
        );

        // One event per transition: the change the bus took is gone from what is owed, so
        // looking again brings no second copy of it.
        let again = over_the_absence_window(&router, &execution_arn, &reached_url).await;
        assert!(
            again.is_empty(),
            "case {case:?}: a transition owes ONE event, so no second copy may arrive, got \
             {again:?}"
        );

        // And the rule watching a status the execution never entered received nothing,
        // whatever the bus did with the envelope it did carry.
        let elsewhere = drain(&router, &missed_url).await;
        assert!(
            elsewhere.is_empty(),
            "case {case:?}: a rule matching {NEVER_REACHED} receives nothing from an \
             execution that reached {REACHED}, got {elsewhere:?}"
        );
    }
}
