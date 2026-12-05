// SPDX-License-Identifier: CC0-1.0

//! An object KEY that carries EMPTY segments, and the copy-source spellings such a key is
//! named by, end to end.
//!
//! The sibling suite [`super::relative_path_segment_keys`] pins the same rule over the dot and
//! parent segments of a key; what is new here is the other half of the class the rule covers —
//! a key whose segments are EMPTY (`videos//clip.wmv`), which no address may collapse either —
//! and the two spellings `CopyObjectRequest$CopySource`'s own pattern (`^\/?.+\/.+$`) admits:
//! `<bucket>/<key>` and `/<bucket>/<key>`. Both suites drive the same walk through the same
//! helpers (this one borrows them from that one), so the two key tables cannot drift apart in
//! how they are asserted.
//!
//! The rule under test: an object key is "a sequence of Unicode characters whose UTF-8
//! encoding is at most 1,024 bytes long" (`smithy_query(query="doc",shape="ObjectKey")`) — an
//! OPAQUE string, in which an empty segment is as ordinary a character sequence as any other.
//! So a write stores it verbatim, a read of that same key answers it, a listing reports and
//! rolls it up verbatim, and a copy whose source names it resolves to that exact object — while
//! the key its segments would COLLAPSE to is a different key, which the bucket holds nothing
//! at, so a copy naming that one is refused with the source key echoed as sent.
//!
//! The rows differ along WHERE the empty segments sit (in the middle, two of them, at the end)
//! and are read beside parent-segment keys that walk back inside the key, so one table spans
//! both ways a key can look like a path.

use super::bucket_lifecycle::router;
use super::object_and_tagging_roundtrip::{bucket, expected_etag, get_object, put_object, text};
use super::relative_path_segment_keys::{body_of, collapsed_form, copy_object, listing};

#[tokio::test]
async fn a_key_whose_characters_look_like_navigation_is_stored_read_listed_and_copied_as_written()
{
    let router = router();
    let name = "opaque-key-segments";
    bucket(&router, name).await;

    let keys = [
        "videos//clip.wmv",
        "videos//2014//clip.wmv",
        "videos/clip.wmv//",
        "videos/2014/../../video1.wmv",
        "videos/2014/../clip.wmv",
        "videos/./clip.wmv",
    ];

    for key in keys {
        let body = body_of(key);
        let written = put_object(&router, name, key, &body, &[]).await;
        assert_eq!(
            written.status, 200,
            "case {key:?}: the write must be served, got {} with body {:?}",
            written.status,
            text(&written)
        );

        let read = get_object(&router, name, key, "", &[]).await;
        assert_eq!(
            read.status, 200,
            "case {key:?}: the key must read back, got {} with body {:?}",
            read.status,
            text(&read)
        );
        assert_eq!(
            read.body.as_ref(),
            body.as_slice(),
            "case {key:?}: expected the bytes written to that key, got {:?}",
            text(&read)
        );

        // A copy whose SOURCE names the same key resolves to that exact object, in either
        // spelling of the reference: with the one leading slash the member's pattern allows
        // and without it.
        for (form, source) in [
            ("bare", format!("{name}/{key}")),
            ("leading-slash", format!("/{name}/{key}")),
        ] {
            let destination = format!("copies/{form}/{}", key.replace('/', "_"));
            let copied = copy_object(&router, name, &destination, &source).await;
            assert_eq!(
                copied.status, 200,
                "case {key:?} ({form}): a copy from that key must be served, got {} with body \
                 {:?}",
                copied.status,
                text(&copied)
            );
            assert_eq!(
                copied.element("ETag").as_deref(),
                Some(expected_etag(&body).as_str()),
                "case {key:?} ({form}): the copy must report the tag of the source's bytes, \
                 got {:?} in {:?}",
                copied.element("ETag"),
                text(&copied)
            );
            assert_eq!(
                copied.header("x-amz-server-side-encryption").as_deref(),
                Some("AES256"),
                "case {key:?} ({form}): a served copy reports the encryption it stored under, \
                 got {:?}",
                copied.header("x-amz-server-side-encryption")
            );
            let read_back = get_object(&router, name, &destination, "", &[]).await;
            assert_eq!(
                read_back.body.as_ref(),
                body.as_slice(),
                "case {key:?} ({form}): the copy must hold the source's bytes, got {:?}",
                text(&read_back)
            );
        }

        // And the key those characters would COLLAPSE to is another key, which holds nothing:
        // it was never written, and no address resolved to it — so a copy naming it answers
        // the refusal for a source key the bucket does not hold, with that key as sent.
        if let Some(collapsed) = collapsed_form(key) {
            let other = get_object(&router, name, &collapsed, "", &[]).await;
            assert_eq!(
                other.status, 404,
                "case {key:?}: the collapsed key {collapsed:?} is another key and holds \
                 nothing, got {} with body {:?}",
                other.status,
                text(&other)
            );
            let copied = copy_object(
                &router,
                name,
                "copies/collapsed",
                &format!("{name}/{collapsed}"),
            )
            .await;
            assert_eq!(
                copied.status, 404,
                "case {key:?}: a copy whose source names the collapsed key {collapsed:?} \
                 resolves to nothing, got {} with body {:?}",
                copied.status,
                text(&copied)
            );
            assert_eq!(
                copied.element("Key").as_deref(),
                Some(collapsed.as_str()),
                "case {key:?}: that refusal names the source key as sent, got {:?}",
                copied.element("Key")
            );
        }
    }

    // The listing reports every one of those keys verbatim, and counts each of them.
    let (listed, key_count, _) = listing(&router, name, "").await;
    for key in keys {
        assert!(
            listed.iter().any(|reported| reported == key),
            "the listing must report {key:?} verbatim, got {listed:?}"
        );
    }
    assert_eq!(
        key_count.as_deref(),
        Some((keys.len() * 3).to_string().as_str()),
        "the listing must count every key the bucket holds — each written key and its two \
         copies — got {key_count:?} for {listed:?}"
    );

    // And under a delimiter they roll up into the prefix their own first segment names, the
    // way any other key does.
    let (_, _, prefixes) = listing(&router, name, "&delimiter=%2F").await;
    for expected in ["videos/", "copies/"] {
        assert!(
            prefixes.iter().any(|prefix| prefix == expected),
            "a delimiter listing must roll those keys up into {expected:?}, got {prefixes:?}"
        );
    }
}
