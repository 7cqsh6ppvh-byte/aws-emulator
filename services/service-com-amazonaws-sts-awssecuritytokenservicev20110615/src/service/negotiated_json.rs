// SPDX-License-Identifier: CC0-1.0

//! The SERIALIZATION this service answers in, when the caller asked for another one.
//!
//! This service's protocol is `awsQuery`, whose default serialization is XML: a success is
//! `<{Operation}Response><{Operation}Result>…</{Operation}Result><ResponseMetadata>…` and a
//! failure is `<ErrorResponse><Error><Type/><Code/><Message/></Error><RequestId/>`. That is
//! what a request which asks for nothing in particular — an SDK's, which sends no `Accept` or
//! `*/*` — is answered with, and nothing about it changes here.
//!
//! A request that ASKS for `application/json` is answered with the same document serialized
//! as JSON instead. That is the content negotiation this front door performs, and it is the
//! only serialization choice a caller has: code that signs this service's requests by hand —
//! without an SDK, and so without an XML parser — reads the answer with a JSON parser, and
//! both the success body and the error body have to be readable that way, or the caller sees
//! a parse failure where the service stated its identity or refused its signature.
//!
//! WHAT that negotiation is — which requests ask for it, what the JSON document of each of
//! the protocol's two documents is, and that nothing but the body and the media type is
//! touched — is the tree's ONE statement of it
//! ([`::service_common::negotiated_json_document`]), because another front door of this tree
//! owes the same negotiation: the queue service, whose model migrated off this protocol and
//! which still serves its request form. This module is where that negotiation is APPLIED to
//! this service.
//!
//! # Where it is applied
//!
//! Every layer that can answer a request of this service, so a caller cannot be answered XML
//! by one of them and JSON by another:
//!
//! * [`NegotiatedJsonDefinition`], the definition wrapper, covers the three responses the
//!   router renders OUTSIDE the dispatch path — a request naming no modelled operation, a
//!   transport-level failure, and a refusal made before any operation ran, which is where an
//!   authentication failure (a signature that does not verify) is stated;
//! * the operation wrapper in the parent module covers a success a handler returned, a
//!   modelled error it raised, and a refusal raised while an operation was being served, by
//!   passing its response through [`as_negotiated`].

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use smithy_server_runtime::{
    ErasedServiceDefinition, OperationRoutingTable, ServerHttpProtocol, ServiceIdentity,
};

/// The negotiation itself, which this tree states once for the two front doors that owe it.
pub(crate) use ::service_common::negotiated_json_document::as_negotiated;

/// A service's model-derived half with the three responses the router renders OUTSIDE the
/// dispatch path answered in the serialization the request asked for (see the module docs).
///
/// Identity, the routing table and the protocol come from the wrapped definition untouched —
/// nothing model-derived is restated here. Generic over that definition rather than over an
/// engine, so this wrapper names no engine type.
pub struct NegotiatedJsonDefinition<D> {
    inner: D,
}

impl<D: ErasedServiceDefinition> NegotiatedJsonDefinition<D> {
    /// Wrap a definition, so what it renders is answered in the serialization the request
    /// asked for.
    pub fn new(inner: D) -> Self {
        Self { inner }
    }
}

impl<D: ErasedServiceDefinition> ErasedServiceDefinition for NegotiatedJsonDefinition<D> {
    fn identity(&self) -> &ServiceIdentity {
        self.inner.identity()
    }

    fn protocol(&self) -> &dyn ServerHttpProtocol {
        self.inner.protocol()
    }

    fn routing_table(&self) -> &OperationRoutingTable {
        self.inner.routing_table()
    }

    fn routing_error_response(&self, req: &RtRequest) -> RtResponse {
        as_negotiated(req, self.inner.routing_error_response(req))
    }

    fn framework_error_response(
        &self,
        error: aws_smithy_schema_server::ProtocolError,
        req: &RtRequest,
    ) -> RtResponse {
        as_negotiated(req, self.inner.framework_error_response(error, req))
    }

    fn refusal_response(
        &self,
        error: aws_smithy_schema_server::ProtocolError,
        chosen: Option<smithy_server_runtime::Refused>,
        req: &RtRequest,
    ) -> RtResponse {
        as_negotiated(req, self.inner.refusal_response(error, chosen, req))
    }

    fn wire_protocol(&self, req: &RtRequest) -> smithy_server_runtime::WireProtocol<'_> {
        self.inner.wire_protocol(req)
    }
}

#[cfg(test)]
mod tests {
    use super::as_negotiated;
    use ::service_common::negotiated_json_document::JSON_MEDIA_TYPE;
    use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse, StatusCode};
    use aws_smithy_types::body::SdkBody;

    /// A request asking for `accepted`, if anything.
    fn asking(accepted: Option<&str>) -> RtRequest {
        let mut request = RtRequest::new(SdkBody::from("Action=GetCallerIdentity"));
        if let Some(accepted) = accepted {
            request
                .headers_mut()
                .insert("accept", accepted.to_string());
        }
        request
    }

    /// One response, as a renderer hands it over.
    fn rendered(status: u16, media_type: Option<&str>, body: &str) -> RtResponse {
        let mut resp = RtResponse::new(
            StatusCode::try_from(status).expect("the status is valid"),
            SdkBody::from(body.to_string()),
        );
        if let Some(media_type) = media_type {
            resp.headers_mut()
                .insert("content-type", media_type.to_string());
        }
        resp
    }

    /// The body of a response, as text.
    fn body_of(resp: &RtResponse) -> String {
        String::from_utf8(resp.body().bytes().expect("an in-memory body").to_vec())
            .expect("a UTF-8 body")
    }

    /// The success document this service's own renderer produces for an identity read.
    const SUCCESS: &str = "<GetCallerIdentityResponse xmlns=\"https://sts.amazonaws.com/doc/2011-06-15/\">\
                           <GetCallerIdentityResult><Arn>arn:aws:iam::000000000000:user/a</Arn>\
                           <UserId>AIDAEXAMPLE</UserId><Account>000000000000</Account>\
                           </GetCallerIdentityResult><ResponseMetadata><RequestId>r-1</RequestId>\
                           </ResponseMetadata></GetCallerIdentityResponse>";

    /// The error document it produces for a signature that does not verify.
    const REFUSAL: &str = "<ErrorResponse xmlns=\"https://sts.amazonaws.com/doc/2011-06-15/\">\
                           <Error><Type>Sender</Type><Code>SignatureDoesNotMatch</Code>\
                           <Message>The request signature we calculated does not match the \
                           signature you provided.</Message></Error><RequestId>r-2</RequestId>\
                           </ErrorResponse>";

    /// RULE: a request that asks for `application/json` is answered the same document
    /// serialized as JSON — the success named by its own response element and the failure by
    /// the members of its error envelope — and one that asks for nothing in particular keeps
    /// this protocol's own XML.
    ///
    /// The rows differ along what the rule generalises over: which document the response
    /// carries (a success, a refusal), and how the request states what it accepts (JSON
    /// alone, JSON with a quality parameter, JSON beside another type, a differing case, no
    /// header at all, anything at all, and another type alone).
    #[test]
    fn a_request_asking_for_json_is_answered_the_same_document_as_json() {
        struct Row {
            case: &'static str,
            accepted: Option<&'static str>,
            document: &'static str,
            status: u16,
            /// The JSON the answer carries, or `None` when the answer stays XML.
            expected: Option<::serde_json::Value>,
        }
        let success = ::serde_json::json!({
            "GetCallerIdentityResponse": {
                "GetCallerIdentityResult": {
                    "Arn": "arn:aws:iam::000000000000:user/a",
                    "UserId": "AIDAEXAMPLE",
                    "Account": "000000000000",
                },
                "ResponseMetadata": { "RequestId": "r-1" },
            },
        });
        let refusal = ::serde_json::json!({
            "Error": {
                "Type": "Sender",
                "Code": "SignatureDoesNotMatch",
                "Message": "The request signature we calculated does not match the \
                            signature you provided.",
            },
            "RequestId": "r-2",
        });
        let rows: Vec<Row> = vec![
            Row {
                case: "the identity document, asked for as JSON",
                accepted: Some(JSON_MEDIA_TYPE),
                document: SUCCESS,
                status: 200,
                expected: Some(success.clone()),
            },
            Row {
                case: "the refusal document, asked for as JSON",
                accepted: Some(JSON_MEDIA_TYPE),
                document: REFUSAL,
                status: 403,
                expected: Some(refusal.clone()),
            },
            Row {
                case: "JSON with a quality parameter",
                accepted: Some("application/json; q=0.9"),
                document: SUCCESS,
                status: 200,
                expected: Some(success.clone()),
            },
            Row {
                case: "JSON beside another serialization",
                accepted: Some("text/xml, application/json"),
                document: REFUSAL,
                status: 403,
                expected: Some(refusal.clone()),
            },
            Row {
                case: "the media type spelled in another case",
                accepted: Some("Application/JSON"),
                document: SUCCESS,
                status: 200,
                expected: Some(success.clone()),
            },
            Row {
                case: "a request that asks for nothing at all, as an SDK's does",
                accepted: None,
                document: SUCCESS,
                status: 200,
                expected: None,
            },
            Row {
                case: "a request that accepts anything, as a command-line client's does",
                accepted: Some("*/*"),
                document: SUCCESS,
                status: 200,
                expected: None,
            },
            Row {
                case: "a request that asks for XML itself",
                accepted: Some("text/xml"),
                document: REFUSAL,
                status: 403,
                expected: None,
            },
        ];

        for row in rows {
            let case = row.case;
            let answered = as_negotiated(
                &asking(row.accepted),
                rendered(row.status, Some("text/xml"), row.document),
            );
            let media_type = answered
                .headers()
                .get("content-type")
                .map(str::to_string)
                .unwrap_or_default();
            let body = body_of(&answered);
            match row.expected {
                Some(expected) => {
                    assert_eq!(
                        media_type, JSON_MEDIA_TYPE,
                        "case {case:?}: expected the answer announced as {JSON_MEDIA_TYPE}, got \
                         {media_type:?}"
                    );
                    let read: ::serde_json::Value = ::serde_json::from_str(&body)
                        .unwrap_or_else(|error| panic!("case {case:?}: {error}: {body}"));
                    assert_eq!(
                        read, expected,
                        "case {case:?}: expected {expected}, got {read}"
                    );
                }
                None => {
                    assert_eq!(
                        media_type, "text/xml",
                        "case {case:?}: expected the answer to stay XML, got {media_type:?}"
                    );
                    assert_eq!(
                        body, row.document,
                        "case {case:?}: expected the document untouched, got {body}"
                    );
                }
            }
            // The status is the renderer's, whichever serialization the answer carries.
            assert_eq!(
                answered.status().as_u16(),
                row.status,
                "case {case:?}: expected the status the renderer chose"
            );
        }
    }

    /// RULE: only a document is re-serialized — a response announced under another media type,
    /// one announcing none, and bytes that are no XML document are handed back as they came,
    /// and re-serializing an answer that is already JSON changes nothing.
    #[test]
    fn only_an_xml_document_is_re_serialized() {
        // (case, the media type the renderer announced, the body it rendered)
        let rows: &[(&str, Option<&str>, &str)] = &[
            ("a response that is already JSON", Some(JSON_MEDIA_TYPE), "{\"Error\":{}}"),
            ("a response announcing no media type", None, "<ErrorResponse/>"),
            ("a plain-text response", Some("text/plain"), "not a document"),
            ("bytes that are no XML document", Some("text/xml"), "not a document"),
            ("an empty body", Some("text/xml"), ""),
        ];
        for (case, media_type, body) in rows {
            let answered = as_negotiated(
                &asking(Some(JSON_MEDIA_TYPE)),
                rendered(200, *media_type, body),
            );
            assert_eq!(
                body_of(&answered),
                *body,
                "case {case:?}: expected the body untouched, got {}",
                body_of(&answered)
            );
            assert_eq!(
                answered.headers().get("content-type"),
                *media_type,
                "case {case:?}: expected the media type untouched"
            );
        }
        // Idempotent: the JSON answer passed through again is the same answer.
        let once = as_negotiated(
            &asking(Some(JSON_MEDIA_TYPE)),
            rendered(403, Some("text/xml"), REFUSAL),
        );
        let body = body_of(&once);
        let twice = as_negotiated(&asking(Some(JSON_MEDIA_TYPE)), once);
        assert_eq!(
            body_of(&twice),
            body,
            "re-serializing an answer that already carries the document changes nothing"
        );
    }
}
