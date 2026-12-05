// SPDX-License-Identifier: CC0-1.0

//! The SERIALIZATION a front door of an AWS QUERY api answers in, when the caller asked for
//! another one.
//!
//! The query protocol's own serialization is XML: a success is
//! `<{Operation}Response><{Operation}Result>…</{Operation}Result><ResponseMetadata>…` and a
//! failure is `<ErrorResponse><Error><Type/><Code/><Message/></Error><RequestId/>`. That is
//! what a request which asks for nothing in particular — an SDK's, which sends no `Accept` or
//! `*/*` — is answered with.
//!
//! A request that ASKS for `application/json` is answered the same document serialized as
//! JSON instead. TWO front doors of this tree owe that negotiation, which is why it is
//! written here once rather than in each:
//!
//! * a service whose protocol IS `awsQuery` and whose callers include code that signs its
//!   requests by hand — without an SDK, and so without an XML parser;
//! * a service that MIGRATED off that protocol (its model declares a JSON protocol with the
//!   `awsQueryCompatible` modifier beside it) and still serves the query request form for the
//!   clients that kept sending it: an old SDK reads the XML that form has always answered,
//!   while a caller that asks for JSON — an API Gateway integration placing the call for a
//!   client, which assumes `application/json` — reads the same envelope as a JSON document.
//!
//! # What the JSON document is
//!
//! The DOCUMENT is the one the XML carries, so no value is invented, defaulted or re-derived
//! here: an element with children is the object of those children, a repeated name is the
//! array of what each of them holds, and an element's text is its value
//! ([`crate::xml_document::as_value`], the tree's one reading of an XML document as the
//! document it carries, parsed by the maintained pull parser and bounded). Every value is
//! therefore the TEXT the document states it in. A SUCCESS is named by its own response
//! element, the member every answer of a query api states its result under —
//! `{"{Operation}Response":{"{Operation}Result":{…},"ResponseMetadata":{"RequestId":"…"}}}` —
//! and a FAILURE is the members of the error envelope,
//! `{"Error":{"Type":"…","Code":"…","Message":"…"},"RequestId":"…"}`, because
//! `<ErrorResponse>` is the protocol's XML framing of a failure rather than a member of it:
//! what a client reads a refusal off is the `Error` and the `RequestId` that envelope carries.
//!
//! Nothing but the body and the media type is touched: the status, every other header and the
//! document's own elements stay with whatever rendered them, and a response that is not an
//! XML document (a body the renderer streamed, bytes that are no document) is handed back
//! exactly as it came.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_types::body::SdkBody;

/// The media type a caller asks for to be answered JSON, and the one such an answer
/// announces.
pub const JSON_MEDIA_TYPE: &str = "application/json";

/// The header a request states the serializations it can read in.
const ACCEPT: &str = "accept";

/// The media types a query front door's own renderers announce an XML document under
/// (`vendor/smithy-schema-server/src/query.rs` stamps `text/xml` on a serialized body and on
/// an error envelope), plus the other spelling of the same document, so a response carrying
/// one of them is the document this module re-serializes and anything else is left alone.
const XML_MEDIA_TYPES: &[&str] = &["text/xml", "application/xml"];

/// The root element of the `awsQuery` ERROR document, which is the protocol's XML FRAMING of
/// a failure rather than a member of it: the failure itself is the `<Error>` beside the
/// `<RequestId>` inside it.
const ERROR_ENVELOPE: &str = "ErrorResponse";

/// Whether `request` asked to be answered `application/json`.
///
/// Only an EXPLICIT ask counts: a request that sends no `Accept`, or one that accepts
/// anything (`*/*`, which is what an SDK and a command-line client send), has asked for no
/// serialization in particular and is answered the protocol's own. The header is a list of
/// media ranges with parameters, and a client may send it as several field lines, so every
/// value is read and each entry is matched without its parameters and case-insensitively, as
/// HTTP compares a media type.
#[must_use]
pub fn asks_for_json(request: &RtRequest) -> bool {
    request
        .headers()
        .get_all(ACCEPT)
        .flat_map(|accepted| accepted.split(','))
        .any(is_json_media_range)
}

/// Whether one entry of an `Accept` list names JSON itself.
fn is_json_media_range(range: &str) -> bool {
    range
        .split(';')
        .next()
        .map(str::trim)
        .is_some_and(|media_type| media_type.eq_ignore_ascii_case(JSON_MEDIA_TYPE))
}

/// `resp` as the serialization `request` asked for: the same document as JSON when it asked
/// for JSON, and `resp` itself otherwise.
///
/// Idempotent and total — a response that is already JSON, one whose body is not an XML
/// document, and one whose renderer announced no XML media type are all handed back
/// untouched — so every response can be passed through without the caller having to know
/// which ones carry a document.
#[must_use]
pub fn as_negotiated(request: &RtRequest, mut resp: RtResponse) -> RtResponse {
    if !asks_for_json(request) {
        return resp;
    }
    let Some(document) = json_document(&resp) else {
        return resp;
    };
    let length = document.len();
    *resp.body_mut() = SdkBody::from(document);
    resp.headers_mut().insert("content-type", JSON_MEDIA_TYPE);
    // Only a response that already states its length gets the new one: a renderer that left
    // the framing to the transport keeps doing so.
    if resp.headers().get("content-length").is_some() {
        resp.headers_mut()
            .insert("content-length", length.to_string());
    }
    resp
}

/// The JSON serialization of the document `resp` carries, or `None` when it carries none to
/// re-serialize: a response announced under no XML media type, a body the renderer streamed,
/// and bytes that are no XML document.
#[must_use]
pub fn json_document(resp: &RtResponse) -> Option<String> {
    let announced = resp.headers().get("content-type")?;
    let announced = announced.split(';').next().map(str::trim)?;
    if !XML_MEDIA_TYPES
        .iter()
        .any(|media_type| announced.eq_ignore_ascii_case(media_type))
    {
        return None;
    }
    let root = crate::xml_document::read(resp.body().bytes()?).ok()?;
    let value = crate::xml_document::as_value(&root);
    // A FAILURE's document is the members of the error envelope — the `Error` and the
    // `RequestId` — because that envelope element is the protocol's XML framing and not a
    // member of what it carries; a SUCCESS is named by its own response element, which is
    // the member every answer of a query api states its result under.
    if root.name == ERROR_ENVELOPE {
        return Some(value.to_string());
    }
    let mut document = ::serde_json::Map::new();
    document.insert(root.name.clone(), value);
    Some(::serde_json::Value::Object(document).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_smithy_runtime_api::http::StatusCode;

    /// A request asking for `accepted`, if anything.
    fn asking(accepted: Option<&str>) -> RtRequest {
        let mut request = RtRequest::new(SdkBody::from("Action=SendMessage"));
        if let Some(accepted) = accepted {
            request.headers_mut().insert("accept", accepted.to_string());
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

    /// The two documents a query front door renders.
    const SUCCESS: &str = "<SendMessageResponse><SendMessageResult><MessageId>m-1</MessageId>\
                           <MD5OfMessageBody>d</MD5OfMessageBody></SendMessageResult>\
                           <ResponseMetadata><RequestId>r-1</RequestId></ResponseMetadata>\
                           </SendMessageResponse>";
    const REFUSAL: &str = "<ErrorResponse><Error><Type>Sender</Type>\
                           <Code>MissingParameter</Code><Message>The request must contain the \
                           parameter MessageGroupId.</Message></Error><RequestId>r-2</RequestId>\
                           </ErrorResponse>";

    /// RULE: a request that asks for `application/json` is answered the same document
    /// serialized as JSON — the success named by its own response element and the failure by
    /// the members of its error envelope — and one that asks for nothing in particular keeps
    /// the protocol's own XML.
    ///
    /// The rows differ along which document the response carries and how the request states
    /// what it accepts.
    #[test]
    fn a_request_asking_for_json_is_answered_the_same_document_as_json() {
        let success = ::serde_json::json!({
            "SendMessageResponse": {
                "SendMessageResult": {"MessageId": "m-1", "MD5OfMessageBody": "d"},
                "ResponseMetadata": {"RequestId": "r-1"},
            },
        });
        let refusal = ::serde_json::json!({
            "Error": {
                "Type": "Sender",
                "Code": "MissingParameter",
                "Message": "The request must contain the parameter MessageGroupId.",
            },
            "RequestId": "r-2",
        });
        // (case, what the request accepts, the document rendered, its status, the JSON owed)
        type Row<'a> = (
            &'a str,
            Option<&'a str>,
            &'a str,
            u16,
            Option<::serde_json::Value>,
        );
        let rows: Vec<Row<'_>> = vec![
            (
                "a served call asked for as JSON",
                Some(JSON_MEDIA_TYPE),
                SUCCESS,
                200,
                Some(success.clone()),
            ),
            (
                "a refusal asked for as JSON",
                Some(JSON_MEDIA_TYPE),
                REFUSAL,
                400,
                Some(refusal.clone()),
            ),
            (
                "JSON with a quality parameter",
                Some("application/json; q=0.9"),
                REFUSAL,
                400,
                Some(refusal.clone()),
            ),
            (
                "JSON beside another type",
                Some("text/plain, application/json"),
                SUCCESS,
                200,
                Some(success.clone()),
            ),
            ("no header at all", None, SUCCESS, 200, None),
            ("anything at all", Some("*/*"), SUCCESS, 200, None),
            ("another type alone", Some("text/xml"), SUCCESS, 200, None),
        ];

        for (case, accepted, document, status, owed) in rows {
            let answered = as_negotiated(
                &asking(accepted),
                rendered(status, Some("text/xml"), document),
            );
            assert_eq!(
                answered.status().as_u16(),
                status,
                "case {case:?}: the status must not change"
            );
            match owed {
                Some(expected) => {
                    assert_eq!(
                        answered.headers().get("content-type"),
                        Some(JSON_MEDIA_TYPE),
                        "case {case:?}: expected the media type the caller asked for, got {:?}",
                        answered.headers().get("content-type")
                    );
                    let parsed: ::serde_json::Value =
                        ::serde_json::from_str(&body_of(&answered)).expect("the answer is JSON");
                    assert_eq!(
                        parsed,
                        expected,
                        "case {case:?}: expected the document the XML carries, got {}",
                        body_of(&answered)
                    );
                }
                None => assert_eq!(
                    (
                        answered.headers().get("content-type"),
                        body_of(&answered).as_str()
                    ),
                    (Some("text/xml"), document),
                    "case {case:?}: a request asking for no serialization in particular keeps \
                     the protocol's own"
                ),
            }
        }
    }

    /// A response that carries no XML document to re-serialize is handed back exactly as it
    /// came, however the request asked: a body of another media type, and bytes that are no
    /// document at all.
    #[test]
    fn a_response_that_carries_no_document_is_untouched() {
        for (case, media_type, body) in [
            ("a JSON body", Some(JSON_MEDIA_TYPE), "{\"already\":true}"),
            ("a body announced under no media type", None, "<Response/>"),
            ("bytes that are no document", Some("text/xml"), "not xml <"),
        ] {
            let answered = as_negotiated(
                &asking(Some(JSON_MEDIA_TYPE)),
                rendered(200, media_type, body),
            );
            assert_eq!(
                (answered.headers().get("content-type"), body_of(&answered)),
                (media_type, body.to_string()),
                "case {case:?}: expected the response to be handed back as it came"
            );
        }
    }
}
