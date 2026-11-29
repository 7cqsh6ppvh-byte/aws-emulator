// SPDX-License-Identifier: CC0-1.0

//! The whole "object written -> EventBridge rule -> Lambda -> `CreateInvalidation` -> the next
//! viewer request is the origin's again" chain, watched from the ONE place a client of AWS
//! watches it from: a socket dialled at the value the distribution published as its
//! `DomainName`.
//!
//! RULE: whatever a distribution publishes as `Distribution$DomainName` — "the distribution's
//! CloudFront domain name. For example: `d111111abcdef8.cloudfront.net`"
//! (`smithy_query(query="shape",shape="Distribution")`) — is an address this emulator itself
//! serves that distribution's viewer traffic on, so a client that holds nothing but that value
//! opens a connection to it as given and is served the distribution's edge there: the first
//! request for an object is the origin's answer, a repeat under a holding cache behaviour is the
//! cache's, an origin write alone changes neither, and once an invalidation naming the object's
//! path has FINISHED the next request is the origin's again. A value in a zone this emulator
//! does not answer in resolves to nothing on the machine it runs on, which leaves every CDN
//! behaviour built on that address — a cache hit, an invalidation taking effect, an edge
//! function — unreachable rather than wrong, and a consumer of the emulator cannot tell a
//! broken cache from an unreachable edge.
//!
//! Only a cross-service suite can state this: the object and the notification configuration are
//! Amazon S3's, the match and the handover EventBridge's, the handler and its runtime Lambda's,
//! the execution role IAM's, the stack CloudFormation's, and the published address, the cache
//! and the invalidation CloudFront's.
//! [`super::s3_object_created_invalidates_the_distribution_edge`] drives this same chain and
//! reads the edge through a DISPATCHED request carrying the published value as its `Host`
//! header, which says nothing about whether that value is an address at all;
//! [`super::cloudfront_dialled_edge_address_over_a_private_s3_origin`] dials a published
//! address but writes its origin once and never invalidates. Neither states that the chain's
//! refresh is observable to a client that only ever dials what the control plane published —
//! which is exactly what a client of AWS does with the value.
//!
//! The harness is those two suites': the router, the bucket, the origin access control, the
//! distribution, the stack and the invalidation readers are reused rather than repeated, so the
//! two readings of one wire cannot drift.
//!
//! The rows differ along what the rule generalises over: the FORM of the written object's key —
//! a bare name at the bucket root, a key under a prefix, and a deeply nested key carrying dots
//! and dashes — which is what the path the chain invalidates, and so the viewer path dialled, is
//! made of. Beside them stands an object whose own write happened while NOTHING was wired: it
//! is what says the refresh each row sees is the chain's doing and that an invalidation reaches
//! only the paths its batch names.

use std::sync::Arc;

use bytes::Bytes;
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudfront_dialled_edge_address_over_a_private_s3_origin::{
    dial, is_dialable, Served,
};
use crate::cloudfront_oac_s3_origin_edge::{
    awaited_deployment, call, create_bucket, create_distribution, create_origin_access_control,
    is_published_edge_address, policy, put_bucket_policy, put_object, API_VERSION, CLOUDFRONT_HOST,
    CLOUDFRONT_PRINCIPAL,
};
use crate::s3_object_created_invalidates_the_distribution_edge::{
    deploy_chain, enable_event_bridge, setup_router, stayed_absent, wait_for_invalidation,
    wait_until_completed, BLOCKED_PREFIX, CACHING_OPTIMIZED, COMPLETED, HIT, MISS,
    PERMITTED_PREFIX,
};

/// The origin bucket every row writes into, the origin access control its origin names, the
/// caller reference the distribution is created under, and the stack that wires the chain.
const BUCKET: &str = "dialled-published-address-object-created";
const CONTROL_NAME: &str = "dialled-published-address-object-created";
const CALLER_REFERENCE: &str = "dialled-published-address-object-created-reference";
const STACK: &str = "xsvc-dialled-published-address-object-created";

/// The object whose second write happens while NOTHING is wired: no rule, no target and no
/// notification configuration exist yet, so no invalidation can be owed for it. What the dialled
/// address serves for it afterwards is the first bytes, held at the edge — the baseline every row
/// below is read against, and the control that says an invalidation reaches only what its batch
/// names.
const UNWIRED_KEY: &str = "baseline/unwired.txt";
const UNWIRED_FIRST: &str = "the bytes the edge held before anything was wired";
const UNWIRED_SECOND: &str = "the bytes written while nothing was wired";

/// One row: a key of its own form, the bytes the edge is first served for it, and the bytes the
/// write that drives the chain puts at the origin.
struct Row {
    case: &'static str,
    key: &'static str,
    first: &'static str,
    second: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "a bare name at the bucket root",
        key: "page.txt",
        first: "the first revision of the page",
        second: "the second revision of the page",
    },
    Row {
        case: "a key under a prefix",
        key: "assets/app.js",
        first: "export const revision = 1;\n",
        second: "export const revision = 2;\n",
    },
    Row {
        case: "a deeply nested key carrying dots and dashes",
        key: "static/v2/app-bundle.min.js",
        first: "/* bundle 1 */\n",
        second: "/* bundle 2 */\n",
    },
];

/// The `DomainName` `GetDistribution` reports for `id` — the value a client that read the
/// distribution back, rather than keeping the create's answer, would dial.
async fn reported_domain_name(router: &MultiServiceRouter, case: &str, id: &str) -> String {
    let read = call(
        router,
        "cloudfront",
        CLOUDFRONT_HOST,
        "GET",
        &format!("/{API_VERSION}/distribution/{id}"),
        &[],
        Bytes::new(),
    )
    .await;
    assert_eq!(
        read.status,
        200,
        "case {case:?}: GetDistribution({id}) must answer, got {} with {:?}",
        read.status,
        read.text()
    );
    read.element("DomainName")
}

/// One VIEWER request: a socket opened to the published value itself, stating that value as the
/// host it addressed and carrying no credential of any kind.
///
/// Whatever comes back is held to being the EDGE's answer — CloudFront identifies every request
/// it served — which is what says the dialled address is this distribution's data plane rather
/// than some other listener that happened to accept the connection.
async fn viewer(case: &str, domain: &str, path: &str) -> Served {
    let answer = dial(case, domain, domain, path).await;
    assert!(
        !answer.header("x-amz-cf-id").is_empty(),
        "case {case:?}: expected the edge's own X-Amz-Cf-Id on the answer from {domain:?}, got \
         {:?}",
        answer.raw
    );
    answer
}

/// Assert one dialled answer is HTTP 200 carrying `bytes`, produced by whoever `cache` names.
fn assert_served(case: &str, beat: &str, answer: &Served, bytes: &str, cache: &str) {
    assert_eq!(
        answer.status, 200,
        "case {case:?} ({beat}): expected the object at the published address, got {} with {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.body, bytes,
        "case {case:?} ({beat}): expected {bytes:?} from the published address, got {:?}",
        answer.body
    );
    assert_eq!(
        answer.header("x-cache"),
        cache,
        "case {case:?} ({beat}): expected an answer {cache:?}, got X-Cache {:?}",
        answer.header("x-cache")
    );
}

/// RULE: a client holding only the value a distribution published as its `DomainName` dials it,
/// is served that distribution's edge there, and sees the whole object-created chain's refresh
/// at that one address.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_object_created_chains_refresh_is_served_at_the_dialled_published_address() {
    let case = "an EventBridge-driven invalidation watched at the published address";
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    // The emulator as it is ASSEMBLED: the listener this distribution's edge is served on hands
    // every request it accepts back to this same emulator, so the origin fetch the dialled viewer
    // drives reaches the bucket below and the handler's own SDK call reaches this CloudFront.
    let router = setup_router(&engine);

    // The origin, holding every row's first revision and the unwired object's, before anything
    // is wired: no notification configuration exists yet, so none of these writes can publish an
    // event.
    create_bucket(&router, case, BUCKET).await;
    for row in ROWS {
        put_object(&router, case, BUCKET, row.key, row.first, &[]).await;
    }
    put_object(&router, case, BUCKET, UNWIRED_KEY, UNWIRED_FIRST, &[]).await;

    let control = create_origin_access_control(&router, case, CONTROL_NAME, "always").await;
    let (distribution, published, arn) = create_distribution(
        &router,
        case,
        CALLER_REFERENCE,
        BUCKET,
        &control,
        CACHING_OPTIMIZED,
    )
    .await;
    // Written AFTER the distribution exists, because it is scoped to that distribution's own ARN
    // — the order a client has to follow.
    put_bucket_policy(
        &router,
        case,
        BUCKET,
        &policy(
            CLOUDFRONT_PRINCIPAL,
            "s3:GetObject",
            &format!("arn:aws:s3:::{BUCKET}/*"),
            Some(&format!(
                "{{\"StringEquals\":{{\"AWS:SourceArn\":\"{arn}\"}}}}"
            )),
        ),
    )
    .await;
    awaited_deployment(&router, case, &distribution).await;

    // The published value is an address a client on this machine opens a connection to as given,
    // or there is nothing for a viewer to dial at all and nothing below is reachable.
    assert!(
        is_published_edge_address(&published),
        "case {case:?}: expected an address this emulator answers on (host:port) as the published \
         DomainName, got {published:?}"
    );
    assert!(
        is_dialable(&published),
        "case {case:?}: expected a host:port a client on this machine can dial, got {published:?}"
    );
    // And a client that read the distribution back rather than keeping the create's answer dials
    // the same place.
    let read_back = reported_domain_name(&router, case, &distribution).await;
    assert_eq!(
        read_back, published,
        "case {case:?}: expected GetDistribution to report the published address {published:?}, \
         got {read_back:?}"
    );

    // Every row's object, and the unwired one, fetched once from the origin and once from the
    // cache the holding behaviour filled — all of it at the dialled address.
    for row in ROWS {
        let path = format!("{PERMITTED_PREFIX}{}", row.key);
        let fetched = viewer(row.case, &published, &path).await;
        assert_served(row.case, "the first request", &fetched, row.first, MISS);
        let cached = viewer(row.case, &published, &path).await;
        assert_served(row.case, "the repeat", &cached, row.first, HIT);
    }
    let unwired_path = format!("{PERMITTED_PREFIX}{UNWIRED_KEY}");
    let fetched = viewer(case, &published, &unwired_path).await;
    assert_served(case, "the unwired object", &fetched, UNWIRED_FIRST, MISS);

    // An ORIGIN WRITE alone changes nothing a viewer sees: nothing is wired, so no invalidation
    // can exist, and the dialled address keeps serving what it holds.
    put_object(&router, case, BUCKET, UNWIRED_KEY, UNWIRED_SECOND, &[]).await;
    let stale = viewer(case, &published, &unwired_path).await;
    assert_served(
        case,
        "an origin write with nothing wired",
        &stale,
        UNWIRED_FIRST,
        HIT,
    );

    // Now the chain: the rule, its permitted Lambda target, the un-permitted sibling, and the
    // bucket's EventBridge notifications.
    let (permitted, _blocked) = deploy_chain(&router, case, STACK, BUCKET, &distribution).await;
    enable_event_bridge(&router, case, BUCKET).await;

    for row in ROWS {
        let path = format!("{PERMITTED_PREFIX}{}", row.key);
        // The write that drives the chain. Everything between it and the dial below is the
        // emulator's own doing.
        put_object(&router, case, BUCKET, row.key, row.second, &[]).await;
        let expected = vec![path.clone()];
        let (found, held) = wait_for_invalidation(&router, row.case, &distribution, &expected).await;
        let found = found.unwrap_or_else(|| {
            panic!(
                "case {:?}: expected the write of {:?} to drive {permitted:?} to invalidate \
                 {expected:?}, got the invalidations {held:?}",
                row.case, row.key
            )
        });
        let status = wait_until_completed(&router, &distribution, &found.read_id).await;
        assert_eq!(
            status, COMPLETED,
            "case {:?}: the chain's invalidation {:?} never reached {COMPLETED}, last read \
             {status:?}",
            row.case, found.read_id
        );

        // The refresh, at the published address: the bytes the write that drove the chain put at
        // the origin, re-read from the origin rather than served from what the edge held.
        let refreshed = viewer(row.case, &published, &path).await;
        assert_served(
            row.case,
            "after the chain's invalidation completed",
            &refreshed,
            row.second,
            MISS,
        );

        // An invalidation reaches the paths its batch names and no others: the object nothing
        // invalidated is still served from the edge, with the bytes it was holding.
        let untouched = viewer(row.case, &published, &unwired_path).await;
        assert_served(
            row.case,
            "the object no batch named",
            &untouched,
            UNWIRED_FIRST,
            HIT,
        );
    }

    // The permission control: the rule's sibling target, which no statement admits, never ran —
    // so the batch its own handler would have submitted for the same write is nowhere.
    let withheld = vec![format!("{BLOCKED_PREFIX}{}", ROWS[0].key)];
    let leaked = stayed_absent(&router, case, &distribution, &withheld).await;
    assert!(
        leaked.is_none(),
        "case {case:?}: no statement admits the sibling target, so expected no invalidation of \
         {withheld:?}, got {leaked:?}"
    );
}
