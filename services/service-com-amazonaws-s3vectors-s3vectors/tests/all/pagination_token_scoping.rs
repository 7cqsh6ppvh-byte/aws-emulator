// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH walk a pagination token names, served over the real
//! `restJson1` wire through the router production uses.
//!
//! THE RULE: a `nextToken` is this service's own handle on a position in ONE paged walk —
//! the operation that minted it over the collection it was walking, narrowed and
//! partitioned as that call asked. A paged read resumes only from a token it minted for
//! that very walk; a token another listing or query of this service minted, and a value
//! nothing minted at all, name no position and are refused with HTTP 400
//! `ValidationException` whose whole message is the service's fixed sentence for that
//! error class. A refusal costs the issuing walk nothing: its own token still resumes it.
//!
//! The rows span what the rule generalises over: every paginated operation of the service
//! (`ListVectors`, `QueryVectors`, `ListIndexes`, `ListVectorBuckets`), each part of a walk
//! a token is bound to (the bucket, the index, the segment partition, the prefix), and the
//! ways a value can fail to be a token this service minted (a bare record key, a number, a
//! hand-written base64 word, a truncated token, an edited token).

use serde_json::{json, Value};
use service_com_amazonaws_s3vectors_s3vectors::state::QUERY_RESULTS_PER_PAGE;
use smithy_server_runtime::MultiServiceRouter;

use crate::vector_lifecycle::{
    call, call_reporting_errortype, error_code, field_list, keys_of, message_of, ok, router,
};

/// The sentence the service answers for a token it did not mint, which has no variable
/// part: the rejected token is not echoed and no cursor form is disclosed.
const INVALID_PAGE_TOKEN: &str = "Invalid page token";

const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The bucket the issuing and the sibling walks live in.
const BUCKET: &str = "token-alpha";

/// A second bucket holding an index of the SAME name, so a token can cross buckets as
/// well as indexes.
const OTHER_BUCKET: &str = "token-beta";

/// The index whose tokens are the ones under test.
const ISSUER: &str = "issuer-idx";

/// A sibling of [`ISSUER`] in the same bucket, holding the same vector keys — so a token
/// read against it would name a real position if the token were read as a bare key cursor.
const SIBLING: &str = "sibling-idx";

/// A second index sharing [`ISSUER`]'s prefix, so a prefix-narrowed `ListIndexes` has more
/// than one page.
const ISSUER_PREFIXED: &str = "issuer-idx-b";

/// The index a query is paged over: it holds more results than one `QueryVectors` response
/// carries, which is what makes that query mint a token at all.
const DEEP: &str = "deep-idx";

/// The vector keys each of the small indexes holds.
fn seeded_keys() -> Vec<String> {
    (0..4).map(|n| format!("k{n}")).collect()
}

/// How many vectors [`DEEP`] holds: one more than a query page carries.
fn deep_count() -> usize {
    QUERY_RESULTS_PER_PAGE + 1
}

/// The key of the vector at distance `index + 1` from the query vector, zero-padded so the
/// keys' own order is the distance order.
fn deep_key(index: usize) -> String {
    format!("d{index:04}")
}

/// Two buckets, four indexes and the vectors they hold:
///
/// * `token-alpha` with `issuer-idx`, `issuer-idx-b`, `sibling-idx` and `deep-idx`,
/// * `token-beta` with an `issuer-idx` of its own.
async fn fixture() -> MultiServiceRouter {
    let router = router();
    for bucket in [BUCKET, OTHER_BUCKET] {
        ok(
            &router,
            "CreateVectorBucket",
            &json!({ "vectorBucketName": bucket }),
        )
        .await;
    }
    for (bucket, index, dimension) in [
        (BUCKET, ISSUER, 2),
        (BUCKET, ISSUER_PREFIXED, 2),
        (BUCKET, SIBLING, 2),
        (BUCKET, DEEP, 1),
        (OTHER_BUCKET, ISSUER, 2),
    ] {
        ok(
            &router,
            "CreateIndex",
            &json!({
                "vectorBucketName": bucket,
                "indexName": index,
                "dataType": "float32",
                "dimension": dimension,
                "distanceMetric": "euclidean",
            }),
        )
        .await;
    }
    // The same keys in every small index, so no refusal below can be explained by the key
    // the token carries being absent from the index it was replayed against.
    for (bucket, index) in [
        (BUCKET, ISSUER),
        (BUCKET, SIBLING),
        (OTHER_BUCKET, ISSUER),
    ] {
        ok(
            &router,
            "PutVectors",
            &json!({
                "vectorBucketName": bucket,
                "indexName": index,
                "vectors": seeded_keys()
                    .iter()
                    .map(|key| json!({ "key": key, "data": { "float32": [1.0, 0.0] } }))
                    .collect::<Vec<Value>>(),
            }),
        )
        .await;
    }
    ok(
        &router,
        "PutVectors",
        &json!({
            "vectorBucketName": BUCKET,
            "indexName": DEEP,
            "vectors": (0..deep_count())
                .map(|index| json!({
                    "key": deep_key(index),
                    "data": { "float32": [(index + 1) as f32] },
                }))
                .collect::<Vec<Value>>(),
        }),
    )
    .await;
    router
}

/// `request` with `nextToken` set.
fn resuming(request: &Value, token: &str) -> Value {
    let mut request = request.clone();
    request["nextToken"] = json!(token);
    request
}

/// The token `operation` mints for `request`, which must carry one.
async fn minted(router: &MultiServiceRouter, case: &str, operation: &str, request: &Value) -> String {
    let body = ok(router, operation, request).await;
    body["nextToken"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: {operation} must mint a token while records are left, got {body}")
        })
        .to_string()
}

/// Assert one refusal: the modelled 400, the error code on the wire and in the body, the
/// fixed sentence as the WHOLE message, and nothing of the rejected token anywhere in it.
async fn refused(router: &MultiServiceRouter, case: &str, operation: &str, request: &Value, token: &str) {
    let (status, errortype, body) = call_reporting_errortype(
        router,
        "POST",
        &format!("/{operation}"),
        Some(&resuming(request, token)),
    )
    .await;
    assert_eq!(
        (
            status,
            error_code(&body).as_str(),
            errortype.as_deref(),
            message_of(&body).as_str()
        ),
        (
            400,
            VALIDATION_EXCEPTION,
            Some(VALIDATION_EXCEPTION),
            INVALID_PAGE_TOKEN
        ),
        "case {case:?}: {operation} must refuse a token it did not mint, got {status} {body}"
    );
    assert_eq!(
        field_list(&body),
        Vec::new(),
        "case {case:?}: a sentence naming no member has no fieldList, got {body}"
    );
    assert!(
        !body.to_string().contains(token),
        "case {case:?}: the rejected token {token:?} must not be echoed, got {body}"
    );
}

/// The request that walks the issuing index one vector at a time.
fn issuer_listing() -> Value {
    json!({ "vectorBucketName": BUCKET, "indexName": ISSUER, "maxResults": 1 })
}

/// The query that pages the deep index.
fn deep_query() -> Value {
    json!({
        "vectorBucketName": BUCKET,
        "indexName": DEEP,
        "topK": QUERY_RESULTS_PER_PAGE + 1,
        "queryVector": { "float32": [0.0] },
    })
}

/// One row: a walk that mints a token, and ANOTHER walk of the same operation that must
/// refuse it.
struct Crossed {
    case: &'static str,
    operation: &'static str,
    minting: Value,
    reading: Value,
}

/// The rows: every paginated operation, crossed along each part of a walk its token is
/// bound to.
fn crossed() -> Vec<Crossed> {
    vec![
        Crossed {
            case: "a sibling index of the same bucket",
            operation: "ListVectors",
            minting: issuer_listing(),
            reading: json!({ "vectorBucketName": BUCKET, "indexName": SIBLING, "maxResults": 1 }),
        },
        Crossed {
            case: "the same index name in another bucket",
            operation: "ListVectors",
            minting: issuer_listing(),
            reading: json!({
                "vectorBucketName": OTHER_BUCKET,
                "indexName": ISSUER,
                "maxResults": 1,
            }),
        },
        Crossed {
            case: "the same index addressed by ARN",
            operation: "ListVectors",
            minting: issuer_listing(),
            reading: json!({
                "indexArn": crate::vector_lifecycle::expected_index_arn(BUCKET, SIBLING),
                "maxResults": 1,
            }),
        },
        Crossed {
            case: "another segment of the same parallel walk",
            operation: "ListVectors",
            minting: json!({
                "vectorBucketName": BUCKET,
                "indexName": ISSUER,
                "maxResults": 1,
                "segmentCount": 2,
                "segmentIndex": 0,
            }),
            reading: json!({
                "vectorBucketName": BUCKET,
                "indexName": ISSUER,
                "maxResults": 1,
                "segmentCount": 2,
                "segmentIndex": 1,
            }),
        },
        Crossed {
            case: "a segmented walk resuming a sequential one's token",
            operation: "ListVectors",
            minting: issuer_listing(),
            reading: json!({
                "vectorBucketName": BUCKET,
                "indexName": ISSUER,
                "maxResults": 1,
                "segmentCount": 2,
                "segmentIndex": 0,
            }),
        },
        Crossed {
            case: "a query over another index of the same bucket",
            operation: "QueryVectors",
            minting: deep_query(),
            reading: json!({
                "vectorBucketName": BUCKET,
                "indexName": SIBLING,
                "topK": 10,
                "queryVector": { "float32": [1.0, 0.0] },
            }),
        },
        Crossed {
            case: "another bucket's index list",
            operation: "ListIndexes",
            minting: json!({ "vectorBucketName": BUCKET, "maxResults": 1 }),
            reading: json!({ "vectorBucketName": OTHER_BUCKET, "maxResults": 1 }),
        },
        Crossed {
            case: "the same index list, no longer narrowed by the prefix",
            operation: "ListIndexes",
            minting: json!({ "vectorBucketName": BUCKET, "maxResults": 1, "prefix": "issuer" }),
            reading: json!({ "vectorBucketName": BUCKET, "maxResults": 1 }),
        },
        Crossed {
            case: "the bucket list, no longer narrowed by the prefix",
            operation: "ListVectorBuckets",
            minting: json!({ "maxResults": 1, "prefix": "token" }),
            reading: json!({ "maxResults": 1 }),
        },
        Crossed {
            case: "the bucket list narrowed by another prefix",
            operation: "ListVectorBuckets",
            minting: json!({ "maxResults": 1 }),
            reading: json!({ "maxResults": 1, "prefix": "token" }),
        },
    ]
}

/// A token one walk minted names no position in another walk of the same operation: every
/// row is refused with the service's fixed sentence.
#[tokio::test]
async fn a_token_another_walk_minted_is_refused_by_every_paged_read() {
    let router = fixture().await;
    for row in crossed() {
        let Crossed {
            case,
            operation,
            minting,
            reading,
        } = row;
        let token = minted(&router, case, operation, &minting).await;
        refused(&router, case, operation, &reading, &token).await;
    }
}

/// A value this service never minted is refused by every paged read, whatever shape it
/// has. The rows differ along how the value fails to be a token.
#[tokio::test]
async fn a_value_nothing_minted_is_refused_by_every_paged_read() {
    let router = fixture().await;
    let real = minted(&router, "the issuing walk", "ListVectors", &issuer_listing()).await;
    let truncated = real[..real.len() / 2].to_string();
    let edited = {
        let mut edited = real.clone();
        // One character of the token's own alphabet, in place of its last: a token a
        // client corrupted in transit or in a cache.
        let last = edited.pop().unwrap_or('A');
        edited.push(if last == 'A' { 'B' } else { 'A' });
        edited
    };
    let forms: Vec<(&str, String)> = vec![
        ("a bare record key", "k0".to_string()),
        ("a bare number", "7".to_string()),
        (
            "a hand-written base64 word",
            "cGFnZS10d28tb2YtYS1xdWVyeS1uZXZlci1ydW4=".to_string(),
        ),
        ("a value outside any token alphabet", "*not a token*".to_string()),
        ("a one-character value", "-".to_string()),
        ("a truncated token", truncated),
        ("a token edited in its last character", edited),
    ];
    // Each paginated operation, with the smallest request that reaches its token decode.
    let reads: Vec<(&str, Value)> = vec![
        ("ListVectors", issuer_listing()),
        ("QueryVectors", deep_query()),
        (
            "ListIndexes",
            json!({ "vectorBucketName": BUCKET, "maxResults": 1 }),
        ),
        ("ListVectorBuckets", json!({ "maxResults": 1 })),
    ];
    for (operation, request) in &reads {
        for (form, token) in &forms {
            let case = format!("{operation}: {form}");
            refused(&router, &case, operation, request, token).await;
        }
    }
}

/// A refusal costs the issuing walk nothing: the token it minted still resumes it, before
/// and after another walk rejected the same token, and draining the walk reports every
/// record exactly once in stored order.
#[tokio::test]
async fn the_issuing_walk_still_resumes_from_its_own_token_after_a_refusal() {
    let router = fixture().await;
    let expected = seeded_keys();
    for page_size in [1_usize, 2, 3] {
        let case = format!("maxResults {page_size}");
        let request = json!({
            "vectorBucketName": BUCKET,
            "indexName": ISSUER,
            "maxResults": page_size,
        });
        let mut seen: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        for _ in 0..=expected.len() {
            let page = match token.as_deref() {
                None => ok(&router, "ListVectors", &request).await,
                Some(token) => {
                    // The sibling refuses this very token, and the issuer serves it.
                    refused(
                        &router,
                        &case,
                        "ListVectors",
                        &json!({
                            "vectorBucketName": BUCKET,
                            "indexName": SIBLING,
                            "maxResults": page_size,
                        }),
                        token,
                    )
                    .await;
                    ok(&router, "ListVectors", &resuming(&request, token)).await
                }
            };
            seen.extend(keys_of(&page));
            token = page["nextToken"].as_str().map(str::to_string);
            if token.is_none() {
                break;
            }
        }
        assert_eq!(
            seen, expected,
            "case {case:?}: the issuer's walk must report every key once, got {seen:?}"
        );
        assert!(
            token.is_none(),
            "case {case:?}: the drained walk must carry no nextToken"
        );
    }
}

/// The same for a query: the deep index's own token still resumes its ranking after a
/// sibling index refused it, and the last page carries no further token.
#[tokio::test]
async fn a_query_still_resumes_from_its_own_token_after_a_refusal() {
    let router = fixture().await;
    let token = minted(&router, "the deep query", "QueryVectors", &deep_query()).await;
    refused(
        &router,
        "the deep query's token read by a sibling index",
        "QueryVectors",
        &json!({
            "vectorBucketName": BUCKET,
            "indexName": SIBLING,
            "topK": 10,
            "queryVector": { "float32": [1.0, 0.0] },
        }),
        &token,
    )
    .await;
    let second = ok(&router, "QueryVectors", &resuming(&deep_query(), &token)).await;
    let remaining = keys_of(&second);
    let expected: Vec<String> = (QUERY_RESULTS_PER_PAGE..deep_count()).map(deep_key).collect();
    assert_eq!(
        remaining, expected,
        "the query must resume its own ranking, got {second}"
    );
    assert!(
        second["nextToken"].is_null(),
        "the last page must carry no nextToken, got {second}"
    );
}

/// A token is a handle, not a record: nothing of the walk it was minted for — the records
/// it reported, the index, the bucket, the operation — is readable in it.
#[tokio::test]
async fn a_token_discloses_nothing_of_the_walk_that_minted_it() {
    let router = fixture().await;
    let first = ok(&router, "ListVectors", &issuer_listing()).await;
    let token = first["nextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a token while vectors are left, got {first}"))
        .to_string();
    let mut internals: Vec<String> = keys_of(&first);
    internals.extend([
        BUCKET.to_string(),
        ISSUER.to_string(),
        "ListVectors".to_string(),
    ]);
    for internal in internals {
        assert!(
            !token.contains(&internal),
            "case {internal:?}: must not be readable in the token, got {token:?}"
        );
    }
    // And the token the service hands out is accepted by the walk that minted it, so the
    // opacity costs the client nothing.
    let (status, body) = call(&router, "ListVectors", &resuming(&issuer_listing(), &token)).await;
    assert_eq!(
        status, 200,
        "the minting walk must serve its own token, got {status} {body}"
    );
}
