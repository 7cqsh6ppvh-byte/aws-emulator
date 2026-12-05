// SPDX-License-Identifier: CC0-1.0

//! The byte POSITIONS a `Range` header may state, end to end over a stored object.
//!
//! Every assertion drives a real HTTP request through the router (the harness the
//! bucket-lifecycle and object suites in this crate own), so what is pinned is the wire
//! behaviour: the status, the `Content-Range` and the bytes a ranged read answers with.
//!
//! The rule under test, asserted over a SET of positions rather than one call: a byte position
//! is `1*DIGIT` in HTTP's range grammar (RFC 9110, *Range*) and a server reads one as a number
//! of a fixed width — the 64-bit signed integer S3 reads a position in. So a spec whose
//! position is AT that ceiling is read and applied (a partial read, HTTP 206 with
//! `Content-Range`, or the 416 an applied range the object cannot satisfy earns), while a spec
//! whose position is PAST it states no position the service can act on: the byte-range-spec is
//! invalid, "a server MAY ignore the Range header field", and the WHOLE object is served with
//! HTTP 200 and no `Content-Range`.
//!
//! The rows differ along which half of the spec carries the wide position (the first byte, the
//! last byte, the suffix length), how far past the ceiling it reaches (one past it, and far
//! past it), and the object the range is read against — and the same positions are driven
//! through every read of this service that binds a `Range`: `GetObject` and `HeadObject`.

use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router, send_bytes, Answer};
use super::object_and_tagging_roundtrip::{bucket, get_object, put_object, text};

/// The widest position a spec may state and still be acted on: `i64::MAX`, the ceiling the
/// shared reading of an HTTP `Range` applies
/// (`service_common::byte_range::POSITION_CEILING`).
const CEILING: i64 = ::service_common::byte_range::POSITION_CEILING;

/// The bytes the object under test holds — content enough that a partial read of it is a
/// different answer from a whole one.
const BODY: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";

/// `HEAD /<bucket>/<key>` carrying `range` — `HeadObject`, the other read that binds one.
async fn head_object(
    router: &MultiServiceRouter,
    bucket: &str,
    key: &str,
    range: &str,
) -> Answer {
    send_bytes(
        router,
        "HEAD",
        &format!("/{bucket}/{key}"),
        &[("range", range)],
        b"",
    )
    .await
}

/// What a read of the whole object answers, whichever header asked for it.
fn assert_whole_object(case: &str, read: &Answer, body_expected: bool) {
    assert_eq!(
        read.status, 200,
        "case {case:?}: a range the service cannot act on is ignored and the whole object \
         served, got {} with body {:?}",
        read.status,
        text(read)
    );
    assert_eq!(
        read.header("content-range"),
        None,
        "case {case:?}: an ignored range reports no Content-Range, got {:?}",
        read.header("content-range")
    );
    if body_expected {
        assert_eq!(
            read.body.as_ref(),
            BODY,
            "case {case:?}: expected the whole object, got {:?}",
            text(read)
        );
    }
}

#[tokio::test]
async fn a_byte_position_past_the_ceiling_leaves_the_whole_object_served() {
    let router = router();
    let name = "range-position-ceiling";
    bucket(&router, name).await;
    let key = "ranged.txt";
    let written = put_object(&router, name, key, BODY, &[]).await;
    assert_eq!(
        written.status, 200,
        "the object must be stored first, got {} with body {:?}",
        written.status,
        text(&written)
    );

    // The rows differ along WHICH half of the spec carries the wide position and HOW FAR past
    // the ceiling it reaches: one past it, far past it (more digits than any 64-bit number),
    // and — for the last byte and the suffix — the same spec with the other half inside the
    // object.
    let past_the_ceiling: Vec<(String, String)> = vec![
        (
            "a first byte one past the ceiling".to_string(),
            format!("bytes={}-", u64::try_from(CEILING).unwrap_or_default() + 1),
        ),
        (
            "a first byte far past the ceiling".to_string(),
            "bytes=99999999999999999999-".to_string(),
        ),
        (
            "a last byte one past the ceiling".to_string(),
            format!("bytes=0-{}", u64::try_from(CEILING).unwrap_or_default() + 1),
        ),
        (
            "a last byte far past the ceiling".to_string(),
            "bytes=4-99999999999999999999".to_string(),
        ),
        (
            "a suffix one past the ceiling".to_string(),
            format!("bytes=-{}", u64::try_from(CEILING).unwrap_or_default() + 1),
        ),
        (
            "a suffix far past the ceiling".to_string(),
            "bytes=-99999999999999999999".to_string(),
        ),
    ];

    for (case, header) in &past_the_ceiling {
        let read = get_object(&router, name, key, "", &[("range", header)]).await;
        assert_whole_object(&format!("{case} (GetObject {header})"), &read, true);
        let headed = head_object(&router, name, key, header).await;
        assert_whole_object(&format!("{case} (HeadObject {header})"), &headed, false);
    }
}

/// One row of the table below: the case name, the `Range` header it sends, the status it
/// earns, the `Content-Range` it reports (none for an answer that carries no window) and the
/// bytes it answers with.
type AppliedRow = (String, String, u16, Option<String>, &'static [u8]);

#[tokio::test]
async fn a_byte_position_at_the_ceiling_is_read_and_applied() {
    let router = router();
    let name = "range-position-at-ceiling";
    bucket(&router, name).await;
    let key = "ranged.txt";
    let written = put_object(&router, name, key, BODY, &[]).await;
    assert_eq!(
        written.status, 200,
        "the object must be stored first, got {} with body {:?}",
        written.status,
        text(&written)
    );
    let last = BODY.len() - 1;

    // (case, header, expected status, expected Content-Range, expected body)
    let rows: Vec<AppliedRow> = vec![
        (
            "a last byte at the ceiling is the end of the object".to_string(),
            format!("bytes=0-{CEILING}"),
            206,
            Some(format!("bytes 0-{last}/{}", BODY.len())),
            BODY,
        ),
        (
            "a window from inside the object to the ceiling".to_string(),
            format!("bytes=10-{CEILING}"),
            206,
            Some(format!("bytes 10-{last}/{}", BODY.len())),
            &BODY[10..],
        ),
        (
            "a suffix at the ceiling is the whole object".to_string(),
            format!("bytes=-{CEILING}"),
            206,
            Some(format!("bytes 0-{last}/{}", BODY.len())),
            BODY,
        ),
        (
            // A FIRST byte at the ceiling is a position the object does not hold, which is
            // the one range condition HTTP answers with a refusal rather than with bytes.
            "a first byte at the ceiling".to_string(),
            format!("bytes={CEILING}-"),
            416,
            None,
            b"",
        ),
    ];

    for (case, header, status, content_range, body) in &rows {
        let read = get_object(&router, name, key, "", &[("range", header)]).await;
        assert_eq!(
            read.status, *status,
            "case {case:?} ({header:?}): expected HTTP {status}, got {} with body {:?}",
            read.status,
            text(&read)
        );
        assert_eq!(
            read.header("content-range"),
            *content_range,
            "case {case:?} ({header:?}): expected Content-Range {content_range:?}, got {:?}",
            read.header("content-range")
        );
        if *status == 206 {
            assert_eq!(
                read.body.as_ref(),
                *body,
                "case {case:?} ({header:?}): expected exactly the selected bytes, got {:?}",
                text(&read)
            );
        }
    }
}
