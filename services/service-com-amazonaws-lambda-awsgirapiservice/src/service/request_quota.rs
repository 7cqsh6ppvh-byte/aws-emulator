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
//! ONE sentence serves every size refusal of this service, the INVOCATION payload quotas
//! included ([`refusing_payload`]): the quota a request was held to and the action it
//! addressed are the only parts that vary, so neither the size submitted nor the invocation
//! type is a second wording. The `<operation>` the sentence names is the ACTION the request's
//! operation requires permission for, which is the operation's own name for every operation
//! here but `Invoke` ([`INVOKE_ACTION`]).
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
/// the request's own `InvocationType` header, and the refusal is the one sentence every
/// size refusal of this service is stated in ([`too_large_message`]): the quota that type is
/// held to, and the action the invocation addressed ([`INVOKE_ACTION`]). The sentence names
/// the quota rather than the size submitted, because what the caller acts on is the quota.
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
    Some(too_large_response(&too_large_message(INVOKE_ACTION, limit)))
}

/// The ACTION `Invoke` is refused in the name of, which is the action it requires permission
/// for: "This operation requires permission for the `lambda:InvokeFunction` action" (the
/// model's own `Invoke` documentation,
/// `smithy_query(query="doc",shape="Invoke",model_path="services/service-com-amazonaws-lambda-awsgirapiservice/smithy-model/com-amazonaws-lambda-awsgirapiservice.json")`).
///
/// It is the one operation of this service whose action is not its own name, which is why the
/// quota sentence takes the action rather than the operation: every other row of
/// [`BODY_QUOTAS`] is refused in the name of the operation the model declares, because that
/// is the action AWS names for it.
const INVOKE_ACTION: &str = "InvokeFunction";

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
    /// refused in the one sentence AWS states a size refusal in — the quota and the action
    /// the request addressed: one row per invocation type, at and around each quota.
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
                    "Request must be smaller than 6291456 bytes for the InvokeFunction \
                     operation",
                ),
            ),
            (
                "RequestResponse over the synchronous quota",
                Some("RequestResponse"),
                MAX_SYNCHRONOUS_PAYLOAD_BYTES + 1,
                Some(
                    "Request must be smaller than 6291456 bytes for the InvokeFunction \
                     operation",
                ),
            ),
            (
                "DryRun over the synchronous quota",
                Some("DryRun"),
                MAX_SYNCHRONOUS_PAYLOAD_BYTES + 2,
                Some(
                    "Request must be smaller than 6291456 bytes for the InvokeFunction \
                     operation",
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
                    "Request must be smaller than 1048576 bytes for the InvokeFunction \
                     operation",
                ),
            ),
            (
                "Event far over its own quota",
                Some("Event"),
                MAX_ASYNCHRONOUS_PAYLOAD_BYTES + 9,
                Some(
                    "Request must be smaller than 1048576 bytes for the InvokeFunction \
                     operation",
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
