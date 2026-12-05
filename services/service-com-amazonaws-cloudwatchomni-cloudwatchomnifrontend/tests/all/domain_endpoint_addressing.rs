// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the ADDRESSES a CloudWatchOmni domain is announced at —
//! `Domain.domainEndpointUrl` ("The HTTPS endpoint URL for accessing the domain") and every
//! `Domain.customEndpointUrls` entry ("Additional endpoint URLs derived from the domain
//! name").
//!
//! The RULE this suite asserts: each member is an `https` URL whose LEFTMOST HOST LABEL is
//! the identity it belongs to — the domain's id for `domainEndpointUrl`, the domain's name
//! for each `customEndpointUrls` entry — over the ONE zone this service publishes its domain
//! endpoints in, with no port and no path. It follows that
//!
//! * the announced address does NOT follow the request: every request that reads one domain,
//!   whatever address it reached this emulator at and however it carried that address, is
//!   answered the same two URLs;
//! * every operation that reports a domain (the create, the read, the patch) announces one
//!   set of addresses, and a read leaves the record alone;
//! * the published address is one this emulator SERVES: a fetch of it renders the stored
//!   domain, and an address of the same shape naming a domain this emulator does not hold
//!   renders no domain.
//!
//! Each row of each table differs along what the rule generalises over — the form the
//! request carried its host in (a `Host` header, an absolute-form target, neither), the
//! address shapes a client reaches an emulator on (an IPv4 address, a loopback name, a
//! bracketed IPv6 literal, a name with no port), a host naming the service itself, and which
//! of the two endpoint members is read. Every assertion names its case and the actual value.

use std::sync::Arc;

use aws_smithy_schema::codec::{Codec, FinishSerializer};
use aws_smithy_schema::serde::ShapeSerializer;
use aws_smithy_schema_server::{CborCodec, DeserializableStruct};
use smithy_server_runtime::{
    EmbeddedEmulator, MultiServiceRouter, Operation, OperationContext, Service,
};

use service_com_amazonaws_cloudwatchomni_cloudwatchomnifrontend as omni;

use omni::ops::create_domain::CreateDomain;
use omni::ops::get_domain::GetDomain;
use omni::ops::types::{
    CreateDomainInput, Domain, GetDomainInput, GetDomainOutput, UpdateDomainInput,
    GET_DOMAIN_INPUT_SCHEMA,
};
use omni::ops::update_domain::UpdateDomain;

/// The region the suite signs for.
pub(crate) const REGION: &str = "us-west-2";

/// The ONE zone this service's domain endpoints are published in — the suffix every announced
/// endpoint's identity label sits on, for every domain and every request.
///
/// The model fixes no hostname, so this is the service's published endpoint identity, written
/// out here rather than read off the code under test.
pub(crate) const DOMAIN_ENDPOINT_ZONE: &str = "cloudwatch-omni.global.app.aws";

/// The request parts a row drives its calls with: a SigV4 credential scope naming this
/// service and the Region the handlers record, the request target `uri`, and the `Host`
/// header the client stated, when it stated one.
pub(crate) fn signed_parts(host: Option<&str>, uri: &str) -> http::request::Parts {
    let mut builder = http::Request::builder()
        .method("POST")
        .uri(uri)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEMULATOR/20260101/{REGION}/cloudwatch/aws4_request, \
                 SignedHeaders=host, Signature=emulator"
            ),
        );
    if let Some(host) = host {
        builder = builder.header("host", host);
    }
    let (parts, ()) = builder
        .body(())
        .expect("a well-formed request")
        .into_parts();
    parts
}

/// The modelled request target this service's operations are addressed at.
pub(crate) const MODELLED_TARGET: &str = "/service/CloudWatchOmniFrontend/operation/Unused";

/// One emulator: one shared engine and the service mounted on a router, driven through
/// whichever request parts a case hands it.
///
/// Shared with the sibling suites that drive the same addresses
/// (`crate::domain_endpoint_identity_label`), so one harness stands up one emulator.
pub(crate) struct Omni {
    engine: Arc<engine::InMemoryEngine>,
    service: omni::EmulatedService<engine::InMemoryEngine>,
    router: MultiServiceRouter,
}

impl Omni {
    pub(crate) fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        // The router's service and the operations constructed below hold the SAME engine, so
        // both front doors read and write one store.
        router.register_service(omni::EmulatedService::new(Arc::clone(&engine)));
        Self {
            service: omni::EmulatedService::new(Arc::clone(&engine)),
            engine,
            router,
        }
    }

    fn ctx<'a>(&'a self, parts: &'a http::request::Parts) -> OperationContext<'a> {
        OperationContext::new(
            parts,
            self.service.definition().identity(),
            EmbeddedEmulator::from_router(self.router.clone()),
        )
    }

    /// The account's domain, created through the handler that persists it, for a request
    /// carrying `parts`.
    pub(crate) async fn create_domain(&self, parts: &http::request::Parts, name: &str) -> Domain {
        CreateDomain::new(Arc::clone(&self.engine))
            .handle(
                CreateDomainInput {
                    name: name.to_string(),
                    identity_providers: vec!["IAM".to_string()],
                    client_token: Some(format!("token-{name}")),
                    ..Default::default()
                },
                &self.ctx(parts),
            )
            .await
            .unwrap_or_else(|error| panic!("case {name:?}: the domain create failed: {error:?}"))
            .domain
    }

    pub(crate) async fn get_domain(&self, parts: &http::request::Parts, domain_id: &str) -> Domain {
        GetDomain::new(Arc::clone(&self.engine))
            .handle(
                GetDomainInput {
                    domain_id: domain_id.to_string(),
                },
                &self.ctx(parts),
            )
            .await
            .unwrap_or_else(|error| panic!("GetDomain({domain_id}) failed: {error:?}"))
            .domain
    }

    pub(crate) async fn rename_domain(
        &self,
        parts: &http::request::Parts,
        domain_id: &str,
        name: &str,
    ) -> Domain {
        UpdateDomain::new(Arc::clone(&self.engine))
            .handle(
                UpdateDomainInput {
                    domain_id: domain_id.to_string(),
                    name: Some(name.to_string()),
                    ..Default::default()
                },
                &self.ctx(parts),
            )
            .await
            .unwrap_or_else(|error| panic!("UpdateDomain({domain_id}) failed: {error:?}"))
            .domain
    }

    /// Dispatch one GET (or HEAD) over HTTP through the router, as a client HOLDING an
    /// announced endpoint URL and a credential does: the URL as it was handed out, and the
    /// SigV4 credential every caller of this emulator signs with — a domain is reached
    /// through an authenticated session, so this is the fetch that is answered the domain.
    pub(crate) async fn fetch(&self, method: &str, url: &str) -> (u16, String, String) {
        self.dispatch(self.request(method, url, None, true)).await
    }

    /// [`Self::fetch`] for a client that presents NO credential at all.
    pub(crate) async fn fetch_unsigned(&self, method: &str, url: &str) -> (u16, String, String) {
        self.dispatch(self.request(method, url, None, false)).await
    }

    /// Dispatch one GET (or HEAD) the way a client that RESOLVED an announced host sends it:
    /// an origin-form target and the announced `host[:port]` in the `Host` header, which is
    /// what reaches this emulator over the wire once the name resolves to the interface it is
    /// bound on. Presents a credential, like [`Self::fetch`].
    pub(crate) async fn fetch_at_host(
        &self,
        method: &str,
        host: &str,
        path: &str,
    ) -> (u16, String, String) {
        self.dispatch(self.request(method, path, Some(host), true))
            .await
    }

    /// [`Self::fetch_at_host`] for a client that presents NO credential at all.
    pub(crate) async fn fetch_at_host_unsigned(
        &self,
        method: &str,
        host: &str,
        path: &str,
    ) -> (u16, String, String) {
        self.dispatch(self.request(method, path, Some(host), false))
            .await
    }

    /// One fetch: the method, the target, the `Host` header when the caller resolved a name,
    /// and whether it presents a credential.
    fn request(
        &self,
        method: &str,
        uri: &str,
        host: Option<&str>,
        signed: bool,
    ) -> http::Request<bytes::Bytes> {
        let mut builder = http::Request::builder().method(method).uri(uri);
        if let Some(host) = host {
            builder = builder.header("host", host);
        }
        if signed {
            builder = builder.header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEMULATOR/20260101/{REGION}/cloudwatch/aws4_request, \
                     SignedHeaders=host, Signature=emulator"
                ),
            );
        }
        builder
            .body(bytes::Bytes::new())
            .expect("a well-formed fetch")
    }

    /// The status, the media type and the body of one dispatched request.
    async fn dispatch(&self, request: http::Request<bytes::Bytes>) -> (u16, String, String) {
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let media_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        (
            status,
            media_type,
            String::from_utf8_lossy(response.body()).to_string(),
        )
    }

    /// `GetDomain` over the rpcv2Cbor wire through the router, for a request whose `Host`
    /// header the row chose — the path a real client takes.
    async fn get_domain_over_the_wire(&self, host: &str, domain_id: &str) -> Domain {
        let codec = CborCodec::default();
        let mut serializer = codec.create_serializer();
        serializer
            .write_struct(
                GET_DOMAIN_INPUT_SCHEMA,
                &GetDomainInput {
                    domain_id: domain_id.to_string(),
                },
            )
            .expect("the input shape serializes");
        let request = http::Request::builder()
            .method("POST")
            .uri("/service/CloudWatchOmniFrontend/operation/GetDomain")
            .header("content-type", "application/cbor")
            .header("smithy-protocol", "rpc-v2-cbor")
            .header("host", host)
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEMULATOR/20260101/{REGION}/cloudwatch/aws4_request, \
                     SignedHeaders=host, Signature=emulator"
                ),
            )
            .body(bytes::Bytes::from(serializer.finish()))
            .expect("a well-formed rpcv2Cbor request");
        let response = self.router.dispatch(request).await;
        assert_eq!(
            response.status().as_u16(),
            200,
            "case {host:?}: GetDomain over the wire answered {}: {:?}",
            response.status(),
            String::from_utf8_lossy(response.body())
        );
        let body = response.body().clone();
        let mut deserializer = codec.create_deserializer(&body);
        GetDomainOutput::deserialize(&mut deserializer)
            .expect("the output deserializes")
            .domain
    }
}

/// The addresses a request reaches this emulator at, every one of which is answered the SAME
/// announced suffix: the zone this service publishes its domain endpoints in
/// ([`DOMAIN_ENDPOINT_ZONE`]). The rows exist to prove that independence — an IP literal with
/// a port, the loopback name on another port, a bracketed IPv6 literal, an address with no
/// port, a second address of the interface, an absolute-form target carrying no header, one of
/// AWS's own hosts (which is what an in-process call of another service addresses), any other
/// named host, and no host at all.
///
/// Rows: (case, the `Host` header the request carried, the request target, the suffix).
pub(crate) fn reached_addresses() -> Vec<(&'static str, Option<&'static str>, &'static str, String)>
{
    let published = DOMAIN_ENDPOINT_ZONE.to_string();
    vec![
        (
            "an IPv4 literal with a port",
            Some("127.0.0.1:9297"),
            MODELLED_TARGET,
            published.clone(),
        ),
        (
            "the loopback name on another port",
            Some("localhost:19297"),
            MODELLED_TARGET,
            published.clone(),
        ),
        (
            "a bracketed IPv6 literal",
            Some("[::1]:443"),
            MODELLED_TARGET,
            published.clone(),
        ),
        (
            "an address with no port",
            Some("127.0.0.1"),
            MODELLED_TARGET,
            published.clone(),
        ),
        (
            "another loopback address of the interface",
            Some("127.0.0.2:19297"),
            MODELLED_TARGET,
            published.clone(),
        ),
        (
            "an absolute-form target and no header",
            None,
            "https://192.0.2.10:8443/service/CloudWatchOmniFrontend/operation/Unused",
            published.clone(),
        ),
        (
            "a caller that addressed one of AWS's own hosts",
            Some("cloudwatch-omni.us-west-2.amazonaws.com"),
            MODELLED_TARGET,
            published.clone(),
        ),
        (
            "a caller that addressed some other named host",
            Some("omni.endpoint.example.test:8443"),
            MODELLED_TARGET,
            published.clone(),
        ),
        ("no host at all", None, MODELLED_TARGET, published),
    ]
}

/// Assert that `domain` announces both endpoint members over `suffix` — the one zone this
/// service publishes its domain endpoints in — with the domain's id as the leftmost label of
/// one and its name as the leftmost label of the other, and no port or path on either.
pub(crate) fn assert_announced_on(case: &str, domain: &Domain, suffix: &str) {
    let expected_id_endpoint = format!("https://{}.{suffix}", domain.domain_id);
    assert_eq!(
        domain.domain_endpoint_url, expected_id_endpoint,
        "case {case:?}: expected domainEndpointUrl {expected_id_endpoint:?}, got {:?}",
        domain.domain_endpoint_url
    );
    let name = domain
        .name
        .clone()
        .unwrap_or_else(|| panic!("case {case:?}: the created domain reports its name"));
    let expected_custom = vec![format!("https://{name}.{suffix}")];
    let custom = domain.custom_endpoint_urls.clone().unwrap_or_default();
    assert_eq!(
        custom, expected_custom,
        "case {case:?}: expected customEndpointUrls {expected_custom:?}, got {custom:?}"
    );
    for url in std::iter::once(&domain.domain_endpoint_url).chain(custom.iter()) {
        let dialled = url
            .strip_prefix("https://")
            .unwrap_or_else(|| panic!("case {case:?}: {url:?} is not an https URL"));
        assert!(
            !dialled.contains(':') && !dialled.contains('/'),
            "case {case:?}: an announced URL carries no port and no path, got {url:?}"
        );
    }
}

/// RULE: both endpoint members carry their own identity as the leftmost host label over the
/// one zone this service publishes its domain endpoints in, whatever address the request
/// reached this emulator at and whichever form it carried that address in.
#[tokio::test]
async fn every_operation_announces_the_published_zone_whatever_address_the_request_reached() {
    // Rows differ along the form the host arrived in and the address shape it named — see
    // [`reached_addresses`].
    for (case, host, uri, suffix) in reached_addresses() {
        // One emulator per row: an account holds at most one domain, so each row creates its
        // own.
        let omni = Omni::new();
        let parts = signed_parts(host, uri);
        let created = omni.create_domain(&parts, "omni-announced").await;
        assert_announced_on(&format!("{case} (CreateDomain)"), &created, &suffix);

        let fetched = omni.get_domain(&parts, &created.domain_id).await;
        assert_announced_on(&format!("{case} (GetDomain)"), &fetched, &suffix);

        let renamed = omni
            .rename_domain(&parts, &created.domain_id, "omni-announced-renamed")
            .await;
        assert_announced_on(&format!("{case} (UpdateDomain)"), &renamed, &suffix);
    }
}

/// RULE: the announced address does not follow the request, so two readers reached at two
/// addresses are handed the same two URLs — and the read writes nothing, so the record is
/// unchanged when the first caller comes back.
#[tokio::test]
async fn every_reader_is_announced_the_same_addresses_and_the_read_leaves_the_record_alone() {
    let omni = Omni::new();
    let first = signed_parts(Some("127.0.0.1:9297"), MODELLED_TARGET);
    let second = signed_parts(Some("localhost:19297"), MODELLED_TARGET);
    let created = omni.create_domain(&first, "omni-two-addresses").await;
    assert_announced_on("the create's own address", &created, DOMAIN_ENDPOINT_ZONE);

    // Rows differ along the address the reader was reached at, in both orders, so neither
    // read can be answered from a value the other one left behind.
    for (case, parts) in [
        ("the other address", &second),
        ("the create's address again", &first),
        ("the other address once more", &second),
    ] {
        let fetched = omni.get_domain(parts, &created.domain_id).await;
        assert_announced_on(case, &fetched, DOMAIN_ENDPOINT_ZONE);
        assert_eq!(
            (
                fetched.domain_id.as_str(),
                fetched.name.as_deref(),
                fetched.domain_arn.as_str(),
                fetched.status.as_str()
            ),
            (
                created.domain_id.as_str(),
                created.name.as_deref(),
                created.domain_arn.as_str(),
                created.status.as_str()
            ),
            "case {case:?}: a read changed the domain it reports, got {fetched:?}"
        );
    }
}

/// RULE: the response announces the published zone over the wire too, whatever host the
/// request stated — the whole point being that a client can open what it was handed.
#[tokio::test]
async fn the_wire_response_announces_the_published_zone_whatever_host_the_request_carried() {
    let omni = Omni::new();
    let parts = signed_parts(Some("127.0.0.1:9297"), MODELLED_TARGET);
    let created = omni.create_domain(&parts, "omni-wire-endpoints").await;

    // Rows differ along the host the wire client stated: an address with a port, the loopback
    // name on another port, and a bracketed IPv6 literal.
    for host in ["127.0.0.1:9297", "localhost:19297", "[::1]:443"] {
        let domain = omni.get_domain_over_the_wire(host, &created.domain_id).await;
        assert_announced_on(host, &domain, DOMAIN_ENDPOINT_ZONE);
    }
}

/// RULE: the announced address is one this emulator SERVES — a fetch of either endpoint
/// renders the stored domain, the local path addressing reaches the same page, and an address
/// of the same shape naming a domain this emulator does not hold renders none.
#[tokio::test]
async fn a_fetch_of_an_announced_endpoint_reaches_the_stored_domain() {
    let omni = Omni::new();
    let parts = signed_parts(Some("127.0.0.1:9297"), MODELLED_TARGET);
    let created = omni.create_domain(&parts, "omni-served").await;
    let name = created.name.clone().expect("the create reports its name");
    let custom = created
        .custom_endpoint_urls
        .clone()
        .unwrap_or_default()
        .first()
        .cloned()
        .expect("the create reports an endpoint derived from its name");

    // Rows differ along which announced endpoint is opened and how: the id-addressed URL as
    // handed out, the name-addressed one, the id-addressed URL with the trailing slash a
    // browser normalises an address to, and a HEAD that asks only what is there.
    for (case, method, url) in [
        (
            "the id-addressed endpoint",
            "GET",
            created.domain_endpoint_url.clone(),
        ),
        ("the name-derived endpoint", "GET", custom.clone()),
        (
            "the id-addressed endpoint with a trailing slash",
            "GET",
            format!("{}/", created.domain_endpoint_url),
        ),
        (
            "a HEAD of the id-addressed endpoint",
            "HEAD",
            created.domain_endpoint_url.clone(),
        ),
        (
            "the id-addressed endpoint on another address of this emulator",
            "GET",
            format!(
                "https://localhost:19297{}",
                omni::state::domain_endpoint_path(&created.domain_id)
            ),
        ),
        (
            "the name-derived endpoint on another address of this emulator",
            "GET",
            format!(
                "https://localhost:19297{}",
                omni::state::domain_name_endpoint_path(&name)
            ),
        ),
    ] {
        let (status, media_type, body) = omni.fetch(method, &url).await;
        assert_eq!(
            status, 200,
            "case {case:?}: fetching {url:?} answered {status}: {body:?}"
        );
        assert!(
            media_type.starts_with("text/html"),
            "case {case:?}: expected a web page, got content-type {media_type:?}"
        );
        if method == "GET" {
            for stated in [created.domain_id.as_str(), name.as_str(), REGION] {
                assert!(
                    body.contains(stated),
                    "case {case:?}: expected the page to state {stated:?}, got {body:?}"
                );
            }
        } else {
            assert!(
                body.is_empty(),
                "case {case:?}: a HEAD carries no body, got {body:?}"
            );
        }
    }

    // Rows differ along what the address of this shape names: a domain id this emulator holds
    // nothing under and a domain name it holds nothing under — neither of which may render a
    // domain.
    let announced_authority = "127.0.0.1:9297";
    for (case, url) in [
        (
            "an id this emulator holds no domain under",
            format!(
                "https://{announced_authority}{}",
                omni::state::domain_endpoint_path("d-doesnotexist")
            ),
        ),
        (
            "a name this emulator holds no domain under",
            format!(
                "https://{announced_authority}{}",
                omni::state::domain_name_endpoint_path("omni-nothing")
            ),
        ),
    ] {
        let (status, _media_type, body) = omni.fetch("GET", &url).await;
        assert_eq!(
            status, 404,
            "case {case:?}: fetching {url:?} answered {status}: {body:?}"
        );
        assert!(
            !body.contains(&created.domain_id),
            "case {case:?}: expected no domain, got {body:?}"
        );
    }

    // A path BELOW an announced endpoint is not that endpoint: the endpoint is one page at the
    // root of its host rather than a path space, so nothing there renders the domain's page.
    let (status, _media_type, body) = omni
        .fetch("GET", &format!("{}/auth/code", created.domain_endpoint_url))
        .await;
    assert_ne!(
        status, 200,
        "case \"a path below the endpoint\": expected no page, got {status}: {body:?}"
    );
    assert!(
        !body.contains(REGION),
        "case \"a path below the endpoint\": expected no domain page, got {body:?}"
    );
}
