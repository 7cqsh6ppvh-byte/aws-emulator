// SPDX-License-Identifier: CC0-1.0

//! An object KEY that contains relative path segments, end to end.
//!
//! Every assertion drives a real HTTP request through the router (the harness the
//! bucket-lifecycle and object suites in this crate own), so what is pinned is the wire
//! behaviour: the key a write stores, the key a read answers, the keys a listing reports and
//! the prefixes they roll up into, and the key a copy source resolves against.
//!
//! The rule under test, asserted over a SET of keys rather than one call: an object key is "a
//! sequence of Unicode characters whose UTF-8 encoding is at most 1,024 bytes long"
//! (`smithy_query(query="doc",shape="ObjectKey")`) — an OPAQUE string, in which `.` and `..`
//! are ordinary characters and not path navigation. So every address this service reads a key
//! at resolves the key as written, with no segment collapsed or removed:
//!
//! * the `{Key+}` label of a write and of a read (`/{Bucket}/{Key+}`, bound on `PutObject`,
//!   `GetObject` and `HeadObject` alike), in both address forms — path-style, where the bucket
//!   is the first path segment, and virtual-hosted, where it is the host's first label;
//! * the `x-amz-copy-source` of a copy ("the name of the source bucket and the key of the
//!   source object, separated by a slash", `CopyObjectRequest$CopySource`), so a copy whose
//!   source names such a key resolves to that exact object;
//! * the keys a listing reports, which it counts in `KeyCount` and rolls up into
//!   `CommonPrefixes` under a delimiter exactly as it does for any other key.
//!
//! Keys that differ only in their segments are therefore DIFFERENT keys: `a/../b.txt` is not
//! `b.txt`, and an address naming one never resolves to the object of the other.

use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router, send, send_bytes, send_bytes_to_host, Answer};
use super::object_and_tagging_roundtrip::{bucket, expected_etag, get_object, put_object, text};

/// The bytes every object in this suite holds, one per key so a read proves WHICH key it
/// resolved.
///
/// `pub(crate)`, like the three helpers below it: the sibling suite over the EMPTY segments a
/// key may carry ([`super::opaque_object_key_segments`]) drives the same walk over its own key
/// table through these, so the two tables cannot drift apart in how they are asserted.
pub(crate) fn body_of(key: &str) -> Vec<u8> {
    format!("bytes of {key}").into_bytes()
}

/// `PUT /<bucket>/<key>` carrying `x-amz-copy-source` — `CopyObject`.
pub(crate) async fn copy_object(
    router: &MultiServiceRouter,
    bucket: &str,
    destination: &str,
    copy_source: &str,
) -> Answer {
    send_bytes(
        router,
        "PUT",
        &format!("/{bucket}/{destination}"),
        &[("x-amz-copy-source", copy_source)],
        b"",
    )
    .await
}

/// `GET /<key>` addressed to the bucket's own VIRTUAL-HOSTED endpoint, where the bucket is the
/// host's first label and the path is the key alone.
async fn get_object_virtual_hosted(
    router: &MultiServiceRouter,
    bucket: &str,
    key: &str,
) -> Answer {
    send_bytes_to_host(
        router,
        "GET",
        &format!("{bucket}.s3.us-east-1.amazonaws.com"),
        &format!("/{key}"),
        &[],
        b"",
    )
    .await
}

/// The keys a listing of `bucket` reports, its `KeyCount`, and the prefixes a listing under
/// `delimiter` rolls them up into.
pub(crate) async fn listing(
    router: &MultiServiceRouter,
    bucket: &str,
    query: &str,
) -> (Vec<String>, Option<String>, Vec<String>) {
    let answer = send(
        router,
        "GET",
        &format!("/{bucket}?list-type=2{query}"),
        &[],
        "",
    )
    .await;
    assert_eq!(
        answer.status,
        200,
        "a listing must answer HTTP 200, got {} with body {:?}",
        answer.status,
        text(&answer)
    );
    (
        answer.elements("Key"),
        answer.element("KeyCount"),
        answer.elements("Prefix")
            .into_iter()
            // The echoed request `<Prefix>` is the first one; the rolled-up prefixes are the
            // `<CommonPrefixes><Prefix>` entries after it.
            .skip(1)
            .collect(),
    )
}

#[tokio::test]
async fn a_key_holding_relative_path_segments_is_stored_read_listed_and_copied_as_written() {
    let router = router();
    let name = "relative-segment-keys";
    bucket(&router, name).await;

    // The rows differ along WHERE the relative segment sits and which one it is: a parent
    // segment in the middle, a current-directory segment at the front, one in the middle, two
    // parent segments that would climb above the bucket, a parent segment as the last segment,
    // and a key that is nothing but segments.
    let keys = [
        "reports/../summary.txt",
        "./notes.txt",
        "reports/./q1.txt",
        "reports/2026/../../escaped.txt",
        "reports/..",
        "..",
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
        assert_eq!(
            written.header("etag").as_deref(),
            Some(expected_etag(&body).as_str()),
            "case {key:?}: the write must report the tag of the bytes it stored, got {:?}",
            written.header("etag")
        );

        // The key reads back under the name it was written with, at either address form.
        for (form, read) in [
            ("path-style", get_object(&router, name, key, "", &[]).await),
            (
                "virtual-hosted",
                get_object_virtual_hosted(&router, name, key).await,
            ),
        ] {
            assert_eq!(
                read.status, 200,
                "case {key:?} ({form}): the key must read back, got {} with body {:?}",
                read.status,
                text(&read)
            );
            assert_eq!(
                read.body.as_ref(),
                body.as_slice(),
                "case {key:?} ({form}): expected the bytes written to that key, got {:?}",
                text(&read)
            );
        }

        // A copy whose SOURCE names the same key resolves to that exact object, and the copy
        // holds its bytes.
        let destination = format!("copies/{}", key.replace('/', "_"));
        let copied = copy_object(&router, name, &destination, &format!("{name}/{key}")).await;
        assert_eq!(
            copied.status, 200,
            "case {key:?}: a copy from that key must be served, got {} with body {:?}",
            copied.status,
            text(&copied)
        );
        assert_eq!(
            copied.element("ETag").as_deref(),
            Some(expected_etag(&body).as_str()),
            "case {key:?}: the copy must report the tag of the source's bytes, got {:?} in {:?}",
            copied.element("ETag"),
            text(&copied)
        );
        assert_eq!(
            copied
                .header("x-amz-server-side-encryption")
                .as_deref(),
            Some("AES256"),
            "case {key:?}: a served copy reports the encryption it stored under, got {:?}",
            copied.header("x-amz-server-side-encryption")
        );
        let read_back = get_object(&router, name, &destination, "", &[]).await;
        assert_eq!(
            read_back.body.as_ref(),
            body.as_slice(),
            "case {key:?}: the copy must hold the source's bytes, got {:?}",
            text(&read_back)
        );

        // And the key the segments would COLLAPSE to is another key, which holds nothing: it
        // was never written, and no address resolved to it.
        if let Some(collapsed) = collapsed_form(key) {
            let other = get_object(&router, name, &collapsed, "", &[]).await;
            assert_eq!(
                other.status, 404,
                "case {key:?}: the collapsed key {collapsed:?} is another key and holds \
                 nothing, got {} with body {:?}",
                other.status,
                text(&other)
            );
        }
    }

    // The listing counts and reports every one of those keys, beside the copies they were
    // copied to — nothing is hidden by the segments it carries.
    let (listed, key_count, _) = listing(&router, name, "").await;
    for key in keys {
        assert!(
            listed.iter().any(|reported| reported == key),
            "the listing must report {key:?} verbatim, got {listed:?}"
        );
    }
    assert_eq!(
        key_count.as_deref(),
        Some((keys.len() * 2).to_string().as_str()),
        "the listing must count every key the bucket holds — each written key and its copy — \
         got {key_count:?} for {listed:?}"
    );

    // And under a delimiter they roll up into the prefixes their own first segment names, the
    // way any other key does.
    let (_, _, prefixes) = listing(&router, name, "&delimiter=%2F").await;
    for expected in ["./", "reports/", "copies/"] {
        assert!(
            prefixes.iter().any(|prefix| prefix == expected),
            "a delimiter listing must roll those keys up into {expected:?}, got {prefixes:?}"
        );
    }
    // A key with no delimiter in it at all is reported as a key rather than rolled up.
    let (rolled_keys, _, _) = listing(&router, name, "&delimiter=%2F").await;
    assert!(
        rolled_keys.iter().any(|key| key == ".."),
        "a key holding no delimiter must still be listed, got {rolled_keys:?}"
    );
}

/// The key `key` would name if its relative segments were resolved as path navigation —
/// `None` for a key whose segments resolve to itself, which is no second key to look for.
///
/// A current-directory segment and an EMPTY one both drop out, and a parent segment removes
/// the segment in front of it: the three forms a path resolution collapses.
///
/// Nothing in this service performs this resolution: it is computed HERE so each row can
/// assert that the object the collapsed form names is NOT there.
pub(crate) fn collapsed_form(key: &str) -> Option<String> {
    let mut segments: Vec<&str> = Vec::new();
    for segment in key.split('/') {
        match segment {
            "." | "" => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    let collapsed = segments.join("/");
    (!collapsed.is_empty() && collapsed != key).then_some(collapsed)
}
