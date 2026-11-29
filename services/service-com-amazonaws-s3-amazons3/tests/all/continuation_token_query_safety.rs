// SPDX-License-Identifier: CC0-1.0

//! The continuation token a paged listing hands back, as it travels BACK on the wire.
//!
//! RULE under test: a `ContinuationToken` / `NextContinuationToken` is an opaque value the
//! service mints for the caller to hand back on the `continuation-token` query parameter —
//! "you can use this ContinuationToken for the pagination of the list results"
//! (`ListDirectoryBucketsRequest$ContinuationToken`), "an opaque value that Amazon S3
//! understands" (`ListBucketMetricsConfigurationsOutput$NextContinuationToken`) — so a client
//! that returns the value it was given resumes the SAME page in either of the two spellings a
//! query value has on the wire: percent-encoded, as an SDK writes one
//! ([`handed_back_in_query`]), or verbatim. The hex alphabet one of this service's listings
//! writes is inside RFC 3986's unreserved set end to end, so its two hand-backs are the same
//! bytes; the standard base64 the object listings write carries characters a query component
//! reads otherwise, and the service reads the verbatim spelling of those back as the value it
//! handed out (`super::continuation_token_alphabet` states which listing writes which).
//!
//! The rows span what the rule generalises over: WHICH paged listing minted the token, which
//! covers both alphabets this service writes a token in — the OBJECT listing, whose token is
//! base64, and the account's own bucket listing and its directory-bucket listing, whose tokens
//! are lowercase hex — and, per listing, the position the token resumes at and the SPELLING
//! the client hands it back in.
//!
//! Each call goes over the wire through the harness the bucket and object suites own, so what
//! is pinned is the wire document.

use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{create_bucket, router, send_bytes_signed, Answer};
use super::continuation_token_alphabet::{handed_back_in_query, is_standard_base64};
use super::list_buckets::list_buckets;
use super::object_and_tagging_roundtrip::text;
use super::object_storage::{list_objects_v2, listing_of, store_keys};

/// The credential scope a client of the S3 EXPRESS control endpoint presents, which is what
/// tells that endpoint's `GET /` (the directory-bucket listing) from the general purpose
/// endpoint's.
const S3_EXPRESS_AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=emulator-test-key/20260101/us-east-1/s3express/aws4_request, \
     SignedHeaders=host, Signature=not-verified";

/// The host the S3 Express control endpoint is addressed as — "the HTTP Host header syntax is
/// `s3express-control.region.amazonaws.com`" (`ListDirectoryBuckets`).
const S3_EXPRESS_CONTROL_HOST: &str = "s3express-control.us-east-1.amazonaws.com";

/// The zone the directory buckets below are placed in.
const ZONE_ID: &str = "use1-az4";

/// `GET /<query>` on the S3 Express control endpoint — `ListDirectoryBuckets`.
async fn list_directory_buckets(router: &MultiServiceRouter, query: &str) -> Answer {
    send_bytes_signed(
        router,
        S3_EXPRESS_AUTHORIZATION,
        "GET",
        S3_EXPRESS_CONTROL_HOST,
        &format!("/{query}"),
        &[],
        b"",
    )
    .await
}

/// Whether every character of `token` is one a URI query component carries unchanged: RFC
/// 3986's unreserved set, `A-Za-z0-9` with `-`, `.`, `_` and `~`.
///
/// `pub(crate)`: the suite that holds the DIRECTORY-bucket listing's token to that set
/// ([`super::directory_bucket_listing_token_alphabet`]) reads the rule here rather than
/// keeping a second copy of it.
pub(crate) fn is_unreserved(token: &str) -> bool {
    !token.is_empty()
        && token.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '.' | '_' | '~')
        })
}

/// Whether `token` is written in one of the two alphabets this service writes a token in:
/// lowercase hex, or base64's standard alphabet with its padding.
fn is_a_published_alphabet(token: &str) -> bool {
    is_standard_base64(token)
        || (!token.is_empty()
            && token
                .chars()
                .all(|character| matches!(character, '0'..='9' | 'a'..='f')))
}

/// Assert the rule about the token ITSELF: it is written in one of the two alphabets this
/// service publishes, and a client that percent-encodes it as a query value hands back the
/// same value — the encoding is reversible, so the service sees the characters it wrote.
fn assert_a_published_alphabet(case: &str, token: &str) {
    assert!(
        is_a_published_alphabet(token),
        "case {case:?}: a continuation token is written in one of the two published alphabets, \
         got {token:?}"
    );
    assert_travels_unchanged(case, token);
}

/// Assert the rule that holds for a token of EITHER alphabet: percent-encoding it as a client
/// encodes a query value and decoding that again is the value the listing handed out, so the
/// hand-back names the cursor the service minted.
fn assert_travels_unchanged(case: &str, token: &str) {
    let encoded = handed_back_in_query(token);
    let decoded = percent_encoding::percent_decode_str(&encoded)
        .decode_utf8()
        .unwrap_or_else(|error| {
            panic!("case {case:?}: the encoded hand-back must be UTF-8, got {error}")
        });
    assert_eq!(
        decoded, token,
        "case {case:?}: the encoded hand-back must decode to the value the listing handed \
         out, got {encoded:?} for {token:?}"
    );
}

/// RULE on the DIRECTORY-bucket listing: its token is written in a published alphabet and
/// resumes the account's listing where the page stopped, handed back the way a client puts a
/// query value on the wire. Which alphabet that is, and that either hand-back of it resumes
/// the same page, is `super::directory_bucket_listing_token_alphabet`'s rule.
#[tokio::test]
async fn the_directory_bucket_listing_token_travels_unchanged_and_resumes_the_listing() {
    let router = router();
    // Two buckets, so one page of one bucket leaves a second page to resume; the names are
    // directory-bucket names (`<base>--<az-id>--x-s3`) and are created as such.
    let names = [
        format!("tokensafe-a--{ZONE_ID}--x-s3"),
        format!("tokensafe-b--{ZONE_ID}--x-s3"),
    ];
    for name in &names {
        super::directory_bucket_sessions_and_appends::directory_bucket(&router, name, ZONE_ID)
            .await;
    }

    // One bucket per page, so each page hands back the cursor for the next.
    let mut resumed_names: Vec<String> = Vec::new();
    let mut query = "?max-directory-buckets=1".to_string();
    for page_number in 1..=names.len() {
        let case = format!("page {page_number} of the directory-bucket listing");
        let page = list_directory_buckets(&router, &query).await;
        assert_eq!(
            page.status,
            200,
            "case {case:?}: expected HTTP 200, got {} with body {:?}",
            page.status,
            text(&page)
        );
        resumed_names.extend(page.elements("Name"));
        let token = page
            .element("ContinuationToken")
            .filter(|token| !token.is_empty());
        match token {
            Some(token) => {
                assert_a_published_alphabet(&case, &token);
                // Handed back the way a client puts a query value on the wire: the characters
                // a query component reads otherwise percent-encoded, everything else as it was
                // given.
                query = format!(
                    "?max-directory-buckets=1&continuation-token={}",
                    handed_back_in_query(&token)
                );
            }
            None => {
                assert_eq!(
                    page_number,
                    names.len(),
                    "case {case:?}: only the last page owes no cursor, got body {:?}",
                    text(&page)
                );
            }
        }
    }
    assert_eq!(
        resumed_names, names,
        "paging one bucket at a time must report every directory bucket exactly once, got \
         {resumed_names:?}"
    );
}

/// RULE on the OBJECT listing, whose token is the base64 one: the value handed back resumes
/// the listing in EITHER spelling a client puts a query value on the wire in — percent-encoded
/// as an SDK writes it, and verbatim.
#[tokio::test]
async fn the_object_listing_token_travels_unchanged_and_resumes_the_listing() {
    let router = router();
    let bucket_name = "token-query-safety-objects";
    create_bucket(&router, bucket_name, None, None).await;
    // Keys of three lengths, so the token is minted at each of base64's padding classes and
    // the rule is not read back at one alignment alone.
    let keys = ["a", "beta.txt", "media/2024/april.jpg"];
    store_keys(&router, bucket_name, &keys).await;

    // The two spellings a client hands a query value back in, alternating down the pages so
    // each of them resumes a page of this listing.
    type HandBack = (&'static str, fn(&str) -> String);
    let spellings: [HandBack; 2] = [
        ("percent-encoded", |token| handed_back_in_query(token)),
        ("verbatim", |token| token.to_string()),
    ];

    let mut listed: Vec<String> = Vec::new();
    let mut query = "&max-keys=1".to_string();
    for page_number in 1..=keys.len() {
        let (spelling, hand_back) = spellings[page_number % spellings.len()];
        let case = format!("page {page_number} of the object listing, handed back {spelling}");
        let page = list_objects_v2(&router, bucket_name, &query).await;
        assert_eq!(
            page.status,
            200,
            "case {case:?}: expected HTTP 200, got {} with body {:?}",
            page.status,
            text(&page)
        );
        let listing = listing_of(&page);
        listed.extend(listing.keys());
        let token = listing.field("NextContinuationToken");
        if token.is_empty() {
            assert_eq!(
                page_number,
                keys.len(),
                "case {case:?}: only the last page owes no cursor, got body {:?}",
                text(&page)
            );
            continue;
        }
        assert_a_published_alphabet(&case, &token);
        query = format!("&max-keys=1&continuation-token={}", hand_back(&token));
    }
    let mut expected: Vec<String> = keys.iter().map(|key| (*key).to_string()).collect();
    expected.sort();
    assert_eq!(
        listed, expected,
        "paging one key at a time must report every key exactly once, in order, got {listed:?}"
    );
}

/// RULE on the listing whose token is written in the OTHER alphabet: the account's own bucket
/// listing hands back a hex token, which is inside RFC 3986's unreserved set — so the encoded
/// hand-back and the verbatim one are the same bytes, and both resume the listing.
#[tokio::test]
async fn the_bucket_listing_token_travels_unchanged_and_resumes_the_account() {
    let router = router();
    let names = ["token-safety-a", "token-safety-b"];
    for name in names {
        create_bucket(&router, name, None, None).await;
    }

    let case = "the account's buckets, one per page";
    let first = list_buckets(&router, "&max-buckets=1").await;
    assert_eq!(
        first.status,
        200,
        "case {case:?}: expected HTTP 200, got {} with body {:?}",
        first.status,
        text(&first)
    );
    let token = first
        .element("ContinuationToken")
        .filter(|token| !token.is_empty())
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: a truncated page hands back a cursor, got body {:?}",
                text(&first)
            )
        });
    assert_travels_unchanged(case, &token);
    assert!(
        is_unreserved(&token),
        "case {case:?}: a hex token is written in the characters a query component carries \
         unchanged, got {token:?}"
    );

    // Handed back VERBATIM: a hex token needs no encoding at all.
    let resumed = list_buckets(&router, &format!("&max-buckets=1&continuation-token={token}")).await;
    assert_eq!(
        resumed.status,
        200,
        "case {case:?}: the value the listing handed back resumes it, got {} with body {:?}",
        resumed.status,
        text(&resumed)
    );
    assert_eq!(
        resumed.elements("Name"),
        vec![names[1].to_string()],
        "case {case:?}: the resumed page reports the bucket the first page left, got {:?}",
        resumed.elements("Name")
    );
}
