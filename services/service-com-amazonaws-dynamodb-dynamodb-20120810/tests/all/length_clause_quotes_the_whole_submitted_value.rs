// SPDX-License-Identifier: CC0-1.0

//! A LENGTH-constraint refusal quotes the value the request submitted, WHOLE.
//!
//! One rule, asserted over a table of members rather than over one recorded request:
//!
//! > a member outside the `@length` maximum the model declares on it is refused with HTTP
//! > 400 `ValidationException` whose clause quotes the value the request carried — the whole
//! > value, however long it was, with no prefix of this emulator's own and no summary of the
//! > bytes it left out — under the member path the request validator reports the violation
//! > at and the limit the model declares.
//!
//! The clause is therefore `1 validation error detected: Value '<the submitted value>' at
//! '<member path>' failed to satisfy constraint: Member must have length less than or equal
//! to <maximum>`: fixed text around three variable parts, two of them (the path and the
//! limit) the model's and one (the value) the request's.
//!
//! The rows below span what the rule generalises over — the member's SHAPE, the POSITION it
//! sits at (a request-level string, a member of a nested structure, a member of a list
//! element's structure), the operation carrying it, and how far past the limit the value
//! reaches (one character, a few, hundreds, thousands) — because a value quoted through a
//! ceiling of the server's own would read the same at one character past the limit and
//! differ at hundreds. Each row is also driven AT the limit, where the member is admitted
//! and no length clause is stated at all.
//!
//! Every call goes over the wire (`POST /` with
//! `X-Amz-Target: DynamoDB_20120810.<OperationName>`) through the same `MultiServiceRouter`
//! the emulator's front doors use, with nothing seeded through the store: what is under test
//! is how a request is refused, so no row needs a table to exist.

use serde_json::{json, Value};

use crate::emulator::{call, emulator, error_code, message, REGION};

/// How a request builds its body around the value under test.
type Body = fn(String) -> Value;

/// One row: the case, the operation served, the member path the validating walk reports the
/// violation at, the `@length` maximum the model declares on that member, and the body the
/// value travels in.
type Row = (&'static str, &'static str, &'static str, usize, Body);

/// The ARN of a table of this endpoint, for the rows whose own member under test is another
/// one of the request.
fn table_arn(table: &str) -> String {
    format!("arn:aws:dynamodb:{REGION}:000000000000:table/{table}")
}

/// A value of exactly `length` characters for a member that takes free text.
fn filler(length: usize) -> String {
    "q".repeat(length)
}

/// A PartiQL statement of exactly `length` characters: the form a statement member carries,
/// padded in one of its own attribute values to reach the length under test.
fn statement(length: usize) -> String {
    let frame = "INSERT INTO \"Probe\" VALUE {'pk': 'row', 'pad': ''}";
    let pad = length
        .checked_sub(frame.len())
        .expect("every length under test is longer than the statement's own frame");
    frame.replace("'pad': ''", &format!("'pad': '{}'", "p".repeat(pad)))
}

/// The members under test, with the maximum each one declares.
///
/// The maxima are the model's own, read per member:
/// `smithy_query(query="operation", operation="DisableKinesisStreamingDestination")` gives
/// `StreamArn` targeting `StreamArn`, `@length` 37..1024 (`EnableKinesisStreamingDestination`
/// and `UpdateKinesisStreamingDestination` carry the same member);
/// `smithy_query(query="operation", operation="RestoreTableToPointInTime")` gives
/// `SourceTableArn` targeting `TableArn`, `@length` 1..1024;
/// `smithy_query(query="shape", shape="com.amazonaws.dynamodb#S3Prefix")` gives `@length`
/// 0..1024, which both bulk-operation configurations' `S3KeyPrefix` and the export's
/// `S3Prefix` target; and
/// `smithy_query(query="shape", shape="com.amazonaws.dynamodb#PartiQLStatement")` gives
/// `@length` 1..8192, which every statement member targets.
fn rows() -> Vec<Row> {
    vec![
        (
            "the stream a destination is stopped on",
            "DisableKinesisStreamingDestination",
            "streamArn",
            1024,
            |value| json!({"TableName": "Probe", "StreamArn": value}),
        ),
        (
            "the stream a destination is registered on",
            "EnableKinesisStreamingDestination",
            "streamArn",
            1024,
            |value| json!({"TableName": "Probe", "StreamArn": value}),
        ),
        (
            "the stream a destination's precision is changed on",
            "UpdateKinesisStreamingDestination",
            "streamArn",
            1024,
            |value| json!({"TableName": "Probe", "StreamArn": value}),
        ),
        (
            "the ARN a restore reads its source by",
            "RestoreTableToPointInTime",
            "sourceTableArn",
            1024,
            |value| {
                json!({"SourceTableArn": value, "TargetTableName": "Target",
                       "UseLatestRestorableTime": true})
            },
        ),
        (
            "the prefix a bulk load writes its output under",
            "StartBulkPutItems",
            "outputS3Configuration.s3KeyPrefix",
            1024,
            |value| {
                json!({
                    "TableName": "Probe",
                    "InputS3Configuration": {
                        "S3Bucket": "bucket-name", "InputFormat": "DYNAMODB_JSON",
                    },
                    "OutputS3Configuration": {
                        "S3Bucket": "bucket-name", "OutputType": ["ERROR"],
                        "S3KeyPrefix": value,
                    },
                })
            },
        ),
        (
            "the prefix a bulk load reads its input under",
            "StartBulkPutItems",
            "inputS3Configuration.s3KeyPrefix",
            1024,
            |value| {
                json!({
                    "TableName": "Probe",
                    "InputS3Configuration": {
                        "S3Bucket": "bucket-name", "InputFormat": "DYNAMODB_JSON",
                        "S3KeyPrefix": value,
                    },
                    "OutputS3Configuration": {
                        "S3Bucket": "bucket-name", "OutputType": ["ERROR"],
                    },
                })
            },
        ),
        (
            "the prefix an export writes under",
            "ExportTableToPointInTime",
            "s3Prefix",
            1024,
            |value| {
                json!({"TableArn": table_arn("Probe"), "S3Bucket": "bucket",
                       "S3Prefix": value})
            },
        ),
        (
            "the statement a single PartiQL call runs",
            "ExecuteStatement",
            "statement",
            8192,
            |value| json!({"Statement": value}),
        ),
        (
            "one statement of a PartiQL batch",
            "BatchExecuteStatement",
            "statements.1.member.statement",
            8192,
            |value| json!({"Statements": [{"Statement": value}]}),
        ),
        (
            "one statement of a PartiQL transaction",
            "ExecuteTransaction",
            "transactStatements.1.member.statement",
            8192,
            |value| json!({"TransactStatements": [{"Statement": value}]}),
        ),
    ]
}

/// The value a row of `length` characters submits: a statement member carries a statement,
/// the ARN-only source member carries something spelled as an ARN — a value that is no ARN
/// at all is refused by THAT rule instead
/// (`restore_source_table_arn_is_read_as_an_arn`) — and every other member carries free
/// text.
fn value_for(path: &str, length: usize) -> String {
    if path.ends_with("statement") {
        statement(length)
    } else if path == "sourceTableArn" {
        format!("arn:{}", filler(length - "arn:".len()))
    } else {
        filler(length)
    }
}

/// How far past the declared maximum the value under test reaches.
///
/// One character past it is the boundary; the rest are there because a clause rendered
/// through a ceiling of the server's own is right at the boundary and wrong further out —
/// the recorded defect quoted about 250 characters and then summarised the rest.
const OVERSHOOTS: [usize; 4] = [1, 2, 300, 7000];

#[tokio::test]
async fn a_length_clause_quotes_the_whole_submitted_value() {
    let router = emulator();
    for (case, operation, path, maximum, body) in rows() {
        for overshoot in OVERSHOOTS {
            let value = value_for(path, maximum + overshoot);
            let (status, answered) = call(&router, operation, body(value.clone())).await;
            let said = message(&answered);
            assert_eq!(
                (status, error_code(&answered).as_str()),
                (400, "ValidationException"),
                "case {case:?} ({operation}, {overshoot} past {maximum}): expected 400 \
                 ValidationException, got {status} with {said:?}"
            );
            assert_eq!(
                said,
                format!(
                    "1 validation error detected: Value '{value}' at '{path}' failed to \
                     satisfy constraint: Member must have length less than or equal to \
                     {maximum}"
                ),
                "case {case:?} ({operation}, {overshoot} past {maximum}): expected the whole \
                 submitted value quoted at {path:?}, got {said:?}"
            );
            assert!(
                !said.contains("bytes]") && !said.contains("..."),
                "case {case:?} ({operation}, {overshoot} past {maximum}): the clause must \
                 carry no elision of its own, got {said:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_value_at_the_declared_maximum_earns_no_length_clause() {
    let router = emulator();
    for (case, operation, path, maximum, body) in rows() {
        let value = value_for(path, maximum);
        let (status, answered) = call(&router, operation, body(value)).await;
        let said = message(&answered);
        assert!(
            !said.contains("Member must have length"),
            "case {case:?} ({operation}, exactly {maximum}): the member is admitted at its \
             maximum, so no length clause may be stated, got {status} with {said:?}"
        );
    }
}
