// SPDX-License-Identifier: CC0-1.0

//! The web ACL in front of a distribution whose ORIGIN NOTHING SERVES, decided on the address
//! that distribution publishes — a socket client dials the listener this emulator opened for
//! the edge.
//!
//! RULE: the web ACL a distribution's stored configuration names decides every viewer request
//! BEFORE the edge reads its cache and before any origin request is made — "CloudFront
//! responds to requests either with the requested content or with an HTTP 403 status code
//! (Forbidden)" — so what the ORIGIN would answer decides nothing about the refusal: a request
//! a terminating action does not let through is answered `403` by the edge whether the origin
//! would have served it, refused it or answered nothing at all. And a request the web ACL
//! lets through is answered DEFINITELY either way: an origin this emulator does not serve is
//! reported as CloudFront reports an origin it could not reach, never left unanswered.
//!
//! Why this suite is its own, beside [`crate::edge_web_acl_at_the_published_address`]: that
//! one puts the web ACL in front of an origin that really answers, so each of its refusals is
//! read against the origin's own document. Here the origin answers NOTHING, which is the one
//! topology that tells the enforcement apart from the origin fetch: if the edge asked the
//! origin first, the blocked request would carry CloudFront's own origin diagnosis instead of
//! the refusal, and a client waiting for a definite `403` would be left waiting on a
//! distribution it cannot reach the origin of. The rows therefore read the refusal's STATUS
//! rather than the absence of an origin document.
//!
//! The rows differ along what the rule generalises over: WHAT in the web ACL refuses the
//! request — a `DefaultAction` that blocks everything, with no rules at all, and a blocking
//! RULE over the viewer's URI path whose default action allows — crossed with the three stages
//! of the association (before it, while it stands, after `DisassociateDistributionWebACL`) and
//! the viewer path (one the rule matches, one it does not).

use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{
    awaited_deployment, create_distribution, edge_listener_authority, emulator_with_engine,
    get_distribution, API_VERSION,
};
use crate::distribution_web_acl_association::disassociate_web_acl;
use crate::edge_signed_access::CACHING_DISABLED;
use crate::published_edge_address::dial_as;
use crate::waf_control_plane::{create_web_acl, SCOPE_CLOUDFRONT};
use crate::web_acl_association::associate_web_acl;

/// A host nothing in this emulator serves, addressed over the scheme its protocol policy
/// names: the origin fetch reaches no endpoint, which is what CloudFront reports as an origin
/// it could not reach.
const UNREACHABLE_ORIGIN_HOST: &str = "origin-nothing-serves.example.com";

/// The viewer paths each row dials: the path the blocking RULE matches (its search string is
/// `blockme`) and one it does not. Both are paths the origin would be asked for, and neither
/// is answered by anything.
const MATCHED_PATH: &str = "/blockme/index.html";
const UNMATCHED_PATH: &str = "/index.html";

/// The status the edge answers a request the web ACL did not let through, and the cache
/// outcome CloudFront reports an answer it produced ITSELF under — carried by the refusal and
/// by the origin diagnosis alike, which is why the rows read the status to tell them apart.
const REFUSED_STATUS: &str = "HTTP/1.1 403";
const CLOUDFRONT_OWN_ANSWER: &str = "x-cache: error from cloudfront";

/// The status CloudFront answers for an origin it could not get a response from, which is
/// what every request that gets PAST the web ACL here receives: the origin request is made in
/// process, nothing serves that host, so the edge has no origin response to serve.
const NO_ORIGIN_STATUS: u16 = 502;

/// The heading CloudFront's own generated page carries for that status, which says the answer
/// is the edge's own diagnosis rather than anything an origin produced.
const NO_ORIGIN_PAGE: &str = "502 ERROR";

/// The `ByteMatchStatement` blocking RULE: `SearchString` is a blob, so the JSON carries the
/// base64 of `blockme`, which is the segment [`MATCHED_PATH`] carries.
const BLOCKING_RULE: &str = "{\"Name\":\"block-the-path\",\"Priority\":0,\
     \"Statement\":{\"ByteMatchStatement\":{\"SearchString\":\"YmxvY2ttZQ==\",\
     \"FieldToMatch\":{\"UriPath\":{}},\
     \"TextTransformations\":[{\"Priority\":0,\"Type\":\"NONE\"}],\
     \"PositionalConstraint\":\"CONTAINS\"}},\
     \"Action\":{\"Block\":{}},\
     \"VisibilityConfig\":{\"SampledRequestsEnabled\":false,\
     \"CloudWatchMetricsEnabled\":false,\"MetricName\":\"blockthepath\"}}";

/// One row: what the web ACL is made of, and which of the two dialled paths it refuses.
struct Row {
    case: &'static str,
    /// `WebACL$DefaultAction`, the action for a request no rule matched.
    default_action: &'static str,
    /// `WebACL$Rules`, empty for a web ACL that carries none.
    rules: &'static str,
    /// Whether the web ACL refuses [`UNMATCHED_PATH`] as well as [`MATCHED_PATH`].
    refuses_every_path: bool,
}

/// The table: a web ACL that refuses everything by its default action with no rules at all,
/// and one whose default action allows and whose single rule refuses one path.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a DefaultAction that blocks, with no rules at all",
            default_action: "{\"Block\":{}}",
            rules: "",
            refuses_every_path: true,
        },
        Row {
            case: "a blocking rule over the URI path, with a DefaultAction that allows",
            default_action: "{\"Allow\":{}}",
            rules: BLOCKING_RULE,
            refuses_every_path: false,
        },
    ]
}

/// One `DistributionConfig` whose single origin is the unreachable custom origin, under the
/// managed `CachingDisabled` policy so every dial goes the whole way rather than being
/// answered out of the edge cache.
fn config_xml(reference: &str) -> String {
    format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>{reference}</CallerReference>\
         <Origins><Quantity>1</Quantity><Items>\
         <Origin><Id>primary</Id><DomainName>{UNREACHABLE_ORIGIN_HOST}</DomainName>\
         <CustomOriginConfig><HTTPPort>80</HTTPPort><HTTPSPort>443</HTTPSPort>\
         <OriginProtocolPolicy>https-only</OriginProtocolPolicy></CustomOriginConfig>\
         </Origin></Items></Origins>\
         <DefaultCacheBehavior><TargetOriginId>primary</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
         <CachePolicyId>{CACHING_DISABLED}</CachePolicyId>\
         </DefaultCacheBehavior>\
         <Comment>{reference}</Comment>\
         <Enabled>true</Enabled>\
         </DistributionConfig>"
    )
}

/// `GetDistribution`'s current version token, which every association call is held to.
async fn current_version(router: &MultiServiceRouter, case: &str, id: &str) -> String {
    let read = get_distribution(router, id).await;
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

/// The status line of one dial, and the whole message for the failure text.
struct Dialled {
    raw: String,
    status: u16,
}

impl Dialled {
    async fn of(address: &str, path: &str, domain: &str) -> Self {
        let raw = dial_as(address, "GET", path, domain).await;
        let status = raw
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse::<u16>().ok())
            .unwrap_or_else(|| panic!("the published address answered no status line: {raw:?}"));
        Self { raw, status }
    }
}

/// Assert the EDGE refused this dial under the web ACL: the refusal status, reported as an
/// answer CloudFront produced itself.
fn assert_refused_by_the_web_acl(dialled: &Dialled, case: &str, stage: &str, path: &str) {
    assert!(
        dialled.raw.starts_with(REFUSED_STATUS),
        "case {case} ({stage}, GET {path}): expected the edge to refuse the request \
         {REFUSED_STATUS} whatever the origin would answer, got {:?}",
        dialled.raw
    );
    assert!(
        dialled
            .raw
            .to_ascii_lowercase()
            .contains(CLOUDFRONT_OWN_ANSWER),
        "case {case} ({stage}, GET {path}): expected the answer to be reported as CloudFront's \
         own ({CLOUDFRONT_OWN_ANSWER}), got {:?}",
        dialled.raw
    );
}

/// Assert the edge reached PAST the web ACL and answered the origin diagnosis instead: the
/// exact status and page CloudFront answers for an origin it could not get a response from,
/// never the web ACL's `403` and never nothing.
fn assert_origin_diagnosis(dialled: &Dialled, case: &str, stage: &str, path: &str) {
    assert_eq!(
        dialled.status, NO_ORIGIN_STATUS,
        "case {case} ({stage}, GET {path}): expected CloudFront's own report of an origin it \
         could not reach ({NO_ORIGIN_STATUS}), got {} with {:?}",
        dialled.status, dialled.raw
    );
    assert!(
        dialled.raw.contains(NO_ORIGIN_PAGE),
        "case {case} ({stage}, GET {path}): expected the page CloudFront generates for an \
         origin it could not reach ({NO_ORIGIN_PAGE}), got {:?}",
        dialled.raw
    );
    assert!(
        dialled
            .raw
            .to_ascii_lowercase()
            .contains(CLOUDFRONT_OWN_ANSWER),
        "case {case} ({stage}, GET {path}): expected the diagnosis to be reported as \
         CloudFront's own ({CLOUDFRONT_OWN_ANSWER}), got {:?}",
        dialled.raw
    );
}

/// RULE: at the address the distribution publishes, the associated web ACL's refusal is
/// answered before the origin is asked — so it stands for a distribution whose origin nothing
/// serves — and every request it lets through is answered the definite origin diagnosis, both
/// before the association and after the disassociation.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_web_acl_decides_before_an_origin_nothing_serves() {
    let (router, engine) = emulator_with_engine();

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let web_acl = create_web_acl(
            &router,
            &format!("unreachable-origin-acl-{index}"),
            SCOPE_CLOUDFRONT,
            row.default_action,
            row.rules,
        )
        .await;

        let created =
            create_distribution(&router, &config_xml(&format!("ref-unreachable-{index}"))).await;
        assert_eq!(
            created.status, 201,
            "case {case}: expected HTTP 201 creating the distribution, got {} with {}",
            created.status, created.raw
        );
        let id = created.root().find_text("Id").unwrap_or_default().to_string();
        let domain = created
            .root()
            .find_text("DomainName")
            .unwrap_or_default()
            .to_string();
        let address = edge_listener_authority(&engine, case, &id);
        awaited_deployment(&router, case, &id).await;

        // BEFORE THE ASSOCIATION: nothing is in front of the distribution, so both paths are
        // answered the origin diagnosis — the control that makes each refusal below the web
        // ACL's doing rather than the origin's absence.
        for path in [UNMATCHED_PATH, MATCHED_PATH] {
            let dialled = Dialled::of(&address, path, &domain).await;
            assert_origin_diagnosis(&dialled, case, "before the association", path);
        }

        // WHILE IT STANDS: the request the web ACL refuses is answered 403 by the edge, with
        // no origin request made — which is the only way such an answer can exist here, the
        // origin answering nothing.
        let version = current_version(&router, case, &id).await;
        let associated = associate_web_acl(&router, &id, &web_acl.arn, Some(&version)).await;
        assert_eq!(
            associated.status, 200,
            "case {case}: AssociateDistributionWebACL must answer HTTP 200, got {} with {}",
            associated.status, associated.raw
        );
        awaited_deployment(&router, case, &id).await;
        let dialled = Dialled::of(&address, MATCHED_PATH, &domain).await;
        assert_refused_by_the_web_acl(&dialled, case, "with the web ACL associated", MATCHED_PATH);
        let dialled = Dialled::of(&address, UNMATCHED_PATH, &domain).await;
        if row.refuses_every_path {
            assert_refused_by_the_web_acl(
                &dialled,
                case,
                "with the web ACL associated",
                UNMATCHED_PATH,
            );
        } else {
            assert_origin_diagnosis(&dialled, case, "with the web ACL associated", UNMATCHED_PATH);
        }

        // AFTER THE DISASSOCIATION: nothing is in front of the distribution again, so the
        // refused request is answered the origin diagnosis on the very next dial.
        let version = current_version(&router, case, &id).await;
        let cleared = disassociate_web_acl(&router, &id, Some(&version)).await;
        assert_eq!(
            cleared.status, 200,
            "case {case}: DisassociateDistributionWebACL must answer HTTP 200, got {} with {}",
            cleared.status, cleared.raw
        );
        awaited_deployment(&router, case, &id).await;
        for path in [MATCHED_PATH, UNMATCHED_PATH] {
            let dialled = Dialled::of(&address, path, &domain).await;
            assert_origin_diagnosis(&dialled, case, "after the disassociation", path);
        }
    }
}
