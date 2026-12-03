// SPDX-License-Identifier: CC0-1.0

//! The refusal a `NextToken` this service never ISSUED is answered with, end to end
//! over HTTP.
//!
//! A pagination token of this plane is self-describing: it names the operation whose
//! result set its offset indexes into, the stream, the timestamp field and range the
//! set was computed over, and — for a page of sampled instants — the interval those
//! instants were sampled at. A well-formed token that names no page of the requested
//! operation's own walk is therefore a BAD ARGUMENT, and every paginated read of this
//! plane refuses it with the same HTTP status, the same error code and the same fixed
//! sentence, whichever way the token fails to be one of its own.
//!
//! The harness is `get_images_generation`'s — the real `MultiServiceRouter` with this
//! one service registered, over the same seeded archive — so both paginated reads are
//! driven against streams that really hold the pages a token could have been issued
//! for, and the issued token of a first page is shown to resume beside every refusal.

use service_com_amazonaws_kinesisvideoarchivedmedia_awsacuityreader as archived_media;

use archived_media::state::{CursorScope, FragmentCursor, TimestampOrigin};

use crate::archived_media_read_path::{body_json, with_members, STREAM, T0_SECS};
use crate::get_images_generation::{harness, producer_secs, reported, IMAGES_STREAM};

/// The code a refused pagination token carries (HTTP 400).
const INVALID_ARGUMENT: &str = "InvalidArgumentException";

/// The one sentence every token a paginated read of this plane cannot continue is
/// refused with. Entirely fixed text: it carries neither the member name nor the
/// token value from the request.
const INVALID_TOKEN: &str = "The pagination token is not valid.";

/// The sampling interval the image walk below is paged at, in milliseconds.
/// `SamplingInterval` — "The minimum value that can be provided is 200 ms (5 images
/// per second)" — so this is a value an image-page cursor can be minted with.
const SAMPLING_INTERVAL_MILLIS: i64 = 1_000;

/// The scope of the OTHER paginated operation's cursors: each operation documents
/// its `NextToken` as its own output's, so a cursor of the other one's result set is
/// no token of this one's.
fn other_scope(scope: CursorScope) -> CursorScope {
    match scope {
        CursorScope::FragmentListing => CursorScope::ImagePage,
        CursorScope::ImagePage => CursorScope::FragmentListing,
    }
}

/// A sampling interval no cursor of `scope` is ever minted with: a fragment
/// listing's results are the archive's own, so no interval shapes the set its offset
/// indexes into, while an image page's instants are sampled at an interval the
/// request had to be admitted with — never one under the documented 200 ms minimum.
fn unmintable_interval(scope: CursorScope) -> Option<i64> {
    match scope {
        CursorScope::FragmentListing => Some(SAMPLING_INTERVAL_MILLIS),
        CursorScope::ImagePage => Some(100),
    }
}

/// Base64 of `text`, which is the token alphabet the model's `NextToken` pattern
/// admits (`^[a-zA-Z0-9+/]+={0,2}$`), so every row below is refused by the handler
/// rather than by the boundary validator.
fn token_of(text: &str) -> String {
    ::aws_smithy_types::base64::encode(text)
}

/// Every form of a well-formed `NextToken` that names no page of the walk `minted`
/// describes: text that is no cursor at all, and cursors of a shape or a query this
/// operation's own walk never issues.
fn unissued_tokens(minted: &FragmentCursor) -> Vec<(&'static str, String)> {
    vec![
        (
            "base64 text that is no cursor at all",
            token_of("not-a-pagination-token"),
        ),
        (
            "base64 of a JSON object carrying none of a cursor's members",
            token_of("{\"page\":1}"),
        ),
        ("base64 of a single character", token_of("A")),
        (
            "a cursor of the other paginated operation's result set",
            FragmentCursor {
                scope: other_scope(minted.scope),
                ..minted.clone()
            }
            .encode(),
        ),
        (
            "a cursor carrying a sampling interval its own scope never mints",
            FragmentCursor {
                interval_millis: unmintable_interval(minted.scope),
                ..minted.clone()
            }
            .encode(),
        ),
        (
            "a cursor issued for another stream",
            FragmentCursor {
                stream_name: format!("{}-elsewhere", minted.stream_name),
                ..minted.clone()
            }
            .encode(),
        ),
        (
            "a cursor naming another range than the request",
            FragmentCursor {
                start_millis: minted.start_millis + 1,
                ..minted.clone()
            }
            .encode(),
        ),
        (
            "a cursor naming the other timestamp field",
            FragmentCursor {
                origin: TimestampOrigin::Server,
                ..minted.clone()
            }
            .encode(),
        ),
    ]
}

/// One paginated read's walk: its name, the path it is asked at, the request that
/// opens the walk, and the cursor that walk's own first page hands out.
struct Walk {
    operation: &'static str,
    path: &'static str,
    first: serde_json::Value,
    minted: FragmentCursor,
}

/// RULE: a well-formed `NextToken` that names no page of the requested operation's
/// own walk is refused HTTP 400 `InvalidArgumentException` with one fixed sentence,
/// in every paginated read of this plane — while the token that read ISSUED resumes
/// the walk it was issued for.
///
/// The rows differ along what the rule generalises over: which paginated operation is
/// asked (a fragment listing and a page of sampled images), and how the token fails
/// to be one of that operation's own — text that decodes to no cursor, a cursor of
/// the other operation's result set, one carrying a member its scope never mints, and
/// ones naming another stream, another range or the other timestamp field.
#[tokio::test]
async fn an_unissued_pagination_token_is_refused_with_one_sentence() {
    let harness = harness();
    let listing_selector = serde_json::json!({
        "FragmentSelectorType": TimestampOrigin::Producer.as_str(),
        "TimestampRange": {
            "StartTimestamp": T0_SECS,
            "EndTimestamp": T0_SECS + 1_000,
        },
    });
    let listing_first = serde_json::json!({
        "StreamName": STREAM,
        "MaxResults": 1,
        "FragmentSelector": listing_selector,
    });
    let images_from = producer_secs(0);
    let images_first = serde_json::json!({
        "StreamName": IMAGES_STREAM,
        "ImageSelectorType": TimestampOrigin::Producer.as_str(),
        "StartTimestamp": images_from,
        "EndTimestamp": images_from + 1,
        "SamplingInterval": SAMPLING_INTERVAL_MILLIS,
        "MaxResults": 1,
        "Format": "JPEG",
    });
    let walks: [Walk; 2] = [
        Walk {
            operation: "ListFragments",
            path: "/listFragments",
            first: listing_first,
            minted: FragmentCursor {
                scope: CursorScope::FragmentListing,
                stream_name: STREAM.to_string(),
                origin: TimestampOrigin::Producer,
                start_millis: T0_SECS * 1000,
                end_millis: (T0_SECS + 1_000) * 1000,
                offset: 1,
                interval_millis: None,
            },
        },
        Walk {
            operation: "GetImages",
            path: "/getImages",
            first: images_first,
            minted: FragmentCursor {
                scope: CursorScope::ImagePage,
                stream_name: IMAGES_STREAM.to_string(),
                origin: TimestampOrigin::Producer,
                start_millis: images_from * 1000,
                end_millis: (images_from + 1) * 1000,
                offset: 1,
                interval_millis: Some(SAMPLING_INTERVAL_MILLIS),
            },
        },
    ];

    for Walk {
        operation,
        path,
        first,
        minted,
    } in walks
    {
        // The walk's own first page, and the token it hands out: the issued/unissued
        // distinction is only a distinction if the issued one resumes.
        let response = harness.post(path, &first).await;
        assert_eq!(
            response.status().as_u16(),
            200,
            "case {operation} first page: expected HTTP 200, got {} with body {:?}",
            response.status(),
            String::from_utf8_lossy(response.body())
        );
        let issued = body_json(&response)["NextToken"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            issued,
            minted.encode(),
            "case {operation} first page: expected the cursor of the next page, got {issued:?}"
        );
        let resumed = harness
            .post(
                path,
                &with_members(&first, &serde_json::json!({ "NextToken": issued.clone() })),
            )
            .await;
        assert_eq!(
            resumed.status().as_u16(),
            200,
            "case {operation} issued token: expected the walk to resume, got {} with body {:?}",
            resumed.status(),
            String::from_utf8_lossy(resumed.body())
        );

        for (form, token) in unissued_tokens(&minted) {
            let case = format!("{operation} with {form}");
            assert_ne!(
                token, issued,
                "case {case:?}: the row must differ from the token this walk issued"
            );
            let response = harness
                .post(
                    path,
                    &with_members(&first, &serde_json::json!({ "NextToken": token.clone() })),
                )
                .await;
            assert_eq!(
                response.status().as_u16(),
                400,
                "case {case:?}: expected HTTP 400, got {} with body {:?}",
                response.status(),
                String::from_utf8_lossy(response.body())
            );
            let (code, message) = reported(&response);
            assert_eq!(
                code, INVALID_ARGUMENT,
                "case {case:?}: expected {INVALID_ARGUMENT}, got {code:?}"
            );
            assert_eq!(
                message, INVALID_TOKEN,
                "case {case:?}: expected {INVALID_TOKEN:?}, got {message:?}"
            );
            assert!(
                !message.contains(&token) && !message.contains("NextToken"),
                "case {case:?}: the sentence carries nothing of the request, but {message:?} does"
            );
        }
    }
}
