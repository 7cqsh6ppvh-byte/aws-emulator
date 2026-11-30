// SPDX-License-Identifier: CC0-1.0

//! Every PROJECTION of a distribution's published `DomainName`, dialled as published — and the
//! edge's own refusal answered there.
//!
//! RULE: the address an operation publishes for a resource's data plane is the address this
//! emulator serves that resource on, stated as a bare authority with no scheme, no userinfo and
//! no URI path in it — `Distribution$DomainName` is "the distribution's CloudFront domain name.
//! For example: `d111111abcdef8.cloudfront.net`", a value a client composes
//! `<scheme>://<DomainName>/<object>` from — and that address belongs to the RECORD rather than
//! to the call that minted it, so whichever projection a viewer read the value from, dialling it
//! reaches that distribution's edge and the edge ANSWERS: the origin's object for a request it
//! grants, and CloudFront's own refusal for one it does not.
//!
//! The rows span what the rule generalises over: every projection of a distribution that reports
//! a domain name — the create's own payload, `GetDistribution`, the `ListDistributions` summary
//! and the `UpdateDistribution` answer, which is the call that could move the address and does
//! not — crossed with the two outcomes the edge decides between, a request the matched cache
//! behaviour serves and one it refuses. The refusal row is the issue's point as much as the
//! served one: a denied viewer has to be told apart from a granted one AT the published address,
//! which a value nothing answers on cannot do, since both then fail to connect.
//!
//! Each dial is placed by the shared viewer client ([`crate::published_edge_address::dial_as`]),
//! handed the PUBLISHED value as the address to dial and as the host to state — nothing is read
//! out of this emulator's own records to reach it, so a published value carrying a URI path, or
//! naming a port no listener holds, fails these rows at the connect.
//!
//! The origin is an endpoint this emulator really serves — this service's own control-plane
//! host, whose `GET /2020-05-31/distribution` answers a `DistributionList` — so what the viewer
//! is served is an origin's own answer rather than bytes invented for a fetch nothing made.
//!
//! Which methods a cache behaviour admits is pinned by [`crate::edge_allowed_method_sets`], and
//! that the minting operations each publish an address of their own by
//! [`crate::published_address_every_mint`]; what this suite adds is the projection the value was
//! read from, and the refusal answered at it.
//!
//! The harness is the sibling suites': the router, the configuration builder, the dialable-form
//! predicate and the deployment poll loop are [`crate::distribution_lifecycle`]'s, the stored
//! configuration read is [`crate::connection_mode_immutable`]'s and the viewer dial is
//! [`crate::published_edge_address`]'s — each reused rather than copied.

use smithy_server_runtime::MultiServiceRouter;

use crate::connection_mode_immutable::get_distribution_config;
use crate::distribution_lifecycle::{
    awaited_deployment, create_distribution, edge_listener_authority, emulator_with_engine,
    get_distribution, is_published_edge_address, list_distributions, update_distribution, Answer,
};
use crate::published_address_every_mint::{served_origin_config, ORIGIN_DOCUMENT, VIEWER_PATH};
use crate::published_domain_name_viewer_traffic::header_value;
use crate::published_edge_address::dial_as;

/// A method the default cache behaviour of [`served_origin_config`] does not allow: with no
/// `AllowedMethods` stated, a behaviour allows `GET` and `HEAD`, so a `DELETE` is a request the
/// edge refuses itself.
const REFUSED_METHOD: &str = "DELETE";

/// The `DomainName` an answer reports for one distribution.
fn published_name(answer: &Answer) -> String {
    answer
        .root()
        .find_text("DomainName")
        .unwrap_or_default()
        .to_string()
}

// ---------------------------------------------------------------------------
// Where a viewer read the published value
// ---------------------------------------------------------------------------

/// The projection a viewer read a distribution's `DomainName` from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Projection {
    /// The payload of the call that minted the distribution.
    MintingCall,
    /// `GET /2020-05-31/distribution/<id>`.
    Read,
    /// The distribution's own summary in `GET /2020-05-31/distribution`.
    Listing,
    /// The answer to `PUT /2020-05-31/distribution/<id>/config`, the call that resubmits the
    /// whole configuration — and so the one that could move the address.
    Update,
}

/// Every projection of a distribution that reports a domain name.
const PROJECTIONS: [Projection; 4] = [
    Projection::MintingCall,
    Projection::Read,
    Projection::Listing,
    Projection::Update,
];

impl Projection {
    /// The projection's own name, which every assertion names its row by.
    fn case(self) -> &'static str {
        match self {
            Projection::MintingCall => "the minting call's payload",
            Projection::Read => "GetDistribution",
            Projection::Listing => "the ListDistributions summary",
            Projection::Update => "the UpdateDistribution answer",
        }
    }
}

/// One distribution: its id, the authority of the listener this emulator opened for it, and the
/// value each projection of it reports as its `DomainName`.
///
/// The configuration is resubmitted WHOLE here, which is what gives the update row its value: the
/// address has to survive a reconfiguration, because it belongs to the record rather than to a
/// call.
async fn published_by_every_projection(
    router: &MultiServiceRouter,
    engine: &::std::sync::Arc<engine::InMemoryEngine>,
    case: &str,
    reference: &str,
) -> (String, String, Vec<(Projection, String)>) {
    let created = create_distribution(router, &served_origin_config(reference).xml()).await;
    assert_eq!(
        created.status, 201,
        "case {case}: expected HTTP 201 from the create, got {} with {}",
        created.status, created.raw
    );
    let id = created.root().text_at("Id").unwrap_or_default().to_string();
    assert!(
        !id.is_empty(),
        "case {case}: the create carried no Id: {}",
        created.raw
    );
    let etag = created.header("etag").to_string();

    let read = get_distribution(router, &id).await;
    assert_eq!(
        read.status, 200,
        "case {case}: expected HTTP 200 from GetDistribution, got {} with {}",
        read.status, read.raw
    );

    let listed = list_distributions(router, "").await;
    assert_eq!(
        listed.status, 200,
        "case {case}: expected HTTP 200 from ListDistributions, got {} with {}",
        listed.status, listed.raw
    );
    let summary_domain = listed
        .root()
        .child("Items")
        .map(|items| items.children_named("DistributionSummary"))
        .unwrap_or_default()
        .into_iter()
        .find(|summary| summary.text_at("Id").unwrap_or_default() == id)
        .and_then(|summary| summary.text_at("DomainName"))
        .unwrap_or_default()
        .to_string();

    let stored = get_distribution_config(router, &id).await;
    assert_eq!(
        stored.status, 200,
        "case {case}: expected HTTP 200 from GetDistributionConfig, got {} with {}",
        stored.status, stored.raw
    );
    let updated = update_distribution(router, &id, &stored.raw, Some(&etag)).await;
    assert_eq!(
        updated.status, 200,
        "case {case}: expected HTTP 200 from UpdateDistribution, got {} with {}",
        updated.status, updated.raw
    );

    // One entry per projection of the table, so a projection cannot be left out of the rows
    // without being taken out of the table itself.
    let published = PROJECTIONS
        .iter()
        .map(|projection| {
            let value = match projection {
                Projection::MintingCall => published_name(&created),
                Projection::Read => published_name(&read),
                Projection::Listing => summary_domain.clone(),
                Projection::Update => published_name(&updated),
            };
            (*projection, value)
        })
        .collect();
    // The address the emulator OPENED for this distribution, read out of the store the create
    // wrote it to: what every projection is held to, so a value of the right form naming
    // anything else fails the rows below rather than being compared only against itself.
    let authority = edge_listener_authority(engine, case, &id);
    (id, authority, published)
}

/// Whether an answer off the wire was produced by the EDGE: CloudFront reports where it came
/// from in `X-Cache`, which an origin answered directly carries nothing of.
///
/// The header is read by the sibling suites' reader
/// ([`crate::published_domain_name_viewer_traffic::header_value`]), so an answer that came back
/// on a connection has its headers read in one place.
fn reported_by_the_edge(answer: &str) -> bool {
    let head = answer
        .split_once("\r\n\r\n")
        .map_or(answer, |(head, _body)| head);
    header_value(head, "x-cache")
        .to_ascii_lowercase()
        .contains("from cloudfront")
}

// ---------------------------------------------------------------------------
// The rules
// ---------------------------------------------------------------------------

/// RULE: every projection of a distribution reports the one address its edge is served on, and a
/// viewer that dials the value any of them reported is answered there with the origin's own
/// object, reported by the edge.
#[tokio::test]
async fn every_projection_of_the_published_domain_name_is_dialled_and_served() {
    let (router, engine) = emulator_with_engine();
    let case = "every projection of one published address";
    let (id, expected, published) =
        published_by_every_projection(&router, &engine, case, "ref-projection-dialled").await;
    awaited_deployment(&router, case, &id).await;

    for (projection, value) in &published {
        let case = format!("{case}, read from {}", projection.case());
        assert!(
            is_published_edge_address(value),
            "case {case}: expected a bare authority this emulator answers on (host:port, with \
             no scheme, no userinfo and no URI path), got {value:?}"
        );
        assert_eq!(
            *value, expected,
            "case {case}: expected the address this emulator opened for the distribution \
             ({expected:?}), got {value:?}"
        );
        let served = dial_as(value, "GET", VIEWER_PATH, value).await;
        assert!(
            served.starts_with("HTTP/1.1 200"),
            "case {case}: expected the published {value} to serve the origin's answer, got \
             {served:?}"
        );
        assert!(
            served.contains(ORIGIN_DOCUMENT),
            "case {case}: expected the origin's own {ORIGIN_DOCUMENT} through the published \
             {value}, got {served:?}"
        );
        assert!(
            reported_by_the_edge(&served),
            "case {case}: expected the edge's own X-Cache report on the answer from {value}, got \
             {served:?}"
        );
    }
}

/// RULE: the published address answers a viewer the edge REFUSES as well as one it serves — the
/// refusal is CloudFront's own, with no origin bytes in it — so a denied request and a granted
/// one are told apart at the address the distribution published, whichever projection the viewer
/// read that address from.
#[tokio::test]
async fn every_projection_of_the_published_domain_name_answers_a_refused_viewer() {
    let (router, engine) = emulator_with_engine();
    let case = "a refused viewer at every projection of one published address";
    let (id, _authority, published) =
        published_by_every_projection(&router, &engine, case, "ref-projection-refused").await;
    awaited_deployment(&router, case, &id).await;

    for (projection, value) in &published {
        let case = format!("{case}, read from {}", projection.case());
        let refused = dial_as(value, REFUSED_METHOD, VIEWER_PATH, value).await;
        assert!(
            refused.starts_with("HTTP/1.1 403"),
            "case {case}: expected CloudFront's own 403 for a {REFUSED_METHOD} at the published \
             {value}, got {refused:?}"
        );
        assert!(
            !refused.contains(ORIGIN_DOCUMENT),
            "case {case}: expected no origin bytes in a refusal CloudFront produced at {value}, \
             got {refused:?}"
        );
        // The same address still serves what the behaviour DOES allow, so the refusal above is
        // the edge's decision about the request and not an address that stopped answering.
        let served = dial_as(value, "GET", VIEWER_PATH, value).await;
        assert!(
            served.starts_with("HTTP/1.1 200") && reported_by_the_edge(&served),
            "case {case}: expected the published {value} to keep serving what the behaviour \
             allows, got {served:?}"
        );
    }
}
