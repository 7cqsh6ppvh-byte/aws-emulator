// SPDX-License-Identifier: CC0-1.0

//! The address a distribution publishes as its `DomainName`, read back out of the FILTERED
//! distribution listings and dialled as read.
//!
//! RULE: the address a service publishes for a client to dial belongs to the RESOURCE, so every
//! projection that reports it — not only the create's payload and the read, but each listing
//! that answers a `DistributionList` for a filter — reports the one authority this emulator
//! answers that distribution's edge on, and a viewer handed the value from any of them is served
//! there. `Distribution$DomainName` is "the domain name that corresponds to the distribution …
//! such as `d111111abcdef8.cloudfront.net`": the value a client composes
//! `<scheme>://<DomainName>/<object>` from, points a DNS record at and states as the host it
//! addressed. A projection that answered a name in a zone Amazon Web Services publishes its own
//! endpoints in would hand a client an address that resolves to nothing on the machine this
//! emulator runs on, so a viewer that read the value THERE could open no connection at all,
//! while a viewer that read it somewhere else could.
//!
//! What this suite adds to its siblings is the projection the value was read from.
//! [`crate::published_address_every_mint`] holds the minting payload, `GetDistribution`, the
//! unfiltered `ListDistributions` summary and the `UpdateDistribution` answer to this rule, and
//! [`crate::dialled_published_domain_name`] dials the value the minting call published; no suite
//! reads it out of a listing that FILTERS, which is how a client that holds a web ACL or a
//! connection mode rather than a distribution id finds its distributions.
//!
//! The rows span what the rule generalises over: the projection the value was read from — the
//! create's own payload, `GetDistribution`, `ListDistributions`,
//! `ListDistributionsByConnectionMode` and `ListDistributionsByWebACLId`, the last two being
//! every filtered listing of this service that answers a `DistributionList` and needs no
//! resource of another service to select by — crossed with the two distributions one engine
//! holds, which differ in the selector each is found under: one associated with a web ACL and
//! one associated with none, which is the `null` sentinel that listing documents. Each
//! distribution has an address of its own, so a listing reporting the other one's is a failure
//! here rather than a value that happens to serve.
//!
//! Every expected value is the address this emulator OPENED for that distribution, read from the
//! store the create wrote it to ([`crate::distribution_lifecycle::edge_listener_authority`]) — no
//! row states an address of its own, since the port is the host's to hand out.
//!
//! The harness is [`crate::distribution_lifecycle`]'s, the configuration and the viewer path are
//! [`crate::published_address_every_mint`]'s, the viewer dial is
//! [`crate::published_edge_address`]'s and the WAF Classic identifier is
//! [`crate::web_acl_association`]'s — each reused rather than copied.

use service_com_amazonaws_cloudfront_cloudfront2020_05_31::state::WEB_ACL_ID_NONE;
use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{
    awaited_deployment, call, create_distribution, edge_listener_authority, emulator_with_engine,
    get_distribution, is_published_edge_address, list_distributions, Answer, Config, Node,
    API_VERSION,
};
use crate::published_address_every_mint::{served_origin_config, ORIGIN_DOCUMENT, VIEWER_PATH};
use crate::published_edge_address::dial_as;
use crate::web_acl_association::CLASSIC_WEB_ACLS;

/// The `ConnectionMode` a configuration naming no tenancy member describes, from the model's
/// enum (`smithy_query(query="shape",shape="ConnectionMode")`, whose values are `direct` and
/// `tenant-only`): a distribution with a traffic domain of its own is a direct one, and only a
/// direct distribution publishes an address at all.
const DIRECT_CONNECTION_MODE: &str = "direct";

/// The `X-Cache` header CloudFront reports who produced an answer in, whichever of its values it
/// carries: what every row asserts is that the answer came from the EDGE at all, never which of
/// the edge's own sources served it.
const FROM_CLOUDFRONT: &str = "from cloudfront";

/// One distribution this suite creates: the selector its `ListDistributionsByWebACLId` row finds
/// it under, and the `WebACLId` its configuration states to be found there.
struct Subject {
    case: &'static str,
    caller_reference: &'static str,
    /// The `DistributionConfig$WebACLId` the create states, or `None` for a distribution
    /// associated with no web ACL at all.
    web_acl_id: Option<&'static str>,
}

/// The distributions under test: one associated with a web ACL and one associated with none, so
/// both selectors `ListDistributionsByWebACLId` answers for are covered and each listing has two
/// distributions to tell apart.
fn subjects() -> [Subject; 2] {
    // The WAF CLASSIC id a configuration may name ("to specify a web ACL created using WAF
    // Classic, use the ACL ID"), taken from the one catalog of those forms this crate's suites
    // share: it names a resource of a service this emulator holds no web ACL of, so the create
    // resolves nothing and the listing selector is the bare id, which is what a URI label can
    // carry.
    let classic_id = CLASSIC_WEB_ACLS
        .iter()
        .find(|(case, _)| *case == "waf-classic-id")
        .map(|(_, identifier)| *identifier)
        .expect("the shared catalog carries the bare WAF Classic id");
    [
        Subject {
            case: "a distribution associated with a web ACL",
            caller_reference: "ref-filtered-listing-with-web-acl",
            web_acl_id: Some(classic_id),
        },
        Subject {
            case: "a distribution associated with no web ACL",
            caller_reference: "ref-filtered-listing-without-web-acl",
            web_acl_id: None,
        },
    ]
}

impl Subject {
    /// The `DistributionConfig` this subject submits: the shared one whose origin is an endpoint
    /// this emulator really serves, plus the web ACL association this subject is selected by.
    fn config(&self) -> Config {
        Config {
            web_acl_id: self.web_acl_id.map(str::to_string),
            ..served_origin_config(self.caller_reference)
        }
    }

    /// The selector `ListDistributionsByWebACLId` finds this subject under: the identifier its
    /// configuration states, or the sentinel that listing documents for the distributions
    /// associated with no web ACL ("if you specify "null" for the ID, the request returns a list
    /// of the distributions that aren't associated with a web ACL").
    fn web_acl_selector(&self) -> &str {
        self.web_acl_id.unwrap_or(WEB_ACL_ID_NONE)
    }
}

/// Where a client read a distribution's `DomainName`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Projection {
    /// The payload of the call that minted the distribution.
    CreatePayload,
    /// `GET /2020-05-31/distribution/{Id}`.
    Read,
    /// The distribution's summary in `GET /2020-05-31/distribution`.
    Listing,
    /// Its summary in `GET /2020-05-31/distributionsByConnectionMode/{ConnectionMode}`.
    ByConnectionMode,
    /// Its summary in `GET /2020-05-31/distributionsByWebACLId/{WebACLId}`.
    ByWebAclId,
}

/// Every projection a client can read the published address from here, the two filtered listings
/// last.
const PROJECTIONS: [Projection; 5] = [
    Projection::CreatePayload,
    Projection::Read,
    Projection::Listing,
    Projection::ByConnectionMode,
    Projection::ByWebAclId,
];

impl Projection {
    /// The projection's own name, which every assertion names its row by.
    fn case(self) -> &'static str {
        match self {
            Projection::CreatePayload => "the create's payload",
            Projection::Read => "GetDistribution",
            Projection::Listing => "the ListDistributions summary",
            Projection::ByConnectionMode => "the ListDistributionsByConnectionMode summary",
            Projection::ByWebAclId => "the ListDistributionsByWebACLId summary",
        }
    }
}

/// The `DomainName` the summary of `id` carries in a `DistributionList` answer — the empty
/// string when the listing reported no summary for that distribution at all, which fails the row
/// that asked for it.
fn summary_domain(list: &Node, id: &str) -> String {
    list.child("Items")
        .map(|items| items.children_named("DistributionSummary"))
        .unwrap_or_default()
        .into_iter()
        .find(|summary| summary.text_at("Id").unwrap_or_default() == id)
        .and_then(|summary| summary.text_at("DomainName"))
        .unwrap_or_default()
        .to_string()
}

/// The status each projection is read from: the create is the one that MINTS the distribution,
/// which `CreateDistribution` answers 201 ("the fully qualified URI of the new distribution
/// resource just created" accompanies it), and every read below answers 200.
const CREATED: u16 = 201;
const READ: u16 = 200;

/// Assert that `answer` carries the `expected` status its projection is read from, and hand back
/// its document.
fn answered<'answer>(answer: &'answer Answer, case: &str, expected: u16) -> &'answer Node {
    assert_eq!(
        answer.status, expected,
        "case {case}: expected HTTP {expected} from the projection, got {} with {}",
        answer.status, answer.raw
    );
    answer.root()
}

/// What `projection` reports as the `DomainName` of the distribution `id`.
async fn reported_domain(
    router: &MultiServiceRouter,
    subject: &Subject,
    created: &Answer,
    id: &str,
    projection: Projection,
) -> String {
    let case = format!("{} / {}", subject.case, projection.case());
    match projection {
        // `Distribution` carries the member itself, so the read is of that element's own child
        // rather than of the first `DomainName` under it: the configuration beneath names the
        // ORIGIN's domain in a member of the same name.
        Projection::CreatePayload => answered(created, &case, CREATED)
            .text_at("DomainName")
            .unwrap_or_default()
            .to_string(),
        Projection::Read => {
            let read = get_distribution(router, id).await;
            answered(&read, &case, READ)
                .text_at("DomainName")
                .unwrap_or_default()
                .to_string()
        }
        Projection::Listing => {
            let listed = list_distributions(router, "").await;
            summary_domain(answered(&listed, &case, READ), id)
        }
        Projection::ByConnectionMode => {
            let listed = call(
                router,
                "GET",
                &format!("/{API_VERSION}/distributionsByConnectionMode/{DIRECT_CONNECTION_MODE}"),
                None,
                None,
            )
            .await;
            summary_domain(answered(&listed, &case, READ), id)
        }
        Projection::ByWebAclId => {
            let listed = call(
                router,
                "GET",
                &format!(
                    "/{API_VERSION}/distributionsByWebACLId/{}",
                    subject.web_acl_selector()
                ),
                None,
                None,
            )
            .await;
            summary_domain(answered(&listed, &case, READ), id)
        }
    }
}

/// Dial `domain` as a viewer handed exactly that value does — a socket to it, stating it as the
/// host it addressed — and assert that this emulator's edge answered with the origin's own
/// document.
async fn assert_serves(case: &str, domain: &str) {
    let served = dial_as(domain, "GET", VIEWER_PATH, domain).await;
    assert!(
        served.starts_with("HTTP/1.1 200"),
        "case {case}: expected the published address {domain:?} to serve the origin's answer, got \
         {served:?}"
    );
    assert!(
        served.contains(ORIGIN_DOCUMENT),
        "case {case}: expected the origin's own {ORIGIN_DOCUMENT} document from {domain:?}, got \
         {served:?}"
    );
    assert!(
        served.to_ascii_lowercase().contains(FROM_CLOUDFRONT),
        "case {case}: expected the answer from {domain:?} to come from the edge, got {served:?}"
    );
}

/// Whichever projection a client read the value from — the filtered listings included — it reads
/// the one address this emulator opened for that distribution, and dialling the value it read is
/// served by that distribution's edge.
#[tokio::test]
async fn every_filtered_listing_reports_the_address_the_edge_is_served_on() {
    let (router, engine) = emulator_with_engine();

    // Both distributions are created before either is dialled, so the propagation the clock owes
    // them runs for both at once rather than one after the other.
    let subjects = subjects();
    let mut created: Vec<(&Subject, Answer, String, String)> = Vec::new();
    for subject in &subjects {
        let case = subject.case;
        let answer = create_distribution(&router, &subject.config().xml()).await;
        assert_eq!(
            answer.status, CREATED,
            "case {case}: expected HTTP {CREATED} from CreateDistribution, got {} with {}",
            answer.status, answer.raw
        );
        let id = answer.root().text_at("Id").unwrap_or_default().to_string();
        assert!(
            !id.is_empty(),
            "case {case}: the create carried no Id: {}",
            answer.raw
        );
        // The address this emulator OPENED for it, which is what every projection below is held
        // to: read from the store the create wrote it to, because no modelled member carries the
        // listener's own authority.
        let opened = edge_listener_authority(&engine, case, &id);
        created.push((subject, answer, id, opened));
    }

    // Each distribution has an address of ITS OWN, so a projection reporting the other one's is
    // caught below rather than passing because the value happens to serve.
    let addresses: ::std::collections::BTreeSet<&String> =
        created.iter().map(|(_, _, _, opened)| opened).collect();
    assert_eq!(
        addresses.len(),
        created.len(),
        "expected each distribution to be served on an address of its own, got {addresses:?}"
    );

    for (subject, answer, id, opened) in &created {
        awaited_deployment(&router, subject.case, id).await;
        for projection in PROJECTIONS {
            let case = format!("{} / {}", subject.case, projection.case());
            let reported = reported_domain(&router, subject, answer, id, projection).await;
            assert!(
                is_published_edge_address(&reported),
                "case {case}: expected an address a client on this machine can dial (host:port) \
                 as the published DomainName, got {reported:?}"
            );
            assert_eq!(
                &reported, opened,
                "case {case}: expected the address this emulator opened for {id} ({opened:?}), \
                 got {reported:?}"
            );
            assert_serves(&case, &reported).await;
        }
    }
}
