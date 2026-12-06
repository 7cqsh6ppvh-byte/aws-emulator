// SPDX-License-Identifier: CC0-1.0

//! The size a REQUEST to one operation of this service may reach, and the refusal for one
//! that passes it.
//!
//! # The rule
//!
//! A quota on the size of the request itself is separate from any quota on what the request
//! would store. `AddPermission` is where the two meet: it binds
//! `PolicyLengthExceededException` for a grant that would push the function's
//! resource-based policy past the policy quota, and the model also declares
//! `RequestTooLargeException` — "The request payload exceeded the … request body … quota",
//! `@error("client")` with `@httpError(413)`
//! (`smithy_query(query="shape",shape="RequestTooLargeException",model_path="services/service-com-amazonaws-lambda-awsgirapiservice/smithy-model/com-amazonaws-lambda-awsgirapiservice.json")`)
//! — for a request whose own body is too big to accept at all. The two are different
//! conditions and are answered at different statuses, because a caller acts on them
//! differently: a 413 says to send less in ONE call, a 400 policy-length refusal says the
//! resulting policy is too big however it is sent.
//!
//! So a request whose body exceeds the quota published for the operation it addresses is
//! refused `413 RequestTooLargeException`, stating that quota and that operation:
//! `Request must be smaller than <quota> bytes for the <operation> operation`. Both parts
//! are variables of one sentence, which is why the quota is a per-operation table rather
//! than a constant: each row is the quota AWS publishes for that operation, and an
//! operation with no row has no body quota this emulator knows of and is never refused
//! here.
//!
//! An INVOCATION's payload is held to a different quota and refused in a different sentence
//! ([`refusing_payload`]), because the two refusals are about different things: a per-operation
//! request quota is the OPERATION's, while the payload cap is the INVOCATION TYPE's — the
//! caller chose that type, and changing it (or splitting the payload) is what gets the request
//! under the cap. So that refusal states what the caller acts on: the size submitted, the
//! invocation type that imposed the cap, and the cap
//! ([`payload_too_large_message`]). The RESPONSE-STREAMING invocation carries a payload too,
//! and is held to the synchronous cap in that same sentence
//! ([`refusing_streamed_payload`]).
//!
//! # What this emulator can and cannot refuse here
//!
//! The refusal is the SERVICE's, so it is answered to every request that reaches this
//! service: an in-process caller's (another emulated service calling this one over the
//! callback) as much as a client's. A request far larger than that is not this layer's to
//! answer at all — the core buffers at most a fixed number of bytes of a request body on the
//! production serve path and answers a status-only `413` before any service is handed the
//! request — so the operations whose published quota is above that cap are refused by the
//! core, with no error code, however this table is written.
//!
//! # Why it is stated here
//!
//! The check is on the request's BODY, before it is read as that operation's input: a body
//! past the quota is refused whatever it holds, so no handler — which is only ever handed
//! an input the framework already deserialized and validated — can answer for it. The one
//! seam that sees the whole request as it arrived is the per-operation wrapper every
//! modelled operation of this service is served behind ([`crate::service`]), so the rule
//! lives beside it and is applied to every operation alike.
//!
//! The answer is this service's error envelope, built here rather than from the operation's
//! modelled error enum, because `AddPermission` does not BIND `RequestTooLargeException` in
//! the on-disk model while AWS answers it there: the status and the error code come from the
//! error shape the model declares, and the message member is the one AWS's recorded body
//! carries it in. The class of the fault is named on it by
//! [`crate::service::fault_class`], as it is on every other error body of this service.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse, StatusCode};
use aws_smithy_types::body::SdkBody;

/// The error code a request past its operation's quota is refused as on the WIRE, and so
/// the `x-amzn-errortype` the refusal carries.
///
/// It is the code AWS's recorded answer names, which is not the name of the modelled shape:
/// the model declares `RequestTooLargeException` — `@error("client")` with
/// `@httpError(413)`
/// (`smithy_query(query="shape",shape="RequestTooLargeException",model_path="services/service-com-amazonaws-lambda-awsgirapiservice/smithy-model/com-amazonaws-lambda-awsgirapiservice.json")`),
/// which is how an SDK models the refusal — while the answer on the wire names the entity
/// that was too large (corpus `simparity-wire-aws-v1`, fixture
/// `lam-err-policy-length-exceeded`).
const REQUEST_TOO_LARGE: &str = "RequestEntityTooLargeException";

/// The status that shape declares (`@httpError(413)`).
const REQUEST_TOO_LARGE_STATUS: u16 = 413;

/// The member AWS's recorded body for this refusal carries its sentence in.
const MESSAGE_MEMBER: &str = "Message";

/// The member every error body of this service names its error shape in.
const SHAPE_MEMBER: &str = "__type";

/// The largest request body one operation of this service accepts.
struct BodyQuota {
    /// The operation, as the model names it — the name the routing table is keyed by.
    operation: &'static str,
    /// The quota AWS publishes for that operation's request, in bytes.
    max_bytes: usize,
}

/// Every operation of this service with a published request-body quota, one row each.
///
/// A row is the quota for that operation and nothing else: the sentence names both, so two
/// operations with different quotas are refused with their own. An operation absent from
/// this table is never refused for its size here.
const BODY_QUOTAS: &[BodyQuota] = &[
    // AddPermission: 5 KB. Recorded behaviour (corpus `simparity-wire-aws-v1`, fixture
    // `lam-err-policy-length-exceeded`): a request over it is answered 413, naming this
    // quota, while the resource policy's own 20480-byte quota is answered 400.
    BodyQuota {
        operation: "AddPermission",
        max_bytes: 5_120,
    },
    // CreateEventSourceMapping: 5 KB, the same envelope quota. Recorded behaviour (corpus
    // `simparity-wire-aws-v1`, fixture
    // `lambda-esm-kms-key-arn-at-model-maximum-refused-by-request-size-cap`): a create whose
    // body is pushed past it — by a member the model admits thousands of characters in — is
    // answered 413 naming this quota and this operation, and no mapping is created.
    BodyQuota {
        operation: "CreateEventSourceMapping",
        max_bytes: 5_120,
    },
    // The operations that carry an ARCHIVE INLINE — a deployment package
    // (`FunctionCode$ZipFile` on a create, `UpdateFunctionCodeRequest$ZipFile` on an update)
    // or a layer archive (`LayerVersionContentInput$ZipFile`) — each have a published
    // request quota of their own, and AWS's `413` for each of them names that operation's
    // own number. They are stated per operation rather than as one shared constant because
    // the numbers differ: the quota is on the whole REQUEST, so it is neither the account's
    // `CodeSizeZipped` limit ("the maximum size of a deployment package when it's uploaded
    // directly to Lambda", `crate::state::CODE_SIZE_ZIPPED_LIMIT`) nor a fixed multiple of
    // it — an archive travels inline as base64, 4 bytes per 3 (RFC 4648 §4), and each
    // operation's request carries different members around it.
    //
    // The number in each row is the one AWS's own refusal for that operation states, and it
    // is quoted into the sentence verbatim ([`too_large_message`]), so a row may not be
    // "rounded" to a neighbouring quota.
    BodyQuota {
        operation: "CreateFunction",
        max_bytes: 69_905_067,
    },
    BodyQuota {
        operation: "UpdateFunctionCode",
        max_bytes: 70_167_211,
    },
    BodyQuota {
        operation: "PublishLayerVersion",
        max_bytes: 70_167_211,
    },
];

/// The sentence a request past `max_bytes` for `operation` is refused with.
fn too_large_message(operation: &str, max_bytes: usize) -> String {
    format!("Request must be smaller than {max_bytes} bytes for the {operation} operation")
}

/// The sentence an INVOCATION whose payload is past the cap of its invocation type is refused
/// with: the size that payload actually was, the invocation type that imposed the cap, and the
/// cap itself.
///
/// `pub(crate)` because every entry point that carries an invocation payload answers the one
/// sentence for it, the response-streaming one included
/// ([`crate::ops::invoke_with_response_stream`]), rather than wording a second copy of it.
pub(crate) fn payload_too_large_message(
    payload_bytes: usize,
    invocation_type: &str,
    limit: usize,
) -> String {
    format!(
        "{payload_bytes} byte payload is too large for the {invocation_type} invocation type \
         (limit {limit} bytes)"
    )
}

/// How this service refuses a request to `operation` whose body is past the quota
/// published for it, or `None` when it is within it — which includes every operation this
/// emulator knows no request quota for.
pub(super) fn refusing_body(operation: &str, req: &RtRequest) -> Option<RtResponse> {
    let body_bytes = req.body().bytes().map_or(0, <[u8]>::len);
    if let Some(refusal) = refusing_payload(operation, req, body_bytes) {
        return Some(refusal);
    }
    let quota = BODY_QUOTAS
        .iter()
        .find(|quota| quota.operation == operation)?;
    if body_bytes <= quota.max_bytes {
        return None;
    }
    Some(too_large_response(&too_large_message(
        operation,
        quota.max_bytes,
    )))
}

/// The operation whose request body IS the event payload a function is invoked with, and
/// whose quota is therefore the INVOCATION TYPE's rather than the operation's.
const INVOKE: &str = "Invoke";

/// The header `Invoke` binds its `InvocationType` to
/// (`smithy_query(query="operation",operation="Invoke")`).
const INVOCATION_TYPE_HEADER: &str = "x-amz-invocation-type";

/// The `InvocationType` whose payload quota is the asynchronous one.
const INVOCATION_TYPE_EVENT: &str = "Event";

/// The `InvocationType` an invocation that names none is: "RequestResponse (default) –
/// Invoke the function synchronously" (the model's own `InvocationType` documentation).
const INVOCATION_TYPE_REQUEST_RESPONSE: &str = "RequestResponse";

/// The `InvocationType` that validates parameters and runs nothing, whose payload is still
/// the synchronous one's.
const INVOCATION_TYPE_DRY_RUN: &str = "DryRun";

/// Every value the model's `InvocationType` enum admits
/// (`smithy_query(query="shape",shape="InvocationType")`: `DryRun | Event |
/// RequestResponse`).
///
/// A header carrying anything else names no invocation type the service accepts, so the
/// quota check leaves it to the boundary validator rather than naming the caller's text in
/// a quota sentence.
const INVOCATION_TYPES: &[&str] = &[
    INVOCATION_TYPE_DRY_RUN,
    INVOCATION_TYPE_EVENT,
    INVOCATION_TYPE_REQUEST_RESPONSE,
];

/// "For synchronous invocations, the maximum payload size is 6 MB" (the model's own
/// `Invoke` documentation).
///
/// `pub(crate)` because it is the quota of the invocation itself and not of this front door:
/// an event source mapping hands each of its batches to its function through exactly such an
/// invocation, so the batch it assembles is bounded by this same figure
/// ([`crate::state::event_source_poller`]) rather than by a second copy of it.
pub(crate) const MAX_SYNCHRONOUS_PAYLOAD_BYTES: usize = 6 * 1024 * 1024;

/// "For asynchronous invocations, the maximum payload size is 1 MB" (the model's own
/// `Invoke` documentation).
const MAX_ASYNCHRONOUS_PAYLOAD_BYTES: usize = 1024 * 1024;

/// How an INVOCATION whose payload is past the quota for its invocation type is refused.
///
/// The quota is the invocation TYPE's — "The maximum payload size is 6 MB for synchronous
/// invocations and 1 MB for asynchronous invocations" — so which one applies is read off
/// the request's own `InvocationType` header, and the refusal states that cap beside the two
/// things that say how far over the request was and which choice imposed the cap: the size
/// the payload actually had, and the invocation type ([`payload_too_large_message`]).
///
/// The type named has to be one the model declares ([`INVOCATION_TYPES`]): a header carrying
/// anything else names no invocation type, so there is no quota of its to state and nothing
/// of the caller's text is reflected — the request falls through to the boundary validator,
/// which refuses the value against the modelled enum.
fn refusing_payload(operation: &str, req: &RtRequest, body_bytes: usize) -> Option<RtResponse> {
    if operation != INVOKE {
        return None;
    }
    let invocation_type = match req.headers().get(INVOCATION_TYPE_HEADER) {
        None => INVOCATION_TYPE_REQUEST_RESPONSE,
        Some(named) => *INVOCATION_TYPES.iter().find(|known| **known == named)?,
    };
    let limit = if invocation_type == INVOCATION_TYPE_EVENT {
        MAX_ASYNCHRONOUS_PAYLOAD_BYTES
    } else {
        MAX_SYNCHRONOUS_PAYLOAD_BYTES
    };
    if body_bytes <= limit {
        return None;
    }
    Some(too_large_response(&payload_too_large_message(
        body_bytes,
        invocation_type,
        limit,
    )))
}

/// How the RESPONSE-STREAMING invocation whose payload is past the synchronous cap is
/// refused.
///
/// `InvokeWithResponseStream` is synchronous whatever invocation type names it — it runs the
/// function and streams what the handler produced — so the request half of it is held to
/// [`MAX_SYNCHRONOUS_PAYLOAD_BYTES`], the same figure every synchronous invocation is held
/// to, measured on the request's own body before it is read as an input at all.
///
/// The sentence is the ONE every invocation payload is refused in
/// ([`payload_too_large_message`]): the size submitted, the invocation type the request
/// named — defaulting to the one an invocation that names none is ("RequestResponse (default)
/// – Invoke the function synchronously") — and the cap. A header carrying a type this route
/// does not admit names no invocation type to state, so the request falls through to the
/// boundary validator, which refuses the value itself.
///
/// It is answered in the same envelope and under the same error code as every other size
/// refusal of this service ([`too_large_response`]).
pub(crate) fn refusing_streamed_payload(req: &RtRequest) -> Option<RtResponse> {
    let body_bytes = req.body().bytes().map_or(0, <[u8]>::len);
    if body_bytes <= MAX_SYNCHRONOUS_PAYLOAD_BYTES {
        return None;
    }
    let invocation_type = match req.headers().get(INVOCATION_TYPE_HEADER) {
        None => INVOCATION_TYPE_REQUEST_RESPONSE,
        Some(named) => *crate::ops::ADMITTED_RESPONSE_STREAMING_INVOCATION_TYPES
            .iter()
            .find(|known| **known == named)?,
    };
    Some(too_large_response(&payload_too_large_message(
        body_bytes,
        invocation_type,
        MAX_SYNCHRONOUS_PAYLOAD_BYTES,
    )))
}

/// The refusal itself: this service's JSON error envelope, at the status the error shape
/// declares.
fn too_large_response(message: &str) -> RtResponse {
    let mut document = ::serde_json::Map::new();
    document.insert(
        SHAPE_MEMBER.to_string(),
        ::serde_json::Value::String(REQUEST_TOO_LARGE.to_string()),
    );
    document.insert(
        MESSAGE_MEMBER.to_string(),
        ::serde_json::Value::String(message.to_string()),
    );
    let body = ::serde_json::Value::Object(document).to_string();
    let status = StatusCode::try_from(REQUEST_TOO_LARGE_STATUS)
        .expect("the status the model declares is a valid one");
    let mut response = RtResponse::new(status, SdkBody::from(body));
    response
        .headers_mut()
        .insert("content-type", "application/json");
    response
        .headers_mut()
        .insert("x-amzn-errortype", REQUEST_TOO_LARGE);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A request to `operation` with a body of `body_bytes` and, where it is an
    /// invocation, the `InvocationType` header it carries.
    fn request(body_bytes: usize, invocation_type: Option<&str>) -> RtRequest {
        let mut req = RtRequest::new(SdkBody::from(vec![b'x'; body_bytes]));
        if let Some(invocation_type) = invocation_type {
            req.headers_mut()
                .insert(INVOCATION_TYPE_HEADER, invocation_type.to_string());
        }
        req
    }

    /// The decoded body of a refusal.
    fn decoded(response: &RtResponse) -> ::serde_json::Value {
        ::serde_json::from_slice(response.body().bytes().expect("an in-memory body"))
            .expect("the refusal body is JSON")
    }

    /// One row per size class, at and around every quota this table holds: the quota itself
    /// and one byte under it are accepted, one byte over it and far over it are refused.
    ///
    /// Each size is stated as an OFFSET from the row's own quota rather than as a multiple
    /// of it, so a row whose quota is tens of megabytes is exercised at its boundary without
    /// building a body several times that size.
    #[test]
    fn a_body_is_refused_exactly_past_its_operations_quota() {
        for quota in BODY_QUOTAS {
            let cases: &[(&str, usize, bool)] = &[
                ("an empty body", 0, false),
                ("one byte under the quota", quota.max_bytes - 1, false),
                ("exactly the quota", quota.max_bytes, false),
                ("one byte over the quota", quota.max_bytes + 1, true),
                ("far over the quota", quota.max_bytes + 4_096, true),
            ];
            for (case, body_bytes, refused) in cases {
                let stated = refusing_body(quota.operation, &request(*body_bytes, None));
                assert_eq!(
                    stated.is_some(),
                    *refused,
                    "case {case:?} on {}: expected refused {refused}, got {:?}",
                    quota.operation,
                    stated.map(|response| response.status().as_u16())
                );
            }
        }
    }

    /// An INVOCATION's payload is held to the quota of its invocation TYPE, and each is
    /// refused in the sentence AWS states a payload refusal in — the size submitted, the
    /// invocation type and that type's cap: one row per invocation type, at and around each
    /// quota. Every expected sentence is written out, so a row cannot agree with the
    /// formatter that built it.
    #[test]
    fn an_invocation_payload_is_held_to_the_quota_of_its_type() {
        let cases: &[(&str, Option<&str>, usize, Option<&str>)] = &[
            ("no type, under the synchronous quota", None, 16, None),
            (
                "no type, exactly the synchronous quota",
                None,
                MAX_SYNCHRONOUS_PAYLOAD_BYTES,
                None,
            ),
            (
                "no type, one byte over the synchronous quota",
                None,
                MAX_SYNCHRONOUS_PAYLOAD_BYTES + 1,
                Some(
                    "6291457 byte payload is too large for the RequestResponse invocation \
                     type (limit 6291456 bytes)",
                ),
            ),
            (
                "RequestResponse over the synchronous quota",
                Some("RequestResponse"),
                MAX_SYNCHRONOUS_PAYLOAD_BYTES + 1,
                Some(
                    "6291457 byte payload is too large for the RequestResponse invocation \
                     type (limit 6291456 bytes)",
                ),
            ),
            (
                "DryRun over the synchronous quota",
                Some("DryRun"),
                MAX_SYNCHRONOUS_PAYLOAD_BYTES + 2,
                Some(
                    "6291458 byte payload is too large for the DryRun invocation type \
                     (limit 6291456 bytes)",
                ),
            ),
            (
                "Event under its own quota",
                Some("Event"),
                MAX_ASYNCHRONOUS_PAYLOAD_BYTES,
                None,
            ),
            (
                "Event one byte over its own quota",
                Some("Event"),
                MAX_ASYNCHRONOUS_PAYLOAD_BYTES + 1,
                Some(
                    "1048577 byte payload is too large for the Event invocation type \
                     (limit 1048576 bytes)",
                ),
            ),
            (
                "Event far over its own quota",
                Some("Event"),
                MAX_ASYNCHRONOUS_PAYLOAD_BYTES + 9,
                Some(
                    "1048585 byte payload is too large for the Event invocation type \
                     (limit 1048576 bytes)",
                ),
            ),
            // A header the model's enum does not admit names no invocation type, so there
            // is no quota of its to refuse against: the request is left to the boundary
            // validator, which refuses the value itself.
            (
                "an unmodelled type, far over every quota",
                Some("NotAType"),
                MAX_SYNCHRONOUS_PAYLOAD_BYTES * 2,
                None,
            ),
            (
                "an empty type header, far over every quota",
                Some(""),
                MAX_SYNCHRONOUS_PAYLOAD_BYTES * 2,
                None,
            ),
        ];
        for (case, invocation_type, body_bytes, expected) in cases {
            let stated = refusing_body(INVOKE, &request(*body_bytes, *invocation_type));
            match (stated, expected) {
                (None, None) => {}
                (Some(response), Some(expected)) => {
                    assert_eq!(
                        response.status().as_u16(),
                        REQUEST_TOO_LARGE_STATUS,
                        "case {case:?}: expected the status the model declares, got {}",
                        response.status().as_u16()
                    );
                    assert_eq!(
                        response.headers().get("x-amzn-errortype"),
                        Some(REQUEST_TOO_LARGE),
                        "case {case:?}: expected the error code AWS answers, got {:?}",
                        response.headers().get("x-amzn-errortype")
                    );
                    let document = decoded(&response);
                    assert_eq!(
                        document
                            .get(MESSAGE_MEMBER)
                            .and_then(::serde_json::Value::as_str),
                        Some(*expected),
                        "case {case:?}: expected {expected:?}, got {document}"
                    );
                }
                (stated, expected) => panic!(
                    "case {case:?}: expected {expected:?}, got {:?}",
                    stated.map(|response| response.status().as_u16())
                ),
            }
        }
    }

    /// The refusal names the status, the error shape and the quota of the operation it
    /// refused — the whole wire answer, so a caller can tell it from the policy-size one.
    #[test]
    fn the_refusal_names_the_shape_the_quota_and_the_operation() {
        for quota in BODY_QUOTAS {
            let response = refusing_body(quota.operation, &request(quota.max_bytes + 1, None))
                .unwrap_or_else(|| panic!("case {}: expected a refusal", quota.operation));
            assert_eq!(
                response.status().as_u16(),
                REQUEST_TOO_LARGE_STATUS,
                "case {}: expected the status the model declares, got {}",
                quota.operation,
                response.status().as_u16()
            );
            assert_eq!(
                response.headers().get("x-amzn-errortype"),
                Some(REQUEST_TOO_LARGE),
                "case {}: expected the error shape in the header, got {:?}",
                quota.operation,
                response.headers().get("x-amzn-errortype")
            );
            let document = decoded(&response);
            let expected = format!(
                "Request must be smaller than {} bytes for the {} operation",
                quota.max_bytes, quota.operation
            );
            assert_eq!(
                document
                    .get(MESSAGE_MEMBER)
                    .and_then(::serde_json::Value::as_str),
                Some(expected.as_str()),
                "case {}: expected {expected:?}, got {document}",
                quota.operation
            );
        }
    }

    /// RULE: the response-streaming invocation's request is held to the synchronous payload
    /// quota, and a request past it is refused in the sentence AWS answers that operation
    /// with — the measured size, the invocation type the request named and the quota.
    ///
    /// The rows span what the rule generalises over: the size (under the quota, exactly it,
    /// one byte over it, far over it) and the invocation type the request named, including
    /// the absent header that names the synchronous default and a value this route does not
    /// admit.
    #[test]
    fn a_streamed_payload_is_refused_past_the_synchronous_quota() {
        // (case, the invocation type the request named, the body size, the sentence)
        let cases: &[(&str, Option<&str>, usize, Option<String>)] = &[
            ("no type, a small payload", None, 16, None),
            (
                "no type, exactly the quota",
                None,
                MAX_SYNCHRONOUS_PAYLOAD_BYTES,
                None,
            ),
            (
                "no type, one byte over the quota",
                None,
                MAX_SYNCHRONOUS_PAYLOAD_BYTES + 1,
                Some(format!(
                    "{} byte payload is too large for the RequestResponse invocation type \
                     (limit {MAX_SYNCHRONOUS_PAYLOAD_BYTES} bytes)",
                    MAX_SYNCHRONOUS_PAYLOAD_BYTES + 1
                )),
            ),
            (
                "RequestResponse, far over the quota",
                Some("RequestResponse"),
                MAX_SYNCHRONOUS_PAYLOAD_BYTES + 4_096,
                Some(format!(
                    "{} byte payload is too large for the RequestResponse invocation type \
                     (limit {MAX_SYNCHRONOUS_PAYLOAD_BYTES} bytes)",
                    MAX_SYNCHRONOUS_PAYLOAD_BYTES + 4_096
                )),
            ),
            (
                "Event, one byte over the quota",
                Some("Event"),
                MAX_SYNCHRONOUS_PAYLOAD_BYTES + 1,
                Some(format!(
                    "{} byte payload is too large for the Event invocation type (limit \
                     {MAX_SYNCHRONOUS_PAYLOAD_BYTES} bytes)",
                    MAX_SYNCHRONOUS_PAYLOAD_BYTES + 1
                )),
            ),
            (
                "DryRun, one byte over the quota",
                Some("DryRun"),
                MAX_SYNCHRONOUS_PAYLOAD_BYTES + 1,
                Some(format!(
                    "{} byte payload is too large for the DryRun invocation type (limit \
                     {MAX_SYNCHRONOUS_PAYLOAD_BYTES} bytes)",
                    MAX_SYNCHRONOUS_PAYLOAD_BYTES + 1
                )),
            ),
            (
                "an unmodelled type, far over the quota",
                Some("NotAType"),
                MAX_SYNCHRONOUS_PAYLOAD_BYTES * 2,
                None,
            ),
        ];
        for (case, invocation_type, body_bytes, expected) in cases {
            let stated = refusing_streamed_payload(&request(*body_bytes, *invocation_type));
            match (stated, expected) {
                (None, None) => {}
                (Some(response), Some(expected)) => {
                    assert_eq!(
                        response.status().as_u16(),
                        REQUEST_TOO_LARGE_STATUS,
                        "case {case:?}: expected the status the model declares, got {}",
                        response.status().as_u16()
                    );
                    assert_eq!(
                        response.headers().get("x-amzn-errortype"),
                        Some(REQUEST_TOO_LARGE),
                        "case {case:?}: expected the error code AWS answers, got {:?}",
                        response.headers().get("x-amzn-errortype")
                    );
                    let document = decoded(&response);
                    assert_eq!(
                        document
                            .get(MESSAGE_MEMBER)
                            .and_then(::serde_json::Value::as_str),
                        Some(expected.as_str()),
                        "case {case:?}: expected {expected:?}, got {document}"
                    );
                }
                (stated, expected) => panic!(
                    "case {case:?}: expected {expected:?}, got {:?}",
                    stated.map(|response| response.status().as_u16())
                ),
            }
        }
    }

    /// An operation this emulator knows no request quota for is never refused for its
    /// size, however large the body.
    #[test]
    fn an_operation_with_no_quota_is_never_refused_here() {
        for case in ["GetPolicy", "PutResourcePolicy", "InvokeAsync", ""] {
            let stated = refusing_body(case, &request(10 * 1_024 * 1_024, None));
            assert!(
                stated.is_none(),
                "case {case:?}: expected no size refusal, got {:?}",
                stated.map(|response| response.status().as_u16())
            );
        }
    }
}
