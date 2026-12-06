// SPDX-License-Identifier: CC0-1.0

//! What a RUNNING handler reads and writes about the encryption types a bucket BLOCKS, through
//! the AWS SDK the runtime supplies: Lambda, IAM, the token service and Amazon S3 on ONE
//! engine, a Python function that reads the bucket's default encryption, replaces it and resets
//! it, and every answer checked against what Amazon S3 itself holds.
//!
//! RULE: the SDK a managed runtime supplies answers a call with that operation's OWN output
//! members, so a member the called service reports reaches the handler. `BlockedEncryptionTypes`
//! is "a bucket-level setting for Amazon S3 general purpose buckets used to prevent the upload
//! of new objects encrypted with the specified server-side encryption type"
//! (`smithy_query(query="doc",shape="ServerSideEncryptionRule",
//! member="BlockedEncryptionTypes",
//! model_path="services/service-com-amazonaws-s3-amazons3/smithy-model/com-amazonaws-s3-amazons3.json")`),
//! which the service reports for every rule in force on such a bucket — so a handler reading
//! the configuration is handed the set in force, and a handler that names a set of its own has
//! that set reach the bucket.
//!
//! The rows differ along what the rule generalises over: HOW the bucket came by the
//! configuration the handler reads (nothing configured, an algorithm alone, an algorithm with
//! the Bucket Key on, a configuration naming the customer-key type itself, a configuration
//! naming the published value that blocks nothing) and whether the handler then WITHDRAWS it,
//! which puts the bucket back on the set it carries of its own.
//!
//! The suite RUNS a handler, so it takes the target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mapping_role_access::given_role;
use crate::event_source_mappings::{await_function_active, call};
use crate::handler_bucket_subresource_sdk::{emulator, s3};

/// Where `CreateFunction` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The bucket the handler reads and reconfigures.
const BUCKET: &str = "handler-blocked-types-bucket";

/// The two published `EncryptionType` values
/// (`smithy_query(query="shape",shape="EncryptionType",
/// model_path="services/service-com-amazonaws-s3-amazons3/smithy-model/com-amazonaws-s3-amazons3.json")`
/// reports `values: [NONE, SSE-C]`): the first blocks no upload at all, the second names
/// server-side encryption with customer-provided keys, the one type the setting supports today.
const PERMITTED_TYPE: &str = "NONE";
const CUSTOMER_KEY_TYPE: &str = "SSE-C";

/// The algorithm a general purpose bucket applies by default: "by default, all buckets have a
/// default encryption configuration that uses server-side encryption with Amazon S3 managed
/// keys (SSE-S3)" (`GetBucketEncryption`'s own documentation), which is `AES256`.
const DEFAULT_ALGORITHM: &str = "AES256";

/// One row: what it is called, the rules the handler PUTS before the read (none at all for the
/// bucket as the create left it), what the read must then report, and whether the handler
/// withdraws the configuration afterwards.
struct Row {
    case: &'static str,
    put: Value,
    reported: Value,
    reset: bool,
}

/// How one rule is reported to the assertion: the algorithm, the key, the Bucket Key setting and
/// the blocked set, as primitive values the handler read out of the answer.
fn reported(algorithm: &str, bucket_key: bool, blocked: &[&str]) -> Value {
    json!({
        "algorithm": algorithm,
        "key": Value::Null,
        "bucket_key": bucket_key,
        "blocked": blocked,
    })
}

/// The rows this suite drives, in the order one invocation walks them: each one leaves the
/// bucket in the state the next reads from.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the bucket as the create left it",
            put: Value::Null,
            reported: json!([reported(DEFAULT_ALGORITHM, false, &[CUSTOMER_KEY_TYPE])]),
            reset: false,
        },
        Row {
            case: "a configuration naming the algorithm alone",
            put: json!([{ "ApplyServerSideEncryptionByDefault": { "SSEAlgorithm": DEFAULT_ALGORITHM } }]),
            reported: json!([reported(DEFAULT_ALGORITHM, false, &[CUSTOMER_KEY_TYPE])]),
            reset: false,
        },
        Row {
            case: "a configuration naming the algorithm with the Bucket Key on",
            put: json!([{
                "ApplyServerSideEncryptionByDefault": { "SSEAlgorithm": DEFAULT_ALGORITHM },
                "BucketKeyEnabled": true,
            }]),
            reported: json!([reported(DEFAULT_ALGORITHM, true, &[CUSTOMER_KEY_TYPE])]),
            reset: false,
        },
        Row {
            case: "a configuration the handler names the customer-key type in",
            put: json!([{
                "ApplyServerSideEncryptionByDefault": { "SSEAlgorithm": DEFAULT_ALGORITHM },
                "BlockedEncryptionTypes": { "EncryptionType": [CUSTOMER_KEY_TYPE] },
            }]),
            reported: json!([reported(DEFAULT_ALGORITHM, false, &[CUSTOMER_KEY_TYPE])]),
            reset: true,
        },
        Row {
            case: "a configuration the handler names the unblocking value in",
            put: json!([{
                "ApplyServerSideEncryptionByDefault": { "SSEAlgorithm": DEFAULT_ALGORITHM },
                "BlockedEncryptionTypes": { "EncryptionType": [PERMITTED_TYPE] },
            }]),
            reported: json!([reported(DEFAULT_ALGORITHM, false, &[PERMITTED_TYPE])]),
            reset: false,
        },
    ]
}

/// What the read after a reset must report: the bucket back on the settings it carries of its
/// own, blocked set included.
fn after_reset() -> Value {
    json!([reported(DEFAULT_ALGORITHM, false, &[CUSTOMER_KEY_TYPE])])
}

/// The handler this suite runs: for each row, the replacement it asks for (when any), the read
/// that follows it and — where the row asks — the removal and the read after that, each reported
/// under the row's own name as values the invocation's answer carries.
const HANDLER_SOURCE: &str = r#"
import boto3


def _rules(read):
    """Every rule the read reports, member by member, as primitive values."""
    reported = []
    for rule in read["ServerSideEncryptionConfiguration"]["Rules"]:
        applied = rule.get("ApplyServerSideEncryptionByDefault") or {}
        blocked = rule.get("BlockedEncryptionTypes") or {}
        reported.append(
            {
                "algorithm": applied.get("SSEAlgorithm"),
                "key": applied.get("KMSMasterKeyID"),
                "bucket_key": bool(rule.get("BucketKeyEnabled")),
                "blocked": blocked.get("EncryptionType"),
            }
        )
    return reported


def lambda_handler(event, context):
    client = boto3.client("s3")
    bucket = event["bucket"]
    report = {}
    for row in event["rows"]:
        case = row["case"]
        if row["put"]:
            client.put_bucket_encryption(
                Bucket=bucket,
                ServerSideEncryptionConfiguration={"Rules": row["put"]},
            )
        report[case] = _rules(client.get_bucket_encryption(Bucket=bucket))
        if row["reset"]:
            client.delete_bucket_encryption(Bucket=bucket)
            report[case + "/after the reset"] = _rules(
                client.get_bucket_encryption(Bucket=bucket)
            )
    return report
"#;

/// Create the bucket the handler reconfigures.
async fn given_bucket(router: &MultiServiceRouter, case: &str) {
    let (status, document) = s3(router, "PUT", &format!("/{BUCKET}"), b"").await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected CreateBucket to answer 200, got {status}: {document}"
    );
}

/// Create the function `name`, running as `role_arn`, out of [`HANDLER_SOURCE`].
async fn given_function(router: &MultiServiceRouter, case: &str, name: &str, role_arn: &str) {
    let created = call(
        router,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": name,
            "Role": role_arn,
            "Runtime": "python3.12",
            "Handler": "lambda_function.lambda_handler",
            "Timeout": 60,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(crate::synchronous_invoke_run::package(HANDLER_SOURCE)),
            },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: expected CreateFunction to answer 201, got {} {}",
        created.status,
        created.text()
    );
    await_function_active(router, case, name).await;
}

/// Invoke `name`, handing it the table of rows to walk.
async fn invoked(router: &MultiServiceRouter, case: &str, name: &str, rows: &[Row]) -> Value {
    let payload = json!({
        "bucket": BUCKET,
        "rows": rows
            .iter()
            .map(|row| json!({ "case": row.case, "put": row.put, "reset": row.reset }))
            .collect::<Vec<Value>>(),
    });
    let answered = call(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{name}/invocations"),
        &payload,
    )
    .await;
    assert_eq!(
        answered.status,
        200,
        "case {case:?}: expected HTTP 200 from Invoke, got {} {}",
        answered.status,
        answered.text()
    );
    assert_eq!(
        answered.header("X-Amz-Function-Error"),
        None,
        "case {case:?}: expected the handler to run without a function error, got {}",
        answered.text()
    );
    answered.json()
}

/// RULE: a handler reading a bucket's default encryption through the runtime's SDK is handed the
/// blocked set in force on the bucket, for every rule and in every row — and a set the handler
/// itself names reaches the bucket, which the service's own read then reports.
#[tokio::test]
async fn a_handler_reads_and_writes_the_blocked_encryption_types_through_the_runtimes_sdk() {
    let _stream = crate::invoke_request_id::one_invocation_stream_at_a_time().await;
    let case = "a handler reading and writing a bucket's blocked encryption types";
    let router = emulator();
    given_bucket(&router, case).await;
    let role = given_role(
        &router,
        case,
        "handler-blocked-types-role",
        Some(json!([{ "Effect": "Allow", "Action": "s3:*", "Resource": "*" }])),
    )
    .await;
    let function = "handler-blocked-types-driver";
    given_function(&router, case, function, &role).await;
    let rows = rows();
    let report = invoked(&router, case, function, &rows).await;

    for row in &rows {
        assert_eq!(
            report[row.case], row.reported,
            "case {:?}: the handler's read must report {}, got {}",
            row.case, row.reported, report[row.case]
        );
        if row.reset {
            let label = format!("{}/after the reset", row.case);
            assert_eq!(
                report[&label],
                after_reset(),
                "case {:?}: the read after the reset must report {}, got {}",
                row.case,
                after_reset(),
                report[&label]
            );
        }
    }

    // What Amazon S3 itself holds once the handler has run: the set the LAST row's handler wrote
    // — which is the one the service answers its own clients with, so the handler's view and the
    // bucket's state are one.
    let (status, document) = s3(&router, "GET", &format!("/{BUCKET}?encryption"), b"").await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected GetBucketEncryption to answer 200, got {status}: {document}"
    );
    let expected =
        format!("<BlockedEncryptionTypes><EncryptionType>{PERMITTED_TYPE}</EncryptionType>");
    assert!(
        document.contains(&expected),
        "case {case:?}: expected the service's own answer to carry {expected:?}, got {document}"
    );
}
