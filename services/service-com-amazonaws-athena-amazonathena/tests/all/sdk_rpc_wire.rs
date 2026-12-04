// SPDX-License-Identifier: CC0-1.0

//! The input bindings a call in the awsJson RPC form carries that [`crate::rpc_wire_form`]'s
//! own rows do not span.
//!
//! THE RULE UNDER TEST is that suite's: a request naming the RPC form is served by the
//! operation its target names, with every input member read out of its JSON body whatever
//! binding the form the model binds gives that member. What is added here are the binding
//! CLASSES that suite's table leaves out — a member the modelled form binds to the query string
//! as a LIST, one it binds there as a BOOLEAN, and two path-label members carried by one call —
//! each followed by the read that reports what the call before it stored, so a member read out
//! of the body is a member that reached this service's state.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{aws_json_request, error_code, router};

/// The `X-Amz-Target` prefix a client names this service by: the Smithy service shape's local
/// name, as `smithy_query(query="service_info")` reports it (`AmazonAthena`).
const TARGET_PREFIX: &str = "AmazonAthena";

/// The Region the harness signs its requests for, and so the Region in the ARN of a resource
/// those requests address.
const REGION: &str = "us-east-1";

/// The workgroup this suite creates, tags, reads back and deletes.
const WORK_GROUP: &str = "rpc-bindings-wg";

/// The prepared statement it creates inside that workgroup, addressed by two path labels.
const STATEMENT: &str = "rpc_bindings_statement";

/// That statement's SQL, read back verbatim.
const STATEMENT_SQL: &str = "SELECT ? AS answered";

/// The tag key and value written onto the workgroup and then removed again.
const TAG_KEY: &str = "rpc-bindings";
const TAG_VALUE: &str = "yes";

/// The ARN of the Athena workgroup `name`, through [`engine::emulator_arn`] — the one canonical
/// ARN builder, so the account segment is the one every generated emulator presents.
fn work_group_arn(name: &str) -> String {
    ::engine::emulator_arn("athena", REGION, &format!("workgroup/{name}"))
}

/// Invoke one operation in the RPC form — `POST /`, the operation in `X-Amz-Target`, the whole
/// input in the body — through the harness's shared builder for that form.
async fn rpc_call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let response = router
        .dispatch(aws_json_request("athena", TARGET_PREFIX, operation, body))
        .await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One row of the table: a call in the RPC form, the status it must be answered with, and the
/// members its answer must carry, each named by its JSON pointer.
struct Call {
    /// The binding class this row exercises.
    case: &'static str,
    /// The operation named in `X-Amz-Target`.
    operation: &'static str,
    /// The whole input, as an SDK client puts it in the body.
    body: Value,
    /// The status the call must be answered with.
    status: u16,
    /// `(pointer, value)` pairs the answer must carry.
    reports: Vec<(&'static str, Value)>,
    /// The wire error code the answer must carry, for a row that is refused.
    error: Option<&'static str>,
}

/// Every member of a call in the RPC form is read out of its body, whatever binding the
/// modelled form gives it — and what one call wrote is what the next one reports.
#[tokio::test]
async fn the_binding_classes_of_an_rpc_call_are_read_out_of_its_body() {
    let router = router();
    let arn = work_group_arn(WORK_GROUP);

    let table: Vec<Call> = vec![
        Call {
            case: "the workgroup the rows below address",
            operation: "CreateWorkGroup",
            body: json!({ "Name": WORK_GROUP }),
            status: 200,
            reports: Vec::new(),
            error: None,
        },
        Call {
            case: "a path label beside members the modelled form binds to the body",
            operation: "CreatePreparedStatement",
            body: json!({
                "WorkGroup": WORK_GROUP,
                "StatementName": STATEMENT,
                "QueryStatement": STATEMENT_SQL,
            }),
            status: 200,
            reports: Vec::new(),
            error: None,
        },
        Call {
            case: "TWO path labels carried by one call, and nothing else",
            operation: "GetPreparedStatement",
            body: json!({ "WorkGroup": WORK_GROUP, "StatementName": STATEMENT }),
            status: 200,
            reports: vec![
                ("/PreparedStatement/StatementName", json!(STATEMENT)),
                ("/PreparedStatement/QueryStatement", json!(STATEMENT_SQL)),
            ],
            error: None,
        },
        Call {
            case: "a path label beside a list the modelled form binds to the body",
            operation: "TagResource",
            body: json!({
                "ResourceARN": arn,
                "Tags": [{ "Key": TAG_KEY, "Value": TAG_VALUE }],
            }),
            status: 200,
            reports: Vec::new(),
            error: None,
        },
        Call {
            case: "the tag that write stored, read back by its own reader",
            operation: "ListTagsForResource",
            body: json!({ "ResourceARN": arn }),
            status: 200,
            reports: vec![
                ("/Tags/0/Key", json!(TAG_KEY)),
                ("/Tags/0/Value", json!(TAG_VALUE)),
            ],
            error: None,
        },
        Call {
            case: "a LIST-valued member the modelled form binds to the query string",
            operation: "UntagResource",
            body: json!({ "ResourceARN": arn, "TagKeys": [TAG_KEY] }),
            status: 200,
            reports: Vec::new(),
            error: None,
        },
        Call {
            case: "the removal that call made, read back by its own reader",
            operation: "ListTagsForResource",
            body: json!({ "ResourceARN": arn }),
            status: 200,
            reports: vec![("/Tags", json!([]))],
            error: None,
        },
        Call {
            case: "a BOOLEAN member the modelled form binds to the query string",
            operation: "DeleteWorkGroup",
            body: json!({ "WorkGroup": WORK_GROUP, "RecursiveDeleteOption": true }),
            status: 200,
            reports: Vec::new(),
            error: None,
        },
        Call {
            case: "the delete that call made, read back by its own reader",
            operation: "GetWorkGroup",
            body: json!({ "WorkGroup": WORK_GROUP }),
            status: 400,
            reports: Vec::new(),
            error: Some("InvalidRequestException"),
        },
    ];

    for row in &table {
        let case = row.case;
        let (status, answer) = rpc_call(&router, row.operation, &row.body).await;
        assert_eq!(
            status, row.status,
            "case {case:?}: expected {} {} in the RPC form, got {status} with {answer:?}",
            row.operation, row.status
        );
        for (pointer, expected) in &row.reports {
            let actual = answer.pointer(pointer).cloned().unwrap_or(Value::Null);
            assert_eq!(
                &actual, expected,
                "case {case:?}: expected {} to report {pointer} as {expected:?}, got {actual:?} \
                 in {answer:?}",
                row.operation
            );
        }
        if let Some(expected) = row.error {
            let actual = error_code(&answer);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {} to be refused as {expected:?}, got {actual:?} with \
                 {answer:?}",
                row.operation
            );
        }
    }
}
