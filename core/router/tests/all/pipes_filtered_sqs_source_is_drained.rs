// SPDX-License-Identifier: CC0-1.0

//! A filtered Amazon SQS-sourced pipe driven the way a CLIENT drives one: the execution role
//! carries ONLY the calls the pipe's stages make, `SourceParameters` carry the `FilterCriteria`
//! and nothing else, and the source queue keeps the checkout a queue a client creates has.
//!
//! RULE: a RUNNING pipe over an Amazon SQS source admits only the records its `FilterCriteria`
//! match, delivers each of those to its target as that record's envelope, and CONSUMES every
//! record it polled — the suppressed ones included — so the source drains; the calls it is
//! authorized for are the ones its stages make (the receive that takes the records, the delete
//! that finishes with them, the target's own delivery call), and a grant no stage uses decides
//! nothing.
//!
//! [`crate::pipes_filtered_sqs_delivery`] asserts the envelope's own members over a table of
//! patterns, with a role that also grants the source's attribute reads, `SqsQueueParameters`
//! configuring the batch and a source queue given a visibility timeout of its own. Its harness is
//! reused here rather than copied; what is NEW is the configuration a client that configured
//! nothing but the criteria is left with — the role WITHOUT the attribute grant, source
//! parameters carrying no `SqsQueueParameters` at all, the queue's default checkout — a batch
//! EVERY record of which the criteria suppress (consumed before the admitted record is even
//! sent), and the same sequence on the emulator a client STARTS, under long-polling receives.
//!
//! The rows differ along what the rule generalises over: which record of a batch the pattern
//! admits and in what order, a body spelling no JSON document among the suppressed ones, and how
//! many patterns are ORed.

use std::collections::BTreeSet;
use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::opt_element;

use crate::pipes_filtered_sqs_delivery::{
    assert_envelope, collect_at_least, collect_during, emulator, envelope_body, envelope_of,
    given_pipe, given_queue, iam, send, wait_for_held, Receipt, Sent, BUDGET, HELD_ATTRIBUTES,
    LOOK_AGAIN, PROBE_ATTRIBUTE, PROBE_DATA_TYPE, QUIET, SQS_EVENT_SOURCE,
};

/// The `CurrentState` a pipe whose `DesiredState` is RUNNING comes to rest in.
const RUNNING: &str = "RUNNING";

/// The calls a queue source's stage makes ON THE SOURCE, which is all the role below is granted
/// there: the receive that takes the records and the delete that finishes with them. The source's
/// attribute reads are deliberately NOT granted — no stage of a batch the pipe can move makes
/// one.
const SOURCE_CALLS: [&str; 2] = ["sqs:ReceiveMessage", "sqs:DeleteMessage"];

/// The pattern every case below filters by: a clause on a field of the record's JSON body.
const CONTROL_PATTERN: &str = r#"{"body":{"marker":["control"]}}"#;

/// How long a LONG-POLLING receive of the target waits for a delivery to turn up: a consumer of a
/// pipe's target waits ON the queue rather than spinning on it, and a delivery that arrives while
/// such a receive is waiting ends that wait ("if a message is available, the call returns sooner
/// than `WaitTimeSeconds`", `ReceiveMessageRequest$WaitTimeSeconds`).
const LONG_POLL_SECONDS: i64 = 5;

/// One row of the table.
struct Row {
    /// The case, which also names the row's pipe and its queues.
    case: &'static str,
    /// The patterns `FilterCriteria.Filters` carries, in order.
    patterns: &'static [&'static str],
    /// What the row sends to its source, in send order.
    messages: &'static [Sent],
}

/// RULE: see the module docs.
#[tokio::test]
async fn a_filtered_queue_source_pipe_delivers_what_it_admits_and_drains_the_rest() {
    let rows = [
        Row {
            // The suppressed record FIRST, so the admitted one is behind it in the queue.
            case: "suppressed-then-control",
            patterns: &[CONTROL_PATTERN],
            messages: &[
                Sent {
                    body: r#"{"marker":"noise","leg":"one"}"#,
                    probe: None,
                    admitted: false,
                },
                Sent {
                    body: r#"{"marker":"control","leg":"two"}"#,
                    probe: None,
                    admitted: true,
                },
            ],
        },
        Row {
            // The admitted record first, and a body spelling no JSON document among the
            // suppressed ones: a document clause reads nothing in it.
            case: "control-then-suppressed",
            patterns: &[CONTROL_PATTERN],
            messages: &[
                Sent {
                    body: r#"{"marker":"control","leg":"one"}"#,
                    probe: None,
                    admitted: true,
                },
                Sent {
                    body: "not a document at all",
                    probe: None,
                    admitted: false,
                },
            ],
        },
        Row {
            // Two patterns ORed, each admitting one record, around a suppressed one.
            case: "two-patterns-around-a-suppressed-record",
            patterns: &[CONTROL_PATTERN, r#"{"body":{"marker":["also-control"]}}"#],
            messages: &[
                Sent {
                    body: r#"{"marker":"also-control","leg":"one"}"#,
                    probe: None,
                    admitted: true,
                },
                Sent {
                    body: r#"{"marker":"noise","leg":"two"}"#,
                    probe: None,
                    admitted: false,
                },
                Sent {
                    body: r#"{"marker":"control","leg":"three"}"#,
                    probe: None,
                    admitted: true,
                },
            ],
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
    // No attributes on either queue: the source keeps the checkout a queue a client creates has.
    let (source_url, source_arn) = given_queue(&router, case, &format!("{case}-src"), None).await;
    let (target_url, target_arn) = given_queue(&router, case, &format!("{case}-tgt"), None).await;
    let role_arn = given_stage_only_role(
        &router,
        case,
        &format!("{case}-role"),
        &source_arn,
        &target_arn,
    )
    .await;

    given_pipe(
        &router,
        case,
        &source_arn,
        &target_arn,
        &role_arn,
        None,
        criteria_only(row.patterns),
    )
    .await;

    // What each send reported for a record: the values that record's envelope must carry are the
    // SOURCE message's, never values computed here.
    let mut receipts: Vec<(&str, Receipt)> = Vec::new();
    for message in row.messages {
        receipts.push((message.body, send(&router, case, &source_url, message).await));
    }

    let admitted: Vec<&Sent> = row.messages.iter().filter(|sent| sent.admitted).collect();
    // Wait for everything the patterns admit, then keep watching: a record the filter must DROP
    // would arrive late, so the quiet window is what makes its absence an answer and not a race.
    let mut delivered = collect_at_least(&router, case, &target_url, admitted.len(), BUDGET).await;
    delivered.extend(collect_during(&router, case, &target_url, QUIET).await);

    let bodies: Vec<String> = delivered
        .iter()
        .map(|message| envelope_body(case, message))
        .collect();
    let seen: BTreeSet<String> = bodies.iter().cloned().collect();
    let wanted: BTreeSet<String> = admitted.iter().map(|sent| sent.body.to_string()).collect();
    assert_eq!(
        seen, wanted,
        "case {case:?}: expected the target to receive exactly the admitted records {wanted:?}, \
         got {bodies:?}"
    );
    assert_eq!(
        delivered.len(),
        admitted.len(),
        "case {case:?}: expected {} deliveries and no record delivered twice, got {bodies:?}",
        admitted.len()
    );

    for message in &delivered {
        let body = envelope_body(case, message);
        let sent = row
            .messages
            .iter()
            .find(|sent| sent.body == body)
            .unwrap_or_else(|| panic!("case {case:?}: the delivered body {body:?} was never sent"));
        let receipt = receipts
            .iter()
            .find(|(reported, _)| *reported == body)
            .map(|(_, receipt)| receipt)
            .unwrap_or_else(|| panic!("case {case:?}: no SendMessage receipt for {body:?}"));
        assert_envelope(
            case,
            &envelope_of(case, message),
            sent,
            receipt,
            &source_arn,
        );
    }

    // Every record the pipe polled — the admitted ones and the suppressed ones — is consumed:
    // nothing is left waiting on the source and nothing is left checked out of it.
    let held = wait_for_held(&router, case, &source_url, 0, BUDGET).await;
    assert_eq!(
        held, 0,
        "case {case:?}: expected every polled record consumed, the source still holds {held}"
    );
}

/// RULE: a batch EVERY record of which the criteria suppress is still a batch the pipe decided
/// and finished with — it consumes those records and goes on polling — so a record sent AFTER
/// such a batch is admitted and delivered exactly as one sent beside an admitted record is.
///
/// What no single wave can show: the suppressed record is consumed FIRST, with the target still
/// empty, and only then is the admitted record sent.
#[tokio::test]
async fn a_pipe_that_suppressed_a_whole_batch_still_delivers_the_next_admitted_record() {
    let case = "wholly-suppressed-batch-then-a-control-record";
    let router = emulator();
    let (source_url, source_arn) = given_queue(&router, case, &format!("{case}-src"), None).await;
    let (target_url, target_arn) = given_queue(&router, case, &format!("{case}-tgt"), None).await;
    let role_arn = given_stage_only_role(
        &router,
        case,
        &format!("{case}-role"),
        &source_arn,
        &target_arn,
    )
    .await;
    given_pipe(
        &router,
        case,
        &source_arn,
        &target_arn,
        &role_arn,
        None,
        criteria_only(&[CONTROL_PATTERN]),
    )
    .await;

    // One record no pattern admits, on its own: the pipe polls it, suppresses it, consumes it.
    let suppressed = Sent {
        body: r#"{"marker":"noise","leg":"alone"}"#,
        probe: None,
        admitted: false,
    };
    send(&router, case, &source_url, &suppressed).await;
    let held = wait_for_held(&router, case, &source_url, 0, BUDGET).await;
    assert_eq!(
        held, 0,
        "case {case:?}: expected the suppressed record consumed from the source, it still holds \
         {held}"
    );
    let delivered = collect_during(&router, case, &target_url, QUIET).await;
    let bodies: Vec<String> = delivered
        .iter()
        .map(|message| envelope_body(case, message))
        .collect();
    assert!(
        bodies.is_empty(),
        "case {case:?}: expected the suppressed record never to reach the target, got {bodies:?}"
    );

    // The pipe is still polling: the record sent now is admitted and delivered.
    let control = Sent {
        body: r#"{"marker":"control","leg":"after"}"#,
        probe: Some("attr-after"),
        admitted: true,
    };
    let receipt = send(&router, case, &source_url, &control).await;
    let delivered = collect_at_least(&router, case, &target_url, 1, BUDGET).await;
    assert_eq!(
        delivered.len(),
        1,
        "case {case:?}: expected the admitted record delivered after a wholly suppressed batch, \
         got {:?}",
        delivered
            .iter()
            .map(|message| envelope_body(case, message))
            .collect::<Vec<String>>()
    );
    assert_envelope(
        case,
        &envelope_of(case, &delivered[0]),
        &control,
        &receipt,
        &source_arn,
    );
    let held = wait_for_held(&router, case, &source_url, 0, BUDGET).await;
    assert_eq!(
        held, 0,
        "case {case:?}: expected the delivered record consumed from the source, it still holds \
         {held}"
    );
}

/// The `SourceParameters` every case creates its pipe with: the criteria and NOTHING else — no
/// `SqsQueueParameters`, so the pipe polls with the batch size and the batching window a pipe
/// that configures neither uses.
fn criteria_only(patterns: &[&str]) -> Value {
    let filters: Vec<Value> = patterns
        .iter()
        .map(|pattern| json!({ "Pattern": pattern }))
        .collect();
    json!({ "FilterCriteria": { "Filters": filters } })
}

/// A role trusting EventBridge Pipes and allowing EXACTLY the calls this pipe's stages make:
/// [`SOURCE_CALLS`] on the source queue and the delivery on the target, and nothing else.
/// Answered with the ARN IAM persisted.
///
/// The sibling suite's role also grants the source's attribute reads; this one is what a client
/// who granted a queue-to-queue pipe only the calls it makes is left with.
async fn given_stage_only_role(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    source_arn: &str,
    target_arn: &str,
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
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [
            { "Effect": "Allow", "Action": SOURCE_CALLS, "Resource": source_arn },
            { "Effect": "Allow", "Action": "sqs:SendMessage", "Resource": target_arn },
        ],
    })
    .to_string();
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

/// RULE: the same rule on the emulator a client STARTS — the built binary, on its own port, with
/// request authentication on, every service mounted and each call signed over TLS — because a
/// pipe that moves a filtered batch in process and not there is a failure only a client sees.
///
/// The target is read with the LONG-POLLING receive a consumer writes, asking for every attribute
/// a delivery could carry under both spellings of the system-attribute selector.
#[test]
fn a_filtered_queue_source_pipe_moves_its_records_on_a_started_emulator() {
    use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;

    let case = "started-filtered-source";
    let started = Started::start();

    let sqs_call = |operation: &str, body: &Value| -> (u16, Value) {
        let (status, text) = started.rpc(
            "sqs",
            &format!("AmazonSQS.{operation}"),
            "application/x-amz-json-1.0",
            body,
        );
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    };
    let queue = |name: &str| -> (String, String) {
        let (status, created) = sqs_call("CreateQueue", &json!({ "QueueName": name }));
        assert_eq!(
            status, 200,
            "case {case:?}: CreateQueue({name:?}) answered {status} {created}"
        );
        let url = created["QueueUrl"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {created}"))
            .to_string();
        let (status, attributes) = sqs_call(
            "GetQueueAttributes",
            &json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
        );
        assert_eq!(
            status, 200,
            "case {case:?}: GetQueueAttributes answered {status} {attributes}"
        );
        let arn = attributes["Attributes"]["QueueArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no QueueArn in {attributes}"))
            .to_string();
        (url, arn)
    };
    let (source_url, source_arn) = queue(&format!("{case}-src"));
    let (target_url, target_arn) = queue(&format!("{case}-tgt"));

    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "pipes.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let role_name = format!("{case}-role");
    let (status, created) = started.form_call(
        "iam",
        "2010-05-08",
        "CreateRole",
        &[
            ("RoleName", &role_name),
            ("AssumeRolePolicyDocument", &trust),
        ],
    );
    assert_eq!(
        status, 200,
        "case {case:?}: CreateRole answered {status} {created}"
    );
    let role_arn =
        opt_element(&created, "Arn").unwrap_or_else(|| panic!("case {case:?}: no Arn in {created}"));
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [
            { "Effect": "Allow", "Action": SOURCE_CALLS, "Resource": source_arn },
            { "Effect": "Allow", "Action": "sqs:SendMessage", "Resource": target_arn },
        ],
    })
    .to_string();
    let (status, written) = started.form_call(
        "iam",
        "2010-05-08",
        "PutRolePolicy",
        &[
            ("RoleName", &role_name),
            ("PolicyName", "move-records"),
            ("PolicyDocument", &document),
        ],
    );
    assert_eq!(
        status, 200,
        "case {case:?}: PutRolePolicy answered {status} {written}"
    );

    let body = json!({
        "Source": source_arn,
        "Target": target_arn,
        "RoleArn": role_arn,
        "SourceParameters": criteria_only(&[CONTROL_PATTERN]),
    });
    let (status, created) = started.call(
        "pipes",
        "POST",
        &format!("/v1/pipes/{case}"),
        &[("content-type", "application/json")],
        body.to_string().into_bytes(),
    );
    assert_eq!(
        status, 200,
        "case {case:?}: CreatePipe answered {status} {created}"
    );

    let giving_up_at = Instant::now() + BUDGET;
    let described = loop {
        let (status, text) = started.call(
            "pipes",
            "GET",
            &format!("/v1/pipes/{case}"),
            &[("content-type", "application/json")],
            Vec::new(),
        );
        assert_eq!(
            status, 200,
            "case {case:?}: DescribePipe answered {status} {text}"
        );
        let described: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if described["CurrentState"].as_str() == Some(RUNNING) || Instant::now() >= giving_up_at {
            break described;
        }
        std::thread::sleep(LOOK_AGAIN);
    };
    assert_eq!(
        described["CurrentState"].as_str(),
        Some(RUNNING),
        "case {case:?}: expected the pipe to rest in {RUNNING}, got {described}; the emulator's \
         log:\n{}",
        started.log()
    );

    let suppressed = r#"{"marker":"noise","leg":"started"}"#;
    let control = r#"{"marker":"control","leg":"started"}"#;
    let mut reported: Vec<(&str, String)> = Vec::new();
    for sent in [suppressed, control] {
        // The admitted record carries a message attribute of its own, so the envelope has one to
        // report inside it — which is what makes the assertion that the DELIVERY carries none say
        // something.
        let (status, answered) = sqs_call(
            "SendMessage",
            &json!({
                "QueueUrl": source_url,
                "MessageBody": sent,
                "MessageAttributes": {
                    PROBE_ATTRIBUTE: { "DataType": PROBE_DATA_TYPE, "StringValue": sent },
                },
            }),
        );
        assert_eq!(
            status, 200,
            "case {case:?}: SendMessage({sent:?}) answered {status} {answered}"
        );
        reported.push((
            sent,
            answered["MessageId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no MessageId in {answered}"))
                .to_string(),
        ));
    }

    // Every message waiting at the target, left there: `VisibilityTimeout: 0` takes no checkout,
    // so a later look sees what is still there.
    let messages_at_the_target = || -> Vec<Value> {
        let (status, received) = sqs_call(
            "ReceiveMessage",
            &json!({
                "QueueUrl": target_url,
                "MaxNumberOfMessages": 10,
                "VisibilityTimeout": 0,
                "WaitTimeSeconds": LONG_POLL_SECONDS,
                "MessageSystemAttributeNames": ["All"],
                "AttributeNames": ["All"],
                "MessageAttributeNames": ["All"],
            }),
        );
        assert_eq!(
            status, 200,
            "case {case:?}: ReceiveMessage answered {status} {received}"
        );
        received["Messages"].as_array().cloned().unwrap_or_default()
    };

    let giving_up_at = Instant::now() + BUDGET;
    loop {
        if !messages_at_the_target().is_empty() || Instant::now() >= giving_up_at {
            break;
        }
        std::thread::sleep(LOOK_AGAIN);
    }
    // Everything that is at the target once a delivery has arrived and an idle window has run: a
    // delivery that was going to be made would have been by then, so this is the whole of what
    // the pipe put there.
    let watching_until = Instant::now() + QUIET;
    while Instant::now() < watching_until {
        std::thread::sleep(LOOK_AGAIN);
    }
    let waiting = messages_at_the_target();
    let envelopes: Vec<Value> = waiting
        .iter()
        .map(|message| {
            let payload = message["Body"].as_str().unwrap_or_default();
            serde_json::from_str(payload).unwrap_or(Value::Null)
        })
        .collect();
    let seen: BTreeSet<String> = envelopes
        .iter()
        .map(|envelope| envelope["body"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        seen,
        [control.to_string()].into_iter().collect::<BTreeSet<String>>(),
        "case {case:?}: expected exactly the admitted record {control:?} at the target, got \
         {seen:?}; the emulator's log:\n{}",
        started.log()
    );
    assert_eq!(
        envelopes.len(),
        1,
        "case {case:?}: expected exactly one delivery, got {envelopes:?}"
    );
    let envelope = &envelopes[0];
    let control_id = reported
        .iter()
        .find(|(sent, _)| *sent == control)
        .map(|(_, id)| id.clone())
        .unwrap_or_default();
    assert_eq!(
        envelope["messageId"].as_str(),
        Some(control_id.as_str()),
        "case {case:?}: expected the envelope to report the source MessageId {control_id:?}, got \
         {envelope}"
    );
    assert_eq!(
        envelope["eventSource"].as_str(),
        Some(SQS_EVENT_SOURCE),
        "case {case:?}: expected the envelope to report eventSource {SQS_EVENT_SOURCE:?}, got \
         {envelope}"
    );
    assert_eq!(
        envelope["eventSourceARN"].as_str(),
        Some(source_arn.as_str()),
        "case {case:?}: expected the envelope to name the SOURCE queue {source_arn:?}, got \
         {envelope}"
    );
    // A record's own attributes travel INSIDE the envelope — the delivered record carries the one
    // its send gave it — while the DELIVERY itself carries none of its own, which is what the
    // receive above asked for under both selectors.
    assert_eq!(
        envelope["messageAttributes"][PROBE_ATTRIBUTE]["stringValue"].as_str(),
        Some(control),
        "case {case:?}: expected the envelope to carry the {PROBE_ATTRIBUTE} attribute the source \
         message was sent with, got {envelope}"
    );
    for message in &waiting {
        assert!(
            message["MessageAttributes"].is_null(),
            "case {case:?}: expected the delivery to carry no MessageAttributes of its own, got {}",
            message["MessageAttributes"]
        );
    }

    // Both records — the delivered one and the suppressed one — are consumed from the source.
    let held = |url: &str| -> i64 {
        let (status, answered) = sqs_call(
            "GetQueueAttributes",
            &json!({ "QueueUrl": url, "AttributeNames": HELD_ATTRIBUTES }),
        );
        assert_eq!(
            status, 200,
            "case {case:?}: GetQueueAttributes answered {status} {answered}"
        );
        // Each attribute has to be THERE and parse: a count that read as absent while the other
        // reported a record would sum to the 0 this is waiting for.
        HELD_ATTRIBUTES
            .iter()
            .map(|attribute| {
                let reported = answered["Attributes"][attribute].as_str().unwrap_or_else(|| {
                    panic!("case {case:?}: GetQueueAttributes reported no {attribute}: {answered}")
                });
                reported.parse::<i64>().unwrap_or_else(|error| {
                    panic!("case {case:?}: {attribute} is no count ({error}): {reported:?}")
                })
            })
            .sum()
    };
    let giving_up_at = Instant::now() + BUDGET;
    let mut still_held = held(&source_url);
    while still_held != 0 && Instant::now() < giving_up_at {
        std::thread::sleep(LOOK_AGAIN);
        still_held = held(&source_url);
    }
    assert_eq!(
        still_held, 0,
        "case {case:?}: expected the source drained of every record the pipe polled, it still \
         holds {still_held}; the emulator's log:\n{}",
        started.log()
    );
}
