// SPDX-License-Identifier: CC0-1.0

//! What a client does with the `DomainName` a distribution PUBLISHES, whichever surface it read
//! that value from — end to end over HTTP, with a Lambda function URL as the origin.
//!
//! RULE: a distribution the control plane reports `Deployed` publishes, as its `DomainName`, an
//! address this emulator serves that distribution's edge on — the same value from every surface
//! that reports it — so a client holding nothing but that value DIALS it and is answered there
//! from the origin the matched behaviour targets, through the edge: the origin's own bytes under
//! the edge's own `X-Cache` and `Via`, the headers the edge generates about the viewer's
//! connection at the origin, and a second request for the same object served from the cache with
//! no further origin request at all.
//!
//! `Distribution$DomainName` is "the distribution's CloudFront domain name. For example:
//! `d111111abcdef8.cloudfront.net`", and `DistributionSummary$DomainName` is "the domain name
//! that corresponds to the distribution" — one value per distribution, which a client composes
//! `https://<DomainName>/<path>` from. A name in a zone Amazon Web Services publishes its own
//! endpoints in resolves nowhere near the machine this emulator runs on, so a client handed one
//! opens no connection at all and NOTHING of the edge — the relay to the origin, the cache, the
//! generated headers — can be reached, while the control plane reports a healthy distribution.
//! So each row below takes the published value from one read, dials THAT value, and is served by
//! that distribution's edge.
//!
//! The rows differ along what the rule generalises over: the READ the client took the value from
//! (the create's own answer, the single-resource read, the collection listing, and a page of that
//! listing cut at `MaxItems`) crossed with the viewer path it then asked for (the root, a file, a
//! nested path, and one carrying a query string). Each row asks for a path of its own, so each is
//! an object of its own in the edge cache.
//!
//! The topology, the function URL origin, the dial of the published address and the invocation
//! counts are [`crate::edge_lambda_url_origin`]'s, reused rather than copied: the origin REPORTS
//! the request it was handed, so what reached it is read off its own answer, and how often it was
//! reached is read off Lambda's own `Invocations` series, which is the owning service's record of
//! it.

use crate::distribution_lifecycle::{is_published_edge_address, API_VERSION};
use crate::edge_lambda_url_origin::{
    element, Answered, Edge, Topology, ALL_VIEWER_AND_CLOUDFRONT, MISS,
};
// `X-Cache` for an answer the edge cache held, beside the `MISS` the origin produced: the value
// the sibling suites already share rather than another copy of the string.
use crate::edge_origin_response_headers::HIT;

/// The TTLs the behaviour's cache policy pins, in seconds: an hour, so the object the first
/// request of a row fills the cache with is still fresh when that row asks again. The suite's own
/// pinning, not a duration this service owes anyone.
const PINNED_TTL: i64 = 3600;

/// The shape of a `Via` value CloudFront states: a pseudonym in its own zone, followed by the
/// comment that names the service — `"<protocol> <pseudonym>.cloudfront.net (CloudFront)"`, so the
/// comment carries the space that separates it from the pseudonym.
const VIA_ZONE: &str = ".cloudfront.net";
const VIA_COMMENT: &str = " (CloudFront)";

/// The scheme every dial below really uses: these viewers dial the plaintext half of the one
/// address the distribution published, so this is the scheme the edge reports to the origin.
const DIALLED_SCHEME: &str = "http";

/// Which surface the client read the published `DomainName` from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Read {
    /// `CreateDistribution`'s own answer, which is where a client that just created one has it.
    Create,
    /// `GetDistribution`, the single-resource read.
    Get,
    /// `ListDistributions`, where the value travels in a `DistributionSummary`.
    List,
    /// `ListDistributions` cut at `MaxItems`, which is the page a paginating client reads.
    Page,
}

/// One row: the read the value came from, the viewer path dialled with it, and the path the
/// origin is then asked for.
struct Row {
    case: &'static str,
    read: Read,
    /// The path (and query) the viewer asks for. Each row's is its own, so each row is its own
    /// object in the edge cache.
    path: &'static str,
    /// The path the ORIGIN is asked for: the viewer's path without the query string, which is no
    /// part of a path.
    origin_path: &'static str,
}

/// The rows: every read appears, and every viewer path form appears.
const ROWS: [Row; 4] = [
    Row {
        case: "the create's own answer, dialled at the distribution's root",
        read: Read::Create,
        path: "/",
        origin_path: "/",
    },
    Row {
        case: "the single-resource read, dialled for a file",
        read: Read::Get,
        path: "/whoami.json",
        origin_path: "/whoami.json",
    },
    Row {
        case: "the collection listing, dialled for a nested path",
        read: Read::List,
        path: "/assets/reports/latest.json",
        origin_path: "/assets/reports/latest.json",
    },
    Row {
        case: "a page of that listing, dialled for a path carrying a query string",
        read: Read::Page,
        path: "/search?term=cloudfront&page=2",
        origin_path: "/search",
    },
];

/// One `DistributionConfig` over the function URL `origin`: one origin, one default behaviour
/// serving viewers either scheme under `cache_policy`, and the AWS-managed origin request policy
/// that forwards the viewer's parameters and the `CloudFront-*` headers the edge generates — so
/// the origin's report says what the edge told it about the viewer's connection.
fn config_xml(caller_reference: &str, origin: &str, cache_policy: &str) -> String {
    format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>{caller_reference}</CallerReference>\
         <Origins><Quantity>1</Quantity><Items><Origin>\
         <Id>function-url</Id><DomainName>{origin}</DomainName>\
         <CustomOriginConfig><HTTPPort>80</HTTPPort><HTTPSPort>443</HTTPSPort>\
         <OriginProtocolPolicy>https-only</OriginProtocolPolicy>\
         <OriginSslProtocols><Quantity>1</Quantity>\
         <Items><SslProtocol>TLSv1.2</SslProtocol></Items></OriginSslProtocols>\
         </CustomOriginConfig>\
         </Origin></Items></Origins>\
         <DefaultCacheBehavior><TargetOriginId>function-url</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
         <AllowedMethods><Quantity>2</Quantity>\
         <Items><Method>GET</Method><Method>HEAD</Method></Items></AllowedMethods>\
         <CachePolicyId>{cache_policy}</CachePolicyId>\
         <OriginRequestPolicyId>{ALL_VIEWER_AND_CLOUDFRONT}</OriginRequestPolicyId>\
         </DefaultCacheBehavior>\
         <Comment>a function url behind a distribution</Comment>\
         <Enabled>true</Enabled>\
         </DistributionConfig>"
    )
}

/// The cache policy the behaviour runs under: every TTL pinned to [`PINNED_TTL`] and nothing of
/// the viewer's request keyed, so a second request for the same path is the same cache key.
async fn cache_policy(topology: &Topology, setup: &str) -> String {
    let (status, raw) = topology
        .cloudfront(
            setup,
            "POST",
            &format!("/{API_VERSION}/cache-policy"),
            Some(&format!(
                "<CachePolicyConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
                 <Name>published-domain-name-from-every-read</Name>\
                 <MinTTL>{PINNED_TTL}</MinTTL><DefaultTTL>{PINNED_TTL}</DefaultTTL>\
                 <MaxTTL>{PINNED_TTL}</MaxTTL>\
                 <ParametersInCacheKeyAndForwardedToOrigin>\
                 <EnableAcceptEncodingGzip>false</EnableAcceptEncodingGzip>\
                 <EnableAcceptEncodingBrotli>false</EnableAcceptEncodingBrotli>\
                 <HeadersConfig><HeaderBehavior>none</HeaderBehavior></HeadersConfig>\
                 <CookiesConfig><CookieBehavior>none</CookieBehavior></CookiesConfig>\
                 <QueryStringsConfig><QueryStringBehavior>none</QueryStringBehavior>\
                 </QueryStringsConfig>\
                 </ParametersInCacheKeyAndForwardedToOrigin>\
                 </CachePolicyConfig>"
            )),
        )
        .await;
    assert_eq!(
        status, 201,
        "setup {setup:?}: CreateCachePolicy must be accepted, got {status} with {raw}"
    );
    let id = element(&raw, "Id");
    assert!(
        !id.is_empty(),
        "setup {setup:?}: the created cache policy reports no id: {raw}"
    );
    id
}

/// The `DomainName` the `DistributionSummary` for `id` carries in a listing body: the summary
/// states the distribution's own domain name ahead of the origins it names, so the value read out
/// of that one summary is the distribution's rather than an origin's.
fn listed_domain(body: &str, id: &str) -> String {
    body.split("<DistributionSummary>")
        .find(|summary| summary.contains(&format!("<Id>{id}</Id>")))
        .map(|summary| element(summary, "DomainName"))
        .unwrap_or_default()
}

/// The published `DomainName` as `row`'s own read reports it.
async fn domain_reported(topology: &Topology, row: &Row, id: &str, created: &Edge) -> String {
    let case = row.case;
    let (uri, listing) = match row.read {
        Read::Create => return created.domain.clone(),
        Read::Get => (format!("/{API_VERSION}/distribution/{id}"), false),
        Read::List => (format!("/{API_VERSION}/distribution"), true),
        Read::Page => (format!("/{API_VERSION}/distribution?MaxItems=1"), true),
    };
    let (status, raw) = topology.cloudfront(case, "GET", &uri, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the read {uri:?} must be answered, got {status} with {raw}"
    );
    let domain = if listing {
        listed_domain(&raw, id)
    } else {
        element(&raw, "DomainName")
    };
    assert!(
        !domain.is_empty(),
        "case {case:?}: the read {uri:?} reports no DomainName for {id}: {raw}"
    );
    domain
}

/// Whether `reported` is a country the edge resolved for the viewer: two uppercase letters, which
/// is the form `CloudFront-Viewer-Country` carries.
fn is_country_code(reported: &str) -> bool {
    reported.len() == 2 && reported.bytes().all(|byte| byte.is_ascii_uppercase())
}

/// A client holding nothing but the value a read reported as the distribution's `DomainName`
/// dials it and is served that distribution's edge over its function URL origin — and the second
/// request for the same object is served from the edge cache without asking the origin again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_domain_name_every_read_publishes_is_the_address_the_edge_answers_on() {
    let topology = Topology::new();
    let setup = "a function URL origin behind a deployed distribution";
    let function = "cf-published-domain-read";
    let origin = topology.public_function_url_host(setup, function).await;
    let policy = cache_policy(&topology, setup).await;
    let (id, _arn, created) = topology
        .created_distribution(
            setup,
            &config_xml("published-domain-name-from-every-read", &origin, &policy),
        )
        .await;
    topology.awaited_deployment(setup, &id).await;

    for row in &ROWS {
        let case = row.case;
        let published = domain_reported(&topology, row, &id, &created).await;

        // The published value is an address a client on this machine can dial, it is the ONE
        // address this emulator serves that distribution's edge on, and every read reports it.
        assert!(
            is_published_edge_address(&published),
            "case {case:?}: expected an address a client can dial (host:port), got {published:?}"
        );
        assert_eq!(
            published, created.domain,
            "case {case:?}: expected every read to report the one published address {:?}, got \
             {published:?}",
            created.domain
        );
        assert_eq!(
            Some(published.as_str()),
            created.address.as_deref(),
            "case {case:?}: expected the published value to be the address the edge is served on \
             ({:?}), got {published:?}",
            created.address
        );

        // The dial itself: a socket opened to the published value, stating it as the host it
        // addressed. Nothing else of this emulator is used to reach it.
        let viewer = Edge {
            domain: published.clone(),
            address: Some(published.clone()),
        };

        let before = topology.invocations(case, function).await;
        let miss = Answered::of_stating(case, &viewer, "GET", row.path, &[]).await;
        let fetched = topology.invocations(case, function).await;
        assert_eq!(
            miss.status, 200,
            "case {case:?}: expected the published address {published:?} to serve this object, \
             got {} with {:?}",
            miss.status, miss.raw
        );
        assert!(
            miss.carries_the_origins_bytes(),
            "case {case:?}: expected the origin's own bytes from {published:?}, got {:?}",
            miss.body
        );
        assert!(
            miss.reports_cache(MISS),
            "case {case:?}: expected X-Cache {MISS:?} for the answer the origin produced, got \
             {:?}",
            miss.raw
        );
        let via = miss.stated("via").unwrap_or_default();
        assert!(
            via.contains(VIA_ZONE) && via.ends_with(VIA_COMMENT),
            "case {case:?}: expected a Via naming the edge that relayed this answer, got \
             {via:?}"
        );
        assert_eq!(
            miss.stated("age"),
            None,
            "case {case:?}: the origin produced this answer for this request, so the edge states \
             no age about it, got {:?}",
            miss.stated("age")
        );
        assert!(
            (fetched - before - 1.0).abs() < 0.5,
            "case {case:?}: expected exactly one origin request for this object, but the \
             function's invocations moved from {before} to {fetched}"
        );

        // What the ORIGIN was handed: the viewer's own path, and the headers the edge generates
        // about the connection the viewer opened — which is what an origin doing scheme- or
        // geo-dependent work reads.
        let report = miss.report(case);
        let (origin_path, country, proto) = (
            report["path"].as_str().unwrap_or_default(),
            report["country"].as_str().unwrap_or_default(),
            report["proto"].as_str().unwrap_or_default(),
        );
        assert_eq!(
            origin_path, row.origin_path,
            "case {case:?}: expected the origin to be asked for {:?}, got {origin_path:?}",
            row.origin_path
        );
        assert!(
            is_country_code(country),
            "case {case:?}: expected the edge's own CloudFront-Viewer-Country at the origin, got \
             {country:?}"
        );
        assert_eq!(
            proto, DIALLED_SCHEME,
            "case {case:?}: expected CloudFront-Forwarded-Proto to be the scheme the viewer \
             dialled, got {proto:?}"
        );

        // The same request again: the edge already holds the object, so it answers from its cache
        // and the origin is not asked at all.
        let hit = Answered::of_stating(case, &viewer, "GET", row.path, &[]).await;
        let settled = topology.invocations(case, function).await;
        assert_eq!(
            hit.status, 200,
            "case {case:?}: expected the cached object from {published:?}, got {} with {:?}",
            hit.status, hit.raw
        );
        assert!(
            hit.reports_cache(HIT),
            "case {case:?}: expected X-Cache {HIT:?} for an object the edge holds, got {:?}",
            hit.raw
        );
        assert_eq!(
            hit.body, miss.body,
            "case {case:?}: expected the cached answer to be the one the origin produced, got \
             {:?}",
            hit.body
        );
        let age = hit.stated("age").unwrap_or_default();
        assert!(
            age.trim().parse::<u64>().is_ok(),
            "case {case:?}: expected an Age in seconds on an answer the edge held, got {age:?}"
        );
        assert!(
            (settled - fetched).abs() < 0.5,
            "case {case:?}: an answer the edge already holds must ask the origin for nothing, \
             but the function's invocations moved from {fetched} to {settled}"
        );
    }
}
