// SPDX-License-Identifier: CC0-1.0

//! The legacy query report a refusal of a body this endpoint's JSON wire could not READ
//! carries, driven over the wire (`POST /` with `X-Amz-Target: AmazonSQS.<Operation>`)
//! through the shared harness in [`super::support`].
//!
//! The rule under test: this service's model carries the protocol modifier
//! `awsQueryCompatible`, so EVERY error answer names its class twice — the error shape in
//! the body's `__type`, and the legacy query code of the same class in the
//! `x-amzn-query-error` response header beside the fault side. That holds for the refusal
//! the framework renders OUTSIDE the per-operation sequence too: a body whose JSON types the
//! operation's modelled shapes cannot hold is answered as the serialization fault it is, and
//! the query code of that class is `MalformedInput`. With the header missing the error
//! degrades to an unclassified client fault for every SDK that still maps this API's errors
//! through the query code, which is what the modifier exists for.
//!
//! The rows span what the rule generalises over: the OPERATION, the MEMBER whose declared
//! shape the body contradicts (a string, an integer, a list, a map, a batch entry), WHICH
//! JSON type the body held there, and whether the client sent the query-mode opt-in at all —
//! nothing of the REQUEST decides the report, so a client that opts in and one that does not
//! read the same two names.
//!
//! The classes the same header reports for every OTHER layer that answers an error — a
//! handler's modelled error, a parameter refusal, an authorization denial — are
//! [`super::query_compatible_error_envelope`]'s.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::support::{
    call_in_query_mode, call_with_headers, create_ok, emulator, error_shape, ok, QUERY_ERROR_HEADER,
};

/// The class such a refusal names in the body: the shape id of the request framework in
/// front of Amazon SQS, written out here rather than read off the service so a name that
/// drifts from the one a client resolves its typed exception from fails this suite.
const SHAPE: &str = "com.amazon.coral.service#SerializationException";

/// The legacy query code of that class, with the fault side a refusal the caller caused is
/// reported under.
const QUERY_REPORT: &str = "MalformedInput;Sender";

/// The status it carries: the caller's serializer wrote a body this API cannot read, which
/// is a fault in the request.
const STATUS: u16 = 400;

/// Bodies whose JSON types no shape of the operation can hold, with the operation each is
/// sent as.
///
/// Each row contradicts one member's declared shape: a string member given a number, an
/// integer member given a string, a list given a scalar and a structure, a map given a list,
/// and a batch entry given a number.
fn unreadable_bodies(url: &str) -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "a number where a string member is declared",
            "ReceiveMessage",
            json!({"QueueUrl": 5}),
        ),
        (
            "a string where an integer member is declared",
            "ReceiveMessage",
            json!({"QueueUrl": url, "MaxNumberOfMessages": "two"}),
        ),
        (
            "a scalar where a list member is declared",
            "ReceiveMessage",
            json!({"QueueUrl": url, "MessageAttributeNames": 42}),
        ),
        (
            "a structure in a list of strings",
            "ReceiveMessage",
            json!({"QueueUrl": url, "MessageAttributeNames": [{"a": "b"}]}),
        ),
        (
            "a list where a map member is declared",
            "SetQueueAttributes",
            json!({"QueueUrl": url, "Attributes": []}),
        ),
        (
            "a number where a batch entry is declared",
            "SendMessageBatch",
            json!({"QueueUrl": url, "Entries": [7]}),
        ),
    ]
}

/// Assert one answer: the status, the class in the body and the legacy report in the header.
fn assert_reported(case: &str, status: u16, headers: &http::HeaderMap, answer: &Value) {
    assert_eq!(
        (status, error_shape(answer)),
        (STATUS, SHAPE.to_string()),
        "case {case}: expected a {STATUS} naming {SHAPE}, got {status} with {answer}"
    );
    assert_eq!(
        headers
            .get(QUERY_ERROR_HEADER)
            .and_then(|value| value.to_str().ok()),
        Some(QUERY_REPORT),
        "case {case}: expected {QUERY_ERROR_HEADER} {QUERY_REPORT:?}, got {answer}"
    );
}

/// A body the JSON wire cannot read is answered with its class in the body AND the legacy
/// query code of that class in the header — for a client that sends the query-mode opt-in
/// and for one that does not.
#[tokio::test]
async fn an_unreadable_body_reports_its_legacy_query_code() {
    let router = emulator();
    let url = create_ok(&router, "unreadable-body-report", &json!({})).await;

    for (case, operation, body) in unreadable_bodies(&url) {
        let (status, headers, answer) = call_with_headers(&router, operation, &body).await;
        assert_reported(&format!("{operation} with {case}"), status, &headers, &answer);

        // The same answer for a query-compatible SDK, which sends the opt-in: nothing of the
        // request decides the report.
        let (status, headers, answer) = call_in_query_mode(&router, operation, &body).await;
        assert_reported(
            &format!("{operation} with {case}, under the query-mode opt-in"),
            status,
            &headers,
            &answer,
        );
    }

    // A body this wire CAN read is still served afterwards, and carries no report at all:
    // the header names an error class, so a success has none to name.
    assert_served(&router, &url).await;
}

/// One well-formed call, which must be served and must carry no error report.
async fn assert_served(router: &MultiServiceRouter, url: &str) {
    let (status, headers, answer) = call_with_headers(
        router,
        "SendMessage",
        &json!({"QueueUrl": url, "MessageBody": "payload"}),
    )
    .await;
    assert_eq!(
        (status, headers.get(QUERY_ERROR_HEADER).is_some()),
        (200, false),
        "case a body the wire can read: expected a 200 carrying no {QUERY_ERROR_HEADER}, got \
         {status} with {answer}"
    );
    // And the message it carried really is on the queue.
    let reported = ok(
        router,
        "GetQueueAttributes",
        json!({"QueueUrl": url, "AttributeNames": ["ApproximateNumberOfMessages"]}),
    )
    .await;
    assert_eq!(
        reported["Attributes"]["ApproximateNumberOfMessages"].as_str(),
        Some("1"),
        "case a body the wire can read: the message must be enqueued, got {reported}"
    );
}
