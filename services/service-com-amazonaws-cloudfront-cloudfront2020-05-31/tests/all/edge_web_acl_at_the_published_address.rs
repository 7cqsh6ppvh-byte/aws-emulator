// SPDX-License-Identifier: CC0-1.0

//! The web ACL in front of a distribution, decided on the address that distribution PUBLISHES
//! — the viewer here is a SOCKET client that dials the listener this emulator opened for the
//! distribution's edge, not a request placed through the router.
//!
//! The rule under test: a `CLOUDFRONT`-scope web ACL is in front of a distribution exactly
//! while the distribution's stored configuration names it, however the configuration came to
//! name it, and it decides every viewer request BEFORE the edge reads its cache or asks the
//! origin — "CloudFront responds to requests either with the requested content or with an HTTP
//! 403 status code (Forbidden)". Taking the association off restores the origin's answer on the
//! very request that was refused.
//!
//! Why this suite is its own: the sibling suites ([`crate::edge_web_acl`] for a web ACL the
//! create's own configuration named, [`crate::edge_associated_web_acl`] for one
//! `AssociateDistributionWebACL` bound) place the viewer request THROUGH THE ROUTER, which is
//! the addressing an in-process client has. A client that only holds the address the
//! distribution published reaches the edge over a socket, through the per-distribution listener
//! that forwards what it accepts into this service's data plane — a leg with its own reading of
//! the request (its own host, its own forwarded headers) that no in-process case exercises. The
//! enforcement has to be the same one there, which is what each row below holds it to.
//!
//! The rows span what the rule generalises over: the path the blocking rule matches and a path
//! it does not, each dialled at three stages — before the association, while it stands, and
//! after `DisassociateDistributionWebACL` takes it off — the method the viewer used (`GET`
//! and `HEAD`, both of which the behaviour allows), since a web ACL decides a request whatever
//! method it carries, and what the web ACL's own `VisibilityConfig` asks WAF to RECORD about
//! the requests it decides (nothing, and both the sampled requests and the CloudWatch series),
//! since what a web ACL records about a request is no part of what it decides about it.
//!
//! The origin is this service's own control-plane endpoint, which really serves both paths
//! under test (`GET /2020-05-31/distribution` answers a `DistributionList` and
//! `GET /2020-05-31/public-key` a `PublicKeyList`), so an allowed request demonstrably carries
//! the origin's document and a refused one demonstrably carries none of it. The managed
//! `CachingDisabled` cache policy is on the default behaviour, so every dial reaches the origin
//! rather than a copy of an earlier answer.

use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{
    awaited_deployment, create_distribution, edge_listener_authority, emulator_with_engine,
    API_VERSION, HOST,
};
use crate::distribution_web_acl_association::disassociate_web_acl;
use crate::published_edge_address::dial_as;
use crate::waf_control_plane::{waf_call, SCOPE_CLOUDFRONT};
use crate::web_acl_association::associate_web_acl;

/// The AWS-managed cache policy `Managed-CachingDisabled`, whose TTLs are all zero.
const CACHING_DISABLED: &str = "4135ea2d-6df8-44a3-9df3-4b5a84be39ad";

/// The viewer path the blocking rule matches: `BLOCKING_RULE` searches the URI path for
/// `blockme`, so the row dials a path of the served origin carrying that word.
///
/// The origin answers it the way Amazon S3 answers a key it does not hold — with its own error
/// document — which is enough for the rows that only ask WHO answered: a refusal the EDGE
/// produced carries the edge's own cache outcome and none of the origin's document.
const MATCHED_PATH: &str = "/2020-05-31/blockme";

/// A path the blocking rule does NOT match, which the origin serves: the element only that
/// path's answer carries says the origin answered it.
const UNMATCHED_PATH: &str = "/2020-05-31/public-key";
const UNMATCHED_DOCUMENT: &str = "PublicKeyList";

/// What the edge answers a viewer request the web ACL did not let through, and the cache
/// outcome it reports an answer of its own under.
const REFUSED_STATUS: &str = "HTTP/1.1 403";
const SERVED_STATUS: &str = "HTTP/1.1 200";
const CLOUDFRONT_OWN_ANSWER: &str = "x-cache: error from cloudfront";

/// One `DistributionConfig` over the served origin: one custom origin pointing at this
/// service's own control-plane host, which the edge fetches in process.
fn config_xml(reference: &str) -> String {
    format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>{reference}</CallerReference>\
         <Origins><Quantity>1</Quantity><Items>\
         <Origin><Id>primary</Id><DomainName>{HOST}</DomainName></Origin>\
         </Items></Origins>\
         <DefaultCacheBehavior><TargetOriginId>primary</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
         <CachePolicyId>{CACHING_DISABLED}</CachePolicyId>\
         </DefaultCacheBehavior>\
         <Comment>{reference}</Comment>\
         <PriceClass>PriceClass_All</PriceClass>\
         <Enabled>true</Enabled>\
         </DistributionConfig>"
    )
}

/// What one dial received, lowercased for the header reads below.
struct Dialled {
    raw: String,
    lowercase: String,
}

impl Dialled {
    /// Dial the published address over a socket, stating `domain` — the name the distribution
    /// published — as the host the viewer addressed.
    async fn of(address: &str, method: &str, path: &str, domain: &str) -> Self {
        let raw = dial_as(address, method, path, domain).await;
        let lowercase = raw.to_ascii_lowercase();
        Self { raw, lowercase }
    }
}

/// `GetDistribution`'s current version token, which every association call is held to.
async fn current_version(router: &MultiServiceRouter, case: &str, id: &str) -> String {
    let read = crate::distribution_lifecycle::get_distribution(router, id).await;
    assert_eq!(
        read.status, 200,
        "case {case}: GetDistribution must answer HTTP 200, got {} with {}",
        read.status, read.raw
    );
    let etag = read.header("etag").to_string();
    assert!(
        !etag.is_empty(),
        "case {case}: GetDistribution must report the current version, got {}",
        read.raw
    );
    etag
}

/// Assert the ORIGIN answered this dial: the served status, the origin's own document and no
/// answer of CloudFront's own.
fn assert_served(dialled: &Dialled, case: &str, stage: &str, method: &str) {
    assert!(
        dialled.lowercase.starts_with(SERVED_STATUS.to_ascii_lowercase().as_str()),
        "case {case} ({stage}, {method}): expected the origin's answer {SERVED_STATUS}, got \
         {:?}",
        dialled.raw
    );
    // A `HEAD` carries the headers of the answer and none of its bytes, so only a `GET` can
    // show the origin's document.
    if method == "GET" {
        assert!(
            dialled.raw.contains(UNMATCHED_DOCUMENT),
            "case {case} ({stage}, {method}): expected the origin's own document, got {:?}",
            dialled.raw
        );
    }
}

/// Assert the EDGE refused this dial itself: the refusal status, the cache outcome CloudFront
/// reports its own answers under, and none of the origin's document.
fn assert_refused(dialled: &Dialled, case: &str, stage: &str, method: &str) {
    assert!(
        dialled.lowercase.starts_with(REFUSED_STATUS.to_ascii_lowercase().as_str()),
        "case {case} ({stage}, {method}): expected the edge to refuse the request \
         {REFUSED_STATUS}, got {:?}",
        dialled.raw
    );
    assert!(
        dialled.lowercase.contains(CLOUDFRONT_OWN_ANSWER),
        "case {case} ({stage}, {method}): expected the answer to be reported as CloudFront's \
         own ({CLOUDFRONT_OWN_ANSWER}), got {:?}",
        dialled.raw
    );
    assert!(
        !dialled.raw.contains(UNMATCHED_DOCUMENT),
        "case {case} ({stage}, {method}): a refusal the edge produced carries none of the \
         origin's document, got {:?}",
        dialled.raw
    );
}

/// One web ACL whose single rule BLOCKS a viewer request whose URI path contains `blockme`,
/// recording what `record` says about the requests it decides, and the ARN WAFv2 minted for it.
///
/// `ByteMatchStatement$SearchString` is a blob, so the JSON carries the base64 of `blockme`.
/// The `VisibilityConfig` is a parameter because it is what a row varies: it states "whether WAF
/// should store a sampling of the web requests that match the rules" and whether it "should
/// publish the metrics", neither of which is part of the DECISION the web ACL makes.
async fn create_blocking_web_acl(router: &MultiServiceRouter, name: &str, record: bool) -> String {
    let visibility = format!(
        "{{\"SampledRequestsEnabled\":{record},\"CloudWatchMetricsEnabled\":{record},\
         \"MetricName\":\"{}\"}}",
        name.replace('-', "")
    );
    let body = format!(
        "{{\"Name\":\"{name}\",\"Scope\":\"{SCOPE_CLOUDFRONT}\",\
         \"DefaultAction\":{{\"Allow\":{{}}}},\"VisibilityConfig\":{visibility},\
         \"Rules\":[{{\"Name\":\"block-the-path\",\"Priority\":0,\
         \"Statement\":{{\"ByteMatchStatement\":{{\"SearchString\":\"YmxvY2ttZQ==\",\
         \"FieldToMatch\":{{\"UriPath\":{{}}}},\
         \"TextTransformations\":[{{\"Priority\":0,\"Type\":\"NONE\"}}],\
         \"PositionalConstraint\":\"CONTAINS\"}}}},\
         \"Action\":{{\"Block\":{{}}}},\"VisibilityConfig\":{visibility}}}]}}"
    );
    let (status, answered) = waf_call(router, "CreateWebACL", &body).await;
    assert_eq!(
        status, 200,
        "case {name}: expected HTTP 200 from CreateWebACL, got {status} with {answered}"
    );
    crate::waf_control_plane::json_string(&answered, "ARN")
        .unwrap_or_else(|| panic!("case {name}: CreateWebACL answered no ARN: {answered}"))
}

/// RULE: on the address a distribution publishes, the web ACL an association puts in front of
/// it refuses the request its rule matches — 403, produced by the edge, carrying none of the
/// origin's bytes — serves every other request from the origin, and the disassociation restores
/// the origin's answer on the very request that was refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_published_address_enforces_the_associated_web_acl() {
    let (router, engine) = emulator_with_engine();
    // (the case, what the web ACL's `VisibilityConfig` asks WAF to record)
    for (index, (case, record)) in [
        ("a blocking rule recording nothing", false),
        (
            "a blocking rule sampling its requests and publishing its metrics",
            true,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        run_row(&router, &engine, case, index, record).await;
    }
}

/// One row of [`the_published_address_enforces_the_associated_web_acl`].
async fn run_row(
    router: &MultiServiceRouter,
    engine: &::std::sync::Arc<engine::InMemoryEngine>,
    case: &str,
    index: usize,
    record: bool,
) {
    let web_acl_arn = create_blocking_web_acl(
        router,
        &format!("published-address-block-path-{index}"),
        record,
    )
    .await;

    let created =
        create_distribution(router, &config_xml(&format!("ref-published-web-acl-{index}"))).await;
    assert_eq!(
        created.status, 201,
        "case {case}: expected HTTP 201 creating the distribution, got {} with {}",
        created.status, created.raw
    );
    let id = created
        .root()
        .find_text("Id")
        .unwrap_or_default()
        .to_string();
    let domain = created
        .root()
        .find_text("DomainName")
        .unwrap_or_default()
        .to_string();
    let address = edge_listener_authority(engine, case, &id);
    awaited_deployment(router, case, &id).await;

    // The methods a REFUSAL is dialled with: both are methods the behaviour allows, and a web
    // ACL decides a request whatever method it carries. The origin's own answer is read with
    // `GET` alone, because the control-plane route under test serves that method.
    let methods = ["GET", "HEAD"];

    // BEFORE THE ASSOCIATION: nothing is in front of the distribution, so both paths are the
    // origin's own answer — the positive control that makes a refusal below the web ACL's doing
    // rather than an origin that never answered.
    for method in methods {
        for path in [UNMATCHED_PATH, MATCHED_PATH] {
            let dialled = Dialled::of(&address, method, path, &domain).await;
            assert!(
                !dialled.lowercase.contains(CLOUDFRONT_OWN_ANSWER),
                "case {case} (before the association, {method} {path}): expected the origin to \
                 answer, got {:?}",
                dialled.raw
            );
        }
    }
    assert_served(
        &Dialled::of(&address, "GET", UNMATCHED_PATH, &domain).await,
        case,
        "before the association",
        "GET",
    );

    // WHILE IT STANDS: the path the rule matches is refused by the edge, and the path it does
    // not match is still served from the origin.
    let version = current_version(router, case, &id).await;
    let associated = associate_web_acl(router, &id, &web_acl_arn, Some(&version)).await;
    assert_eq!(
        associated.status, 200,
        "case {case}: AssociateDistributionWebACL must answer HTTP 200, got {} with {}",
        associated.status, associated.raw
    );
    awaited_deployment(router, case, &id).await;
    for method in methods {
        assert_refused(
            &Dialled::of(&address, method, MATCHED_PATH, &domain).await,
            case,
            "with the web ACL associated",
            method,
        );
    }
    assert_served(
        &Dialled::of(&address, "GET", UNMATCHED_PATH, &domain).await,
        case,
        "with the web ACL associated",
        "GET",
    );

    // AFTER THE DISASSOCIATION: nothing is in front of the distribution again, so the refused
    // request is answered by the origin on the very next dial.
    let version = current_version(router, case, &id).await;
    let cleared = disassociate_web_acl(router, &id, Some(&version)).await;
    assert_eq!(
        cleared.status, 200,
        "case {case}: DisassociateDistributionWebACL must answer HTTP 200, got {} with {}",
        cleared.status, cleared.raw
    );
    awaited_deployment(router, case, &id).await;
    for method in methods {
        let dialled = Dialled::of(&address, method, MATCHED_PATH, &domain).await;
        assert!(
            !dialled.lowercase.contains(CLOUDFRONT_OWN_ANSWER),
            "case {case} (after the disassociation, {method}): expected the origin to answer \
             the request the web ACL had refused, got {:?}",
            dialled.raw
        );
    }
    assert_served(
        &Dialled::of(&address, "GET", UNMATCHED_PATH, &domain).await,
        case,
        "after the disassociation",
        "GET",
    );
}
