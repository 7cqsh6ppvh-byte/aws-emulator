// SPDX-License-Identifier: CC0-1.0

//! What a function's `Timeout` has to have room for: the WHOLE of a conversion the handler
//! makes, at every span a create may state — the documented default included.
//!
//! The rule under test: **a function's `Timeout` — "the amount of time (in seconds) that Lambda
//! allows a function to run before stopping it", whose default is 3 seconds — bounds the work
//! the HANDLER itself does, so a handler whose work is an object read, an in-memory archive
//! build and an object write runs to completion at every `Timeout` the model admits, down to the
//! smallest one, and the artifact it wrote is what Amazon S3 serves.** How fast this emulator
//! interprets that handler decides nothing: a client that configures no `Timeout` at all gets
//! its conversion done.
//!
//! This is the one configuration the suites that RUN handlers do NOT drive: each of them states a
//! generous `Timeout` ([`crate::handler_workbook_pipeline`] states 25 seconds, to cover this test
//! binary's own scheduling), so the DEFAULT span — the span a client that says nothing about
//! `Timeout` really gets, and the one an event-driven pipeline is usually wired with — is pinned
//! here. A run stopped on its deadline is invisible to the client that uploaded the object: the
//! output prefix simply stays empty and the delivery is attempted again only a minute later, so
//! the span a conversion is judged against decides whether the whole pipeline appears to work.
//!
//! The rows differ along what the rule generalises over: the `Timeout` the create states — none
//! at all, the smallest the model allows, and a generous one. The sibling suite
//! [`crate::handler_pipeline_inside_the_default_span`] drives the same conversion from an armed
//! `s3:ObjectCreated:*` notification, where nothing waits for the run at all, and spans the shape
//! of the key instead.
//!
//! The handler, the four services on one engine, the Amazon S3 requests and the assertions over a
//! produced package are [`crate::handler_workbook_pipeline`]'s, so the only thing either suite
//! states of its own is the span its function is created with. The suite RUNS handlers, so it
//! takes the target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mapping_role_access::{given_role_with, BASIC_EXECUTION_POLICY};
use crate::event_source_mappings::{await_function_active, call};
use crate::handler_workbook_pipeline::{
    assert_workbook_holds, csv_text, emulator, object_access, s3_ok, BUCKET, FUNCTIONS_URI,
    OUTPUT_PREFIX, PIPELINE_SOURCE,
};
use crate::invoke_request_id::one_invocation_stream_at_a_time;
use crate::synchronous_invoke_run::package;

/// The default `Timeout` a create that states none takes: "the default is 3 seconds"
/// (`FunctionConfiguration$Timeout`). It is the span the default rows have to fit, and it is
/// never sent in a request — the point of those rows is that the request says nothing.
pub(crate) const DOCUMENTED_DEFAULT_TIMEOUT: i64 = 3;

/// The smallest `Timeout` the model allows (`smithy_query(query="shape",shape="Timeout")`:
/// `@range(min: 1)`), and a generous one well past what this handler needs of its own time.
const SMALLEST_TIMEOUT: i64 = 1;
const GENEROUS_TIMEOUT: i64 = 30;

/// The CSV every row of either suite uploads: three rows of three cells, so a conversion that
/// happened is told from one that did not by what the worksheet holds.
pub(crate) fn source_cells() -> Vec<Vec<String>> {
    [
        ["id", "name", "value"],
        ["1", "alpha", "100"],
        ["2", "beta", "200"],
    ]
    .iter()
    .map(|row| row.iter().map(|cell| (*cell).to_string()).collect())
    .collect()
}

/// The execution role both suites' functions run as: the log grant AWS publishes for one
/// attached by ARN, and the two object actions the handler makes — on the objects of this
/// bucket and on nothing else — as its inline policy.
pub(crate) async fn given_pipeline_role(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
) -> String {
    given_role_with(
        router,
        case,
        name,
        Some(object_access()),
        &[BASIC_EXECUTION_POLICY],
    )
    .await
}

/// Create the function `name` out of the shared pipeline handler, stating `timeout` — or stating
/// NO `Timeout` at all, which is what the default rows are about — and answer the ARN Lambda
/// minted for it.
pub(crate) async fn given_function(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    role_arn: &str,
    timeout: Option<i64>,
) -> String {
    let mut request = json!({
        "FunctionName": name,
        "Role": role_arn,
        "Runtime": "python3.12",
        "Handler": "lambda_function.lambda_handler",
        "Code": {
            "ZipFile": base64::engine::general_purpose::STANDARD.encode(package(PIPELINE_SOURCE)),
        },
    });
    if let Some(timeout) = timeout {
        request["Timeout"] = json!(timeout);
    }
    let created = call(router, "POST", FUNCTIONS_URI, &request).await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: expected CreateFunction to answer 201, got {} {}",
        created.status,
        created.text()
    );
    let reported = created.json();
    assert_eq!(
        reported["Timeout"],
        json!(timeout.unwrap_or(DOCUMENTED_DEFAULT_TIMEOUT)),
        "case {case:?}: expected the function to carry the span the create asked for, got \
         {reported}"
    );
    let arn = reported["FunctionArn"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        !arn.is_empty(),
        "case {case:?}: expected the create to answer the function's ARN, got {reported}"
    );
    await_function_active(router, case, name).await;
    arn
}

/// RULE: the whole conversion is work every span a create may state has room for — the create
/// that states no `Timeout` at all included.
#[tokio::test]
async fn the_whole_conversion_fits_every_span_a_create_may_state() {
    let _stream = one_invocation_stream_at_a_time().await;
    let router = emulator();
    let role = given_pipeline_role(&router, "setup", "default-span-pipeline-role").await;
    s3_ok(&router, "setup", "PUT", &format!("/{BUCKET}"), &[]).await;
    let cells = source_cells();

    // (case, the `Timeout` the create states)
    let rows: &[(&str, Option<i64>)] = &[
        ("no Timeout stated, so the documented default", None),
        (
            "the smallest Timeout the model allows",
            Some(SMALLEST_TIMEOUT),
        ),
        ("a generous Timeout", Some(GENEROUS_TIMEOUT)),
    ];
    for (index, (case, timeout)) in rows.iter().enumerate() {
        let source_key = format!("raw/span-{index}.csv");
        let output_key = format!("{OUTPUT_PREFIX}span-{index}.xlsx");
        s3_ok(
            &router,
            case,
            "PUT",
            &format!("/{BUCKET}/{source_key}"),
            csv_text(&cells).as_bytes(),
        )
        .await;
        let function = format!("default-span-pipeline-{index}");
        given_function(&router, case, &function, &role, *timeout).await;

        let answered = call(
            &router,
            "POST",
            &format!("{FUNCTIONS_URI}/{function}/invocations"),
            &json!({
                "bucket": BUCKET,
                "key": source_key,
                "output": output_key,
                "compressed": true,
            }),
        )
        .await;
        assert_eq!(
            (answered.status, answered.header("x-amz-function-error")),
            (200, None),
            "case {case:?}: the whole conversion must run inside the function's own span, got \
             {} {:?} {}",
            answered.status,
            answered.header("x-amz-function-error"),
            answered.text()
        );
        let report: Value = answered.json()["converted"][0].clone();
        assert_eq!(
            report["rows"],
            json!(cells.len()),
            "case {case:?}: expected one worksheet row per source row, got {report}"
        );

        // What the BUCKET holds: the package is read back where a client reads it and opened as
        // the archive it claims to be, so a run that answered without writing one fails here.
        assert_workbook_holds(&router, case, &output_key, &cells).await;
        let (_headers, stored) = s3_ok(
            &router,
            case,
            "GET",
            &format!("/{BUCKET}/{output_key}"),
            &[],
        )
        .await;
        assert_eq!(
            stored.len() as u64,
            report["bytes"].as_u64().unwrap_or_default(),
            "case {case:?}: expected exactly the package the handler built, got {} bytes against \
             {report}",
            stored.len()
        );
    }
}
