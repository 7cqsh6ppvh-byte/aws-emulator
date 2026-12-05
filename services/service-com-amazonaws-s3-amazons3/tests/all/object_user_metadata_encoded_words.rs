// SPDX-License-Identifier: CC0-1.0

//! The USER-DEFINED metadata a write carries, as a read of the object states it.
//!
//! "When uploading an object, you can also assign metadata to the object. You provide this
//! optional information as a name-value pair when you send a PUT or POST Object request"
//! (`PutObjectRequest$Metadata`), and the pairs travel as the `x-amz-meta-`-prefixed HEADERS of
//! the request and of every answer that reports them (`GetObjectOutput$Metadata`,
//! `HeadObjectOutput$Metadata`, bound with `httpPrefixHeaders "x-amz-meta-"`).
//!
//! RULE: an HTTP header field value carries US-ASCII text alone, so text outside it is written
//! as an RFC 2047 ENCODED WORD — `=?<charset>?<encoding>?<text>?=` in either defined encoding,
//! `Q` or `B`. The value a write STATES is the text such a word encodes, so the two spellings
//! of one text are ONE metadata value; and what a read states for stored text outside US-ASCII
//! is one encoded word again, so a reader recovers that same text whichever spelling the write
//! arrived in.
//!
//! Every assertion drives a real HTTP request through the router, so what is pinned is the wire
//! behaviour: the header a read carries, and the text it states.

use base64::Engine;
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router, Answer};
use super::object_and_tagging_roundtrip::{bucket, get_object, put_object, text};

/// The prefix the pairs travel under, which the model binds the `Metadata` map with
/// (`smithy_query(query="operation",operation="PutObject")`:
/// `Metadata: {httpPrefixHeaders: "x-amz-meta-"}`).
const METADATA_PREFIX: &str = "x-amz-meta-";

/// `HEAD /<bucket>/<key>` — `HeadObject`, the other reader of the same pairs.
async fn head_object(router: &MultiServiceRouter, bucket: &str, key: &str) -> Answer {
    super::bucket_lifecycle::send_bytes(router, "HEAD", &format!("/{bucket}/{key}"), &[], b"").await
}

/// The TEXT a metadata header value states, read the way a client reads one: an RFC 2047
/// encoded word states the text it encodes, and any other value states itself.
///
/// Written here rather than taken from the crate under test, so the rule is judged against a
/// reading of the published form rather than against the emulator's own.
fn stated_text(value: &str) -> String {
    let Some(word) = value
        .strip_prefix("=?")
        .and_then(|rest| rest.strip_suffix("?="))
    else {
        return value.to_string();
    };
    let mut parts = word.splitn(3, '?');
    let charset = parts.next().unwrap_or_default();
    let encoding = parts.next().unwrap_or_default();
    let encoded = parts.next().unwrap_or_default();
    assert!(
        charset.eq_ignore_ascii_case("UTF-8"),
        "an encoded word naming the charset {charset:?} cannot be read as UTF-8 text: {value:?}"
    );
    let bytes = match encoding.to_ascii_uppercase().as_str() {
        // The `B` encoding is the base64 of the text in that charset.
        "B" => base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .unwrap_or_else(|error| panic!("{value:?} must carry base64: {error}")),
        // The `Q` encoding states a byte as `=` and its two hex digits, and a space as `_`.
        "Q" => {
            let mut bytes = Vec::new();
            let mut rest = encoded.chars();
            while let Some(character) = rest.next() {
                match character {
                    '_' => bytes.push(b' '),
                    '=' => {
                        let high = rest.next().unwrap_or('0');
                        let low = rest.next().unwrap_or('0');
                        let digits = format!("{high}{low}");
                        bytes.push(
                            u8::from_str_radix(&digits, 16)
                                .unwrap_or_else(|_| panic!("{value:?} must carry hex digits")),
                        );
                    }
                    other => {
                        let mut buffer = [0_u8; 4];
                        bytes.extend_from_slice(other.encode_utf8(&mut buffer).as_bytes());
                    }
                }
            }
            bytes
        }
        other => panic!("{value:?} names the unknown encoded-word encoding {other:?}"),
    };
    String::from_utf8(bytes).unwrap_or_else(|error| panic!("{value:?} must state UTF-8: {error}"))
}

/// RULE: the value a metadata header STATES is what the object holds, so every spelling of one
/// text is one value and every reader states that text back.
///
/// The rows differ along what the rule generalises over: the ENCODING of the word (`Q` and
/// `B`), the case the charset and the encoding are spelled in, whether the text the word
/// encodes is outside US-ASCII at all, and ordinary header text that is no encoded word.
#[tokio::test]
async fn a_metadata_value_states_the_text_its_spelling_encodes() {
    let router = router();
    bucket(&router, "metadata-encoded-words").await;

    // (case, the name the pair travels under, the value the write sends, the text it states).
    let rows: &[(&str, &str, &str, &str)] = &[
        (
            "the Q encoding of text outside US-ASCII",
            "q-spelling",
            "=?UTF-8?Q?caf=C3=A9?=",
            "café",
        ),
        (
            "the B encoding of the same text",
            "b-spelling",
            "=?UTF-8?B?Y2Fmw6k=?=",
            "café",
        ),
        (
            "a lower-cased charset and encoding",
            "lower-cased",
            "=?utf-8?q?caf=C3=A9?=",
            "café",
        ),
        (
            "the Q encoding whose underscore stands for a space",
            "spaced",
            "=?UTF-8?Q?caf=C3=A9_au_lait?=",
            "café au lait",
        ),
        (
            "an encoded word whose text is US-ASCII",
            "ascii-word",
            "=?UTF-8?B?cGxhaW4=?=",
            "plain",
        ),
        (
            "text that is no encoded word at all",
            "ordinary",
            "a plain value",
            "a plain value",
        ),
        (
            "text carrying one of the marks without being a word",
            "nearly",
            "why?=",
            "why?=",
        ),
    ];

    for (case, name, sent, _) in rows {
        let header = format!("{METADATA_PREFIX}{name}");
        let written = put_object(
            &router,
            "metadata-encoded-words",
            &format!("objects/{name}"),
            b"bytes",
            &[(header.as_str(), sent)],
        )
        .await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: the write must be served, got {} with body {:?}",
            written.status,
            text(&written)
        );
    }

    for (case, name, _, expected) in rows {
        let header = format!("{METADATA_PREFIX}{name}");
        let key = format!("objects/{name}");
        for (reader, read) in [
            ("GetObject", get_object(&router, "metadata-encoded-words", &key, "", &[]).await),
            ("HeadObject", head_object(&router, "metadata-encoded-words", &key).await),
        ] {
            assert_eq!(
                read.status, 200,
                "case {case:?}: {reader} must serve the object, got {} with body {:?}",
                read.status,
                text(&read)
            );
            let carried = read.header(&header);
            let Some(carried) = carried else {
                panic!("case {case:?}: {reader} carried no {header} header at all");
            };
            let stated = stated_text(&carried);
            assert_eq!(
                stated, *expected,
                "case {case:?}: {reader} carried {carried:?}, which states {stated:?}, expected \
                 {expected:?}"
            );
        }
    }

    // And the two spellings of ONE text are one value: the pairs a read carries for them are
    // identical, which is what lets a client compare metadata it did not write itself.
    let q_spelling = get_object(
        &router,
        "metadata-encoded-words",
        "objects/q-spelling",
        "",
        &[],
    )
    .await;
    let b_spelling = get_object(
        &router,
        "metadata-encoded-words",
        "objects/b-spelling",
        "",
        &[],
    )
    .await;
    let (q_value, b_value) = (
        q_spelling.header(&format!("{METADATA_PREFIX}q-spelling")),
        b_spelling.header(&format!("{METADATA_PREFIX}b-spelling")),
    );
    assert_eq!(
        q_value, b_value,
        "case \"one text in two spellings\": the Q spelling read back as {q_value:?} and the B \
         spelling as {b_value:?}, expected one value for both"
    );
}

/// RULE, over the OTHER writes that carry the same pairs: a copy that REPLACES the metadata
/// stores the text ITS headers state, and one that KEEPS it carries the text the source holds —
/// the pairs belong to the write, whichever write it is.
#[tokio::test]
async fn every_write_that_carries_metadata_stores_the_text_it_states() {
    let router = router();
    bucket(&router, "metadata-write-paths").await;
    let header = format!("{METADATA_PREFIX}label");

    let source = put_object(
        &router,
        "metadata-write-paths",
        "source.txt",
        b"bytes",
        &[(header.as_str(), "=?UTF-8?Q?caf=C3=A9?=")],
    )
    .await;
    assert_eq!(
        source.status, 200,
        "the source must be written first, got {} with body {:?}",
        source.status,
        text(&source)
    );

    // A copy that REPLACES the metadata takes the REQUEST's pairs, so its own spelling is read.
    let copied = super::bucket_lifecycle::send_bytes(
        &router,
        "PUT",
        "/metadata-write-paths/copy.txt",
        &[
            ("x-amz-copy-source", "/metadata-write-paths/source.txt"),
            ("x-amz-metadata-directive", "REPLACE"),
            (header.as_str(), "=?UTF-8?B?Y2Fmw6k=?="),
        ],
        b"",
    )
    .await;
    assert_eq!(
        copied.status, 200,
        "case \"a copy replacing the metadata\": expected the copy to be served, got {} with \
         body {:?}",
        copied.status,
        text(&copied)
    );

    // A copy that KEEPS it carries the source's stored text, which is the same text again.
    let kept = super::bucket_lifecycle::send_bytes(
        &router,
        "PUT",
        "/metadata-write-paths/kept.txt",
        &[
            ("x-amz-copy-source", "/metadata-write-paths/source.txt"),
            ("x-amz-metadata-directive", "COPY"),
        ],
        b"",
    )
    .await;
    assert_eq!(
        kept.status, 200,
        "case \"a copy keeping the metadata\": expected the copy to be served, got {} with body \
         {:?}",
        kept.status,
        text(&kept)
    );

    for (case, key) in [
        ("the write itself", "source.txt"),
        ("a copy replacing the metadata", "copy.txt"),
        ("a copy keeping the metadata", "kept.txt"),
    ] {
        let read = get_object(&router, "metadata-write-paths", key, "", &[]).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the object must be served, got {} with body {:?}",
            read.status,
            text(&read)
        );
        let carried = read
            .header(&header)
            .unwrap_or_else(|| panic!("case {case:?}: no {header} header at all"));
        let stated = stated_text(&carried);
        assert_eq!(
            stated, "café",
            "case {case:?}: carried {carried:?}, which states {stated:?}, expected \"café\""
        );
    }
}
