// SPDX-License-Identifier: CC0-1.0

//! WHEN a bucket's notification configuration starts to matter, and what a client does about
//! the objects that predate it.
//!
//! RULE: a notification configuration covers the object changes that happen while it is in
//! force — Amazon S3 "sends a notification when it detects an event of the specified type"
//! (`PutBucketNotificationConfiguration`'s own documentation), so recording a configuration
//! publishes nothing for the objects the bucket ALREADY HOLDS (their creations happened when no
//! configuration named a destination, and are not detected afterwards), while every later write
//! the configuration's key-name `Filter` admits is published to the named function. What that
//! function then does with an event is its own code's business, so the same event record handed
//! to it by a client's OWN `Invoke` is processed identically — which is how a client processes
//! the objects that predate the configuration, with no second configuration and no rewrite of
//! the objects themselves.
//!
//! The sibling suite [`crate::notification_lambda_handler_run`] pins which keys an armed
//! configuration admits, and owns the emulator, the deployment package and the converting
//! handler this suite drives; [`crate::notification_pipeline_dismantling`] pins what the
//! delivery does once a part of the pipeline is taken away. What only this suite reaches is the
//! OTHER edge of the configuration's life — the writes that happened BEFORE it was recorded —
//! and the invocation a client makes for them itself: an emulator that replayed a bucket's
//! existing objects into a freshly recorded configuration, or whose function behaved differently
//! depending on whether S3 or a client handed it the record, would pass every other notification
//! suite in this crate.
//!
//! The rows differ along what the rule generalises over: which rules of the configuration's
//! filter the already-held key satisfies (both, both with the key nested deep under the prefix,
//! the prefix alone, the suffix spelled in another case, neither), and so also whether that key
//! is one the handler's own code converts when the record reaches it directly.
//!
//! Every absence is read only AFTER a key written through the live configuration has been
//! converted, so an absence is the delivery Amazon S3 did not make rather than one it has not
//! made yet.
//!
//! Amazon S3, Lambda, IAM and the token service are mounted on ONE engine, exactly as
//! `core/router/src/lib.rs` mounts them, so the bucket this suite reads is the bucket the
//! handler wrote.

use std::time::Instant;

use base64::Engine as _;
use serde_json::{json, Value};

use crate::notification_lambda_handler_run::{
    converted_document, converted_key, lambda_configuration, package, Emulator, BUDGET,
    CONVERTING_HANDLER, CSV_BODY, FILTER_PREFIX, FILTER_SUFFIX, FUNCTIONS_URI, HANDLER,
    INVOKE_ACTION, LOOK, REGION, S3_PRINCIPAL,
};

/// The bucket, the function and the execution role this suite drives.
const BUCKET: &str = "notification-recorded-after-the-objects";
const FUNCTION: &str = "predating-object-converter";
const ROLE: &str = "predating-object-converter-role";
const ROLE_POLICY: &str = "convert";

/// The event class the configuration covers: the whole-type wildcard that covers every way an
/// object is created (`smithy_query(query="shape",shape="Event")`).
const OBJECT_CREATED: &str = "s3:ObjectCreated:*";

/// The key written AFTER the configuration is recorded, whose conversion is this suite's
/// barrier: it proves the pipeline is live and has drained an event, so every absence read after
/// it is an absence.
const BARRIER_KEY: &str = "raw/barrier.csv";

/// One row: a key the bucket ALREADY HOLDS when the configuration is recorded.
struct Row {
    case: &'static str,
    key: &'static str,
    /// Whether the handler's own code converts this key when the record reaches it directly —
    /// it reads any key whose name ends in the CSV suffix, in whatever case, wherever it sits.
    converted_when_invoked: bool,
}

/// The table: one row per way an already-held key stands to the configuration's filter.
const ROWS: [Row; 5] = [
    Row {
        case: "an already-held key both filter rules admit",
        key: "raw/orders.csv",
        converted_when_invoked: true,
    },
    Row {
        case: "an already-held key deep under the prefix",
        key: "raw/2026/02/ledger.csv",
        converted_when_invoked: true,
    },
    Row {
        case: "an already-held key the prefix rule alone admits",
        key: "raw/notes.txt",
        converted_when_invoked: false,
    },
    Row {
        case: "an already-held key whose suffix is spelled in another case",
        key: "raw/upper.CSV",
        converted_when_invoked: true,
    },
    Row {
        case: "an already-held key under another prefix",
        key: "staging/archive.csv",
        converted_when_invoked: true,
    },
];

/// Wait until the object at `key` is served, and answer what it held. A delivery is
/// asynchronous, so this waits for the CONDITION rather than for a span of this suite's own
/// choosing.
async fn converted_within(emulator: &Emulator, case: &str, key: &str) -> String {
    let deadline = Instant::now() + BUDGET;
    loop {
        let answer = emulator.s3("GET", &format!("/{BUCKET}/{key}"), &[]).await;
        if answer.status == 200 {
            return answer.body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: nothing was ever served at {key:?} (last read answered {} with {})",
            answer.status,
            answer.body
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// The document the handler is expected to have written at `key`, parsed.
fn converted_at(case: &str, key: &str, served: &str) -> Value {
    serde_json::from_str(served).unwrap_or_else(|error| {
        panic!(
            "case {case:?}: expected the handler's converted document at {key:?}, got {error} \
             for {served:?}"
        )
    })
}

/// The `Records` envelope Amazon S3 publishes for one object creation, as a client writes it
/// when it hands the same event to the function itself: the two members the handler reads are
/// the bucket's name and the object's key
/// (Amazon S3 User Guide, *Event message structure*).
fn event_record(key: &str) -> Value {
    json!({
        "Records": [{
            "eventSource": "aws:s3",
            "eventName": "ObjectCreated:Put",
            "s3": {
                "bucket": {"name": BUCKET},
                "object": {"key": key},
            },
        }],
    })
}

/// RULE: the configuration covers what is written after it is recorded, and a client reaches the
/// objects that predate it through its own invocation of the same function.
#[tokio::test]
async fn a_recorded_configuration_covers_later_writes_and_a_client_invokes_for_the_earlier_ones() {
    let emulator = Emulator::new();
    let account = engine::emulator_account_id();
    let function_arn = format!("arn:aws:lambda:{REGION}:{account}:function:{FUNCTION}");

    // ---- the estate: the execution role the handler's own Amazon S3 calls are made as, the
    // function whose package really holds the converting handler, the grant Amazon S3 publishes
    // under, and the bucket.
    emulator
        .query(
            "setup",
            "iam",
            "CreateRole",
            &[
                ("RoleName", ROLE.to_string()),
                (
                    "AssumeRolePolicyDocument",
                    json!({
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": {"Service": "lambda.amazonaws.com"},
                            "Action": "sts:AssumeRole",
                        }],
                    })
                    .to_string(),
                ),
            ],
        )
        .await;
    emulator
        .query(
            "setup",
            "iam",
            "PutRolePolicy",
            &[
                ("RoleName", ROLE.to_string()),
                ("PolicyName", ROLE_POLICY.to_string()),
                (
                    "PolicyDocument",
                    json!({
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Action": ["s3:GetObject", "s3:PutObject"],
                            "Resource": format!("arn:aws:s3:::{BUCKET}/*"),
                        }],
                    })
                    .to_string(),
                ),
            ],
        )
        .await;
    let created = emulator
        .lambda(
            "POST",
            FUNCTIONS_URI,
            serde_json::to_vec(&json!({
                "FunctionName": FUNCTION,
                "Role": format!("arn:aws:iam::{account}:role/{ROLE}"),
                "Runtime": "python3.12",
                "Handler": HANDLER,
                "Timeout": 30,
                "Code": {
                    "ZipFile": base64::engine::general_purpose::STANDARD
                        .encode(package(CONVERTING_HANDLER)),
                },
            }))
            .expect("the create body serializes"),
        )
        .await;
    assert_eq!(
        created.status, 201,
        "case \"setup\": CreateFunction must succeed, got {} with {}",
        created.status, created.body
    );

    // An invocation needs a function in `Active`, which the clock owes: waited for by LOOKING
    // rather than by sleeping a span of this suite's own choosing.
    let deadline = Instant::now() + BUDGET;
    loop {
        let read = emulator
            .lambda("GET", &format!("{FUNCTIONS_URI}/{FUNCTION}"), Vec::new())
            .await;
        assert_eq!(
            read.status, 200,
            "case \"setup\": GetFunction must succeed, got {} with {}",
            read.status, read.body
        );
        let reported: Value = serde_json::from_str(&read.body).unwrap_or(Value::Null);
        let state = reported["Configuration"]["State"].as_str().unwrap_or("");
        if state == "Active" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case \"setup\": the function never reached Active, last reported {state:?}"
        );
        tokio::time::sleep(LOOK).await;
    }

    let granted = emulator
        .lambda(
            "POST",
            &format!("{FUNCTIONS_URI}/{FUNCTION}/policy"),
            serde_json::to_vec(&json!({
                "StatementId": "s3-invoke",
                "Action": INVOKE_ACTION,
                "Principal": S3_PRINCIPAL,
                "SourceArn": format!("arn:aws:s3:::{BUCKET}"),
            }))
            .expect("the permission body serializes"),
        )
        .await;
    assert_eq!(
        granted.status, 201,
        "case \"setup\": AddPermission must succeed, got {} with {}",
        granted.status, granted.body
    );
    emulator
        .s3_ok("setup", "PUT", &format!("/{BUCKET}"), &[])
        .await;

    // ---- the objects the bucket already holds, written while NO configuration names a
    // destination: their creations are owed to nobody.
    for row in &ROWS {
        emulator
            .s3_ok(
                row.case,
                "PUT",
                &format!("/{BUCKET}/{}", row.key),
                CSV_BODY.as_bytes(),
            )
            .await;
    }

    // ---- the configuration, recorded only now, and read back so what is in force is what the
    // rows are judged against.
    let configuration = lambda_configuration(&function_arn, OBJECT_CREATED);
    emulator
        .s3_ok(
            "the recorded configuration",
            "PUT",
            &format!("/{BUCKET}?notification"),
            configuration.as_bytes(),
        )
        .await;
    let reported = emulator
        .s3("GET", &format!("/{BUCKET}?notification"), &[])
        .await;
    assert_eq!(
        reported.status, 200,
        "case \"the recorded configuration\": GetBucketNotificationConfiguration must succeed, \
         got {} with {}",
        reported.status, reported.body
    );
    for named in [
        function_arn.as_str(),
        OBJECT_CREATED,
        FILTER_PREFIX,
        FILTER_SUFFIX,
    ] {
        assert!(
            reported.body.contains(named),
            "case \"the recorded configuration\": expected the read-back to name {named:?}, got {}",
            reported.body
        );
    }

    // ---- the barrier: one key written AFTER the configuration was recorded is converted, so the
    // pipeline is live and has drained an event by the time the absences below are read.
    emulator
        .s3_ok(
            "the barrier",
            "PUT",
            &format!("/{BUCKET}/{BARRIER_KEY}"),
            CSV_BODY.as_bytes(),
        )
        .await;
    let barrier_output = converted_key(BARRIER_KEY);
    let served = converted_within(&emulator, "the barrier", &barrier_output).await;
    assert_eq!(
        converted_at("the barrier", &barrier_output, &served),
        converted_document(),
        "case \"the barrier\": expected the live configuration to convert {BARRIER_KEY:?} row \
         for row, got {served}"
    );

    // ---- and nothing was published for the objects the bucket already held: recording the
    // configuration replays none of them, whatever its filter would have admitted.
    for row in &ROWS {
        let output = converted_key(row.key);
        let answer = emulator
            .s3("GET", &format!("/{BUCKET}/{output}"), &[])
            .await;
        assert_eq!(
            answer.status, 404,
            "case {:?}: {:?} was written before the configuration was recorded, so nothing may \
             be written to {output:?}; the read answered {} with {}",
            row.case, row.key, answer.status, answer.body
        );
    }

    // ---- the client's own invocation for each of them: the same record, handed to the same
    // function by the caller, is processed exactly as a published one is.
    for row in &ROWS {
        let case = row.case;
        let output = converted_key(row.key);
        let answered = emulator
            .lambda(
                "POST",
                &format!("{FUNCTIONS_URI}/{FUNCTION}/invocations"),
                serde_json::to_vec(&event_record(row.key)).expect("the event serializes"),
            )
            .await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: the client's own Invoke for {:?} must be served, got {} with {}",
            row.key, answered.status, answered.body
        );
        let answer: Value = serde_json::from_str(&answered.body).unwrap_or_else(|error| {
            panic!(
                "case {case:?}: expected the handler's own answer, got {error} for {:?}",
                answered.body
            )
        });
        let expected = if row.converted_when_invoked {
            json!({"converted": [output.clone()]})
        } else {
            json!({"converted": []})
        };
        assert_eq!(
            answer, expected,
            "case {case:?}: expected the handler to answer {expected} for {:?}, got {answer}",
            row.key
        );

        let read = emulator
            .s3("GET", &format!("/{BUCKET}/{output}"), &[])
            .await;
        if row.converted_when_invoked {
            assert_eq!(
                read.status, 200,
                "case {case:?}: the handler answered that it converted {:?}, so {output:?} must \
                 be readable; the read answered {} with {}",
                row.key, read.status, read.body
            );
            assert_eq!(
                converted_at(case, &output, &read.body),
                converted_document(),
                "case {case:?}: expected {:?} converted row for row, got {}",
                row.key,
                read.body
            );
        } else {
            assert_eq!(
                read.status, 404,
                "case {case:?}: the handler converts no key whose name does not end in the CSV \
                 suffix, so nothing may be written to {output:?}; the read answered {} with {}",
                read.status, read.body
            );
        }
    }
}
