// SPDX-License-Identifier: CC0-1.0

//! A `LAMBDA()` call of a metric math expression reads its series from a DATA SOURCE: the
//! Lambda connector the call names, invoked with a `GetMetricData` event.
//!
//! Driven end to end over the wire through the real `MultiServiceRouter` with CloudWatch and
//! AWS Lambda on one engine, so what is asserted is what a client sees: the series the RUNNING
//! connector answered with, and the status or the refusal its answer leads to.
//!
//! The RULE asserted: `LAMBDA('<function>', …)` invokes that function with the window and
//! granularity the query asks over and the arguments the call passes, and reports what it
//! answered — its `MetricDataResults` as the query's series; an `Error` whose `Code` is
//! `Validation` as a refusal of the whole call, in the connector's own message under the query
//! that called it; any other `Error` as that result's own status, translated from the error's
//! code; and a connector whose resource-based policy does not admit the invocation as the
//! `Forbidden` status, with no values either way.
//!
//! The rows differ along what the rule generalises over: what the connector answers, whether
//! the call stands alone or inside another expression, and whether the connector's policy
//! grants the invocation at all.

use std::io::Write as _;

use base64::Engine as _;
use serde_json::{json, Value};

use crate::harness::REGION;
use crate::lambda_alarm_actions::{emulator_with_lambda, lambda, until_active};

/// One minute, in the epoch seconds the window below is measured in.
const MINUTE: f64 = 60.0;

/// The principal AWS has a client grant a CloudWatch data source's invocation to.
const DATA_SOURCE_PRINCIPAL: &str = "lambda.datasource.cloudwatch.amazonaws.com";

/// The IAM action that invocation performs.
const INVOKE_ACTION: &str = "lambda:InvokeFunction";

/// The module and attribute the deployment package carries its handler as.
const HANDLER: &str = "lambda_function.lambda_handler";

/// The role the created connector names. No IAM store is mounted here, so it is a value the
/// create carries rather than a record this suite relies on.
const ROLE: &str = "arn:aws:iam::000000000000:role/lambda-exec";

/// The connector this suite deploys: it answers the event it is handed according to the first
/// argument the call passed it, so one function serves every row.
///
/// The `error` mode answers with the documented `Error` object under the CODE the call passed
/// after it, which is how a caller picks the fault a connector reports.
const CONNECTOR_SOURCE: &str = r#"
def lambda_handler(event, context):
    request = event.get("GetMetricDataRequest") or {}
    arguments = request.get("Arguments") or []
    mode = arguments[0] if arguments else "series"
    start = int(request.get("StartTime") or 0)
    period = int(request.get("Period") or 60)
    if mode == "refuse":
        return {"Error": {"Code": "Validation", "Value": "the dataset test-set is unknown"}}
    if mode == "fail":
        return {"Error": {"Code": "Internal", "Value": "the data store is unreachable"}}
    if mode == "error":
        code = arguments[1] if len(arguments) > 1 else "Internal"
        token = arguments[2] if len(arguments) > 2 else ""
        return {"Error": {"Code": code, "Value": "store " + str(token) + " did not answer"}}
    if mode == "raise":
        raise Exception("the connector crashed")
    return {"MetricDataResults": [{
        "StatusCode": "Complete",
        "Label": "connector " + str(mode),
        "Timestamps": [start, start + period],
        "Values": [1.0, 2.0],
    }]}
"#;

/// A .zip deployment package holding the connector as `lambda_function.py`, base64-encoded the
/// way `FunctionCode$ZipFile` carries one.
fn package() -> String {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options: zip::write::FileOptions<'_, '_, ()> = zip::write::FileOptions::default();
        writer
            .start_file("lambda_function.py", options)
            .expect("the entry starts");
        writer
            .write_all(CONNECTOR_SOURCE.as_bytes())
            .expect("the entry's bytes");
        writer.finish().expect("a finished archive");
    }
    base64::engine::general_purpose::STANDARD.encode(buffer.into_inner())
}

/// Create the connector and answer the ARN Lambda assigned it.
pub(crate) async fn create_connector(
    emulator: &crate::harness::Emulator,
    case: &str,
    name: &str,
) -> String {
    let (status, created) = lambda(
        emulator,
        "POST",
        "/2015-03-31/functions",
        Some(json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": HANDLER,
            "Timeout": 20,
            "Code": {"ZipFile": package()},
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected HTTP 201 from Lambda CreateFunction, got {status} ({created})"
    );
    created["FunctionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a FunctionArn, got {created}"))
        .to_string()
}

/// Grant the data-source principal the invocation of `function`, which is how a client admits
/// a CloudWatch data source onto its connector — scoped by `source_account` when the row writes
/// the grant the way AWS has a client scope a service principal's.
pub(crate) async fn grant_data_source(
    emulator: &crate::harness::Emulator,
    case: &str,
    function: &str,
    source_account: Option<&str>,
) {
    let mut body = json!({
        "StatementId": "cloudwatch-data-source",
        "Action": INVOKE_ACTION,
        "Principal": DATA_SOURCE_PRINCIPAL,
    });
    if let Some(account) = source_account {
        body["SourceAccount"] = json!(account);
    }
    let (status, answered) = lambda(
        emulator,
        "POST",
        &format!("/2015-03-31/functions/{function}/policy"),
        Some(body),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected HTTP 201 from Lambda AddPermission, got {status} ({answered})"
    );
}

/// One CloudWatch `GetMetricData` over `queries`, answering its status and body.
pub(crate) async fn read(
    emulator: &crate::harness::Emulator,
    base: f64,
    queries: Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("monitoring.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header(
            "x-amz-target",
            format!("{}.GetMetricData", crate::harness::TARGET_PREFIX),
        )
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTESTTESTTEST/20260101/{REGION}/monitoring/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(
            json!({
                "MetricDataQueries": queries,
                "StartTime": base,
                "EndTime": base + 2.0 * MINUTE,
                "ScanBy": "TimestampAscending",
            })
            .to_string(),
        ))
        .expect("the test request is well formed");
    let response = emulator.router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered = response.into_body();
    let parsed: Value = serde_json::from_slice(&answered).unwrap_or(Value::Null);
    (status, parsed)
}

/// A minute-aligned instant ten minutes in the past, where the documented `StartTime` rounding
/// leaves it as the request wrote it.
pub(crate) fn base_time() -> f64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64();
    (now / MINUTE).floor() * MINUTE - 10.0 * MINUTE
}

/// What one result of the answer carries: its label, its status and its values.
pub(crate) fn result_of(body: &Value, id: &str) -> (String, String, Vec<f64>) {
    let results = body
        .get("MetricDataResults")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let found = results
        .iter()
        .find(|result| result.get("Id").and_then(Value::as_str) == Some(id))
        .unwrap_or_else(|| panic!("expected a result for the query {id:?}, got {body}"));
    (
        found
            .get("Label")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        found
            .get("StatusCode")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        found
            .get("Values")
            .and_then(Value::as_array)
            .map(|values| values.iter().filter_map(Value::as_f64).collect())
            .unwrap_or_default(),
    )
}

/// The time stamps one result of the answer carries, in the order the response listed them.
pub(crate) fn timestamps_of(body: &Value, id: &str) -> Vec<Value> {
    body.get("MetricDataResults")
        .and_then(Value::as_array)
        .and_then(|results| {
            results
                .iter()
                .find(|result| result.get("Id").and_then(Value::as_str) == Some(id))
        })
        .and_then(|result| result.get("Timestamps"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The messages one result of the answer carries, in the order the response listed them.
pub(crate) fn messages_of(body: &Value, id: &str) -> Vec<Value> {
    body.get("MetricDataResults")
        .and_then(Value::as_array)
        .and_then(|results| {
            results
                .iter()
                .find(|result| result.get("Id").and_then(Value::as_str) == Some(id))
        })
        .and_then(|result| result.get("Messages"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The text a client reads off a refusal body.
fn message_of(body: &Value) -> String {
    ["message", "Message"]
        .iter()
        .find_map(|member| body.get(*member).and_then(Value::as_str))
        .unwrap_or_default()
        .to_string()
}

/// RULE: a data-source call reports what the connector it names answered — its results as the
/// query's series, under the label the connector gave them.
#[tokio::test]
async fn a_data_source_query_reports_what_its_connector_answered() {
    let case = "a connector answering a series";
    let emulator = emulator_with_lambda();
    let base = base_time();
    let function = "metric-data-connector";
    create_connector(&emulator, case, function).await;
    grant_data_source(&emulator, case, function, None).await;
    until_active(&emulator, case, function).await;

    for (case, expression, expected_label, expected_values) in [
        (
            "the call on its own",
            format!("LAMBDA('{function}', 'series')"),
            "connector series".to_string(),
            vec![1.0, 2.0],
        ),
        (
            "the call carrying another argument",
            format!("LAMBDA('{function}', 'loadtest', 3)"),
            "connector loadtest".to_string(),
            vec![1.0, 2.0],
        ),
        (
            // The call's value is an array of series, so it stands where one does: the query's
            // own `Id` labels what the expression computed from it.
            "the call inside another expression",
            format!("SUM(LAMBDA('{function}', 'series')) * 10"),
            "healthy".to_string(),
            vec![10.0, 20.0],
        ),
    ] {
        let (status, body) = read(
            &emulator,
            base,
            json!([{"Id": "healthy", "Expression": expression, "Period": 60}]),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with {body}"
        );
        let (label, found_status, values) = result_of(&body, "healthy");
        assert_eq!(
            values, expected_values,
            "case {case:?}: expected the connector's series {expected_values:?}, got {values:?} \
             in {body}"
        );
        assert_eq!(
            label, expected_label,
            "case {case:?}: expected the label {expected_label:?}, got {label:?}"
        );
        assert_eq!(
            found_status, "Complete",
            "case {case:?}: expected the status Complete, got {found_status:?} in {body}"
        );
    }
}

/// RULE: a connector that REFUSES the request refuses the whole call, in its own message under
/// the query that called it — and a connector that failed is that one result's `InternalError`.
#[tokio::test]
async fn a_connectors_refusal_refuses_the_call_and_its_failure_is_one_result() {
    let case = "a connector refusing the request";
    let emulator = emulator_with_lambda();
    let base = base_time();
    let function = "refusing-connector";
    create_connector(&emulator, case, function).await;
    grant_data_source(&emulator, case, function, None).await;
    until_active(&emulator, case, function).await;

    // The refusing query arrives beside a control query that the same connector answers, so
    // what the refusal governs is the WHOLE call and not just its own result.
    let (status, body) = read(
        &emulator,
        base,
        json!([
            {"Id": "good", "Expression": format!("LAMBDA('{function}', 'series')"), "Period": 60},
            {"Id": "bad", "Expression": format!("LAMBDA('{function}', 'refuse')"), "Period": 60},
        ]),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400, got {status} with {body}"
    );
    let expected = "Error in expression 'bad': the dataset test-set is unknown";
    let found = message_of(&body);
    assert_eq!(
        found, expected,
        "case {case:?}: expected the message {expected:?}, got {found:?} in {body}"
    );

    // A connector reporting a failure of its OWN, or raising, produces no data: the result
    // carries the modelled InternalError status with no values, and the request is answered.
    // What the connector SAID about a failure it reported travels with that result, beside
    // CloudWatch's own note naming the status it translated that error into.
    for (case, mode, expected_messages) in [
        (
            "a connector reporting a failure of its own",
            "fail",
            vec![
                json!({"Code": "Internal", "Value": "the data store is unreachable"}),
                json!({
                    "Code": "Lambda",
                    "Value": "The Lambda function returned StatusCode 'InternalError'",
                }),
            ],
        ),
        ("a connector that raised", "raise", Vec::new()),
    ] {
        let (status, body) = read(
            &emulator,
            base,
            json!([{
                "Id": "healthy",
                "Expression": format!("LAMBDA('{function}', '{mode}')"),
                "Period": 60,
            }]),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with {body}"
        );
        let (_label, found_status, values) = result_of(&body, "healthy");
        assert_eq!(
            found_status, "InternalError",
            "case {case:?}: expected the status InternalError, got {found_status:?} in {body}"
        );
        assert!(
            values.is_empty(),
            "case {case:?}: expected no values for a connector that produced none, got {values:?}"
        );
        let messages = messages_of(&body, "healthy");
        assert_eq!(
            messages, expected_messages,
            "case {case:?}: expected the messages {expected_messages:?}, got {messages:?} in \
             {body}"
        );
    }
}

/// RULE: a connector whose resource-based policy does not admit this service's invocation is
/// not invoked at all, and the result reports the modelled `Forbidden` status.
///
/// The rows differ along the FORM the grant takes: none at all, the unscoped grant, the grant
/// AWS has a client scope to the account whose CloudWatch reads the source, and the same scope
/// naming another account.
#[tokio::test]
async fn a_connector_that_grants_nothing_is_forbidden() {
    let own_account = ::emulator_server::emulator_account_id().to_string();
    for (index, (case, grant, admitted)) in [
        ("a connector granting the data source nothing", None, false),
        ("an unscoped grant of the invocation", Some(None), true),
        (
            "a grant scoped to the account reading the source",
            Some(Some(own_account.clone())),
            true,
        ),
        (
            "a grant scoped to another account",
            Some(Some("210987654321".to_string())),
            false,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let emulator = emulator_with_lambda();
        let base = base_time();
        let function = format!("data-source-grant-{index}");
        create_connector(&emulator, case, &function).await;
        if let Some(source_account) = grant {
            grant_data_source(&emulator, case, &function, source_account.as_deref()).await;
        }
        until_active(&emulator, case, &function).await;

        let (status, body) = read(
            &emulator,
            base,
            json!([{
                "Id": "healthy",
                "Expression": format!("LAMBDA('{function}', 'series')"),
                "Period": 60,
            }]),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with {body}"
        );
        let (_label, found_status, values) = result_of(&body, "healthy");
        let (expected_status, expected_values) = if admitted {
            ("Complete", vec![1.0, 2.0])
        } else {
            ("Forbidden", Vec::new())
        };
        assert_eq!(
            found_status, expected_status,
            "case {case:?}: expected the status {expected_status:?}, got {found_status:?} in \
             {body}"
        );
        assert_eq!(
            values, expected_values,
            "case {case:?}: expected the values {expected_values:?}, got {values:?} in {body}"
        );
    }
}
