// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `UpdateIndexMode`, served over the real `restJson1` wire through
//! the router production uses.
//!
//! The rule under test: the operation assigns the `IndexMode` a request names to the ONE
//! vector index the request addresses — reported by every later read of that index, and
//! by nothing else: not the bucket's default, not another index — and the mode it will
//! accept is decided by the creation time of the vector bucket that index lives in.
//! `ENHANCED` is open to every vector index; `CLASSIC` only to an index whose bucket was
//! created before the date the model publishes, and a request for it anywhere else is
//! refused as invalid with nothing changed.
//!
//! The rows differ along what the rule generalises over: which mode is asked for, which
//! of the two selector forms addresses the index, the mode the index already carries, and
//! where the bucket's creation time falls against the published date — on both sides of
//! it and on the instant itself.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_s3vectors_s3vectors::state::service_state;
use smithy_server_runtime::MultiServiceRouter;

use crate::vector_lifecycle::{
    call, error_code, expected_bucket_arn, expected_index_arn, field_list, message_of, ok,
};

/// Every value of the model's `IndexMode` enum, from
/// `smithy_query(query="shape",shape="IndexMode")`: `CLASSIC` and `ENHANCED`.
const EVERY_MODE: [&str; 2] = ["CLASSIC", "ENHANCED"];

/// The mode a vector index carries before anything updates it: the one its bucket's
/// default assigns it at create. Spelled out so this suite pins the value a client sees
/// rather than restating the implementation's own constant.
const SERVICE_ASSIGNED_MODE: &str = "ENHANCED";

/// 2026-09-30T00:00:00Z as a Unix timestamp — the date `UpdateIndexModeInput$indexMode`
/// publishes for `CLASSIC`
/// (`smithy_query(query="doc",shape="UpdateIndexModeInput",member="indexMode")`: "you can
/// specify `CLASSIC` only for a vector index in a vector bucket created before September
/// 30, 2026"). Written out here, from that sentence, so the rows pin the boundary a
/// client sees.
const CUTOFF_UNIX_SECONDS: u64 = 1_790_726_400;

/// [`CUTOFF_UNIX_SECONDS`] as an instant.
fn cutoff() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(CUTOFF_UNIX_SECONDS)
}

/// The sentence the service words a refusal of `CLASSIC` with, for a vector index whose
/// bucket does not support that mode: the message a client reads, written out here rather
/// than taken from the crate so the suite pins what goes over the wire.
const CLASSIC_REFUSAL: &str = "indexMode cannot be set to CLASSIC because the vector bucket \
does not support CLASSIC mode";

/// The production router with this one service mounted, and the engine it stores into, so
/// a case can state the creation time a bucket was recorded with.
fn router_with_engine() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_s3vectors_s3vectors::EmulatedService::new(Arc::clone(&engine)),
    );
    (router, engine)
}

/// Record that the vector bucket `bucket` was created at `created`.
///
/// A bucket this emulator creates carries the instant its create ran, so a case on the
/// far side of a published date states the creation time directly — the same field
/// `GetVectorBucket` reports as `creationTime`. Nothing else about the bucket changes,
/// and no clock is waited on.
fn given_bucket_created_at(
    engine: &Arc<engine::InMemoryEngine>,
    bucket: &str,
    created: SystemTime,
) {
    let state = service_state(&**engine).expect("the S3 Vectors store");
    let mut store = state.lock();
    store
        .buckets
        .get_mut(bucket)
        .unwrap_or_else(|| panic!("the fixture must have created the bucket {bucket:?}"))
        .creation_time = created;
}

/// A CreateIndex request for `index` in `bucket`, in the smallest form the model takes.
fn index_request(bucket: &str, index: &str) -> Value {
    json!({
        "vectorBucketName": bucket,
        "indexName": index,
        "dataType": "float32",
        "dimension": 4,
        "distanceMetric": "cosine",
    })
}

/// A router holding `bucket` with one index per name in `indexes`, and the engine behind
/// it.
async fn fixture(
    bucket: &str,
    indexes: &[&str],
) -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let (router, engine) = router_with_engine();
    ok(
        &router,
        "CreateVectorBucket",
        &json!({ "vectorBucketName": bucket }),
    )
    .await;
    for index in indexes {
        ok(&router, "CreateIndex", &index_request(bucket, index)).await;
    }
    (router, engine)
}

/// The `indexMode` GetIndex reports for the index `bucket`/`index`. Panics when the
/// member is absent: a client reading back the mode it just assigned must find one.
async fn reported_index_mode(router: &MultiServiceRouter, bucket: &str, index: &str) -> String {
    let body = ok(
        router,
        "GetIndex",
        &json!({ "vectorBucketName": bucket, "indexName": index }),
    )
    .await;
    body["index"]["indexMode"]
        .as_str()
        .unwrap_or_else(|| panic!("GetIndex must report an indexMode string, got {body}"))
        .to_string()
}

/// The `defaultIndexMode` GetVectorBucket reports for `bucket`.
async fn reported_default_mode(router: &MultiServiceRouter, bucket: &str) -> String {
    let body = ok(
        router,
        "GetVectorBucket",
        &json!({ "vectorBucketName": bucket }),
    )
    .await;
    body["vectorBucket"]["defaultIndexMode"]
        .as_str()
        .unwrap_or_else(|| panic!("GetVectorBucket must report a defaultIndexMode, got {body}"))
        .to_string()
}

/// The `creationTime` GetVectorBucket reports for `bucket`, as an instant: the service's
/// own record of when it created the bucket, which is what the published date is weighed
/// against.
async fn reported_creation_time(router: &MultiServiceRouter, bucket: &str) -> SystemTime {
    let body = ok(
        router,
        "GetVectorBucket",
        &json!({ "vectorBucketName": bucket }),
    )
    .await;
    let seconds = body["vectorBucket"]["creationTime"]
        .as_f64()
        .unwrap_or_else(|| panic!("GetVectorBucket must report a creationTime, got {body}"));
    assert!(
        seconds >= 0.0,
        "GetVectorBucket must report a creationTime at or after the epoch, got {seconds}"
    );
    SystemTime::UNIX_EPOCH + Duration::from_secs_f64(seconds)
}

/// Whichever mode is not `mode`, so a row can ask for a change rather than a restatement.
fn other_mode(mode: &str) -> &'static str {
    if mode == "CLASSIC" {
        "ENHANCED"
    } else {
        "CLASSIC"
    }
}

/// The update is assigned to the index the request addresses, through either selector
/// form, and leaves every other mode in the account alone.
///
/// The bucket predates the published date, so both values of the enum are open to its
/// indexes and the rows cover the whole enum: each mode is assigned over the mode the
/// service assigned at create, then over the other value, then re-stated — the operation
/// is `@idempotent`, so the restatement must answer the same way.
#[tokio::test]
async fn an_update_assigns_the_mode_to_the_index_it_addresses_and_to_nothing_else() {
    for mode in EVERY_MODE {
        let bucket = format!("mode-update-{}", mode.to_lowercase());
        let (router, engine) = fixture(&bucket, &["idx-target", "idx-other"]).await;
        given_bucket_created_at(&engine, &bucket, cutoff() - Duration::from_secs(86_400));

        for (case, selector) in [
            (
                "by the name pair",
                json!({ "vectorBucketName": bucket, "indexName": "idx-target" }),
            ),
            (
                "by the index ARN",
                json!({ "indexArn": expected_index_arn(&bucket, "idx-target") }),
            ),
        ] {
            // Over whatever the index carries now: the first pass starts from the mode
            // the service assigned at create, the second from the other value.
            let mut request = selector.clone();
            request["indexMode"] = json!(other_mode(mode));
            let body = ok(&router, "UpdateIndexMode", &request).await;
            assert_eq!(
                body,
                json!({}),
                "case {case:?} {mode:?}: the output models no members, got {body}"
            );

            let mut request = selector.clone();
            request["indexMode"] = json!(mode);
            ok(&router, "UpdateIndexMode", &request).await;
            let reported = reported_index_mode(&router, &bucket, "idx-target").await;
            assert_eq!(
                reported, mode,
                "case {case:?} {mode:?}: the index must report the mode just assigned, \
                 got {reported:?}"
            );

            // `@idempotent`: the same request again leaves the same mode.
            ok(&router, "UpdateIndexMode", &request).await;
            let repeated = reported_index_mode(&router, &bucket, "idx-target").await;
            assert_eq!(
                repeated, mode,
                "case {case:?} {mode:?}: a repeated update must leave the same mode, \
                 got {repeated:?}"
            );

            // "This operation doesn't change the default index mode of the vector bucket
            // or the mode of other vector indexes."
            let other = reported_index_mode(&router, &bucket, "idx-other").await;
            let default = reported_default_mode(&router, &bucket).await;
            assert_eq!(
                (other.as_str(), default.as_str()),
                (SERVICE_ASSIGNED_MODE, SERVICE_ASSIGNED_MODE),
                "case {case:?} {mode:?}: another index and the bucket's default must be \
                 untouched, got {other:?} and {default:?}"
            );
        }
    }
}

/// `CLASSIC` is open exactly to a vector index whose bucket was created BEFORE the
/// published date, and `ENHANCED` to every vector index whatever that date says.
///
/// The rows walk the boundary: a day before it, the second before it, the instant itself,
/// the second after it and a day after it. A refusal is the modelled 400
/// `ValidationException`, names the input member it is about, and leaves the index on the
/// mode it already carried.
#[tokio::test]
async fn classic_is_open_exactly_to_an_index_whose_bucket_predates_the_published_date() {
    let rows: Vec<(&str, SystemTime, bool)> = vec![
        (
            "a bucket created a day before the published date",
            cutoff() - Duration::from_secs(86_400),
            true,
        ),
        (
            "a bucket created the second before the published date",
            cutoff() - Duration::from_secs(1),
            true,
        ),
        (
            "a bucket created at the published date itself, which is not before it",
            cutoff(),
            false,
        ),
        (
            "a bucket created the second after the published date",
            cutoff() + Duration::from_secs(1),
            false,
        ),
        (
            "a bucket created a day after the published date",
            cutoff() + Duration::from_secs(86_400),
            false,
        ),
    ];

    for (row, (case, created, classic_open)) in rows.into_iter().enumerate() {
        let bucket = format!("mode-cutoff-{row}");
        let (router, engine) = fixture(&bucket, &["idx-cutoff"]).await;
        given_bucket_created_at(&engine, &bucket, created);

        // ENHANCED is open to every vector index, whichever side of the date the bucket
        // falls on.
        ok(
            &router,
            "UpdateIndexMode",
            &json!({ "vectorBucketName": bucket, "indexName": "idx-cutoff",
                     "indexMode": "ENHANCED" }),
        )
        .await;
        let reported = reported_index_mode(&router, &bucket, "idx-cutoff").await;
        assert_eq!(
            reported, "ENHANCED",
            "case {case:?}: ENHANCED must be accepted for any vector index, got {reported:?}"
        );

        let (status, body) = call(
            &router,
            "UpdateIndexMode",
            &json!({ "vectorBucketName": bucket, "indexName": "idx-cutoff",
                     "indexMode": "CLASSIC" }),
        )
        .await;
        if classic_open {
            assert_eq!(
                (status, error_code(&body).as_str()),
                (200, ""),
                "case {case:?}: CLASSIC must be accepted, got {status} {body}"
            );
            let reported = reported_index_mode(&router, &bucket, "idx-cutoff").await;
            assert_eq!(
                reported, "CLASSIC",
                "case {case:?}: the index must report CLASSIC, got {reported:?}"
            );
        } else {
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "ValidationException"),
                "case {case:?}: CLASSIC must be refused as invalid, got {status} {body}"
            );
            let message = message_of(&body);
            assert_eq!(
                message, CLASSIC_REFUSAL,
                "case {case:?}: the refusal must carry the sentence this error class is \
                 worded with, got {message:?}"
            );
            assert_eq!(
                field_list(&body),
                Vec::new(),
                "case {case:?}: a sentence naming the member itself has no fieldList, \
                 got {body}"
            );
            // Nothing changed: the index still carries the mode it had.
            let reported = reported_index_mode(&router, &bucket, "idx-cutoff").await;
            assert_eq!(
                reported, "ENHANCED",
                "case {case:?}: a refused update must leave the mode alone, got {reported:?}"
            );
        }
    }
}

/// A bucket this emulator creates is judged by the creation time it REPORTS, not by
/// anything in the request: whether `CLASSIC` is open to its indexes follows from that
/// recorded instant and the published date, and the refusal when it is not open is the
/// same 400 as for a creation time a case states.
#[tokio::test]
async fn a_bucket_the_service_created_is_judged_by_the_creation_time_it_reports() {
    const BUCKET: &str = "mode-created-now";
    let (router, _engine) = fixture(BUCKET, &["idx-now"]).await;

    let created = reported_creation_time(&router, BUCKET).await;
    let classic_open = created < cutoff();
    let (status, body) = call(
        &router,
        "UpdateIndexMode",
        &json!({ "vectorBucketName": BUCKET, "indexName": "idx-now", "indexMode": "CLASSIC" }),
    )
    .await;
    let expected = if classic_open {
        (200, "")
    } else {
        (400, "ValidationException")
    };
    assert_eq!(
        (status, error_code(&body).as_str()),
        expected,
        "a bucket the service recorded as created at {created:?} must answer CLASSIC with \
         {expected:?}, got {status} {body}"
    );
    let reported = reported_index_mode(&router, BUCKET, "idx-now").await;
    let expected_mode = if classic_open {
        "CLASSIC"
    } else {
        SERVICE_ASSIGNED_MODE
    };
    assert_eq!(
        reported, expected_mode,
        "the index must report {expected_mode:?} after that answer, got {reported:?}"
    );
}

/// An update that cannot resolve the index it addresses is refused the way every other
/// index-addressing operation refuses it — a selector that is not exactly one accepted
/// form, or a name no index could carry, is the modelled 400; an index this account does
/// not hold is the modelled 404 — and no refusal leaves a mode behind.
#[tokio::test]
async fn an_update_refuses_a_target_it_cannot_resolve() {
    const BUCKET: &str = "mode-unresolved";
    let (router, engine) = fixture(BUCKET, &["idx-unresolved"]).await;
    // Before the published date, so no row below is refused for the mode it names.
    given_bucket_created_at(&engine, BUCKET, cutoff() - Duration::from_secs(86_400));

    let cases: Vec<(&str, Value, u16, &str)> = vec![
        (
            "no selector at all",
            json!({ "indexMode": "CLASSIC" }),
            400,
            "ValidationException",
        ),
        (
            "half of the name pair",
            json!({ "vectorBucketName": BUCKET, "indexMode": "CLASSIC" }),
            400,
            "ValidationException",
        ),
        (
            "both accepted selector forms at once",
            json!({ "vectorBucketName": BUCKET, "indexName": "idx-unresolved",
                    "indexArn": expected_index_arn(BUCKET, "idx-unresolved"),
                    "indexMode": "CLASSIC" }),
            400,
            "ValidationException",
        ),
        (
            "a bucket ARN where an index ARN belongs",
            json!({ "indexArn": expected_bucket_arn(BUCKET), "indexMode": "CLASSIC" }),
            400,
            "ValidationException",
        ),
        (
            "an index name no index could carry",
            json!({ "vectorBucketName": BUCKET, "indexName": "Idx_Unresolved",
                    "indexMode": "CLASSIC" }),
            400,
            "ValidationException",
        ),
        (
            "a mode outside the modelled enum",
            json!({ "vectorBucketName": BUCKET, "indexName": "idx-unresolved",
                    "indexMode": "TURBO" }),
            400,
            "ValidationException",
        ),
        (
            "an index this bucket does not hold",
            json!({ "vectorBucketName": BUCKET, "indexName": "idx-absent",
                    "indexMode": "CLASSIC" }),
            404,
            "NotFoundException",
        ),
        (
            "an index of a bucket this account does not hold",
            json!({ "vectorBucketName": "mode-absent-bucket", "indexName": "idx-unresolved",
                    "indexMode": "CLASSIC" }),
            404,
            "NotFoundException",
        ),
    ];

    for (case, request, status, code) in cases {
        let (actual_status, body) = call(&router, "UpdateIndexMode", &request).await;
        assert_eq!(
            (actual_status, error_code(&body).as_str()),
            (status, code),
            "case {case:?}: the update must answer {status} {code}, got {actual_status} {body}"
        );
    }

    let reported = reported_index_mode(&router, BUCKET, "idx-unresolved").await;
    assert_eq!(
        reported, SERVICE_ASSIGNED_MODE,
        "no refused update may change a mode, got {reported:?}"
    );
}

/// The bucket's resource policy decides the call before it changes anything: a statement
/// that denies this operation's IAM action refuses it with the modelled 403 and leaves
/// the mode alone, while a document that denies another action leaves it served.
#[tokio::test]
async fn an_update_a_bucket_policy_denies_is_refused_before_it_changes_anything() {
    const BUCKET: &str = "mode-policy";
    let (router, engine) = fixture(BUCKET, &["idx-policy"]).await;
    given_bucket_created_at(&engine, BUCKET, cutoff() - Duration::from_secs(86_400));

    let request = json!({ "vectorBucketName": BUCKET, "indexName": "idx-policy",
                          "indexMode": "CLASSIC" });
    let deny = |action: &str| {
        json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Deny",
                "Principal": "*",
                "Action": action,
                "Resource": "*",
            }],
        })
        .to_string()
    };

    ok(
        &router,
        "PutVectorBucketPolicy",
        &json!({ "vectorBucketName": BUCKET, "policy": deny("s3vectors:UpdateIndexMode") }),
    )
    .await;
    let (status, body) = call(&router, "UpdateIndexMode", &request).await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (403, "AccessDeniedException"),
        "a denied update must be refused, got {status} {body}"
    );
    let reported = reported_index_mode(&router, BUCKET, "idx-policy").await;
    assert_eq!(
        reported, SERVICE_ASSIGNED_MODE,
        "a denied update must leave the mode alone, got {reported:?}"
    );

    // A deny aimed at another action decides nothing here.
    ok(
        &router,
        "PutVectorBucketPolicy",
        &json!({ "vectorBucketName": BUCKET, "policy": deny("s3vectors:DeleteIndex") }),
    )
    .await;
    ok(&router, "UpdateIndexMode", &request).await;
    let reported = reported_index_mode(&router, BUCKET, "idx-policy").await;
    assert_eq!(
        reported, "CLASSIC",
        "an update no statement denies must be served, got {reported:?}"
    );
}
