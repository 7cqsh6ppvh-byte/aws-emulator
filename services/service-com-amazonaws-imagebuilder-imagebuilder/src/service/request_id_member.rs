// SPDX-License-Identifier: CC0-1.0

//! The `requestId` member EVERY response of this service names the request it answered in —
//! the success body as well as the error body.
//!
//! # The rule
//!
//! Image Builder reports the id of the request a response answers as a TOP-LEVEL `requestId`
//! member of the response body, whatever the operation and whichever way the call went. The
//! member belongs to this service's response ENVELOPE rather than to any one shape: 54 of this
//! model's output structures declare it (`ListComponentsResponse`'s `requestId`, a
//! `NonEmptyString` of `len 1..1024`, is the form —
//! `smithy_query(query="operation",operation="ListComponents")`), no ERROR shape of the model
//! declares it at all, and the newer operations' output structures — the workflow mutations
//! and reads among them
//! (`smithy_query(query="operation",operation="CreateWorkflow,DeleteWorkflow,GetWorkflow")`) —
//! declare it nowhere either, while the wire carries it on all three.
//!
//! So the id is reported at the layer that holds the RENDERED body, which is the only layer
//! every response of this service passes through:
//!
//! * a handler whose own output shape declares the member sets it there, and what it reports
//!   is left exactly as it wrote it (a create replaying an idempotency receipt reports the id
//!   of the request that first ran, which is part of the original response that shape models);
//! * a success whose output shape declares NO such member — a member `smithy_macros::smithy`
//!   refuses as a field, so no handler and no schema serializer in this crate can write it —
//!   has it written here, over the body the protocol's serializer just rendered;
//! * a failure has it written into its JSON error body by the shared writer every emulated
//!   service whose error envelope carries the id there uses
//!   ([`service_common::query_error_envelope::with_request_id_error_member`]).
//!
//! One id per response: a response is a success or a failure, never both, so exactly one of
//! the two writers above can touch it, and neither touches a body that already names its
//! request.
//!
//! # What it does not touch
//!
//! An answer that carries NO CONTENT — the two tag mutations' `204`, framed by
//! [`super::no_content_framing`] — states that it has nothing to parse, so nothing is added
//! to it: there is no JSON object in such a body to carry a member. The same holds for any
//! body that is not a JSON object and for a streamed one, which the shared success-body
//! rewrite leaves alone.
//!
//! The rewrite ITSELF is not this module's: the body is read and written back value by value
//! through the plumbing every service whose wire carries a member its model does not declare
//! uses ([`service_common::success_body_members`]), so every value the renderer wrote — a
//! build number, a timestamp, an ARN — is written back byte for byte.
//!
//! REMOVE the success half when the model is refreshed to a snapshot that declares the member
//! on every output structure: each handler then reports it like any other modelled member,
//! and `tests/all/response_request_id_member.rs` pins the wire form either way.

use ::aws_smithy_runtime_api::http::Response as RtResponse;
use ::service_common::query_error_envelope::with_request_id_error_member;
use ::service_common::success_body_members::{raw_value, with_rewritten_success_body, RawObject};

/// The member a response of this service names the request it answered in.
const REQUEST_ID_MEMBER: &str = "requestId";

/// `body` as this service sends it: the request it answers named in [`REQUEST_ID_MEMBER`], or
/// `None` when this rule owns nothing about it — a body that is not a JSON object (a bodyless
/// answer among them) and one that already names its request, whose id stays the one the
/// layer that wrote it reported.
fn named_success_body(body: &[u8]) -> Option<Vec<u8>> {
    let mut object: RawObject = ::serde_json::from_slice(body).ok()?;
    if object.contains_key(REQUEST_ID_MEMBER) {
        return None;
    }
    // The member's own bytes, rendered before the object that borrows them is built. The id
    // is minted only once it is going to be reported, so no response is named by an id
    // another response was answered under.
    let reported = ::serde_json::to_string(&crate::state::new_request_id()).ok()?;
    object.insert(
        REQUEST_ID_MEMBER.to_string(),
        raw_value(reported.as_bytes())?,
    );
    ::serde_json::to_vec(&object).ok()
}

/// `resp` as this service sends it: the request it answers named in the body, whether that
/// body is a success the output shape models no member for or a JSON error body.
///
/// This service's [`service_common::query_error_envelope::Report`], wired at the two layers
/// every response passes through — around each operation's own front door and around the
/// generated definition's framework-level renderers (see [`super`]).
#[must_use]
pub fn with_named_request(resp: RtResponse) -> RtResponse {
    with_request_id_error_member(with_rewritten_success_body(resp, named_success_body))
}

#[cfg(test)]
mod tests {
    //! The rewriting rule, driven on bodies built by hand. The wire behaviour it adds up to —
    //! which member every response of this service carries, over this service's own wire — is
    //! `tests/all/response_request_id_member.rs`.

    use super::*;
    use ::aws_smithy_runtime_api::http::StatusCode;
    use ::aws_smithy_types::body::SdkBody;
    use ::serde_json::Value;
    // The FORM of a request id is stated once for every emulated service, beside the mint
    // itself, so no test restates it.
    use ::service_common::query_error_envelope::is_request_id;

    /// A response of `status` carrying `body`, with the length its renderer advertised.
    fn response(status: u16, body: &str) -> RtResponse {
        let mut resp = RtResponse::new(
            StatusCode::try_from(status).expect("a status"),
            SdkBody::from(body),
        );
        resp.headers_mut()
            .insert("content-length", body.len().to_string());
        resp
    }

    /// The body of `resp` as text.
    fn rendered(resp: &RtResponse) -> String {
        String::from_utf8(resp.body().bytes().expect("bytes").to_vec()).expect("text")
    }

    /// RULE: a success body that names no request is sent naming one, in the member this
    /// service reports it in, with every value it already carried written back unchanged. The
    /// rows differ along what the rendered output carries beside it.
    #[test]
    fn a_success_that_names_no_request_is_sent_naming_one() {
        for (case, body, kept) in [
            (
                "a create's echo of the resource it minted",
                r#"{"workflowBuildVersionArn":"arn:aws:imagebuilder:us-west-2:000000000000:workflow/build/flow/1.0.0/1"}"#,
                "workflow/build/flow/1.0.0/1",
            ),
            (
                "a delete's echo of the resource it removed",
                r#"{"workflowBuildVersionArn":"arn:aws:imagebuilder:us-west-2:000000000000:workflow/test/flow/2.4.0/3"}"#,
                "workflow/test/flow/2.4.0/3",
            ),
            (
                "a reader's nested structure",
                r#"{"workflow":{"name":"flow","version":"1.0.0","data":"steps:\n"}}"#,
                r#""data":"steps:\n""#,
            ),
            (
                "a listing's page of entries",
                r#"{"workflowVersionList":[{"arn":"a"},{"arn":"b"}],"nextToken":"t"}"#,
                r#"[{"arn":"a"},{"arn":"b"}]"#,
            ),
            ("an empty listing", r#"{"steps":[]}"#, r#""steps":[]"#),
            (
                "a number whose own digits a re-rendering would change",
                r#"{"total":1794894495.4231250}"#,
                "1794894495.4231250",
            ),
        ] {
            let answered = with_named_request(response(200, body));
            let text = rendered(&answered);
            let document: Value = ::serde_json::from_str(&text).expect("the answer is JSON");
            let reported = document[REQUEST_ID_MEMBER].as_str().unwrap_or_default();
            assert!(
                is_request_id(reported),
                "case {case:?}: expected the answer to name the request it answers, got \
                 {reported:?} in {text}"
            );
            assert!(
                text.contains(kept),
                "case {case:?}: expected {kept:?} written back unchanged, got {text}"
            );
            assert_eq!(
                text.matches(r#""requestId""#).count(),
                1,
                "case {case:?}: expected exactly one requestId member, got {text}"
            );
            let advertised = answered.headers().get("content-length");
            assert_eq!(
                advertised,
                Some(text.len().to_string().as_str()),
                "case {case:?}: the advertised length must describe what is sent, got \
                 {advertised:?}"
            );
        }
    }

    /// RULE: a body that ALREADY names its request keeps the id the layer that wrote it
    /// reported — the handler's, whose output shape models the member — so one response can
    /// never carry two ids.
    #[test]
    fn a_body_that_already_names_its_request_keeps_that_id() {
        let stated = "11112222-3333-4444-5555-666677778888";
        for (case, status) in [("a success", 200u16), ("a failure", 404)] {
            let body = format!(r#"{{"requestId":"{stated}","message":"a message"}}"#);
            let answered = with_named_request(response(status, &body));
            let text = rendered(&answered);
            let document: Value = ::serde_json::from_str(&text).expect("the answer is JSON");
            assert_eq!(
                document[REQUEST_ID_MEMBER].as_str(),
                Some(stated),
                "case {case:?}: expected the stated id kept, got {text}"
            );
            assert_eq!(
                text.matches(r#""requestId""#).count(),
                1,
                "case {case:?}: expected exactly one requestId member, got {text}"
            );
        }
    }

    /// RULE: a failure names the request in its error body, and nothing of the success rule
    /// reaches it — the `__type` and the `message` the renderer wrote are untouched.
    #[test]
    fn a_failure_names_the_request_in_its_error_body() {
        let refusal = r#"{"__type":"ResourceNotFoundException","message":"not found"}"#;
        let answered = with_named_request(response(404, refusal));
        let text = rendered(&answered);
        let document: Value = ::serde_json::from_str(&text).expect("the answer is JSON");
        let reported = document[REQUEST_ID_MEMBER].as_str().unwrap_or_default();
        assert!(
            is_request_id(reported),
            "expected the failure to name the request it answers, got {text}"
        );
        assert_eq!(
            document["__type"].as_str(),
            Some("ResourceNotFoundException"),
            "expected the refused shape untouched, got {text}"
        );
        assert_eq!(
            document["message"].as_str(),
            Some("not found"),
            "expected the refusal's message untouched, got {text}"
        );
    }

    /// Nothing to name: an answer that carries no content at all, and one whose body is no
    /// JSON object, are sent byte for byte — there is nothing in either to carry a member.
    #[test]
    fn an_answer_carrying_no_json_object_is_sent_byte_for_byte() {
        for (case, status, body) in [
            ("a tag mutation's no-content answer", 204u16, ""),
            ("a body that is not an object", 200, "[]"),
            ("a body that is not JSON at all", 200, "<Error/>"),
        ] {
            let answered = with_named_request(response(status, body));
            assert_eq!(
                answered.body().bytes().expect("bytes"),
                body.as_bytes(),
                "case {case:?}: the body must be byte-identical"
            );
            assert_eq!(
                answered.headers().get("content-length"),
                Some(body.len().to_string().as_str()),
                "case {case:?}: the advertised length must be untouched"
            );
        }
    }

    /// RULE: the id names the RESPONSE, so two answers to the same call carry two ids.
    #[test]
    fn each_answer_is_named_by_an_id_of_its_own() {
        let body = r#"{"workflowVersionList":[]}"#;
        let first = rendered(&with_named_request(response(200, body)));
        let second = rendered(&with_named_request(response(200, body)));
        assert_ne!(
            first, second,
            "expected an id per response, got {first} twice"
        );
    }
}
