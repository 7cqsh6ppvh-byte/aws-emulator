// SPDX-License-Identifier: CC0-1.0

//! What Amazon S3 checks about a SigV4-SIGNED request beyond comparing its signature, and
//! the one canonical form of a signed header's value the comparison is made over.
//!
//! The framework verifies every signature ([`super::sigv4`] words the refusal of a request
//! it refused). Three things it cannot answer are S3's own, and all three are statements
//! about the request's SIGNATURE rather than about any resource, so they are decided here —
//! before the operation the request addressed is served, and therefore before anything is
//! stored:
//!
//! 1. The signature covers the headers the request's `SignedHeaders` element NAMES and
//!    nothing else, so an `x-amz-` header present on the wire that the list omits is covered
//!    by nothing: its value can be added or changed in flight without invalidating the
//!    signature. S3 refuses such a request rather than applying the header
//!    ([`UNSIGNED_HEADERS`]), which is what makes the metadata, the storage class, the ACL
//!    and the encryption a signed write asks for part of what the signature protects.
//! 2. A request declares the digest of its payload in `x-amz-content-sha256` and SIGNS that
//!    declaration, so a body that does not hash to it is a body the signature never covered.
//!    The signature is intact in that case and the request is refused for the DIGEST
//!    ([`PAYLOAD_HASH_MISMATCH`], whose document names the digest the request declared and
//!    the digest the payload received hashes to) — a client reads the two refusals
//!    differently: a signature mismatch says the credential or the signing is wrong and is
//!    worth retrying with another clock or key, where a digest mismatch says the bytes that
//!    arrived are not the bytes that were sent.
//! 3. The canonical request a signature is taken over states each signed header's value
//!    "trimmed of excess white space before and after, with sequential spaces converted into
//!    a single space" (AWS General Reference, *Create a canonical request*), and every OTHER
//!    byte of the value as the request sent it — a horizontal tab inside a value, a byte
//!    outside ASCII — because the rule is about the spaces around and inside a value and not
//!    an encoding of it. So a value carrying an interior run of SPACES is signed folded, a
//!    signature computed over such a value as sent is not the one that verifies, and one
//!    computed over its folded form is — which is the opposite of what a signer that folds
//!    nothing computes in both directions. The same reading is what covers a value the
//!    routing copy of a request cannot carry at all, since that copy holds its headers as
//!    text and a value outside UTF-8 is not text ([`super::sent_header_bytes`] records the
//!    bytes such a header arrived with). This service verifies both classes of request itself
//!    ([`Verdict::VerifiedHere`] admits them, [`UNCANONICAL_SIGNATURE`] refuses a signature
//!    taken over a value SigV4 states folded), so the canonicalisation and the bytes the
//!    request sent decide the answer rather than the reading of the layer underneath.
//!
//! # What this surface declines to judge
//!
//! Each of the three is answered only for a request whose signature this surface could
//! RECOMPUTE: one naming a credential whose secret this process holds
//! ([`resolvable_secret`], the same reading the other presentation this service
//! authenticates is judged by — [`super::legacy_query_credential`]), whose own recomputed
//! signature is the one the request carries. That is narrower than the rules themselves, and
//! deliberately: a signature this surface cannot reproduce is one it cannot establish is the
//! sender's, so a refusal taken on it would refuse a request for headers or a body that no
//! verified presentation stands behind; and with request authentication OFF no pair is
//! published at all, so the predicate is false for every request and this one surface never
//! demands a signature the rest of the emulator does not verify. Everything it declines keeps
//! exactly the answer the signature boundary already gives it: that layer's own verdict with
//! authentication on, and the serving of the request with it off.

use ::std::time::SystemTime;

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse, StatusCode};
use ::aws_smithy_schema::serde::{SerdeError, SerializableStruct, ShapeSerializer};
use ::aws_smithy_schema::{Schema, ShapeId, ShapeType};
use ::aws_smithy_types::body::SdkBody;
use ::smithy_server_runtime::{BoxFuture, ErasedOperation, OperationContext, Service};

use super::sigv4::{sha256_hex, Presented, Signing};

/// The prefix of the headers whose coverage by the signed-header list is checked: the
/// `x-amz-` headers, which are the ones that carry what a request ASKS FOR beside its
/// payload — the object's metadata, its storage class, its ACL and its encryption — and so
/// the ones an unsigned value changes the meaning of the request by.
const AMZ_HEADER_PREFIX: &str = "x-amz-";

/// The header a request declares the digest of its payload in.
const X_AMZ_CONTENT_SHA256: &str = "x-amz-content-sha256";

/// The marker a request declares when its payload arrives as a stream of SIGNED chunks, each
/// carrying a signature chained from the request's own (with or without trailers).
const SIGNED_CHUNK_MARKER: &str = "STREAMING-AWS4-HMAC-SHA256-PAYLOAD";

/// The number of characters a SHA-256 digest is written in as lowercase hex: a declared
/// value of any other shape is a MARKER standing in for a digest (`UNSIGNED-PAYLOAD`,
/// `STREAMING-…`) rather than a digest of the payload, and nothing is compared against one.
const SHA256_HEX_CHARS: usize = 64;

/// What a request this surface refuses is answered with: the `<Code>` a client branches on,
/// the status it carries and the `<Message>`, which is fixed text in each case — none of the
/// three names a value from the request.
#[derive(Clone, Copy, Debug)]
pub struct VerificationRefusal {
    /// The `<Code>`.
    pub code: &'static str,
    /// The HTTP status it is answered with.
    pub status: u16,
    /// The `<Message>`.
    pub message: &'static str,
    /// What the document carries BESIDE the code and the message.
    pub document: RefusalDocument,
}

/// The elements one of these refusals states beside its code and its sentence — what a
/// caller cannot see from either alone, and which differs per condition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusalDocument {
    /// The code and the sentence alone: the condition names no value from the request.
    Message,
    /// The SigV4 signing diagnostics, which the refusal of a SIGNATURE carries and no other
    /// refusal does ([`super::sigv4`] states why).
    SigningDiagnostics,
    /// The two digests the comparison was made between: the one the request declared and
    /// signed, and the one the bytes that arrived hash to. They are the only way a caller
    /// can tell a corrupted body from a wrongly computed digest.
    ContentDigests,
}

/// An `x-amz-` header was present on the wire that the request's signed-header list does not
/// name, so the signature covers nothing it says.
const UNSIGNED_HEADERS: VerificationRefusal = VerificationRefusal {
    code: crate::state::ACCESS_DENIED_CODE,
    status: crate::state::ACCESS_DENIED_STATUS,
    message: "There were headers present in the request which were not signed",
    document: RefusalDocument::Message,
};

/// The body does not hash to the digest the request declared and signed.
const PAYLOAD_HASH_MISMATCH: VerificationRefusal = VerificationRefusal {
    code: "XAmzContentSHA256Mismatch",
    status: crate::state::INVALID_ARGUMENT_STATUS,
    message: "The provided 'x-amz-content-sha256' header does not match what was computed.",
    document: RefusalDocument::ContentDigests,
};

/// The signature was computed over a signed header's value AS SENT rather than over the
/// canonical form of it, so it is not the signature of this request. The same code, status
/// and sentence every other signature mismatch carries, and the same diagnostics.
const UNCANONICAL_SIGNATURE: VerificationRefusal = VerificationRefusal {
    code: "SignatureDoesNotMatch",
    status: crate::state::ACCESS_DENIED_STATUS,
    message: "The request signature we calculated does not match the signature you provided. \
              Check your key and signing method.",
    document: RefusalDocument::SigningDiagnostics,
};

/// The routing key the refusal of an unsigned `x-amz-` header is held in this service's own
/// table under.
pub const REFUSE_UNSIGNED_HEADERS: &str = "@refuse-unsigned-amz-headers";
/// The routing key the refusal of a payload that does not match its declared digest is held
/// under.
pub const REFUSE_PAYLOAD_HASH_MISMATCH: &str = "@refuse-payload-hash-mismatch";
/// The routing key the refusal of a signature taken over an uncanonicalised value is held
/// under.
pub const REFUSE_UNCANONICAL_SIGNATURE: &str = "@refuse-uncanonical-signature";

/// The refusals this surface answers, each with the key it is served under: keys the model's
/// protocol never resolves, so no modelled request reaches one by name.
pub const SIGV4_VERIFICATION_DENIED_KEYS: [(&str, VerificationRefusal); 3] = [
    (REFUSE_UNSIGNED_HEADERS, UNSIGNED_HEADERS),
    (REFUSE_PAYLOAD_HASH_MISMATCH, PAYLOAD_HASH_MISMATCH),
    (REFUSE_UNCANONICAL_SIGNATURE, UNCANONICAL_SIGNATURE),
];

/// What this surface decided about one request.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Verdict {
    /// Refused, under the [`SIGV4_VERIFICATION_DENIED_KEYS`] key named.
    Refused(&'static str),
    /// The signature VERIFIES as this surface canonicalises the request, and the layer
    /// underneath would read it differently — so this service has authenticated the request
    /// and the framework must not refuse it for a signature it computes over values no
    /// canonicalisation was applied to.
    VerifiedHere,
    /// Nothing this surface judges: the request presents no SigV4 signature, names a
    /// credential whose secret this process cannot read, or carries a signature this surface
    /// did not reproduce — each of which keeps the answer the signature boundary gives it.
    NotThisService,
}

/// What this surface decides about `req`, judged against the clock reading `now`.
///
/// The order is the order the conditions stand in: the credential whose secret this surface
/// can read at all, then the signature recomputed under it — because every judgement below
/// is about a request whose signature is the one its sender computed — then the headers the
/// signature does not cover, then the payload it declared, and last the canonicalisation,
/// the one condition that is about this service's own reading of the request rather than
/// about what the request asked for.
pub(super) fn verdict(req: &RtRequest, now: SystemTime) -> Verdict {
    // The CREDENTIAL first, as the question of whether this surface judges the request at
    // all: without the secret of the key it names, nothing below is this surface's to answer
    // — and nothing of the request is read for it, so a request this surface says nothing
    // about costs it nothing.
    let Some(scope) = super::sigv4::credential_scope(req) else {
        return Verdict::NotThisService;
    };
    let Some(secret) = resolvable_secret(&scope.access_key_id) else {
        return Verdict::NotThisService;
    };
    let presented = Presented::of(req, None);
    let Some(signing) = presented.signing.as_ref() else {
        return Verdict::NotThisService;
    };
    let Some(signed_at) = presented.signed_at() else {
        return Verdict::NotThisService;
    };
    let carried = |canonical_request: Vec<u8>| {
        let computed = signature_over(
            &secret,
            &scope,
            signed_at,
            &signing.string_to_sign(&canonical_request),
        );
        computed.eq_ignore_ascii_case(signing.signature.trim())
    };
    // The signature SigV4 fixes for this request, over each signed value's canonical form —
    // read as the bytes the header carried, or as the text those bytes spell, which are two
    // strings for a value carrying a byte outside ASCII and one string for every other value.
    // A signature verifying under either reading is the signature its sender computed.
    let verifies_canonically =
        carried(signing.canonical_request()) || carried(signing.canonical_request_as_text());
    if !verifies_canonically {
        // The one signature this surface refuses rather than declines: the request is signed
        // over a value AS SENT that SigV4 states folded, so what verifies under the
        // canonical reading cannot be this signature — proven by reproducing it over the
        // unfolded value, in either reading of it.
        let signed_as_sent = !signing.values_are_read_one_way()
            && (carried(signing.canonical_request_as_sent())
                || carried(signing.canonical_request_as_text_sent()));
        return match signed_as_sent {
            true => Verdict::Refused(REFUSE_UNCANONICAL_SIGNATURE),
            false => Verdict::NotThisService,
        };
    }
    if names_an_unsigned_amz_header(req, signing) {
        return Verdict::Refused(REFUSE_UNSIGNED_HEADERS);
    }
    if payload_differs_from_its_digest(req, signing) {
        return Verdict::Refused(REFUSE_PAYLOAD_HASH_MISMATCH);
    }
    // The request verifies under the canonical reading. Where a value is read more than one
    // way, the layer underneath takes one of those readings and would refuse the request for
    // the signature the other one carries, so this service is the one that has authenticated
    // it — provided the instant it signed is one it may be served at, which that layer is
    // also what checks, and provided the request is not one whose payload that layer verifies
    // chunk by chunk ([`streams_signed_chunks`]).
    match !signing.values_are_read_one_way()
        && !streams_signed_chunks(signing)
        && presented.signed_inside_its_window(now)
    {
        true => Verdict::VerifiedHere,
        false => Verdict::NotThisService,
    }
}

/// Whether `signing` declared a payload arriving as a stream of SIGNED chunks
/// ([`SIGNED_CHUNK_MARKER`]).
///
/// Such a request is DECLINED rather than authenticated here, whatever its signed values
/// carry: each of its chunks carries a signature chained from the request's own, taken over
/// the FRAMED body — which the request this surface is handed no longer holds, the framing
/// being stripped from it before any operation is reached — so the layer that does hold it
/// stays the one that verifies the payload, and a request this surface admitted would be one
/// whose body nothing checked.
fn streams_signed_chunks(signing: &Signing) -> bool {
    signing.payload_hash().trim().starts_with(SIGNED_CHUNK_MARKER)
}

/// Whether `req` carries an `x-amz-` header its signed-header list does not name.
///
/// Asked of every header the request SENT: the ones its routing copy carries, and the ones
/// whose value is not text and so is not in that copy
/// ([`super::sent_header_bytes`]) — an unsigned header asks a write for something the
/// signature does not cover whatever its value is made of.
fn names_an_unsigned_amz_header(req: &RtRequest, signing: &Signing) -> bool {
    let unsigned_amz = |name: &str| {
        // `get` rather than a slice: the name is caller text, and a prefix taken by index
        // would be a panic on any value that is not the ASCII it is expected to be.
        name.len() > AMZ_HEADER_PREFIX.len()
            && name
                .get(..AMZ_HEADER_PREFIX.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(AMZ_HEADER_PREFIX))
            && !signing.signs_header(name)
    };
    req.headers().iter().any(|(name, _)| unsigned_amz(name))
        || super::sent_header_bytes::names()
            .iter()
            .any(|name| unsigned_amz(name))
}

/// Whether the body of `req` hashes to something other than the digest its signature
/// declared.
///
/// Judged only where a digest was declared at all and is a digest rather than a marker
/// standing in for one: a request that declared a marker signed no digest of its payload, so
/// there is nothing for the body to differ from.
fn payload_differs_from_its_digest(req: &RtRequest, signing: &Signing) -> bool {
    compared_digests(req, signing.payload_hash())
        .is_some_and(|(declared, computed)| !computed.eq_ignore_ascii_case(&declared))
}

/// The two digests a request's payload is judged between: the one it DECLARED (and signed)
/// and the one the bytes that arrived hash to — or `None` for a request whose payload this
/// comparison says nothing about.
///
/// `declared` is the payload hash the signature covered. Three requests are not judged: one
/// whose declared value is not a SHA-256 written as hex, which is a MARKER standing in for a
/// digest that no body can differ from; one that sent no `x-amz-content-sha256` header, which
/// declared nothing, the value then being this service's own hash of the body; and one whose
/// body is not in memory here, where the bytes that arrived are not available to hash and an
/// empty payload is not what arrived.
fn compared_digests(req: &RtRequest, declared: &str) -> Option<(String, String)> {
    let declared = declared.trim();
    if declared.len() != SHA256_HEX_CHARS || !declared.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    req.headers().get(X_AMZ_CONTENT_SHA256)?;
    Some((declared.to_string(), sha256_hex(req.body().bytes()?)))
}

/// The SECRET of `access_key_id`, or `None` for a key id whose secret this process cannot
/// read.
///
/// This is also the PREDICATE that keeps every judgement below from reaching a request this
/// surface cannot stand behind, and it is deliberately narrower than the rules themselves:
///
/// * a request whose secret cannot be read is one whose signature cannot be reproduced, so
///   nothing here can establish that the signature it carries is its sender's — and a
///   refusal taken on an unverified presentation would refuse the request for what some
///   OTHER caller's headers or body said;
/// * with request authentication OFF no key pair is published at all and the emulator's own
///   in-process hops sign with a placeholder pair, so the predicate is false for every
///   request — which is what keeps this one surface from demanding of a request a signature
///   the rest of the emulator does not verify.
///
/// The one credential whose secret is readable here is the key pair this process PUBLISHED
/// (`SigV4Authenticator::minted_credentials`), which is also the pair a client of this
/// emulator signs with; the secrets of the credentials an operation created live in the
/// framework's store, which hands none of them back. The same reading the other presentation
/// this service authenticates is judged by ([`super::legacy_query_credential`], whose module
/// docs state the same boundary).
fn resolvable_secret(access_key_id: &str) -> Option<String> {
    let published =
        ::emulator_server::request_authentication::SigV4Authenticator::minted_credentials()?;
    (published.access_key_id == access_key_id).then(|| published.secret_access_key.clone())
}

/// The signature `string_to_sign` has under `secret` for the credential scope `scope` at
/// `signed_at`: the SDK signer's own key schedule and signature, so what this surface
/// recomputes is what a client's signer computed rather than a second derivation of it.
fn signature_over(
    secret: &str,
    scope: &::emulator_server::SigV4Scope,
    signed_at: SystemTime,
    string_to_sign: &str,
) -> String {
    let key = ::aws_sigv4::sign::v4::generate_signing_key(
        secret,
        signed_at,
        &scope.region,
        &scope.service,
    );
    ::aws_sigv4::sign::v4::calculate_signature(key, string_to_sign.as_bytes())
}

/// The `<Message>` of the digest refusal's document, named the way every other error
/// document of this service names it.
static DIGEST_MESSAGE: Schema = Schema::new_member(
    ShapeId::from_static(
        "smithy.framework#ContentDigestMismatch$message",
        "smithy.framework",
        "message",
    ),
    ShapeType::String,
    "message",
    0,
)
.with_xml_name("Message");

/// The digest the CLIENT declared in its header and covered by its signature.
static CLIENT_COMPUTED_DIGEST: Schema = Schema::new_member(
    ShapeId::from_static(
        "smithy.framework#ContentDigestMismatch$clientComputedContentSHA256",
        "smithy.framework",
        "clientComputedContentSHA256",
    ),
    ShapeType::String,
    "clientComputedContentSHA256",
    1,
)
.with_xml_name("ClientComputedContentSHA256");

/// The digest the SERVICE computed from the bytes that arrived.
static S3_COMPUTED_DIGEST: Schema = Schema::new_member(
    ShapeId::from_static(
        "smithy.framework#ContentDigestMismatch$s3ComputedContentSHA256",
        "smithy.framework",
        "s3ComputedContentSHA256",
    ),
    ShapeType::String,
    "s3ComputedContentSHA256",
    2,
)
.with_xml_name("S3ComputedContentSHA256");

/// The shape of the digest refusal's document.
///
/// Synthetic, and deliberately in the `smithy.framework` namespace, for the reason
/// [`super::sigv4`]'s own refusal shape is: these are protocol-level S3 error elements, which
/// the model declares no shape for, so the shape must not collide with one it does declare.
/// The wire `<Code>` and the status travel on [`VerificationRefusal`] rather than here.
static CONTENT_DIGEST_SCHEMA: Schema = Schema::new_struct(
    ShapeId::from_static(
        "smithy.framework#ContentDigestMismatch",
        "smithy.framework",
        "ContentDigestMismatch",
    ),
    ShapeType::Structure,
    &[&DIGEST_MESSAGE, &CLIENT_COMPUTED_DIGEST, &S3_COMPUTED_DIGEST],
);

/// The document the digest refusal carries: the sentence, and the two digests the comparison
/// was made between. Both are derived from the request as received — the one it declared in
/// its header, and this service's own hash of the bytes that arrived.
struct ContentDigestMismatch {
    /// The `<Message>`.
    message: &'static str,
    /// `<ClientComputedContentSHA256>` — the digest the request declared.
    client_computed: String,
    /// `<S3ComputedContentSHA256>` — the digest of the payload received.
    s3_computed: String,
}

impl SerializableStruct for ContentDigestMismatch {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        s.write_string(&DIGEST_MESSAGE, self.message)?;
        s.write_string(&CLIENT_COMPUTED_DIGEST, &self.client_computed)?;
        s.write_string(&S3_COMPUTED_DIGEST, &self.s3_computed)?;
        Ok(())
    }
}

/// The operation this service answers a request this surface refused with.
///
/// It holds the refusal rather than deciding it: WHICH condition refused the request is read
/// by the routing seam, which is the seam that has the request before it is authenticated.
pub struct SigV4VerificationDenied {
    /// What that seam decided about the signature this request presented.
    refusal: VerificationRefusal,
}

impl SigV4VerificationDenied {
    /// The operation that answers `refusal`.
    #[must_use]
    pub fn new(refusal: VerificationRefusal) -> Self {
        Self { refusal }
    }

    /// The error document this refusal is answered with, rendered through the SAME protocol
    /// every other answer of this service is rendered through, so it carries this service's
    /// envelope and its correlation headers.
    ///
    /// The refusal of a SIGNATURE carries the signing diagnostics beside its code and
    /// message, derived from the request the way every other signature refusal of this
    /// service derives them ([`super::sigv4`]); the refusal of a payload carries the two
    /// digests it was compared between; and the third carries the code and the sentence
    /// alone, which is also what a document the serializer cannot render falls back to.
    fn answer(&self, svc: &dyn Service, req: &RtRequest) -> RtResponse {
        let protocol = svc
            .override_protocol()
            .unwrap_or_else(|| svc.definition().protocol());
        match self.refusal.document {
            RefusalDocument::Message => {}
            RefusalDocument::SigningDiagnostics => {
                let refusal = Presented::of(req, None).signature_mismatch();
                if let Ok(response) = protocol.serialize_error(
                    &refusal,
                    &super::sigv4::REFUSAL_SCHEMA,
                    refusal.code,
                    refusal.status,
                ) {
                    return response;
                }
            }
            RefusalDocument::ContentDigests => {
                let digests = Presented::of(req, None)
                    .signing
                    .as_ref()
                    .and_then(|signing| compared_digests(req, signing.payload_hash()));
                if let Some((declared, computed)) = digests {
                    let document = ContentDigestMismatch {
                        message: self.refusal.message,
                        client_computed: declared,
                        s3_computed: computed,
                    };
                    if let Ok(response) = protocol.serialize_error(
                        &document,
                        &CONTENT_DIGEST_SCHEMA,
                        self.refusal.code,
                        self.refusal.status,
                    ) {
                        return response;
                    }
                }
            }
        }
        let document = crate::scaffolded::UnmodeledMessage {
            message: self.refusal.message.to_string(),
        };
        protocol
            .serialize_error(
                &document,
                &crate::scaffolded::UNMODELED_SCHEMA,
                self.refusal.code,
                self.refusal.status,
            )
            .unwrap_or_else(|error| {
                ::tracing::warn!(
                    code = self.refusal.code,
                    %error,
                    "this refusal of a signed request could not be rendered in this service's \
                     envelope"
                );
                let status = StatusCode::try_from(self.refusal.status).unwrap_or_else(|_| {
                    StatusCode::try_from(crate::state::ACCESS_DENIED_STATUS)
                        .expect("the status of a refused caller is a status")
                });
                RtResponse::new(status, SdkBody::empty())
            })
    }
}

impl ErasedOperation for SigV4VerificationDenied {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        _ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move { self.answer(svc, req) })
    }

    /// Served under NO scheme the framework verifies: this operation IS the refusal of a
    /// request whose signature THIS SERVICE recomputed, so the request must reach it rather
    /// than be answered for the signature the layer underneath reads differently. Nothing is
    /// waved through — a request that reaches this operation is refused by it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        Some(&[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A request as a row states it: the method, the address, the headers and the body.
    fn request(method: &str, uri: &str, headers: &[(&str, &str)], body: &[u8]) -> RtRequest {
        let mut builder = ::http::Request::builder().method(method).uri(uri);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let request = builder
            .body(SdkBody::from(body.to_vec()))
            .expect("the row must state a request");
        RtRequest::try_from(request).expect("the row's request must convert")
    }

    /// The `Authorization` header of a request signing `signed_headers`, with `signature` as
    /// its `Signature` field.
    fn authorization(signed_headers: &str, signature: &str) -> String {
        format!(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/s3/aws4_request, \
             SignedHeaders={signed_headers}, Signature={signature}"
        )
    }

    /// The signing inputs of `request`, which every row below is read from.
    fn signing_of(request: &RtRequest) -> Signing {
        Presented::of(request, None)
            .signing
            .expect("the row must present a signature")
    }

    /// One row of the coverage table: the case, the signed-header list the request names, the
    /// headers it sends beside the ones every row sends, and whether any of them is unsigned.
    type CoverageRow<'a> = (&'a str, &'a str, Vec<(&'a str, &'a str)>, bool);

    /// RULE: an `x-amz-` header the signed-header list does not name is covered by nothing,
    /// whatever the header is and however many the request carries.
    #[test]
    fn an_amz_header_outside_the_signed_header_list_is_unsigned() {
        // The rows differ along which headers the request sends, which of them the list
        // names, and the case the list spells them in — SigV4 names a header in lower case,
        // and a header name is case-insensitive.
        let rows: [CoverageRow<'_>; 7] = [
            ("nothing but the signed host", "host", vec![], false),
            (
                "every header it sends is signed",
                "host;x-amz-content-sha256;x-amz-date",
                vec![
                    ("x-amz-content-sha256", "UNSIGNED-PAYLOAD"),
                    ("x-amz-date", "20260101T000000Z"),
                ],
                false,
            ),
            (
                "an unsigned metadata header",
                "host;x-amz-date",
                vec![("x-amz-date", "20260101T000000Z"), ("x-amz-meta-note", "added")],
                true,
            ),
            (
                "an unsigned storage class",
                "host",
                vec![("x-amz-storage-class", "STANDARD_IA")],
                true,
            ),
            (
                "an unsigned canned ACL beside a signed date",
                "host;x-amz-date",
                vec![("x-amz-date", "20260101T000000Z"), ("x-amz-acl", "public-read")],
                true,
            ),
            (
                "a header that is not an x-amz- one at all",
                "host",
                vec![("content-type", "text/plain"), ("x-amzn-trace-id", "root=1")],
                false,
            ),
            (
                "the list spelling the signed header in upper case",
                "host;X-Amz-Date",
                vec![("x-amz-date", "20260101T000000Z")],
                false,
            ),
        ];
        for (case, signed_headers, headers, expected) in rows {
            let header = authorization(signed_headers, "00");
            let mut all = vec![
                ("host", "s3.us-east-1.amazonaws.com"),
                ("authorization", header.as_str()),
            ];
            all.extend_from_slice(&headers);
            let request = request("PUT", "/bucket/key.txt", &all, b"");
            let actual = names_an_unsigned_amz_header(&request, &signing_of(&request));
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a body that does not hash to the digest the request declared differs from it;
    /// one that does, and one that declared a marker instead of a digest, does not.
    #[test]
    fn a_payload_is_judged_against_the_digest_its_signature_declared() {
        let body = b"the bytes that were signed".as_slice();
        let digest = sha256_hex(body);
        // The rows differ along what the request declared (the digest of the body, the
        // digest of other bytes, each of the two markers that stand in for a digest, and
        // nothing at all) and whether the body it carries is the one that was signed.
        let rows: [(&str, Option<String>, &[u8], bool); 6] = [
            ("the digest of the body it carries", Some(digest.clone()), body, false),
            ("the same digest in upper case", Some(digest.to_uppercase()), body, false),
            ("the digest of bytes it did not send", Some(digest.clone()), b"altered", true),
            (
                "the digest of the empty body on a body carrying bytes",
                Some(sha256_hex(b"")),
                body,
                true,
            ),
            (
                "the marker of an unsigned payload",
                Some("UNSIGNED-PAYLOAD".to_string()),
                b"altered",
                false,
            ),
            ("no digest at all", None, body, false),
        ];
        for (case, declared, sent, expected) in rows {
            let header = authorization("host;x-amz-content-sha256", "00");
            let mut all = vec![
                ("host", "s3.us-east-1.amazonaws.com"),
                ("authorization", header.as_str()),
            ];
            if let Some(declared) = declared.as_deref() {
                all.push((X_AMZ_CONTENT_SHA256, declared));
            }
            let request = request("PUT", "/bucket/key.txt", &all, sent);
            let actual = payload_differs_from_its_digest(&request, &signing_of(&request));
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a request naming a credential whose secret this process cannot read is judged
    /// by nothing here, whatever else it presents.
    #[test]
    fn a_credential_this_process_holds_no_secret_for_is_not_judged() {
        let header = authorization("host", "00");
        let request = request(
            "PUT",
            "/bucket/key.txt",
            &[
                ("host", "s3.us-east-1.amazonaws.com"),
                ("authorization", header.as_str()),
                ("x-amz-meta-note", "added"),
                ("x-amz-date", "20260101T000000Z"),
            ],
            b"",
        );
        let actual = verdict(&request, SystemTime::now());
        assert_eq!(
            actual,
            Verdict::NotThisService,
            "a key id with no readable secret must be left to the signature boundary, got \
             {actual:?}"
        );
    }
}
