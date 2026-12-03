// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `ListRunCaches`.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes. The HTTP harness is the one
//! `private_workflow_runs` owns.
//!
//! The rules under test:
//!
//! * a listing reports the persisted collection: every run cache `CreateRunCache` stored
//!   appears exactly once, in creation order, and a registry holding none is an empty
//!   page rather than a refusal;
//! * every member of a listed item is the one the single stored record carries, so an
//!   item and `GetRunCache` cannot disagree, and the item carries nothing
//!   `RunCacheListItem` does not model;
//! * `maxResults` bounds one page, only a page with more behind it carries the
//!   `nextToken` that resumes exactly there, and the pages concatenate to the whole
//!   collection at any page size;
//! * a `startingToken` this listing never issued — another listing's included — is the
//!   modelled 400 rather than a resume point;
//! * listing is reporting-only: it moves no cache and restamps nothing, so a second call
//!   answers identically.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::private_workflow_runs::{
    assert_absent, call, created_id, emulator, error_code, items, tag_map,
};
use crate::run_groups::list_groups;

/// An S3 location satisfying the modelled `S3UriForBucketOrObject` pattern.
const CACHE_LOCATION: &str = "s3://omics-emulator-cache/cache/";

/// Every member `RunCacheListItem` models, so each is asserted against the one record
/// `GetRunCache` reports rather than against whichever member a single row happened to
/// carry.
/// Source: `smithy_query(query="shape",shape="RunCacheListItem")` -> arn | cacheBehavior |
/// cacheS3Uri | creationTime | id | name | status.
const LIST_ITEM_MEMBERS: &[&str] = &[
    "arn",
    "cacheBehavior",
    "cacheS3Uri",
    "creationTime",
    "id",
    "name",
    "status",
];

/// Members `RunCacheListItem` does NOT model, so a listed item carries none of them
/// however much the stored cache holds.
/// Source: the same shape, which models neither `description`, `cacheBucketOwnerId` nor
/// `tags`.
const NOT_ON_A_LIST_ITEM: &[&str] = &["description", "cacheBucketOwnerId", "tags"];

/// The published bounds of the modelled `maxResults` range (1..100).
/// Source: the `maxResults` member of `ListRunCachesRequest`.
const MAX_RESULTS_RANGE: (i64, i64) = (1, 100);

/// `POST /runCache`.
async fn create_cache(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(router, "POST", "/runCache", Some(body)).await
}

/// `GET /runCache/{id}`.
async fn get_cache(router: &MultiServiceRouter, id: &str) -> (u16, Value) {
    call(router, "GET", &format!("/runCache/{id}"), None).await
}

/// `GET /runCache{query}`.
async fn list_caches(router: &MultiServiceRouter, query: &str) -> (u16, Value) {
    call(router, "GET", &format!("/runCache{query}"), None).await
}

/// The rows the listing is asserted over: one per way a stored cache can differ, so the
/// rule is asserted over the class and not over one cache. They vary along the members
/// present, the enum value named, the form of the S3 location, the bucket owner and the
/// number of tags.
fn cache_requests() -> Vec<(&'static str, Value)> {
    vec![
        (
            "only the required location",
            json!({ "cacheS3Location": CACHE_LOCATION }),
        ),
        (
            "a named cache",
            json!({ "cacheS3Location": CACHE_LOCATION, "name": "autumn cohort" }),
        ),
        (
            "a described cache",
            json!({
                "cacheS3Location": CACHE_LOCATION,
                "description": "task outputs for the autumn cohort",
            }),
        ),
        (
            // The modelled `S3UriForBucketOrObject` pattern admits a bucket with no key.
            "a bucket-only location",
            json!({ "cacheS3Location": "s3://omics-emulator-cache" }),
        ),
        (
            "an explicit CACHE_ALWAYS behavior",
            json!({ "cacheS3Location": CACHE_LOCATION, "cacheBehavior": "CACHE_ALWAYS" }),
        ),
        (
            "an explicit CACHE_ON_FAILURE behavior",
            json!({ "cacheS3Location": CACHE_LOCATION, "cacheBehavior": "CACHE_ON_FAILURE" }),
        ),
        (
            "a bucket owned by another account",
            json!({
                "cacheS3Location": "s3://omics.emulator.cache/runs/cohort/2026/",
                "cacheBucketOwnerId": "123456789012",
            }),
        ),
        (
            "a tagged cache",
            json!({ "cacheS3Location": CACHE_LOCATION, "tags": tag_map(2) }),
        ),
    ]
}

/// Create every row of [`cache_requests`], in order, and answer the ids handed out.
async fn created_caches(router: &MultiServiceRouter) -> Vec<String> {
    let mut ids = Vec::new();
    for (case, request) in cache_requests() {
        let mut body = request.as_object().cloned().unwrap_or_default();
        body.insert(
            "requestId".to_string(),
            Value::String(format!("listing-{case}")),
        );
        let (status, response) = create_cache(router, &Value::Object(body)).await;
        ids.push(created_id(case, status, &response));
    }
    ids
}

/// The `id` of each item of a listing page, in the order the page carried them.
fn listed_ids(page: &[Value]) -> Vec<String> {
    page.iter()
        .map(|item| {
            item.get("id")
                .and_then(Value::as_str)
                .unwrap_or("<no id>")
                .to_string()
        })
        .collect()
}

/// Walk `ListRunCaches` from the first page to the last at `page_size`, answering every
/// id it reported in order. Follows the token the listing itself issued, so what is
/// asserted is that the pages concatenate to the whole collection.
async fn walk_listing(
    router: &MultiServiceRouter,
    case: &str,
    page_size: usize,
    total: usize,
) -> Vec<String> {
    let mut seen = Vec::new();
    let mut token: Option<String> = None;
    let mut pages = 0;
    loop {
        let paged = match &token {
            Some(token) => format!("?maxResults={page_size}&startingToken={token}"),
            None => format!("?maxResults={page_size}"),
        };
        let (status, body) = list_caches(router, &paged).await;
        let page = items(case, status, &body);
        assert!(
            page.len() <= page_size,
            "case {case:?}: a page of at most {page_size} carried {} items",
            page.len()
        );
        seen.extend(listed_ids(&page));
        pages += 1;
        assert!(
            pages <= total + 1,
            "case {case:?}: paging did not terminate after {pages} pages"
        );
        match body.get("nextToken").and_then(Value::as_str) {
            Some(next) => token = Some(next.to_string()),
            None => break,
        }
    }
    seen
}

#[tokio::test]
async fn list_run_caches_reports_every_persisted_cache_and_pages_over_it() {
    let router = emulator();

    // An empty registry is an empty page, not a refusal and not a token.
    let (status, body) = list_caches(&router, "").await;
    let page = items("an empty registry", status, &body);
    assert!(
        page.is_empty(),
        "an empty registry must list no run caches, got {body:?}"
    );
    assert!(
        body.get("nextToken").is_none(),
        "an empty page must carry no nextToken, got {body:?}"
    );

    let created = created_caches(&router).await;

    // The rule generalises over the page size: the pages concatenate to the whole
    // registry in creation order, whatever size is asked for, and only a page with more
    // behind it carries a nextToken.
    for page_size in [1usize, 2, 3, 5, created.len(), MAX_RESULTS_RANGE.1 as usize] {
        let case = format!("page size {page_size}");
        let seen = walk_listing(&router, &case, page_size, created.len()).await;
        assert_eq!(
            seen, created,
            "case {case:?}: expected every run cache in creation order, got {seen:?}"
        );
    }

    // A page that exactly exhausts the registry has nothing behind it, so it carries no
    // token to resume from.
    let (status, body) = list_caches(&router, &format!("?maxResults={}", created.len())).await;
    let page = items("an exact fit", status, &body);
    assert_eq!(
        page.len(),
        created.len(),
        "an exact fit must carry every run cache, got {body:?}"
    );
    assert!(
        body.get("nextToken").is_none(),
        "a page with nothing behind it must carry no nextToken, got {body:?}"
    );
}

#[tokio::test]
async fn a_listed_run_cache_is_the_record_the_reader_reports() {
    let router = emulator();
    let created = created_caches(&router).await;
    let cases = cache_requests();

    let (status, body) = list_caches(&router, "").await;
    let page = items("the whole registry", status, &body);
    assert_eq!(
        page.len(),
        created.len(),
        "the listing must report every stored cache, got {body:?}"
    );

    for ((case, _), (id, item)) in cases.iter().zip(created.iter().zip(&page)) {
        let (status, stored) = get_cache(&router, id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetRunCache, got {stored:?}"
        );
        for member in LIST_ITEM_MEMBERS {
            assert_eq!(
                item.get(*member),
                stored.get(*member),
                "case {case:?}: the listed {member} must be the one GetRunCache reports, \
                 got {:?} against {stored:?}",
                item.get(*member)
            );
        }
        assert_absent(case, NOT_ON_A_LIST_ITEM, item);
    }

    // Listing reports: a second call answers identically, so nothing was moved or
    // restamped by the read.
    let (status, again) = list_caches(&router, "").await;
    assert_eq!(
        status, 200,
        "expected 200 from a second listing, got {again:?}"
    );
    assert_eq!(
        again, body,
        "a second listing must report the same records, got {again:?}"
    );
    // And every cache still reads back exactly as the listing reported it.
    for (id, item) in created.iter().zip(&page) {
        let (status, stored) = get_cache(&router, id).await;
        assert_eq!(status, 200, "cache {id}: expected 200, got {stored:?}");
        assert_eq!(
            item.get("status"),
            stored.get("status"),
            "cache {id}: a listing must not move the cache, got {stored:?}"
        );
    }
}

#[tokio::test]
async fn a_starting_token_this_listing_never_issued_is_refused() {
    let router = emulator();
    let created = created_caches(&router).await;

    // A token no listing issued, a tag with nothing behind it, and tokens belonging to
    // this crate's OTHER listings: none of them resumes a walk over the run caches.
    for token in ["not-a-token", "rc_", "run_6a6f", "rg_3130", "wf_zz"] {
        let (status, body) = list_caches(&router, &format!("?startingToken={token}")).await;
        assert_eq!(
            status, 400,
            "case {token:?}: an unissued startingToken must be refused, got {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {token:?}: expected ValidationException, got {body:?}"
        );
    }

    // The token this listing DID issue resumes only this listing, and resumes exactly
    // where the first page stopped.
    let (status, body) = list_caches(&router, "?maxResults=1").await;
    let first = items("the first page", status, &body);
    assert_eq!(
        listed_ids(&first),
        created[..1].to_vec(),
        "the first page must carry the first stored cache, got {body:?}"
    );
    let token = body
        .get("nextToken")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("expected a ListRunCaches nextToken, got {body:?}"))
        .to_string();
    let (status, body) = list_caches(&router, &format!("?startingToken={token}")).await;
    let resumed = items("the resumed page", status, &body);
    assert_eq!(
        listed_ids(&resumed),
        created[1..].to_vec(),
        "a nextToken must resume exactly where the page stopped, got {body:?}"
    );
    let (status, body) = list_groups(&router, &format!("?startingToken={token}")).await;
    assert_eq!(
        status, 400,
        "a ListRunCaches token must not resume ListRunGroups, got {body:?}"
    );
    assert_eq!(
        error_code(&body),
        "ValidationException",
        "expected ValidationException from ListRunGroups, got {body:?}"
    );
}

#[tokio::test]
async fn max_results_is_honoured_inside_its_published_bounds() {
    let router = emulator();
    let created = created_caches(&router).await;
    let (min, max) = MAX_RESULTS_RANGE;

    // Each published bound of the modelled range is served, bounding the page by the
    // smaller of what was asked for and what the registry holds.
    for requested in [min, 2, max] {
        let (status, body) = list_caches(&router, &format!("?maxResults={requested}")).await;
        let page = items(&format!("maxResults={requested}"), status, &body);
        let expected = (requested as usize).min(created.len());
        assert_eq!(
            page.len(),
            expected,
            "case maxResults={requested}: expected {expected} items, got {body:?}"
        );
    }

    // One past each bound is outside the modelled range, so it is refused rather than
    // clamped.
    for requested in [min - 1, max + 1] {
        let (status, body) = list_caches(&router, &format!("?maxResults={requested}")).await;
        assert_eq!(
            status, 400,
            "case maxResults={requested}: expected 400, got {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case maxResults={requested}: expected ValidationException, got {body:?}"
        );
    }
}

#[tokio::test]
async fn a_cache_created_after_a_listing_is_listed_next_time() {
    let router = emulator();
    let mut expected = created_caches(&router).await;

    let (status, body) = list_caches(&router, "").await;
    let page = items("before the late create", status, &body);
    assert_eq!(
        listed_ids(&page),
        expected,
        "the listing must report the stored caches, got {body:?}"
    );

    // The listing reads the collection, so a cache stored after it appears in the next
    // call, at the end of the creation order.
    let mut body = Map::new();
    body.insert("cacheS3Location".to_string(), json!(CACHE_LOCATION));
    body.insert("requestId".to_string(), json!("the late cache"));
    let (status, response) = create_cache(&router, &Value::Object(body)).await;
    expected.push(created_id("the late cache", status, &response));

    let (status, body) = list_caches(&router, "").await;
    let page = items("after the late create", status, &body);
    assert_eq!(
        listed_ids(&page),
        expected,
        "a cache stored after a listing must be listed last next time, got {body:?}"
    );
}
