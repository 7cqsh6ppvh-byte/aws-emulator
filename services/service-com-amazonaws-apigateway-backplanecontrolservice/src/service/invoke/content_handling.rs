// SPDX-License-Identifier: CC0-1.0

//! `contentHandling`: which FORM a payload travels in — text, or the bytes that text stands
//! for — on the integration request and on the method response.
//!
//! The form a payload is in is the api's own record to say: `RestApi$binaryMediaTypes` is
//! "the list of binary media types supported by the RestApi. By default, the RestApi supports
//! only UTF-8-encoded text payloads", so a payload whose media type the api declares binary IS
//! the binary form and every other payload is the text form. It is read with the api's OWN
//! reading of that member ([`super::lambda_proxy::declares_binary`]), so the media types this
//! module calls binary and the ones a proxy integration's base64 body is decoded for cannot
//! disagree.
//!
//! The form WANTED is the one the call NAMES: the method request's `Content-Type` for the
//! integration request, and the request's `Accept` for the method response — which is what
//! makes an api that declares a media type binary serve the BYTES a text payload stands for to
//! a client that asks for that type, and the base64 TEXT of a binary one to a client that asks
//! for a type it declares nothing about. A request that names no `Accept` at all accepts
//! whatever the integration answered, so its payload travels in the form it is already in.
//! `Integration$contentHandling` and `IntegrationResponse$contentHandling` OVERRIDE that:
//! "`CONVERT_TO_BINARY`: Converts a request payload from a base64-encoded string to the
//! corresponding binary blob" and "`CONVERT_TO_TEXT`: Converts a request payload from a binary
//! blob to a base64-encoded string". With neither stated an integration request's payload is
//! "passed through from the method request to the integration request without modification",
//! which is what the rule above gives it: the media type that names the form wanted is the
//! very one the payload arrived under.
//!
//! Moving between the two forms is the one conversion each way: the bytes a text payload
//! stands for are its base64 decoded, and the text a binary payload stands for is its base64
//! encoded. A payload already in the form wanted travels unmodified, so neither conversion is
//! performed twice and neither is performed on a payload that needs none.
//!
//! Text the api wants as bytes and that is not base64 at all decodes to nothing: the
//! integration cannot be performed over it, so the call is answered as the configuration error
//! it is rather than with a payload built from part of the text.
//!
//! A STATED conversion names both forms — "converts a request payload from a base64-encoded
//! string to the corresponding binary blob", and the other way round — so what it is applied
//! over is the form the payload IS in, and the text form is UTF-8 text: an api "supports only
//! UTF-8-encoded text payloads" until it declares a media type binary
//! (`RestApi$binaryMediaTypes`), so bytes that are not that encoding are the binary form
//! whatever media type carries them ([`Form::of`]). Where nothing is stated the media types
//! alone decide, so a payload whose form the api declares travels in the form it declares.
//!
//! One payload a conversion is NOT applied to is the one a response template reads: a template
//! renders TEXT, so what it reads is the text form whatever the integration response states
//! ([`read_by_a_template`]), and the rendering it produces is the payload the stated conversion
//! is then applied to on its way to the client. Two payloads, one conversion each.
//!
//! WHERE a stated conversion of the INTEGRATION REQUEST is performed follows from the same
//! fact about a template: it is performed where the payload is in the form it converts FROM.
//! A template reads text and renders text, so the conversion INTO the text form — "converts a
//! request payload from a binary blob to a base64-encoded string" — has only the METHOD
//! REQUEST's own payload to be applied over, before the template reads it
//! ([`request_template_inputs`]), which is what makes `$input.body` the base64 text of a
//! payload the api declares binary; and the conversion into the BINARY form, whose source is
//! text, is applied over the body the template RENDERED ([`after_a_request_template`] names
//! the one left to apply). Each is performed exactly once, so neither a payload a template
//! read nor the body it rendered is encoded twice.

use super::*;

/// "CONVERT_TO_BINARY: Converts a request payload from a base64-encoded string to the
/// corresponding binary blob."
const CONVERT_TO_BINARY: &str = "CONVERT_TO_BINARY";

/// "CONVERT_TO_TEXT: Converts a request payload from a binary blob to a base64-encoded
/// string."
const CONVERT_TO_TEXT: &str = "CONVERT_TO_TEXT";

/// Which of the two forms a payload is in, or is wanted in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// The payload is text — the default, since an api "supports only UTF-8-encoded text
    /// payloads" until it declares a media type binary.
    Text,
    /// The payload is the bytes that text stands for.
    Binary,
}

impl Form {
    /// The form `payload` IS in, which a STATED conversion is applied over: the form the
    /// media type `carried` declares, and the BINARY form for bytes that are not the UTF-8
    /// text the text form is — such a payload is in no text form whatever media type it
    /// arrived under.
    fn of(payload: &[u8], carried: Form) -> Self {
        match carried {
            Form::Binary => Form::Binary,
            Form::Text if ::std::str::from_utf8(payload).is_err() => Form::Binary,
            Form::Text => Form::Text,
        }
    }
}

/// `payload` in the form this call wants it, or the configuration error a payload that cannot
/// be converted to it earns.
///
/// `carried` is the payload's own media type — the `Content-Type` the method request declared
/// for an integration request, and the one the integration answered for a method response —
/// and `wanted` the media type that names the form wanted: the same `Content-Type` for an
/// integration request, and the request's `Accept` for a method response, or `None` for a
/// request that accepts anything. `stated` is the `contentHandling` that overrides it, and
/// `binary_media_types` the api's own `binaryMediaTypes`.
///
/// `named` is what the payload is, for the sentence a refusal carries.
pub(super) fn converted(
    payload: Vec<u8>,
    stated: Option<&str>,
    carried: &str,
    wanted: Option<&str>,
    binary_media_types: &[String],
    named: &str,
) -> Result<Vec<u8>, UnservedIntegration> {
    let declared = declared_form(carried, binary_media_types);
    // What the conversion is applied over, and where it takes the payload: a STATED
    // conversion names the form wanted and is applied over the form the payload IS in
    // ([`Form::of`]), and with nothing stated the form the call NAMES decides — the form the
    // payload is already in where the call names none, since a request that states no
    // `Accept` accepts whatever the integration answered and nothing is converted for it.
    let (held, target) = match stated_conversion(stated) {
        Some(target) => (Form::of(&payload, declared), target),
        None => (
            declared,
            wanted.map_or(declared, |media| declared_form(media, binary_media_types)),
        ),
    };
    moved(payload, held, target, carried, named)
}

/// `payload` in the form a response TEMPLATE reads it in: the TEXT form, since a template
/// renders text — a payload in the binary form is handed to it as the base64 text that stands
/// for those bytes, which is what lets a template carry an object's bytes in the document it
/// renders.
///
/// What form the METHOD RESPONSE then carries the RENDERING in is the integration response's
/// own `contentHandling`'s to decide, applied to that rendering by [`converted`] like any other
/// payload: the payload a template reads and the text it renders are two payloads, so each is
/// converted once and a stated conversion is applied once, to the one that is sent.
///
/// The arguments are [`converted`]'s, minus the conversion stated and the media type that names
/// the form wanted: what a template reads is fixed by the template.
pub(super) fn read_by_a_template(
    payload: Vec<u8>,
    carried: &str,
    binary_media_types: &[String],
    named: &str,
) -> Result<Vec<u8>, UnservedIntegration> {
    let held = Form::of(&payload, declared_form(carried, binary_media_types));
    moved(payload, held, Form::Text, carried, named)
}

/// The form the media type `media` is declared to be in: binary where the api declares it so,
/// and text otherwise.
fn declared_form(media: &str, binary_media_types: &[String]) -> Form {
    if lambda_proxy::declares_binary(media, binary_media_types) {
        Form::Binary
    } else {
        Form::Text
    }
}

/// The form a stated `contentHandling` names, or `None` where it states none.
fn stated_conversion(stated: Option<&str>) -> Option<Form> {
    match stated.filter(|stated| !stated.is_empty())? {
        CONVERT_TO_BINARY => Some(Form::Binary),
        CONVERT_TO_TEXT => Some(Form::Text),
        _ => None,
    }
}

/// What a REQUEST mapping template is rendered against for `call`: its own values, with the
/// payload in the form a conversion `stated` INTO THE TEXT FORM puts it in.
///
/// A mapping template reads text and renders text, so the conversion from the binary form is
/// performed over the payload the template READS — `$input.body` "returns the raw request
/// payload as a string", and the string a payload the api declares binary stands for is its
/// base64 — and the one into the binary form over the body it RENDERED
/// ([`after_a_request_template`]). The call's values are borrowed where nothing is converted,
/// so the payload is copied only for the conversion that is performed.
///
/// `stated` is the integration's own `contentHandling`; which media types the api declares
/// binary, and the payload's own, come off the call itself.
pub(super) fn request_template_inputs<'c>(
    stated: Option<&str>,
    call: &'c MethodRequest,
) -> Cow<'c, TemplateInputs> {
    let read_as_sent = || Cow::Borrowed(&call.inputs);
    if stated_conversion(stated) != Some(Form::Text) {
        return read_as_sent();
    }
    // A call with no payload a template can read has none to convert, and one whose payload
    // already IS text is in the form the template reads: either way the template is rendered
    // against the call as it stands.
    let Some(payload) = call.inputs.payload.as_deref() else {
        return read_as_sent();
    };
    let declared = declared_form(&call.media_type, &call.proxy.binary_media_types);
    if Form::of(payload, declared) == Form::Text {
        return read_as_sent();
    }
    let mut inputs = call.inputs.clone();
    inputs.payload = Some(encoded(payload));
    Cow::Owned(inputs)
}

/// The conversion left to apply to the body a request template RENDERED: the one `stated`,
/// except where that is the conversion into the TEXT form — performed already over the payload
/// the template read ([`request_template_inputs`]), and a conversion is performed once, so the
/// text the template rendered is the body as it stands.
pub(super) fn after_a_request_template(stated: Option<&str>) -> Option<&str> {
    match stated_conversion(stated) {
        Some(Form::Text) => None,
        _ => stated,
    }
}

/// `payload`, held in the form `held`, in the form `target` — the one conversion each way, and
/// nothing at all for a payload already in the form wanted.
fn moved(
    payload: Vec<u8>,
    held: Form,
    target: Form,
    carried: &str,
    named: &str,
) -> Result<Vec<u8>, UnservedIntegration> {
    match (held, target) {
        (Form::Text, Form::Binary) => decoded(&payload).ok_or_else(|| UnservedIntegration {
            refusal: API_CONFIGURATION_ERROR,
            reason: format!(
                "the integration carries {named} as the {} bytes the api wants as binary, and \
                 the {carried} payload is not the base64 text such a conversion decodes",
                payload.len()
            ),
        }),
        (Form::Binary, Form::Text) => Ok(encoded(&payload)),
        // Already in the form wanted: it travels unmodified.
        _ => Ok(payload),
    }
}

/// The base64 text the bytes `payload` stand for — the text form of a binary payload.
///
/// By the maintained coder for the format, over the standard alphabet and padding RFC 4648
/// states, which is what [`decoded`] reads back.
fn encoded(payload: &[u8]) -> Vec<u8> {
    ::base64::Engine::encode(&::base64::engine::general_purpose::STANDARD, payload).into_bytes()
}

/// The bytes the base64 text `payload` stands for, or `None` for text that is not that
/// encoding at all.
///
/// By the maintained coder for the format, over the standard alphabet and padding RFC 4648
/// states — the same encoding every other base64 value of this plane is read in.
fn decoded(payload: &[u8]) -> Option<Vec<u8>> {
    ::base64::Engine::decode(&::base64::engine::general_purpose::STANDARD, payload).ok()
}

/// What the INTEGRATION REQUEST's payload is called in the sentence a refusal carries.
pub(super) const THE_INTEGRATION_REQUEST: &str = "the integration request's payload";

/// What the METHOD RESPONSE's payload is called in that sentence.
pub(super) const THE_METHOD_RESPONSE: &str = "the method response's payload";

#[cfg(test)]
mod tests {
    use super::*;

    /// The api of the cases below declares one media type binary, which is what decides which
    /// form a payload is in and which one a call wants.
    fn binary_media_types() -> Vec<String> {
        vec!["application/octet-stream".to_string()]
    }

    /// RULE: a payload is converted to the form the call wants it in — `contentHandling`
    /// where it states one, and the media type the call names otherwise — and a payload
    /// already in that form travels unmodified.
    #[test]
    fn a_payload_travels_in_the_form_the_call_wants() {
        /// (case, the conversion stated, the payload's media type, the media type naming the
        /// form wanted, the payload, what the conversion makes of it)
        type Row<'a> = (
            &'a str,
            Option<&'a str>,
            &'a str,
            Option<&'a str>,
            &'a [u8],
            &'a [u8],
        );
        let rows: &[Row<'_>] = &[
            (
                "CONVERT_TO_BINARY over a text payload decodes it",
                Some(CONVERT_TO_BINARY),
                "text/plain",
                None,
                b"AAECAw==",
                &[0, 1, 2, 3],
            ),
            (
                "CONVERT_TO_BINARY over a payload the api declares binary passes it through",
                Some(CONVERT_TO_BINARY),
                "application/octet-stream",
                None,
                b"AAECAw==",
                b"AAECAw==",
            ),
            (
                "CONVERT_TO_TEXT over a payload the api declares binary encodes it",
                Some(CONVERT_TO_TEXT),
                "application/octet-stream",
                None,
                &[0, 1, 2, 3],
                b"AAECAw==",
            ),
            (
                "CONVERT_TO_TEXT over a text payload passes it through",
                Some(CONVERT_TO_TEXT),
                "text/plain",
                None,
                b"plain words",
                b"plain words",
            ),
            (
                "nothing stated, and the form wanted is the one the payload is in",
                None,
                "text/plain",
                Some("text/plain"),
                b"AAECAw==",
                b"AAECAw==",
            ),
            (
                "nothing stated over a binary payload the call wants as binary",
                None,
                "application/octet-stream",
                Some("application/octet-stream"),
                &[0, 1, 2, 3],
                &[0, 1, 2, 3],
            ),
            (
                "nothing stated, and the call wants as binary a payload that is text",
                None,
                "text/plain",
                Some("application/octet-stream"),
                b"AAECAw==",
                &[0, 1, 2, 3],
            ),
            (
                "nothing stated, and the call names text for a payload that is binary",
                None,
                "application/octet-stream",
                Some("text/plain"),
                &[0, 1, 2, 3],
                b"AAECAw==",
            ),
            (
                "nothing stated and the call naming no form at all, which moves nothing",
                None,
                "application/octet-stream",
                None,
                &[0, 1, 2, 3],
                &[0, 1, 2, 3],
            ),
            (
                "the media types are matched without the parameters they may carry",
                Some(CONVERT_TO_TEXT),
                "application/octet-stream; charset=binary",
                None,
                &[0, 1, 2, 3],
                b"AAECAw==",
            ),
            (
                "an empty payload converts to an empty one",
                Some(CONVERT_TO_BINARY),
                "text/plain",
                None,
                b"",
                b"",
            ),
        ];
        for (case, stated, carried, wanted, payload, expected) in rows {
            let actual = converted(
                payload.to_vec(),
                *stated,
                carried,
                *wanted,
                &binary_media_types(),
                THE_INTEGRATION_REQUEST,
            );
            assert_eq!(
                actual.as_deref().ok(),
                Some(*expected),
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a STATED conversion is applied over the form the payload IS in, and the text
    /// form is UTF-8 text — so bytes that are not that encoding are converted to the text
    /// form whatever media type carries them, and a payload that already is text is left
    /// alone.
    #[test]
    fn a_stated_conversion_reads_bytes_that_are_not_text_as_the_binary_form() {
        /// (case, the payload's media type, the payload, what CONVERT_TO_TEXT makes of it)
        type Row<'a> = (&'a str, &'a str, &'a [u8], &'a [u8]);
        let rows: &[Row<'_>] = &[
            (
                "bytes that are not text, under a media type the api declares nothing about",
                "image/png",
                &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a],
                b"iVBORw0KGgo=",
            ),
            (
                "bytes that are not text, under a media type the api declares binary",
                "application/octet-stream",
                &[0xff, 0xfe],
                b"//4=",
            ),
            (
                "one byte that is no UTF-8 sequence at all, under a text media type",
                "text/plain",
                &[0xc3],
                b"ww==",
            ),
            (
                "text under a text media type, which is already the form wanted",
                "text/plain",
                b"plain words",
                b"plain words",
            ),
            (
                "text that is multi-byte UTF-8, which is text all the same",
                "text/plain",
                "a résumé".as_bytes(),
                "a résumé".as_bytes(),
            ),
        ];
        for (case, carried, payload, expected) in rows {
            let actual = converted(
                payload.to_vec(),
                Some(CONVERT_TO_TEXT),
                carried,
                None,
                &binary_media_types(),
                THE_METHOD_RESPONSE,
            );
            assert_eq!(
                actual.as_deref().ok(),
                Some(*expected),
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: text the call wants as bytes and that is not base64 is the configuration error of
    /// an integration that cannot be performed, not a payload built from part of it.
    #[test]
    fn text_that_is_not_base64_cannot_be_carried_as_bytes() {
        for payload in [
            &b"not base64 at all"[..],
            &b"AAEC*"[..],
            &b"AAECA"[..],
            &b"=="[..],
        ] {
            for (stated, wanted) in [
                (Some(CONVERT_TO_BINARY), None),
                (None, Some("application/octet-stream")),
            ] {
                let actual = converted(
                    payload.to_vec(),
                    stated,
                    "text/plain",
                    wanted,
                    &binary_media_types(),
                    THE_METHOD_RESPONSE,
                );
                assert!(
                    actual.is_err(),
                    "case {payload:?} with {stated:?}/{wanted:?}: expected the conversion to \
                     be refused, got {actual:?}"
                );
            }
        }
    }

    /// RULE: a stated conversion is performed where the payload is in the form it converts
    /// FROM, and a mapping template reads and renders text — so the conversion into the TEXT
    /// form is performed over the payload the REQUEST template reads, and the one into the
    /// binary form is left for the body that template rendered.
    #[test]
    fn a_request_template_reads_the_form_a_stated_conversion_puts_the_payload_in() {
        /// (case, the conversion stated, the payload's media type, the payload, the payload the
        /// template reads, the conversion left for the rendering)
        type Row<'a> = (
            &'a str,
            Option<&'a str>,
            &'a str,
            &'a [u8],
            &'a [u8],
            Option<&'a str>,
        );
        let rows: &[Row<'_>] = &[
            (
                "CONVERT_TO_TEXT over a payload the api declares binary is read as its base64",
                Some(CONVERT_TO_TEXT),
                "application/octet-stream",
                &[0, 1, 2, 3],
                b"AAECAw==",
                None,
            ),
            (
                "CONVERT_TO_TEXT over bytes that are not text at all, under a text media type",
                Some(CONVERT_TO_TEXT),
                "text/plain",
                &[0xc3],
                b"ww==",
                None,
            ),
            (
                "CONVERT_TO_TEXT over a payload that is already text, which is read as sent",
                Some(CONVERT_TO_TEXT),
                "text/plain",
                b"plain words",
                b"plain words",
                None,
            ),
            (
                "CONVERT_TO_BINARY is the conversion of the RENDERING, so the payload is read \
                 as sent",
                Some(CONVERT_TO_BINARY),
                "text/plain",
                b"AAECAw==",
                b"AAECAw==",
                Some(CONVERT_TO_BINARY),
            ),
            (
                "nothing stated converts nothing before the template",
                None,
                "application/octet-stream",
                &[0, 1, 2, 3],
                &[0, 1, 2, 3],
                None,
            ),
        ];
        for (case, stated, carried, payload, read, left) in rows {
            let call = MethodRequest::simulated(
                Some(carried),
                None,
                TemplateInputs {
                    payload: Some(payload.to_vec()),
                    ..TemplateInputs::default()
                },
                lambda_proxy::ProxyInputs {
                    binary_media_types: binary_media_types(),
                    ..lambda_proxy::ProxyInputs::default()
                },
            );
            let inputs = request_template_inputs(*stated, &call);
            assert_eq!(
                inputs.payload.as_deref(),
                Some(*read),
                "case {case:?}: expected the template to read {read:?}, got {:?}",
                inputs.payload
            );
            let actual = after_a_request_template(*stated);
            assert_eq!(
                actual, *left,
                "case {case:?}: expected {left:?} left for the rendering, got {actual:?}"
            );
        }
    }
}
