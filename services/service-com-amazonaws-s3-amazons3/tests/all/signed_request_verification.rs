// SPDX-License-Identifier: CC0-1.0

//! What a SigV4-SIGNED request is verified against beyond the comparison of its signature,
//! end to end over the wire.
//!
//! Every assertion drives a real HTTP request through a router with request authentication
//! ON — as the emulator runs it by default — and every request under test carries a
//! signature computed HERE, from the published derivation, so what is pinned is the wire
//! behaviour a client sees for a request it really signed: the status, the `<Code>` and the
//! `<Message>` of S3's error document, and what the store holds afterwards.
//!
//! Four rules, each asserted over a set of inputs rather than one call:
//!
//! 1. The signature covers the headers the `SignedHeaders` element NAMES and nothing else, so
//!    an `x-amz-` header present on the wire that the list omits is refused HTTP 403
//!    `AccessDenied` "There were headers present in the request which were not signed" — and
//!    takes no effect, because nothing is stored.
//! 2. A request SIGNS the digest it declares in `x-amz-content-sha256`, so a body that does
//!    not hash to it is refused HTTP 400 `XAmzContentSHA256Mismatch`, not as a signature
//!    failure, with a document naming the digest it declared and the digest the bytes that
//!    arrived hash to, and nothing is stored.
//! 3. The canonical request a signature is taken over states each signed header's value
//!    trimmed with its sequential SPACES folded into one space and every other byte as sent
//!    (AWS General Reference, *Create a canonical request*), so a signature computed over a
//!    value whose canonical form differs from it does not verify and one computed over that
//!    canonical form does — and the value is stored as the request sent it, folding being a
//!    property of the signature and not of the value.
//! 4. An address whose relative segments climb above the root names no resource, so it is
//!    refused with a bare HTTP 400 and nothing is stored — a presigned URL included, whose
//!    signature verifies.
//! 5. The SigV2 query presentation of a credential may not reach data encrypted with AWS
//!    KMS, which requires SigV4, so such a request is refused HTTP 400 `InvalidArgument` and
//!    the data is neither served nor stored.
//!
//! Why it matters: a signature that covers less than the request says it does protects
//! nothing a man in the middle chooses to change — the metadata, the storage class, the ACL
//! and the encryption of a signed write among them — and a refusal worded as a signature
//! failure sends a client looking at its clock and its keys for a corrupted body.

use std::time::SystemTime;

use super::bucket_lifecycle::Answer;
use super::signature_refusal_wording::{
    amz_date_at, credential_scope, Emulator, REGIONAL_ENDPOINT_HOST, SIGNATURE_MISMATCH_MESSAGE,
    SIGV4_ALGORITHM,
};

/// The Region the credential scope names, and the signing name S3 verifies under.
const REGION: &str = "us-east-1";
/// See [`REGION`].
const SIGNING_NAME: &str = "s3";

/// The header a request declares the digest of its payload in.
const CONTENT_SHA256: &str = "x-amz-content-sha256";

/// The code and sentence AWS answers a request carrying an `x-amz-` header its signed-header
/// list does not name (Amazon S3 answers the unsigned-header condition at authentication).
const UNSIGNED_HEADERS_CODE: &str = "AccessDenied";
/// See [`UNSIGNED_HEADERS_CODE`].
const UNSIGNED_HEADERS_MESSAGE: &str =
    "There were headers present in the request which were not signed";

/// The code and sentence AWS answers a body that does not hash to the digest the request
/// declared in `x-amz-content-sha256`.
const DIGEST_MISMATCH_CODE: &str = "XAmzContentSHA256Mismatch";
/// See [`DIGEST_MISMATCH_CODE`].
const DIGEST_MISMATCH_MESSAGE: &str =
    "The provided 'x-amz-content-sha256' header does not match what was computed.";

/// The code and sentence AWS answers a request whose signature scheme may not reach data
/// encrypted with AWS KMS: "requests specifying Server Side Encryption with Amazon Web
/// Services KMS managed keys require AWS Signature Version 4" (Amazon S3 User Guide,
/// *Specifying server-side encryption with KMS keys*).
const SIGV2_FOR_KMS_MESSAGE: &str =
    "Requests specifying Server Side Encryption with AWS KMS managed keys require AWS \
     Signature Version 4.";

/// The `<ArgumentName>` that refusal names: the request field at fault is the AUTHORIZATION
/// the request is presented under, which is what the caller has to change (S3's
/// `InvalidArgument` document names the field it rejected a value in, and for this condition
/// the field is the signature the request carries rather than anything about the object).
const SIGV2_FOR_KMS_ARGUMENT: &str = "Authorization";

/// The characters a query parameter's VALUE keeps: the unreserved set alone, so the `+`, `/`
/// and `=` of a base64 signature all travel percent-encoded.
const QUERY_VALUE_ENCODE_SET: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// The hex SHA-256 of `bytes`, which is how SigV4 writes every digest it carries.
fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(bytes))
}

/// `value` with its leading and trailing whitespace removed and every inner run of SPACE
/// reduced to a single space — the canonical form of a signed header's value. Every other byte
/// stands as sent: a tab inside a value is signed where it is.
fn folded(value: &str) -> String {
    let trimmed = value.trim();
    let mut canonical = String::with_capacity(trimmed.len());
    for character in trimmed.chars() {
        if character == ' ' && canonical.ends_with(' ') {
            continue;
        }
        canonical.push(character);
    }
    canonical
}

/// One row of a table whose case names an address and the headers the request carries at it.
type AddressedHeaderRow<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str)]);

/// One request this suite signs and sends.
struct Signed<'a> {
    method: &'a str,
    /// The path as sent, which for every key here is also its canonical form.
    path: &'a str,
    /// The query as sent, which for every address here is also its canonical form.
    query: &'a str,
    /// The headers the request SIGNS beside `host`, `x-amz-date` and the payload digest.
    signs: &'a [(&'a str, &'a str)],
    /// The headers it carries but leaves OUT of its signed-header list.
    omits: &'a [(&'a str, &'a str)],
    /// The bytes it sends.
    body: &'a [u8],
    /// The digest it declares — the digest of the body unless a row states otherwise.
    declares: Option<&'a str>,
    /// Whether the signature is taken over each signed value's canonical form (as SigV4
    /// states it) or over the value exactly as sent.
    folds_values: bool,
}

/// Send `signed` to `emulator`, signed with the key pair the emulator published.
async fn send(emulator: &Emulator, signed: &Signed<'_>) -> Answer {
    let now = SystemTime::now();
    let amz_date = amz_date_at(now);
    let scope = credential_scope(&emulator.access_key_id, &amz_date);
    let digest = signed
        .declares
        .map_or_else(|| sha256_hex(signed.body), str::to_string);

    // The headers the signature covers: the host the request is addressed to, the instant it
    // signs, the digest it declares, and whatever else the row signs.
    let mut covered: Vec<(String, String)> = vec![
        ("host".to_string(), REGIONAL_ENDPOINT_HOST.to_string()),
        ("x-amz-date".to_string(), amz_date.clone()),
        (CONTENT_SHA256.to_string(), digest.clone()),
    ];
    covered.extend(
        signed
            .signs
            .iter()
            .map(|(name, value)| (name.to_ascii_lowercase(), (*value).to_string())),
    );
    let mut names: Vec<String> = covered.iter().map(|(name, _)| name.clone()).collect();
    names.sort();
    let signed_headers = names.join(";");

    // The canonical request, with each covered value written in the form this row signs.
    let mut lines: Vec<String> = covered
        .iter()
        .map(|(name, value)| match signed.folds_values {
            true => format!("{name}:{}\n", folded(value)),
            false => format!("{name}:{value}\n"),
        })
        .collect();
    lines.sort();
    let canonical_request = format!(
        "{}\n{}\n{}\n{}\n{signed_headers}\n{digest}",
        signed.method,
        signed.path,
        signed.query,
        lines.concat()
    );
    // The string to sign: the algorithm, the signing instant, the credential scope with its
    // key id dropped, and the hash of the canonical request.
    let scoped: Vec<&str> = scope.split('/').skip(1).collect();
    let string_to_sign = format!(
        "{SIGV4_ALGORITHM}\n{amz_date}\n{}\n{}",
        scoped.join("/"),
        sha256_hex(canonical_request.as_bytes())
    );
    // And the signature itself, under the SDK signer's own key schedule.
    let key = aws_sigv4::sign::v4::generate_signing_key(
        &emulator.secret_access_key,
        now,
        REGION,
        SIGNING_NAME,
    );
    let signature = aws_sigv4::sign::v4::calculate_signature(key, string_to_sign.as_bytes());

    let mut headers: Vec<(String, String)> = vec![(
        "authorization".to_string(),
        format!(
            "{SIGV4_ALGORITHM} Credential={scope}, SignedHeaders={signed_headers}, \
             Signature={signature}"
        ),
    )];
    // Every covered header travels but `host`, which the dispatch carries itself.
    headers.extend(
        covered
            .into_iter()
            .filter(|(name, _)| name != "host")
            .collect::<Vec<(String, String)>>(),
    );
    headers.extend(
        signed
            .omits
            .iter()
            .map(|(name, value)| ((*name).to_string(), (*value).to_string())),
    );
    let url = match signed.query.is_empty() {
        true => format!("https://{REGIONAL_ENDPOINT_HOST}{}", signed.path),
        false => format!(
            "https://{REGIONAL_ENDPOINT_HOST}{}?{}",
            signed.path, signed.query
        ),
    };
    emulator
        .fetch(
            REGIONAL_ENDPOINT_HOST,
            signed.method,
            &url,
            &headers,
            signed.body,
        )
        .await
}

/// One fixture call, with signatures off: the bucket and the uploads a row acts on.
async fn staged(emulator: &Emulator, method: &str, uri: &str, body: &[u8]) -> Answer {
    staged_with(emulator, method, uri, &[], body).await
}

/// [`staged`] carrying `headers` beside the credential scope, for a fixture that asks for
/// something a header states.
async fn staged_with(
    emulator: &Emulator,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Answer {
    let authorization = format!(
        "{SIGV4_ALGORITHM} Credential={}/20260101/{REGION}/{SIGNING_NAME}/aws4_request, \
         SignedHeaders=host, Signature=not-verified",
        emulator.access_key_id
    );
    let mut all: Vec<(String, String)> = vec![("authorization".to_string(), authorization)];
    all.extend(
        headers
            .iter()
            .map(|(name, value)| ((*name).to_string(), (*value).to_string())),
    );
    emulator.send_body(method, uri, &all, body).await
}

/// The keys the bucket `bucket` holds, read with signatures off so the listing itself is not
/// what a row is asserting about.
async fn keys_in(emulator: &mut Emulator, bucket: &str) -> Vec<String> {
    emulator.enforce_signatures(false);
    let listed = staged(emulator, "GET", &format!("/{bucket}?list-type=2"), b"").await;
    emulator.enforce_signatures(true);
    assert_eq!(
        listed.status,
        200,
        "a listing must answer HTTP 200, got {} with body {:?}",
        listed.status,
        String::from_utf8_lossy(&listed.body)
    );
    listed.elements("Key")
}

/// An emulator holding the bucket `bucket`, with signatures enforced for the request under
/// test.
async fn emulator_holding(bucket: &str) -> Emulator {
    let mut emulator = Emulator::new();
    emulator.enforce_signatures(false);
    let created = staged(&emulator, "PUT", &format!("/{bucket}"), b"").await;
    assert_eq!(
        created.status, 200,
        "the bucket must be created first, got {} with body {:?}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    emulator.enforce_signatures(true);
    emulator
}

/// RULE 1: an `x-amz-` header the signed-header list does not name is refused, and the
/// header takes no effect.
///
/// The rows differ along WHICH header is left unsigned — the three kinds of thing an
/// `x-amz-` header asks a write for (metadata, a storage class, a canned ACL) and the digest
/// header itself — and the boundary row signs every header it sends.
#[tokio::test]
async fn an_unsigned_amz_header_is_refused_and_takes_no_effect() {
    let bucket = "unsigned-amz-headers";
    let mut emulator = emulator_holding(bucket).await;

    let rows: [AddressedHeaderRow<'_>; 4] = [
        (
            "unsigned user metadata",
            "/unsigned-amz-headers/metadata.txt",
            &[("x-amz-meta-note", "added-in-flight")],
        ),
        (
            "an unsigned storage class",
            "/unsigned-amz-headers/class.txt",
            &[("x-amz-storage-class", "STANDARD_IA")],
        ),
        (
            "an unsigned canned ACL",
            "/unsigned-amz-headers/acl.txt",
            &[("x-amz-acl", "public-read")],
        ),
        (
            "two unsigned headers at once",
            "/unsigned-amz-headers/both.txt",
            &[
                ("x-amz-meta-note", "added-in-flight"),
                ("x-amz-tagging", "added=in-flight"),
            ],
        ),
    ];

    for (case, path, omits) in rows {
        let refused = send(
            &emulator,
            &Signed {
                method: "PUT",
                path,
                query: "",
                signs: &[],
                omits,
                body: b"the signed bytes",
                declares: None,
                folds_values: true,
            },
        )
        .await;
        assert_eq!(
            refused.status, 403,
            "case {case:?}: expected HTTP 403, got {} with body {:?}",
            refused.status,
            String::from_utf8_lossy(&refused.body)
        );
        assert_eq!(
            refused.error_code(),
            UNSIGNED_HEADERS_CODE,
            "case {case:?}: expected the code {UNSIGNED_HEADERS_CODE:?}, got {:?} in {:?}",
            refused.error_code(),
            String::from_utf8_lossy(&refused.body)
        );
        assert_eq!(
            refused.error_message(),
            UNSIGNED_HEADERS_MESSAGE,
            "case {case:?}: expected AWS's unsigned-header sentence, got {:?}",
            refused.error_message()
        );
    }

    // And nothing any of those writes asked for took effect: the bucket holds no object.
    let held = keys_in(&mut emulator, bucket).await;
    assert!(
        held.is_empty(),
        "a refused write must store nothing, got {held:?}"
    );

    // The boundary of the rule: the same write with every header it sends SIGNED is served,
    // and the metadata it asked for is stored.
    let served = send(
        &emulator,
        &Signed {
            method: "PUT",
            path: "/unsigned-amz-headers/signed.txt",
            query: "",
            signs: &[("x-amz-meta-note", "signed-by-its-sender")],
            omits: &[],
            body: b"the signed bytes",
            declares: None,
            folds_values: true,
        },
    )
    .await;
    assert_eq!(
        served.status, 200,
        "case \"every header signed\": expected HTTP 200, got {} with body {:?}",
        served.status,
        String::from_utf8_lossy(&served.body)
    );
    let read_back = send(
        &emulator,
        &Signed {
            method: "GET",
            path: "/unsigned-amz-headers/signed.txt",
            query: "",
            signs: &[],
            omits: &[],
            body: b"",
            declares: None,
            folds_values: true,
        },
    )
    .await;
    assert_eq!(
        read_back.header("x-amz-meta-note").as_deref(),
        Some("signed-by-its-sender"),
        "case \"every header signed\": the signed metadata must be stored, got {:?}",
        read_back.header("x-amz-meta-note")
    );
}

/// RULE 2: a body that does not hash to the digest the request declared is refused for the
/// DIGEST, and nothing is stored.
///
/// The rows differ along the operation the body was sent to (a one-shot write and a part of
/// a multipart upload) and how the bytes differ from the ones that were signed (a changed
/// byte, bytes appended, bytes removed, and a body where none was signed).
#[tokio::test]
async fn a_body_that_differs_from_its_signed_digest_is_refused_for_the_digest() {
    let bucket = "altered-body-digest";
    let mut emulator = emulator_holding(bucket).await;
    let signed_bytes = b"the bytes whose digest was signed".as_slice();
    let digest = sha256_hex(signed_bytes);

    let rows: [(&str, &[u8]); 4] = [
        ("one byte changed", b"the bytes whose digest was signeD"),
        ("bytes appended", b"the bytes whose digest was signed and more"),
        ("bytes removed", b"the bytes whose digest was sign"),
        ("a body where none was signed", b""),
    ];

    for (case, sent) in rows {
        let refused = send(
            &emulator,
            &Signed {
                method: "PUT",
                path: "/altered-body-digest/written.txt",
                query: "",
                signs: &[],
                omits: &[],
                body: sent,
                declares: Some(&digest),
                folds_values: true,
            },
        )
        .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400, got {} with body {:?}",
            refused.status,
            String::from_utf8_lossy(&refused.body)
        );
        assert_eq!(
            refused.error_code(),
            DIGEST_MISMATCH_CODE,
            "case {case:?}: expected the code {DIGEST_MISMATCH_CODE:?}, got {:?} in {:?}",
            refused.error_code(),
            String::from_utf8_lossy(&refused.body)
        );
        assert_eq!(
            refused.error_message(),
            DIGEST_MISMATCH_MESSAGE,
            "case {case:?}: expected AWS's digest-mismatch sentence, got {:?}",
            refused.error_message()
        );
        // And the document names the two digests the comparison was made between: the one
        // the request declared and signed, and the one the bytes that arrived hash to.
        assert_eq!(
            (
                refused.element("ClientComputedContentSHA256"),
                refused.element("S3ComputedContentSHA256")
            ),
            (Some(digest.clone()), Some(sha256_hex(sent))),
            "case {case:?}: expected the signed digest and the digest of the bytes received, \
             got {:?}",
            String::from_utf8_lossy(&refused.body)
        );
    }

    // Nothing was stored by any of them.
    let held = keys_in(&mut emulator, bucket).await;
    assert!(
        held.is_empty(),
        "a refused write must store nothing, got {held:?}"
    );

    // The same rule on a PART of a multipart upload, whose refusal leaves the upload without
    // that part.
    emulator.enforce_signatures(false);
    let initiated = staged(
        &emulator,
        "POST",
        "/altered-body-digest/assembled.bin?uploads",
        b"",
    )
    .await;
    assert_eq!(
        initiated.status, 200,
        "the upload must be initiated first, got {} with body {:?}",
        initiated.status,
        String::from_utf8_lossy(&initiated.body)
    );
    let upload_id = initiated
        .element("UploadId")
        .expect("the initiation must report an upload id");
    emulator.enforce_signatures(true);

    let part = format!("/altered-body-digest/assembled.bin?partNumber=1&uploadId={upload_id}");
    let (path, query) = part
        .split_once('?')
        .expect("the part address carries a query");
    let refused = send(
        &emulator,
        &Signed {
            method: "PUT",
            path,
            query,
            signs: &[],
            omits: &[],
            body: b"the part bytes, altered",
            declares: Some(&sha256_hex(b"the part bytes")),
            folds_values: true,
        },
    )
    .await;
    assert_eq!(
        (refused.status, refused.error_code(), refused.error_message()),
        (
            400,
            DIGEST_MISMATCH_CODE.to_string(),
            DIGEST_MISMATCH_MESSAGE.to_string()
        ),
        "case \"a part whose bytes changed after signing\": expected the digest-mismatch \
         refusal, got {} with body {:?}",
        refused.status,
        String::from_utf8_lossy(&refused.body)
    );
    assert_eq!(
        (
            refused.element("ClientComputedContentSHA256"),
            refused.element("S3ComputedContentSHA256")
        ),
        (
            Some(sha256_hex(b"the part bytes")),
            Some(sha256_hex(b"the part bytes, altered"))
        ),
        "case \"a part whose bytes changed after signing\": expected the signed digest and the \
         digest of the bytes received, got {:?}",
        String::from_utf8_lossy(&refused.body)
    );

    emulator.enforce_signatures(false);
    let parts = staged(
        &emulator,
        "GET",
        &format!("/altered-body-digest/assembled.bin?uploadId={upload_id}"),
        b"",
    )
    .await;
    emulator.enforce_signatures(true);
    assert_eq!(
        parts.elements("PartNumber"),
        Vec::<String>::new(),
        "a refused part must not be listed, got {:?} in {:?}",
        parts.elements("PartNumber"),
        String::from_utf8_lossy(&parts.body)
    );
}

/// RULE 3: a signed header's value is signed in its canonical form — trimmed, with its
/// interior runs of SPACE folded into one space and every OTHER byte as sent — so a signature
/// over a value whose canonical form differs from it does not verify, one over that canonical
/// form does, and a value whose canonical form IS the value as sent verifies either way. The
/// value is stored as the request sent it.
///
/// The rows differ along the whitespace the value carries: a run of spaces (the one kind the
/// fold changes), an interior tab, a tab among single spaces, and a value with no whitespace
/// run at all — the last three all being their own canonical form, since the fold is of
/// SPACE and not of whitespace at large.
#[tokio::test]
async fn a_signed_header_value_is_signed_in_its_canonical_form() {
    let bucket = "canonical-header-values";
    let emulator = emulator_holding(bucket).await;

    // (case, the value as sent, whether its canonical form differs from it)
    let rows: [(&str, &str, bool); 4] = [
        ("a run of spaces", "left   right", true),
        ("an interior tab", "left\tright", false),
        ("a tab among spaces", "left \t right", false),
        ("a value with no whitespace run", "left right", false),
    ];

    for (index, (case, value, folds)) in rows.into_iter().enumerate() {
        let path = format!("/canonical-header-values/value-{index}.txt");
        let as_sent = send(
            &emulator,
            &Signed {
                method: "PUT",
                path: &path,
                query: "",
                signs: &[("x-amz-meta-note", value)],
                omits: &[],
                body: b"the signed bytes",
                declares: None,
                folds_values: false,
            },
        )
        .await;
        match folds {
            true => {
                assert_eq!(
                    as_sent.status, 403,
                    "case {case:?}: a signature over the value as sent must not verify, got {} \
                     with body {:?}",
                    as_sent.status,
                    String::from_utf8_lossy(&as_sent.body)
                );
                assert_eq!(
                    (as_sent.error_code(), as_sent.error_message()),
                    (
                        "SignatureDoesNotMatch".to_string(),
                        SIGNATURE_MISMATCH_MESSAGE.to_string()
                    ),
                    "case {case:?}: expected AWS's signature-mismatch refusal, got {:?} in {:?}",
                    as_sent.error_code(),
                    String::from_utf8_lossy(&as_sent.body)
                );
            }
            false => assert_eq!(
                as_sent.status, 200,
                "case {case:?}: a value that IS its own canonical form is signed the same \
                 either way, got {} with body {:?}",
                as_sent.status,
                String::from_utf8_lossy(&as_sent.body)
            ),
        }

        // The same write signed over the CANONICAL form of that value is served, and the
        // value is stored exactly as the request sent it.
        let canonical = send(
            &emulator,
            &Signed {
                method: "PUT",
                path: &path,
                query: "",
                signs: &[("x-amz-meta-note", value)],
                omits: &[],
                body: b"the signed bytes",
                declares: None,
                folds_values: true,
            },
        )
        .await;
        assert_eq!(
            canonical.status, 200,
            "case {case:?}: a signature over the canonical value must verify, got {} with body \
             {:?}",
            canonical.status,
            String::from_utf8_lossy(&canonical.body)
        );
        let read_back = send(
            &emulator,
            &Signed {
                method: "GET",
                path: &path,
                query: "",
                signs: &[],
                omits: &[],
                body: b"",
                declares: None,
                folds_values: true,
            },
        )
        .await;
        assert_eq!(
            read_back.status, 200,
            "case {case:?}: the object must read back, got {} with body {:?}",
            read_back.status,
            String::from_utf8_lossy(&read_back.body)
        );
        assert_eq!(
            read_back.header("x-amz-meta-note").as_deref(),
            Some(value),
            "case {case:?}: the value must be stored as sent, got {:?}",
            read_back.header("x-amz-meta-note")
        );
    }
}

/// RULE 4: an address whose relative segments climb above the root is refused with a bare
/// HTTP 400, and nothing is stored — the signature it carries verifies.
///
/// The rows differ along how far above the root the key climbs and where its parent segments
/// sit; the boundary rows are the keys whose segments resolve to a resource still under the
/// root, which are stored and read as written.
#[tokio::test]
async fn a_presigned_key_climbing_above_the_url_root_is_refused() {
    let bucket = "keys-above-the-root";
    let mut emulator = emulator_holding(bucket).await;

    let above: [(&str, &str); 3] = [
        ("two segments above the root", "../../clip.txt"),
        ("three segments above the root", "media/../../../clip.txt"),
        ("above the root and back down", "media/../../other/../../clip.txt"),
    ];
    for (case, key) in above {
        let url = presigned(&emulator, "PUT", &format!("/{bucket}/{key}"));
        let refused = emulator
            .fetch(REGIONAL_ENDPOINT_HOST, "PUT", &url, &[], b"written")
            .await;
        assert_eq!(
            (refused.status, refused.body.as_ref()),
            (400, b"".as_slice()),
            "case {case:?}: expected a bare HTTP 400, got {} with body {:?}",
            refused.status,
            String::from_utf8_lossy(&refused.body)
        );
    }

    // Nothing any of them asked to write exists, under the key they named or the one their
    // segments would collapse to.
    let held = keys_in(&mut emulator, bucket).await;
    assert!(
        held.is_empty(),
        "a refused write must store nothing, got {held:?}"
    );

    // The boundary of the rule: a key whose segments stay under the root is an ordinary key,
    // stored and read back through the same presigned addresses — one parent segment past the
    // bucket's own segment still names a resource under the root, so it is one of them.
    let under: [(&str, &str); 4] = [
        ("a parent segment in the middle", "media/../clip.txt"),
        ("two parent segments that do not escape", "a/b/../../clip.txt"),
        ("a parent segment as the last one", "media/.."),
        ("a parent segment in front of the key", "../clip.txt"),
    ];
    for (case, key) in under {
        let written = emulator
            .fetch(
                REGIONAL_ENDPOINT_HOST,
                "PUT",
                &presigned(&emulator, "PUT", &format!("/{bucket}/{key}")),
                &[],
                b"written",
            )
            .await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: a key under the root must be written, got {} with body {:?}",
            written.status,
            String::from_utf8_lossy(&written.body)
        );
        let read_back = emulator
            .fetch(
                REGIONAL_ENDPOINT_HOST,
                "GET",
                &presigned(&emulator, "GET", &format!("/{bucket}/{key}")),
                &[],
                b"",
            )
            .await;
        assert_eq!(
            (read_back.status, read_back.body.as_ref()),
            (200, b"written".as_slice()),
            "case {case:?}: that key must read back, got {} with body {:?}",
            read_back.status,
            String::from_utf8_lossy(&read_back.body)
        );
    }
}

/// The presigned URL for `method` on `path` (decoded, as the model lays it out), signed with
/// the key pair the emulator published through the emulator's OWN presigner — so the
/// signature is one a client's signer and this emulator both compute.
fn presigned(emulator: &Emulator, method: &str, path: &str) -> String {
    let endpoint = format!("https://{REGIONAL_ENDPOINT_HOST}");
    let target = emulator_server::request_authentication::PresignTarget {
        endpoint: &endpoint,
        method,
        signing_name: SIGNING_NAME,
        region: REGION,
        path,
        query: &[],
        headers: &[],
    };
    emulator_server::request_authentication::presign_url(
        &target,
        &emulator.access_key_id,
        &emulator.secret_access_key,
        SystemTime::now(),
        300,
    )
    .expect("the target must be signable")
}

/// The SigV2 presigned URL for `method` on the path-style `resource`: the credential trio
/// `AWSAccessKeyId` / `Signature` / `Expires`, the other presentation AWS accepts a query
/// credential in, whose signature is "the HMAC-SHA1 of the UTF-8 encoding of the
/// StringToSign, base64-encoded" over "HTTP-VERB + "\n" + Content-MD5 + "\n" + Content-Type +
/// "\n" + Expires + "\n" + CanonicalizedAmzHeaders + CanonicalizedResource" (Amazon S3 API
/// Reference, *REST Authentication*) — the three empty lines being the headers these requests
/// do not send.
///
/// Signed with the published pair, so the signature is one this emulator verifies; the suite
/// that spans this presentation's own rules is [`super::query_credential_presigned_reads`].
fn sigv2_url(emulator: &Emulator, method: &str, resource: &str) -> String {
    use base64::Engine as _;
    use hmac::Mac as _;

    let expires = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock must be after the epoch")
        .as_secs()
        + 300;
    let string_to_sign = format!("{method}\n\n\n{expires}\n{resource}");
    let mut mac = <hmac::Hmac<sha1::Sha1> as hmac::Mac>::new_from_slice(
        emulator.secret_access_key.as_bytes(),
    )
    .expect("HMAC takes a key of any length");
    mac.update(string_to_sign.as_bytes());
    let signature = base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());
    // The unreserved set alone, so the `+`, `/` and `=` of a base64 signature all travel
    // percent-encoded.
    let encoded = |text: &str| {
        percent_encoding::utf8_percent_encode(text, QUERY_VALUE_ENCODE_SET).to_string()
    };
    format!(
        "https://{REGIONAL_ENDPOINT_HOST}{resource}?AWSAccessKeyId={}&Signature={}\
         &Expires={expires}",
        encoded(&emulator.access_key_id),
        encoded(&signature)
    )
}

/// RULE 5: the SigV2 query presentation may not reach data encrypted with AWS KMS — "requests
/// specifying Server Side Encryption with Amazon Web Services KMS managed keys require AWS
/// Signature Version 4" — so such a request is refused HTTP 400 `InvalidArgument`, with the
/// `<ArgumentName>` naming the authorization it was presented under, and the data is not
/// served.
///
/// The rows differ along which side of the rule the KMS encryption is on: an object already
/// stored under each of the two KMS algorithms, and a write that asks for one itself. The
/// boundary rows are the same URL against data KMS does not encrypt, which is served.
#[tokio::test]
async fn a_sigv2_url_may_not_reach_kms_encrypted_data() {
    let bucket = "sigv2-and-kms";
    let mut emulator = emulator_holding(bucket).await;
    emulator.enforce_signatures(false);

    // The two KMS algorithms `ServerSideEncryption` names, and the one that is not KMS at
    // all; the KMS rows name the predefined Amazon Web Services alias for Amazon S3, which
    // KMS associates with its managed key the first time something asks for it, so the
    // fixture needs no key of its own.
    let stored: [AddressedHeaderRow<'_>; 3] = [
        (
            "an object stored under SSE-KMS",
            "kms.txt",
            &[
                ("x-amz-server-side-encryption", "aws:kms"),
                ("x-amz-server-side-encryption-aws-kms-key-id", "alias/aws/s3"),
            ],
        ),
        (
            "an object stored under dual-layer SSE-KMS",
            "dsse.txt",
            &[
                ("x-amz-server-side-encryption", "aws:kms:dsse"),
                ("x-amz-server-side-encryption-aws-kms-key-id", "alias/aws/s3"),
            ],
        ),
        (
            "an object stored under SSE-S3",
            "s3.txt",
            &[("x-amz-server-side-encryption", "AES256")],
        ),
    ];
    for (case, key, headers) in stored {
        let written = staged_with(
            &emulator,
            "PUT",
            &format!("/{bucket}/{key}"),
            headers,
            b"the stored bytes",
        )
        .await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: the fixture must be stored, got {} with body {:?}",
            written.status,
            String::from_utf8_lossy(&written.body)
        );
    }
    emulator.enforce_signatures(true);

    for (case, key) in [
        ("an object stored under SSE-KMS", "kms.txt"),
        ("an object stored under dual-layer SSE-KMS", "dsse.txt"),
    ] {
        let resource = format!("/{bucket}/{key}");
        let refused = emulator
            .fetch(
                REGIONAL_ENDPOINT_HOST,
                "GET",
                &sigv2_url(&emulator, "GET", &resource),
                &[],
                b"",
            )
            .await;
        assert_eq!(
            (
                refused.status,
                refused.error_code(),
                refused.error_message()
            ),
            (
                400,
                "InvalidArgument".to_string(),
                SIGV2_FOR_KMS_MESSAGE.to_string()
            ),
            "case {case:?}: expected AWS's refusal of SigV4-only data, got {} with body {:?}",
            refused.status,
            String::from_utf8_lossy(&refused.body)
        );
        assert!(
            !refused.body.as_ref().windows(4).any(|window| window == b"byte"),
            "case {case:?}: the refused read must serve none of the object's bytes, got {:?}",
            String::from_utf8_lossy(&refused.body)
        );
        // And the document names the field at fault, which is what tells the caller to
        // present the request under SigV4 rather than to change anything about the object.
        assert_eq!(
            refused.element("ArgumentName").as_deref(),
            Some(SIGV2_FOR_KMS_ARGUMENT),
            "case {case:?}: the refusal must name {SIGV2_FOR_KMS_ARGUMENT:?} as the argument at \
             fault, got {:?}",
            String::from_utf8_lossy(&refused.body)
        );
    }

    // The write half of the same rule: a request in this presentation that itself asks for
    // SSE-KMS is refused the same way, so nothing is stored under a scheme that may not read
    // it back.
    let resource = format!("/{bucket}/written-under-kms.txt");
    let refused = emulator
        .fetch(
            REGIONAL_ENDPOINT_HOST,
            "PUT",
            &sigv2_url(&emulator, "PUT", &resource),
            &[(
                "x-amz-server-side-encryption".to_string(),
                "aws:kms".to_string(),
            )],
            b"written",
        )
        .await;
    assert_eq!(
        (refused.status, refused.error_code()),
        (400, "InvalidArgument".to_string()),
        "case \"a write asking for SSE-KMS\": expected the same refusal, got {} with body {:?}",
        refused.status,
        String::from_utf8_lossy(&refused.body)
    );
    assert_eq!(
        refused.element("ArgumentName").as_deref(),
        Some(SIGV2_FOR_KMS_ARGUMENT),
        "case \"a write asking for SSE-KMS\": the refusal must name \
         {SIGV2_FOR_KMS_ARGUMENT:?} as the argument at fault, got {:?}",
        String::from_utf8_lossy(&refused.body)
    );

    // The boundary of the rule: the same URL against data KMS does not encrypt is served.
    let served = emulator
        .fetch(
            REGIONAL_ENDPOINT_HOST,
            "GET",
            &sigv2_url(&emulator, "GET", &format!("/{bucket}/s3.txt")),
            &[],
            b"",
        )
        .await;
    assert_eq!(
        (served.status, served.body.as_ref()),
        (200, b"the stored bytes".as_slice()),
        "case \"an object stored under SSE-S3\": a SigV2 URL must serve it, got {} with body \
         {:?}",
        served.status,
        String::from_utf8_lossy(&served.body)
    );
}
