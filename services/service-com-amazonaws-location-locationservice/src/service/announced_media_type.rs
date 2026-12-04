// SPDX-License-Identifier: CC0-1.0

//! The media type this service ANNOUNCES on an answer that carries a JSON document.
//!
//! RULE: a success of this service whose body is the `restJson1` document the protocol
//! rendered announces that document's media type WITH the character set those bytes are
//! encoded in — `application/json; charset=utf-8` — rather than the bare media type the
//! protocol trait implies; an answer whose media type the MODEL binds as an output member
//! announces the value the operation computed for it, and an answer that carries no
//! document announces nothing new.
//!
//! The charset is a fact of this service's recorded wire rather than of its model: a JSON
//! document is UTF-8 by the protocol's own definition, so the parameter names the encoding
//! the bytes already use, and a client that decodes a body by the character set the response
//! declares — falling back to a platform default when none is declared — mis-reads any
//! non-ASCII text in it (a geofence id and a geofence property value are both free text).
//! Neither half can come out of a handler: the media type is stamped by the renderer
//! (`vendor/smithy-schema-server/src/rest_json.rs` writes the bare value, then lets a
//! member bound to the header override it), so it is a property of this service's RESPONSE
//! PATH, uniform across the operations whose body is the rendered document.
//!
//! The two exclusions are what keep that uniform:
//!
//! * the map plane's reads (`GetMapTile`, `GetMapSprites`, `GetMapStyleDescriptor`,
//!   `GetMapGlyphs`) each bind `ContentType` as an `@httpHeader` output member, so the
//!   media type is a VALUE those operations compute from the asset they serve and this
//!   module leaves it exactly as the model rendered it — asked of the output SCHEMA, so an
//!   operation that gains such a member later is covered without this file being edited;
//! * an answer that carries no body — the no-content status this service's tag mutations
//!   answer at (`super::no_content_answers`), and a members-less output — carries no
//!   document whose encoding there would be anything to declare.
//!
//! Applied at the one seam every response a modelled operation of this service produces
//! passes through, the protocol [`super::date_time_timestamps::DateTimeRestJson`], and only
//! on the SUCCESS path: a refusal of this service is announced by the error renderer under
//! the bare media type, which is what its own recorded wire shows. Nothing else about a
//! response is touched: the status, the body bytes and every other header are the
//! renderer's.

use aws_smithy_runtime_api::http::Response as RtResponse;
use aws_smithy_schema::Schema;
use service_common::response_media_type::ResponseMediaType;

/// The media type the `aws.protocols#restJson1` renderer stamps on a rendered JSON
/// document.
const PROTOCOL_JSON: &str = "application/json";

/// The media type this service announces for that document: the same media type, carrying
/// the character set a `restJson1` body is encoded in.
pub const JSON_WITH_CHARSET: &str = "application/json; charset=utf-8";

/// The response header a media type is announced in, as `@httpHeader` spells it on the
/// output members that bind it.
const CONTENT_TYPE_HEADER: &str = "Content-Type";

/// The pair a JSON document's media type is re-announced across, stated once so the seam
/// that applies it and the suites that read it cannot drift apart.
const ANNOUNCED: ResponseMediaType = ResponseMediaType::new(PROTOCOL_JSON, JSON_WITH_CHARSET);

/// Whether `output_schema` binds one of its members to the response's media-type header, in
/// which case the value announced is the one the operation computed rather than this
/// service's own.
///
/// The name is compared case-insensitively, as a header field name is.
fn declares_its_own_media_type(output_schema: &Schema) -> bool {
    output_schema.members().iter().any(|member| {
        member
            .http_header()
            .is_some_and(|bound| bound.value().eq_ignore_ascii_case(CONTENT_TYPE_HEADER))
    })
}

/// `answered` as this service announces it: the rendered JSON document's media type
/// declared with its character set.
///
/// Returned untouched for the two answers the rule does not reach — one whose model binds
/// the header itself, and one carrying no document at all — and for a body the renderer
/// labelled with any other media type (a `@httpPayload` blob or string), which
/// [`ResponseMediaType::announce`] leaves alone.
#[must_use]
pub fn announced(output_schema: &Schema, answered: RtResponse) -> RtResponse {
    let carries_a_document = answered
        .body()
        .bytes()
        .is_some_and(|bytes| !bytes.is_empty());
    if !carries_a_document || declares_its_own_media_type(output_schema) {
        return answered;
    }
    ANNOUNCED.announce(answered)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_smithy_runtime_api::http::StatusCode;
    use aws_smithy_schema::{ShapeId, ShapeType};
    use aws_smithy_types::body::SdkBody;

    /// A response at `status` carrying `body`, labelled `media_type` when the renderer
    /// wrote one — a response as the protocol's serializer hands it back.
    fn rendered(status: u16, media_type: Option<&str>, body: &'static str) -> RtResponse {
        let mut resp = RtResponse::new(
            StatusCode::try_from(status).expect("a status the test states"),
            SdkBody::from(body),
        );
        if let Some(media_type) = media_type {
            resp.headers_mut().insert("content-type", media_type.to_string());
        }
        resp
    }

    /// A body member of an output structure, bound to no header — what every member of
    /// this service's document-bodied outputs is.
    static BODY_MEMBER: Schema = Schema::new_member(
        ShapeId::from_static("test#Output$Member", "test#Output", "Member"),
        ShapeType::String,
        "Member",
        0,
    );

    /// A member bound to the media-type header as the map plane's reads bind it.
    static CONTENT_TYPE_MEMBER: Schema = Schema::new_member(
        ShapeId::from_static("test#Output$ContentType", "test#Output", "ContentType"),
        ShapeType::String,
        "ContentType",
        0,
    )
    .with_http_header("Content-Type");

    /// The same binding written in the header name's lower-case form, since a header field
    /// name is case-insensitive.
    static LOWER_CASE_CONTENT_TYPE_MEMBER: Schema = Schema::new_member(
        ShapeId::from_static("test#Output$ContentType", "test#Output", "ContentType"),
        ShapeType::String,
        "ContentType",
        0,
    )
    .with_http_header("content-type");

    /// An output whose body IS the rendered document.
    static DOCUMENT_OUTPUT: Schema = Schema::new_struct(
        ShapeId::from_static("test#Output", "test", "Output"),
        ShapeType::Structure,
        &[&BODY_MEMBER],
    );

    /// An output that announces its own media type.
    static OWN_MEDIA_TYPE_OUTPUT: Schema = Schema::new_struct(
        ShapeId::from_static("test#Output", "test", "Output"),
        ShapeType::Structure,
        &[&CONTENT_TYPE_MEMBER],
    );

    /// The same, binding the header under the other casing.
    static LOWER_CASE_MEDIA_TYPE_OUTPUT: Schema = Schema::new_struct(
        ShapeId::from_static("test#Output", "test", "Output"),
        ShapeType::Structure,
        &[&LOWER_CASE_CONTENT_TYPE_MEMBER],
    );

    /// A members-less output, which is what the no-content answers of this service declare.
    static EMPTY_OUTPUT: Schema = Schema::new_struct(
        ShapeId::from_static("test#Output", "test", "Output"),
        ShapeType::Structure,
        &[],
    );

    /// One response the protocol rendered, and what this service must announce for it.
    struct Row {
        about: &'static str,
        /// The schema of the output that was rendered.
        output: &'static Schema,
        status: u16,
        /// The media type the renderer wrote, if any.
        written: Option<&'static str>,
        body: &'static str,
        /// The media type the answer must leave announcing.
        announced: Option<&'static str>,
    }

    /// RULE: the rendered JSON document's media type is announced with its charset. The
    /// rows differ along what the rule generalises over: the media type the renderer wrote,
    /// whether the answer carries a document at all, and whether the model binds the header
    /// itself.
    #[test]
    fn a_rendered_json_document_announces_its_charset() {
        let rows = [
            Row {
                about: "a forecast's rendered document",
                output: &DOCUMENT_OUTPUT,
                status: 200,
                written: Some(PROTOCOL_JSON),
                body: r#"{"ForecastedEvents":[]}"#,
                announced: Some(JSON_WITH_CHARSET),
            },
            Row {
                about: "a document whose charset is already declared",
                output: &DOCUMENT_OUTPUT,
                status: 200,
                written: Some(JSON_WITH_CHARSET),
                body: r#"{"ForecastedEvents":[]}"#,
                announced: Some(JSON_WITH_CHARSET),
            },
            Row {
                about: "an output that binds the header itself",
                output: &OWN_MEDIA_TYPE_OUTPUT,
                status: 200,
                written: Some(PROTOCOL_JSON),
                body: r#"{"style":{}}"#,
                announced: Some(PROTOCOL_JSON),
            },
            Row {
                about: "an output that binds the header under another casing",
                output: &LOWER_CASE_MEDIA_TYPE_OUTPUT,
                status: 200,
                written: Some(PROTOCOL_JSON),
                body: r#"{"style":{}}"#,
                announced: Some(PROTOCOL_JSON),
            },
            Row {
                about: "a blob payload the renderer labelled itself",
                output: &DOCUMENT_OUTPUT,
                status: 200,
                written: Some("application/octet-stream"),
                body: "\u{1}\u{2}",
                announced: Some("application/octet-stream"),
            },
            Row {
                about: "a no-content answer",
                output: &EMPTY_OUTPUT,
                status: 204,
                written: Some(PROTOCOL_JSON),
                body: "",
                announced: Some(PROTOCOL_JSON),
            },
            Row {
                about: "an answer carrying no media type at all",
                output: &DOCUMENT_OUTPUT,
                status: 200,
                written: None,
                body: r#"{"Member":"a"}"#,
                announced: None,
            },
        ];

        for row in rows {
            let case = row.about;
            let answered = announced(row.output, rendered(row.status, row.written, row.body));
            assert_eq!(
                answered.headers().get("content-type"),
                row.announced,
                "case {case:?}: expected content-type {:?}, got {:?}",
                row.announced,
                answered.headers().get("content-type")
            );
            assert_eq!(
                answered.status().as_u16(),
                row.status,
                "case {case:?}: the status must not move, got {}",
                answered.status().as_u16()
            );
            assert_eq!(
                answered.body().bytes(),
                Some(row.body.as_bytes()),
                "case {case:?}: the body must not change, got {:?}",
                answered.body().bytes()
            );
        }
    }
}
