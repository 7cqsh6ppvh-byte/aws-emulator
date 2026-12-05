// SPDX-License-Identifier: CC0-1.0

//! What a SigV4 signature covers: the request AS IT ARRIVED, byte for byte.
//!
//! The canonical request a signature is taken over names each header the request's
//! `SignedHeaders` element lists and states the value that header carried, "trimmed of excess
//! white space before and after, with sequential spaces converted into a single space" (AWS
//! General Reference, *Create a canonical request*). The rule under test follows from that
//! sentence and from what a header field value IS — a byte string whose characters are
//! ISO-8859-1 ("words of \*TEXT MAY contain characters from character sets other than
//! ISO-8859-1 only when encoded", RFC 2616, *Message Headers*):
//!
//! > A correctly signed request is served whatever its signed header values carry and however
//! > its body was framed. Only the SPACES around and inside a value are folded; every other
//! > byte of it — a horizontal tab, a byte outside ASCII — is signed exactly where the request
//! > put it, under either reading of such a byte (the byte itself, or the character it spells);
//! > and the values the signature is compared against are the ones the request SENT, not the
//! > ones a rewritten copy of it carries.
//!
//! Every assertion drives a real HTTP request through a router with request authentication ON
//! — as the emulator runs it by default — and every request under test carries a signature
//! computed HERE from the published derivation, so what is pinned is the wire behaviour a
//! client sees for a request it really signed: the status, the error document when it is
//! refused, and what the store holds afterwards.
//!
//! Why it matters: every client whose metadata is not plain ASCII (an accented filename in a
//! `Content-Disposition`, a tab-separated note in an `x-amz-meta-*`) and every client that
//! streams a write in the `aws-chunked` framing signs exactly such a request, so a service
//! that recomputes the signature over anything but the bytes that arrived refuses correct
//! callers — and the read that follows a refused write finds no object, which is the symptom
//! a caller actually sees.

use std::time::SystemTime;

use super::bucket_lifecycle::Answer;
use super::signature_refusal_wording::{
    amz_date_at, credential_scope, Emulator, REGIONAL_ENDPOINT_HOST, SIGV4_ALGORITHM,
};

/// The hex SHA-256 of `bytes`, which is how SigV4 writes every digest it carries.
fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(bytes))
}

/// `payload` in the `aws-chunked` transfer framing an SDK streams a write in: one chunk
/// carrying its bytes, then the zero-length chunk that ends the stream.
fn chunk_framed(payload: &[u8]) -> Vec<u8> {
    let mut framed = format!("{:x}\r\n", payload.len()).into_bytes();
    framed.extend_from_slice(payload);
    framed.extend_from_slice(b"\r\n0\r\n\r\n");
    framed
}

/// The Region the credential scope names, and the signing name S3 verifies under.
pub(crate) const REGION: &str = "us-east-1";
/// See [`REGION`].
pub(crate) const SIGNING_NAME: &str = "s3";

/// The header a request declares the digest of its payload — or the marker standing in for one
/// — in.
const CONTENT_SHA256: &str = "x-amz-content-sha256";

/// The marker an SDK declares instead of a digest when it streams a write in the `aws-chunked`
/// framing and leaves the payload outside the signature.
const STREAMING_UNSIGNED_PAYLOAD: &str = "STREAMING-UNSIGNED-PAYLOAD-TRAILER";

/// How the signer under test reads a signed header's value into the canonical request.
///
/// `pub(crate)`, like the signer below it: the boundary of the same rule — a signature taken
/// over a reading SigV4 does not state — is pinned by
/// [`super::tolerated_signed_header_values`], which drives its requests through this one
/// signer rather than a second copy of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reading {
    /// SigV4's own: trimmed, with interior runs of SPACE folded into one space, every other
    /// byte as sent.
    Canonical,
    /// The same, with the value's bytes read as the ISO-8859-1 characters they are and written
    /// back as UTF-8 — what a sender holding its header values as text signs, since a
    /// canonical request is hashed as UTF-8.
    CanonicalText,
    /// Every run of WHITESPACE folded, tabs included: a fold SigV4 does not state, so a
    /// signature taken this way is not this request's.
    EveryWhitespace,
}

/// `value` as `reading` states it.
fn read(value: &[u8], reading: Reading) -> Vec<u8> {
    match reading {
        Reading::Canonical => canonical(value),
        Reading::CanonicalText => as_text(&canonical(value)),
        Reading::EveryWhitespace => String::from_utf8_lossy(value)
            .split_whitespace()
            .collect::<Vec<&str>>()
            .join(" ")
            .into_bytes(),
    }
}

/// `value` trimmed, with its interior runs of SPACE folded into one space.
fn canonical(value: &[u8]) -> Vec<u8> {
    let start = value
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .unwrap_or(value.len());
    let end = value
        .iter()
        .rposition(|byte| !byte.is_ascii_whitespace())
        .map_or(start, |last| last + 1);
    let mut folded: Vec<u8> = Vec::with_capacity(end - start);
    for byte in value[start..end].iter().copied() {
        if byte == b' ' && folded.last() == Some(&b' ') {
            continue;
        }
        folded.push(byte);
    }
    folded
}

/// `value`'s bytes as the UTF-8 spelling of the ISO-8859-1 characters they are.
fn as_text(value: &[u8]) -> Vec<u8> {
    let mut text = Vec::with_capacity(value.len());
    for byte in value.iter().copied() {
        match byte.is_ascii() {
            true => text.push(byte),
            false => {
                let mut encoded = [0u8; 4];
                text.extend_from_slice(char::from(byte).encode_utf8(&mut encoded).as_bytes());
            }
        }
    }
    text
}

/// One request this suite signs and sends.
pub(crate) struct Signed<'a> {
    pub(crate) method: &'a str,
    /// The path as sent, which for every key here is also its canonical form.
    pub(crate) path: &'a str,
    /// The headers the signature covers beside `host`, `x-amz-date` and the payload digest,
    /// each with the bytes the request puts on the wire.
    pub(crate) signs: &'a [(&'a str, Vec<u8>)],
    /// The bytes the request sends as its body.
    pub(crate) body: &'a [u8],
    /// What it declares in `x-amz-content-sha256` — the digest of the body unless a row says
    /// otherwise.
    pub(crate) declares: Option<&'a str>,
    /// How its signer read each signed value.
    pub(crate) reading: Reading,
}

/// Send `signed` to `emulator`, signed with the key pair the emulator published.
pub(crate) async fn send(emulator: &Emulator, signed: &Signed<'_>) -> Answer {
    let now = SystemTime::now();
    let amz_date = amz_date_at(now);
    let scope = credential_scope(&emulator.access_key_id, &amz_date);
    let digest = signed
        .declares
        .map_or_else(|| sha256_hex(signed.body), str::to_string);

    // The headers the signature covers: the host the request is addressed to, the instant it
    // signs, the digest it declares, and whatever else the row signs.
    let mut covered: Vec<(String, Vec<u8>)> = vec![
        ("host".to_string(), REGIONAL_ENDPOINT_HOST.as_bytes().to_vec()),
        ("x-amz-date".to_string(), amz_date.clone().into_bytes()),
        (CONTENT_SHA256.to_string(), digest.clone().into_bytes()),
    ];
    covered.extend(
        signed
            .signs
            .iter()
            .map(|(name, value)| (name.to_ascii_lowercase(), value.clone())),
    );
    let mut names: Vec<String> = covered.iter().map(|(name, _)| name.clone()).collect();
    names.sort();
    let signed_headers = names.join(";");

    // The canonical request, with each covered value read the way this row's signer reads it.
    // Built as bytes: a value outside UTF-8 is no String.
    let mut lines: Vec<Vec<u8>> = covered
        .iter()
        .map(|(name, value)| {
            let mut line = name.clone().into_bytes();
            line.push(b':');
            line.extend_from_slice(&read(value, signed.reading));
            line.push(b'\n');
            line
        })
        .collect();
    lines.sort();
    let mut canonical_request: Vec<u8> = Vec::new();
    canonical_request.extend_from_slice(signed.method.as_bytes());
    canonical_request.push(b'\n');
    canonical_request.extend_from_slice(signed.path.as_bytes());
    canonical_request.extend_from_slice(b"\n\n");
    for line in &lines {
        canonical_request.extend_from_slice(line);
    }
    canonical_request.push(b'\n');
    canonical_request.extend_from_slice(signed_headers.as_bytes());
    canonical_request.push(b'\n');
    canonical_request.extend_from_slice(digest.as_bytes());

    // The string to sign: the algorithm, the signing instant, the credential scope with its
    // key id dropped, and the hash of the canonical request.
    let scoped: Vec<&str> = scope.split('/').skip(1).collect();
    let string_to_sign = format!(
        "{SIGV4_ALGORITHM}\n{amz_date}\n{}\n{}",
        scoped.join("/"),
        sha256_hex(&canonical_request)
    );
    let key = aws_sigv4::sign::v4::generate_signing_key(
        &emulator.secret_access_key,
        now,
        REGION,
        SIGNING_NAME,
    );
    let signature = aws_sigv4::sign::v4::calculate_signature(key, string_to_sign.as_bytes());

    let mut headers: Vec<(String, Vec<u8>)> = vec![(
        "authorization".to_string(),
        format!(
            "{SIGV4_ALGORITHM} Credential={scope}, SignedHeaders={signed_headers}, \
             Signature={signature}"
        )
        .into_bytes(),
    )];
    // Every covered header travels but `host`, which the dispatch carries itself.
    headers.extend(covered.into_iter().filter(|(name, _)| name != "host"));
    emulator
        .fetch_bytes(
            REGIONAL_ENDPOINT_HOST,
            signed.method,
            &format!("https://{REGIONAL_ENDPOINT_HOST}{}", signed.path),
            &headers,
            signed.body,
        )
        .await
}

/// A `Content-Disposition` naming a file whose name is written in ISO-8859-1 — the bytes
/// `résumé.txt` is spelled in by a client whose filesystem is in that encoding, which are no
/// UTF-8 at all.
const ISO_8859_1_DISPOSITION: &[u8] = b"attachment; filename=\"r\xe9sum\xe9.txt\"";

/// The bytes a user-metadata value carries in the rows that send one that is not text:
/// `\xff\xfe` is a byte pair no UTF-8 string holds.
const NON_TEXT_METADATA: &[u8] = b"\xff\xfe";

/// One row of the table: the case, the headers the request signs and sends, how its signer
/// read them, and the body it sends (framed, for the chunked row).
type Row<'a> = (
    &'a str,
    Vec<(&'a str, Vec<u8>)>,
    Reading,
    Option<(&'a str, Vec<u8>)>,
);

/// RULE: a correctly signed request is served whatever bytes its signed header values carry
/// and however its body was framed — only the spaces around and inside a value are folded,
/// and the values compared against are the ones the request sent.
///
/// The rows differ along what the rule generalises over: the kind of byte the value carries
/// (a horizontal tab, a tab among single spaces, a run of spaces the fold does change, bytes
/// outside ASCII that spell text, bytes outside ASCII that spell nothing), the header it
/// travels in (a modelled one and a user-metadata one), which reading of such a byte the
/// sender signed (the byte, or the character it spells), and the transfer framing of the body
/// (unframed, and `aws-chunked` — whose `content-length`, `content-encoding` and
/// `x-amz-decoded-content-length` the request signs and a decoded copy of it no longer
/// states).
#[tokio::test]
async fn a_signed_request_is_verified_against_the_bytes_it_sent() {
    let bucket = "signed-header-bytes";
    let emulator = emulator_holding(bucket).await;

    let rows: Vec<Row<'_>> = vec![
        (
            "a user-metadata value with an interior tab",
            vec![("x-amz-meta-note", b"left\tright".to_vec())],
            Reading::Canonical,
            None,
        ),
        (
            "a tab among single spaces",
            vec![("x-amz-meta-note", b"left \t right".to_vec())],
            Reading::Canonical,
            None,
        ),
        (
            "a run of spaces, which the fold does change",
            vec![("x-amz-meta-note", b"left   right".to_vec())],
            Reading::Canonical,
            None,
        ),
        (
            "leading and trailing spaces, which the trim removes",
            vec![("x-amz-meta-note", b"  left right  ".to_vec())],
            Reading::Canonical,
            None,
        ),
        (
            "a modelled header whose value is ISO-8859-1",
            vec![("content-disposition", ISO_8859_1_DISPOSITION.to_vec())],
            Reading::Canonical,
            None,
        ),
        (
            "the same value, signed as the text its bytes spell",
            vec![("content-disposition", ISO_8859_1_DISPOSITION.to_vec())],
            Reading::CanonicalText,
            None,
        ),
        (
            "a user-metadata value of bytes that spell no text",
            vec![("x-amz-meta-note", NON_TEXT_METADATA.to_vec())],
            Reading::Canonical,
            None,
        ),
        (
            "two such values at once, beside one of plain text",
            vec![
                ("content-disposition", ISO_8859_1_DISPOSITION.to_vec()),
                ("x-amz-meta-note", b"two values outside text at once".to_vec()),
                ("x-amz-meta-raw", NON_TEXT_METADATA.to_vec()),
            ],
            Reading::Canonical,
            None,
        ),
        (
            "an aws-chunked write whose framing headers it signs",
            vec![("content-disposition", ISO_8859_1_DISPOSITION.to_vec())],
            Reading::Canonical,
            Some(("the streamed bytes", chunk_framed(b"the streamed bytes"))),
        ),
    ];

    for (index, (case, signs, reading, framed)) in rows.into_iter().enumerate() {
        let path = format!("/{bucket}/sent-{index}.txt");
        let unframed = b"the signed bytes".to_vec();
        let (payload, sent_body, mut signs) = match &framed {
            Some((payload, body)) => (payload.as_bytes().to_vec(), body.clone(), signs),
            None => (unframed.clone(), unframed.clone(), signs),
        };
        let declares = framed.as_ref().map(|_| STREAMING_UNSIGNED_PAYLOAD);
        if framed.is_some() {
            // What a streaming SDK write signs beside its payload marker: the framing, the
            // length of the frames and the length the payload decodes to.
            signs.push(("content-encoding", b"aws-chunked".to_vec()));
            signs.push((
                "content-length",
                sent_body.len().to_string().into_bytes(),
            ));
            signs.push((
                "x-amz-decoded-content-length",
                payload.len().to_string().into_bytes(),
            ));
        }
        let written = send(
            &emulator,
            &Signed {
                method: "PUT",
                path: &path,
                signs: &signs,
                body: &sent_body,
                declares,
                reading,
            },
        )
        .await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: a correctly signed write must be served, got {} with body {:?}",
            written.status,
            String::from_utf8_lossy(&written.body)
        );

        // And the object it wrote is there to be read, with the bytes it sent: a write the
        // signature boundary admits is a write the next caller sees.
        let served = send(
            &emulator,
            &Signed {
                method: "GET",
                path: &path,
                signs: &[],
                body: b"",
                declares: None,
                reading: Reading::Canonical,
            },
        )
        .await;
        assert_eq!(
            (served.status, served.body.as_ref()),
            (200, payload.as_slice()),
            "case {case:?}: expected the object's bytes, got {} with body {:?}",
            served.status,
            String::from_utf8_lossy(&served.body)
        );
        // A value that is plain US-ASCII text is stored and echoed as the request sent it,
        // whatever whitespace it carries: the fold is a property of the signature, not of the
        // value. (How a value that is NOT plain text is reported is its own rule, stated by
        // the store's user-metadata surface and asserted where that rule lives.)
        let sent_note = signs
            .iter()
            .find(|(name, value)| *name == "x-amz-meta-note" && value.is_ascii())
            .map(|(_, value)| String::from_utf8_lossy(value).into_owned());
        if let Some(sent_note) = sent_note {
            assert_eq!(
                served.header("x-amz-meta-note"),
                Some(sent_note.clone()),
                "case {case:?}: expected the value as sent ({sent_note:?}), got {:?}",
                served.header("x-amz-meta-note")
            );
        }
    }
}

/// An emulator holding the bucket `bucket`, with signatures enforced for the requests under
/// test — created with signatures off, which is not what this suite is about.
pub(crate) async fn emulator_holding(bucket: &str) -> Emulator {
    let mut emulator = Emulator::new();
    emulator.enforce_signatures(false);
    let authorization = format!(
        "{SIGV4_ALGORITHM} Credential={}/20260101/{REGION}/{SIGNING_NAME}/aws4_request, \
         SignedHeaders=host, Signature=not-verified",
        emulator.access_key_id
    );
    let created = emulator
        .send(
            "PUT",
            &format!("/{bucket}"),
            &[("authorization".to_string(), authorization)],
        )
        .await;
    assert_eq!(
        created.status, 200,
        "the bucket must be created first, got {} with body {:?}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    emulator.enforce_signatures(true);
    emulator
}

/// The keys `bucket` holds, read with signatures off so the listing itself is not what a row
/// is asserting about.
pub(crate) async fn keys_in(emulator: &mut Emulator, bucket: &str) -> Vec<String> {
    emulator.enforce_signatures(false);
    let authorization = format!(
        "{SIGV4_ALGORITHM} Credential={}/20260101/{REGION}/{SIGNING_NAME}/aws4_request, \
         SignedHeaders=host, Signature=not-verified",
        emulator.access_key_id
    );
    let listed = emulator
        .send(
            "GET",
            &format!("/{bucket}?list-type=2"),
            &[("authorization".to_string(), authorization)],
        )
        .await;
    emulator.enforce_signatures(true);
    assert_eq!(
        listed.status, 200,
        "a listing must answer HTTP 200, got {} with body {:?}",
        listed.status,
        String::from_utf8_lossy(&listed.body)
    );
    listed.elements("Key")
}
