// SPDX-License-Identifier: CC0-1.0

//! The gallery ADDRESS this service publishes — for the registry and for every repository
//! in it — driven end to end over the wire.
//!
//! ONE rule is under test, because the model states one kind of value twice:
//! `Registry$registryUri` ("The URI of a public registry. The URI contains a universal
//! prefix and the registry alias") and `Repository$repositoryUri` ("The URI for the
//! repository. You can use this URI for container image `push` and `pull` operations") each
//! LEAD with that universal prefix — the two fixed labels `public` and `ecr` — written over a
//! zone and a port of THIS emulator: the zone the address it is SERVED at is announced in (the
//! authority of the base `OperationContext::endpoint` reports, or the zone RFC 6761 reserves for
//! the loopback interface the core binds on when that address is an IP literal), carrying that
//! address's own port. Then comes the
//! account's primary registry alias
//! (`RegistryAlias$primaryRegistryAlias`, "displayed in both the repository URL and the image
//! URI used in the docker pull commands") — the opaque eight-character identifier the registry
//! was assigned — and, for a repository, its own name. Nothing else belongs in either: the
//! owning account is reported in `registryId`, and a public registry is global, so no Region
//! appears either.
//!
//! The PORT of the serving address is carried too, because that is the half of it a client
//! cannot assume: this emulator answers on the port the core bound, not on the port a bare
//! registry host implies. No address AWS serves is published
//! — the gallery's own universal-prefix host, or any zone AWS publishes its endpoints in —
//! since a push or a pull aimed there leaves the emulated environment altogether. An in-process
//! image fetch resolves a reference composed on the
//! published address through this crate's own reading of one, which reads the fixed labels a
//! container definition written for AWS carries just as readily.
//!
//! The class the rule generalises over is the endpoint a call arrived on crossed with the
//! repository name and the operation reporting the URI — and what is published is INVARIANT
//! under the first of those, because an endpoint is the caller's own claim about where it
//! dialled: so the rows span the endpoint forms a caller reaches this emulator by — the
//! emulator's own socket, a loopback name with
//! another port, a bracketed IPv6 literal, an endpoint carried only on the request URI, this
//! service's own endpoint host (which AWS publishes), the
//! gallery AWS serves, a `Host` that is no endpoint at all, a routable address a wildcard
//! bind was reached by, a host name an operator points a client at, a public-registry name a
//! caller wrote over this emulator's own zone, and no `Host` at all —
//! crossed
//! with the repository-name forms the modelled `RepositoryName` pattern admits, and every one
//! of them is published the one authority composed over the address this process answers on. No
//! row is the
//! recorded request. The address this process is SERVED at is spanned by the last three tests,
//! which serve one emulator per form of it and assert that what is published moves with that
//! address and with nothing else.
//!
//! The composition AWS documents is preserved throughout: a repository's URI is the
//! registry's URI followed by the repository's name, and the four operations that publish
//! one (`CreateRepository`, `DescribeRepositories` filtered and unfiltered,
//! `DeleteRepository`, `DescribeRegistries`) agree for the same repository. The last two
//! tests are what the rule is FOR: the authority the published URI names is dialled and this
//! emulator answers the registry API there, and an image pushed to a repository is pulled
//! back through a container reference composed on the `repositoryUri` the API handed out.
//!
//! A PAGE of repositories is where the composition is read element by element: every element
//! of `DescribeRepositories$repositories` carries the registry's URI followed by THAT
//! element's own `repositoryName`, so a client that enumerates push targets and then pushes
//! to each one reaches the repository it meant rather than its neighbour. That is asserted
//! over the page a registry holding several repositories answers with, over each page of a
//! `maxResults` walk, over a named subset asked for in another order, and over what is left
//! after one repository is deleted.
//!
//! The last two tests take the same rule to DRAWN inputs — endpoints over the host forms a
//! caller reaches this emulator by crossed with the ports and the two places a request states
//! one, and repository names drawn from the modelled `RepositoryName` pattern — and to the
//! rule's FIXPOINT: the authority published is itself an address this gallery answers at, so
//! a client that dials what it was handed is published that very authority again rather than
//! a name composed over it.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_ecrpublic_spencerfrontendservice::state::registry_address;
use service_com_amazonaws_ecrpublic_spencerfrontendservice::state::{gallery_pull, GALLERY_HOST};
use service_com_amazonaws_ecrpublic_spencerfrontendservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::repository_image_lifecycle::{
    call_addressed, registry_alias, ARN_PREFIX, PUBLIC_REGISTRY_LABELS, REGISTRY_ID,
};

/// The same rule against what a request CLAIMS about the endpoint it reached — its `Host`
/// field, an absolute-form target and the `X-Forwarded-*` fields a front end writes — and the
/// order a catalogue is reported in. A child module of this suite, because it is the same
/// published address read from the other side; the `#[path]` names its file because this
/// suite's own module path is set by one (see `tests/all.rs`).
#[path = "published_gallery_address/served_endpoint.rs"]
mod served_endpoint;

/// The address this emulator is SERVED at in this suite: the base a call that reached it on
/// no usable endpoint of its own is told to come back to.
const SERVED_URL_BASE: &str = "https://127.0.0.1:9297";

/// The `host[:port]` half of [`SERVED_URL_BASE`]: the bare serving socket every call in this
/// suite is answered at, which is the authority published to every one of them.
const SERVED_ENDPOINT: &str = "127.0.0.1:9297";

/// The authority published to every call this emulator answers while it is served at
/// [`SERVED_URL_BASE`]: the universal prefix AWS leads a public-registry authority with, over
/// the zone that base's own host is announced in — an IP literal names no zone, so the name
/// stands over the zone RFC 6761 reserves for the loopback interface the core binds on, which a
/// resolver answers with that interface — carrying the port this emulator is served on. Spelled
/// out rather than derived, so what is asserted is the value itself.
const PUBLISHED_SERVED_AUTHORITY: &str = "public.ecr.localhost:9297";

/// The Region every call in this suite is signed for, and the one Region string a published
/// URI is checked against: a public registry is global, so no Region may appear in one.
const SIGNED_REGION: &str = "us-east-1";

/// One endpoint a caller reaches this emulator on: where the endpoint travels (the `Host`
/// header, the request URI's authority, or neither) and the authority every URI published to
/// that call is built on.
struct Endpoint {
    case: &'static str,
    host: Option<&'static str>,
    uri_authority: Option<&'static str>,
    /// The authority this registry publishes to such a call — the universal prefix over the
    /// address this emulator is served at, whatever the row states. Spelled out per row rather
    /// than derived, so what is asserted is the address itself and not a recomputation of the
    /// implementation's own reading.
    published: &'static str,
}

/// The endpoints the table drives, spanning the forms a caller reaches this emulator by.
///
/// Every row is published the SAME authority — the address this emulator is served at
/// ([`PUBLISHED_SERVED_AUTHORITY`]) — because an endpoint a request states is the caller's own
/// claim about where it dialled and says nothing about what this process bound. That is the
/// point of the table: the endpoint the row states varies over the emulator's own socket, a
/// loopback name on another port, a bracketed IPv6 literal, an endpoint carried only on the
/// request URI, an endpoint AWS serves, one that names another service, one no listener of this
/// process answers at, a value that is no address at all, and no endpoint whatever — and what
/// is published never moves.
fn endpoints() -> Vec<Endpoint> {
    vec![
        Endpoint {
            case: "the emulator's own socket",
            host: Some(SERVED_ENDPOINT),
            uri_authority: None,
            published: PUBLISHED_SERVED_AUTHORITY,
        },
        Endpoint {
            case: "a loopback name with another port",
            host: Some("localhost:39355"),
            uri_authority: None,
            published: PUBLISHED_SERVED_AUTHORITY,
        },
        Endpoint {
            case: "a bracketed IPv6 loopback literal",
            host: Some("[::1]:38001"),
            uri_authority: None,
            published: PUBLISHED_SERVED_AUTHORITY,
        },
        Endpoint {
            case: "an endpoint carried only on the request URI",
            host: None,
            uri_authority: Some("127.0.0.1:8443"),
            published: PUBLISHED_SERVED_AUTHORITY,
        },
        Endpoint {
            // A host AWS publishes its own endpoints at routes to a service rather than to a
            // registry, and resolves at AWS rather than here.
            case: "this service's endpoint host, which AWS publishes",
            host: Some("api.ecr-public.us-east-1.amazonaws.com"),
            uri_authority: None,
            published: PUBLISHED_SERVED_AUTHORITY,
        },
        Endpoint {
            // AWS's own gallery host resolves to the real public registry, so it is never an
            // address this emulator publishes.
            case: "the gallery AWS serves",
            host: Some(GALLERY_HOST),
            uri_authority: None,
            published: PUBLISHED_SERVED_AUTHORITY,
        },
        Endpoint {
            case: "a Host that is no endpoint at all",
            host: Some("elsewhere.example.com/gallery"),
            uri_authority: None,
            published: PUBLISHED_SERVED_AUTHORITY,
        },
        Endpoint {
            // A routable literal a caller reached a wildcard bind by is no address this
            // process answers on of its own.
            case: "a routable address a wildcard bind was reached by",
            host: Some("10.1.2.3:5000"),
            uri_authority: None,
            published: PUBLISHED_SERVED_AUTHORITY,
        },
        Endpoint {
            // A name an operator points a client at carries a first label the front door
            // reads as a service, so it is of no use to a registry client either.
            case: "a host name an operator points a client at",
            host: Some("emulator.internal:8080"),
            uri_authority: None,
            published: PUBLISHED_SERVED_AUTHORITY,
        },
        Endpoint {
            case: "no endpoint on the request at all",
            host: None,
            uri_authority: None,
            published: PUBLISHED_SERVED_AUTHORITY,
        },
        Endpoint {
            // The public-registry form a caller may write over this emulator's own zone, which
            // is what a client holding an older reference states: a claim is no evidence of
            // what this process bound, so what is published does not move with it.
            case: "a public-registry name over this emulator's own zone",
            host: Some("public.ecr.localhost:9297"),
            uri_authority: None,
            published: PUBLISHED_SERVED_AUTHORITY,
        },
    ]
}

/// The repository names the table creates, spanning the forms the modelled `RepositoryName`
/// `^[a-z0-9]+((\.|_|__|-+)[a-z0-9]+)*(\/[a-z0-9]+((\.|_|__|-+)[a-z0-9]+)*)*$` (length
/// 2..205) admits — a name at the shortest the bound allows, a flat name, one carrying each
/// separator, and namespaced names of two and three segments. Source: the model, via
/// `smithy_query(query="shape", shape="Repository")`.
const REPOSITORY_NAMES: [&str; 5] = [
    "ab",
    "nginx",
    "team.app_v1-2",
    "project-a/nginx-web-app",
    "org/team/app",
];

/// One emulator: a router carrying only this service over one shared engine, served at
/// [`SERVED_URL_BASE`], with the engine it keeps its registry in handed back — so a pull
/// decided in process reads the very registry the wire calls wrote.
fn emulator_with_engine() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The signature itself is not what these cases are about; the credential scope below
    // still routes the request to `ecr-public`.
    router.set_request_authentication(false);
    router.set_url_base(
        ::smithy_server_runtime::EndpointUrl::parse(SERVED_URL_BASE)
            .expect("the base URL must parse"),
    );
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// One emulator, for a case that drives it over the wire alone.
fn emulator() -> MultiServiceRouter {
    emulator_with_engine().0
}

/// One `awsJson1_1` call that must answer 200, addressed to the endpoint `endpoint`
/// describes.
async fn call_at(
    router: &MultiServiceRouter,
    endpoint: &Endpoint,
    operation: &str,
    body: Value,
) -> Value {
    call_addressed(
        router,
        endpoint.case,
        endpoint.host,
        endpoint.uri_authority,
        operation,
        body,
    )
    .await
}

/// The string `value` carries, or a panic naming the case and what was read instead.
fn string_at(case: &str, value: &Value, label: &str) -> String {
    value
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a string {label}, got {value}"))
        .to_string()
}

/// The registry URI `DescribeRegistries` publishes to a call that arrived at `endpoint`,
/// asserted to be the address this emulator is served at scoped by the registry's PRIMARY alias
/// — the one flagged `RegistryAlias$primaryRegistryAlias` on that very answer, which is the
/// alias a pull URL shows — and to carry neither the owning account nor a Region.
async fn published_registry_uri(router: &MultiServiceRouter, endpoint: &Endpoint) -> String {
    let described = call_at(router, endpoint, "DescribeRegistries", json!({})).await;
    let registry = &described["registries"][0];
    let uri = string_at(endpoint.case, &registry["registryUri"], "registryUri");
    let primary = registry["aliases"]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "case {:?}: expected the registry's alias records, got {described}",
                endpoint.case
            )
        })
        .iter()
        .find(|alias| alias["primaryRegistryAlias"] == json!(true))
        .map(|alias| string_at(endpoint.case, &alias["name"], "aliases[].name"))
        .unwrap_or_else(|| {
            panic!(
                "case {:?}: expected one alias flagged primaryRegistryAlias, got {described}",
                endpoint.case
            )
        });
    assert_eq!(
        uri,
        format!("{}/{primary}", endpoint.published),
        "case {:?}: expected the registry URI on the address this emulator is served at, \
         scoped by the primary alias, got {uri:?}",
        endpoint.case
    );
    assert!(
        !uri.contains(REGISTRY_ID),
        "case {:?}: the owning account is reported in registryId, never in {uri:?}",
        endpoint.case
    );
    assert!(
        !uri.contains(SIGNED_REGION),
        "case {:?}: a public registry is global, so no Region belongs in {uri:?}",
        endpoint.case
    );
    uri
}

/// The authority a published URI names, and the path a client extends on it.
fn dialled(case: &str, uri: &str) -> (String, String) {
    let (authority, path) = uri
        .split_once('/')
        .unwrap_or_else(|| panic!("case {case:?}: {uri:?} names no path"));
    // Every property at once: an address and nothing else, none AWS serves, and one that
    // leads back to this process.
    assert_published_authority(case, authority);
    (authority.to_string(), path.to_string())
}

/// Assert every property a published authority has to carry, so no row can pass on a value a
/// client cannot dial or cannot read as a public registry: it is an ADDRESS and nothing else — a
/// bare `host[:port]`, no scheme, no path, no userinfo — it LEADS with the universal prefix AWS
/// leads a public-registry authority with ([`PUBLIC_REGISTRY_LABELS`] over a non-empty zone,
/// which is how a client tells a public registry URI from a private one), it is none of the
/// addresses AWS serves (the gallery's own universal-prefix host and every zone AWS publishes
/// its endpoints in), and it
/// reads back as naming THIS emulator ([`registry_address::names_this_emulator`], the reading
/// side of the publishing, so a container reference a client composes on what it was handed is
/// recognised as naming this gallery).
fn assert_published_authority(case: &str, authority: &str) {
    assert!(
        service_common::data_plane_addressing::is_host_shaped(authority)
            && !authority.contains('/')
            && !authority.contains('@'),
        "case {case:?}: expected a host[:port] a client can dial, got {authority:?}"
    );
    let [public, ecr] = PUBLIC_REGISTRY_LABELS;
    assert_ne!(
        authority, GALLERY_HOST,
        "case {case:?}: {authority:?} names the real gallery host ({public}.{ecr}.\u{2026}), which \
         this emulator does not answer on"
    );
    // The universal prefix, read here from the labels themselves rather than through the
    // service's own predicate: the two fixed labels lead the authority, and a non-empty name
    // follows them.
    let host = service_common::data_plane_addressing::host_only(authority);
    let labels: Vec<&str> = host.split('.').collect();
    assert!(
        labels.len() > 2
            && labels[0].eq_ignore_ascii_case(public)
            && labels[1].eq_ignore_ascii_case(ecr)
            && labels[2..].iter().all(|label| !label.is_empty()),
        "case {case:?}: expected the universal prefix {public}.{ecr}. over a non-empty name, got \
         {authority:?}"
    );
    for suffix in AWS_ENDPOINT_DNS_SUFFIXES {
        // The authority may carry a `:port`, and it is the HOST that says whose endpoint this
        // is, so the port goes first — by the tree's one reading of that.
        assert!(
            !host.ends_with(suffix),
            "case {case:?}: {authority:?} is in a zone AWS publishes its own endpoints in, \
             which this emulator does not answer in"
        );
    }
    assert!(
        registry_address::names_this_emulator(authority),
        "case {case:?}: expected an address this emulator answers on, got {authority:?}"
    );
}

/// The DNS suffixes AWS publishes its own endpoints under, spelled out here rather than
/// imported so that a published address slipping into one of them fails this suite.
///
/// Source: `service_common::data_plane_addressing::AWS_ENDPOINT_DNS_SUFFIXES`, the tree's one
/// list of them, which this service's reading of the addresses it may publish is written on.
const AWS_ENDPOINT_DNS_SUFFIXES: [&str; 4] =
    [".amazonaws.com", ".amazonaws.com.cn", ".api.aws", ".on.aws"];

/// The form of the alias AWS assigns an account's public registry, asserted on the value
/// reported — spelled out here rather than taken from the crate so a reworded alias fails:
/// an OPAQUE identifier of eight characters alternating a lowercase letter and a digit, well
/// inside the modelled `RegistryAliasName` (`^[a-z][a-z0-9]+(?:[._-][a-z0-9]+)*$`, length
/// 2..50 — source: `smithy_query(query="shape", shape="RegistryAliasName")`).
fn assert_alias_form(case: &str, alias: &str) {
    let characters: Vec<char> = alias.chars().collect();
    assert_eq!(
        characters.len(),
        8,
        "case {case:?}: expected an eight-character registry alias, got {alias:?}"
    );
    for (position, character) in characters.iter().enumerate() {
        let (wanted, holds) = if position % 2 == 0 {
            ("a lowercase letter", character.is_ascii_lowercase())
        } else {
            ("a digit", character.is_ascii_digit())
        };
        assert!(
            holds,
            "case {case:?}: expected {wanted} at position {position} of {alias:?}, got \
             {character:?}"
        );
    }
}

#[tokio::test]
async fn the_registry_alias_every_published_uri_carries_is_the_identifier_aws_assigns() {
    // RULE's other half: the alias scoping every published URI is the opaque identifier the
    // registry was assigned — reported on `Registry$aliases` as both the primary and the
    // default alias — and the same one in every operation that publishes a URI.
    let router = emulator();
    let endpoint = &endpoints()[0];
    let described = call_at(&router, endpoint, "DescribeRegistries", json!({})).await;
    let registry = &described["registries"][0];
    let reported = string_at(
        endpoint.case,
        &registry["aliases"][0]["name"],
        "aliases[0].name",
    );
    assert_alias_form("the alias the registry reports", &reported);
    assert_eq!(
        reported,
        registry_alias(),
        "expected the alias this account's registry is assigned, got {reported:?}"
    );
    for flag in ["primaryRegistryAlias", "defaultRegistryAlias"] {
        assert_eq!(
            registry["aliases"][0][flag],
            json!(true),
            "expected the assigned alias to be flagged {flag}, got {described}"
        );
    }

    // Every operation that publishes a URI scopes it by that very alias, for each repository
    // name form the modelled pattern admits.
    for name in REPOSITORY_NAMES {
        let case = format!("repository {name}");
        let created = call_at(
            &router,
            endpoint,
            "CreateRepository",
            json!({"repositoryName": name}),
        )
        .await;
        let listed = call_at(&router, endpoint, "DescribeRepositories", json!({})).await;
        let deleted = call_at(
            &router,
            endpoint,
            "DeleteRepository",
            json!({"repositoryName": name}),
        )
        .await;
        let published = [
            ("CreateRepository", created["repository"].clone()),
            (
                "DescribeRepositories",
                listed["repositories"]
                    .as_array()
                    .and_then(|page| {
                        page.iter()
                            .find(|repository| repository["repositoryName"] == json!(name))
                            .cloned()
                    })
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: expected it listed, got {listed}")
                    }),
            ),
            ("DeleteRepository", deleted["repository"].clone()),
        ];
        for (operation, repository) in published {
            let uri = string_at(&case, &repository["repositoryUri"], "repositoryUri");
            let (_authority, path) = dialled(&case, &uri);
            let alias = path
                .split_once('/')
                .map(|(alias, _repository)| alias.to_string())
                .unwrap_or_else(|| panic!("case {case:?}: {uri:?} names no repository"));
            assert_alias_form(&format!("{operation} on {case}"), &alias);
            assert_eq!(
                alias, reported,
                "case {case:?}: expected {operation} to scope {uri:?} by the alias the \
                 registry reports, got {alias:?}"
            );
        }
    }
}

#[tokio::test]
async fn every_published_repository_uri_names_the_address_this_emulator_answers_on() {
    for endpoint in endpoints() {
        let router = emulator();
        let registry_uri = published_registry_uri(&router, &endpoint).await;
        for name in REPOSITORY_NAMES {
            let case = format!("{}, repository {name}", endpoint.case);
            // The registry's URI followed by the repository's own name, which is the
            // composition a client splits and extends.
            let expected = format!("{registry_uri}/{name}");

            let created = call_at(
                &router,
                &endpoint,
                "CreateRepository",
                json!({"repositoryName": name}),
            )
            .await;
            let created_uri = string_at(
                &case,
                &created["repository"]["repositoryUri"],
                "repository.repositoryUri",
            );
            assert_eq!(
                created_uri, expected,
                "case {case:?}: expected CreateRepository to publish {expected:?}, got \
                 {created_uri:?}"
            );
            let (authority, path) = dialled(&case, &created_uri);
            assert_eq!(
                authority, endpoint.published,
                "case {case:?}: expected the dialled authority to be the address this \
                 emulator is served at, got {authority:?}"
            );
            assert_eq!(
                path,
                format!("{}/{name}", registry_alias()),
                "case {case:?}: expected the alias-scoped repository path, got {path:?}"
            );

            // The ARN and the registry id are LABELS of the stored record, so the endpoint
            // the call arrived on does not touch them.
            let arn = string_at(
                &case,
                &created["repository"]["repositoryArn"],
                "repository.repositoryArn",
            );
            assert_eq!(
                arn,
                format!("{ARN_PREFIX}{name}"),
                "case {case:?}: expected the stored repository ARN, got {arn:?}"
            );
            assert_eq!(
                string_at(
                    &case,
                    &created["repository"]["registryId"],
                    "repository.registryId"
                ),
                REGISTRY_ID,
                "case {case:?}: expected the registry id of this account, got {created}"
            );

            // The named read, and the unfiltered listing a client discovers push targets
            // through, publish the same address.
            let named = call_at(
                &router,
                &endpoint,
                "DescribeRepositories",
                json!({"repositoryNames": [name]}),
            )
            .await;
            let named_uri = string_at(
                &case,
                &named["repositories"][0]["repositoryUri"],
                "repositories[0].repositoryUri",
            );
            assert_eq!(
                named_uri, expected,
                "case {case:?}: expected the named DescribeRepositories to publish \
                 {expected:?}, got {named_uri:?}"
            );
            let listed = call_at(&router, &endpoint, "DescribeRepositories", json!({})).await;
            let listed_uris: Vec<String> = listed["repositories"]
                .as_array()
                .unwrap_or_else(|| panic!("case {case:?}: expected a page, got {listed}"))
                .iter()
                .map(|repository| {
                    string_at(&case, &repository["repositoryUri"], "repositoryUri")
                })
                .collect();
            assert!(
                listed_uris.contains(&expected),
                "case {case:?}: expected the listing to publish {expected:?}, got \
                 {listed_uris:?}"
            );
            for uri in &listed_uris {
                let (listed_authority, _) = dialled(&case, uri);
                assert_eq!(
                    listed_authority, endpoint.published,
                    "case {case:?}: every discovered push target is on the address this \
                     emulator is served at, got {uri:?}"
                );
            }

            // The echoed repository a delete reports carries the same address.
            let deleted = call_at(
                &router,
                &endpoint,
                "DeleteRepository",
                json!({"repositoryName": name}),
            )
            .await;
            let deleted_uri = string_at(
                &case,
                &deleted["repository"]["repositoryUri"],
                "repository.repositoryUri",
            );
            assert_eq!(
                deleted_uri, expected,
                "case {case:?}: expected DeleteRepository to echo {expected:?}, got \
                 {deleted_uri:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_published_uri_names_the_public_registry_the_read_was_answered_by() {
    // The stored repository is one record, and its ARN — a LABEL — follows from that record
    // alone. Its URI is an ADDRESS, so it is composed per answer, over the address this
    // emulator answers that reader on, and never stored with the record.
    let router = emulator();
    let endpoints = endpoints();
    let creating = &endpoints[0];
    let name = "published/per-reader";
    let created = call_at(
        &router,
        creating,
        "CreateRepository",
        json!({"repositoryName": name}),
    )
    .await;
    let created_at = created["repository"]["createdAt"].clone();
    assert_eq!(
        string_at(
            creating.case,
            &created["repository"]["repositoryUri"],
            "repository.repositoryUri"
        ),
        format!("{}/{}/{name}", creating.published, registry_alias()),
        "case {:?}: expected the create to publish the address this emulator is served at, \
         got {created}",
        creating.case
    );

    for endpoint in &endpoints {
        let case = endpoint.case;
        let registry_uri = published_registry_uri(&router, endpoint).await;
        let listed = call_at(&router, endpoint, "DescribeRepositories", json!({})).await;
        let listed_uri = string_at(
            case,
            &listed["repositories"][0]["repositoryUri"],
            "repositories[0].repositoryUri",
        );
        assert_eq!(
            listed_uri,
            format!("{registry_uri}/{name}"),
            "case {case:?}: expected the read to publish the address this emulator is served \
             at, got {listed_uri:?}"
        );
        // A read publishes an address; it changes nothing a later caller sees, so the
        // record's own labels are the ones the create stored.
        let arn = string_at(
            case,
            &listed["repositories"][0]["repositoryArn"],
            "repositories[0].repositoryArn",
        );
        assert_eq!(
            arn,
            format!("{ARN_PREFIX}{name}"),
            "case {case:?}: expected the stored ARN to be unchanged by the read's endpoint, \
             got {arn:?}"
        );
        assert_eq!(
            listed["repositories"][0]["createdAt"], created_at,
            "case {case:?}: expected the stored createdAt to be unchanged by the read's \
             endpoint, got {listed}"
        );
    }
}

#[tokio::test]
async fn the_authority_a_published_uri_names_answers_the_registry_api() {
    // What the rule is FOR: a client takes the authority it was handed and dials it. Each
    // row dials the authority the URI published and asks this registry about the very
    // repository that URI names, so the address is proved to lead back to this emulator
    // rather than merely to carry the right labels.
    for endpoint in endpoints() {
        let router = emulator();
        let name = "followed/by-a-client";
        let case = endpoint.case;
        let created = call_at(
            &router,
            &endpoint,
            "CreateRepository",
            json!({"repositoryName": name}),
        )
        .await;
        let published = string_at(
            case,
            &created["repository"]["repositoryUri"],
            "repository.repositoryUri",
        );
        let (authority, _path) = dialled(case, &published);

        let answered = call_addressed(
            &router,
            case,
            Some(&authority),
            None,
            "DescribeRepositories",
            json!({"repositoryNames": [name]}),
        )
        .await;
        let reported = string_at(
            case,
            &answered["repositories"][0]["repositoryUri"],
            "repositories[0].repositoryUri",
        );
        assert_eq!(
            reported, published,
            "case {case:?}: expected the registry dialled at {authority:?} to publish the \
             repository {published:?} names, got {reported:?}"
        );
        assert_eq!(
            string_at(
                case,
                &answered["repositories"][0]["repositoryName"],
                "repositories[0].repositoryName"
            ),
            name,
            "case {case:?}: expected the repository the published URI names, got {answered}"
        );
    }
}

#[tokio::test]
async fn a_reference_composed_on_a_published_uri_pulls_the_image_pushed_to_it() {
    // The other half of what the rule is FOR: a client pushes to the URI the API handed it,
    // and a container runtime pulls the reference it composed on that URI — so the address
    // this registry publishes and the address it answers for are the same one. The rows span
    // the reference forms a runtime writes (a tag, the implicit tag, and a digest) over a
    // namespaced repository name, and the reference a container definition spells by hand on
    // the gallery AWS serves, which names this registry by its alias.
    let (router, engine) = emulator_with_engine();
    let endpoints = endpoints();
    let endpoint = &endpoints[0];
    let case = endpoint.case;
    let name = "team/app";
    let created = call_at(
        &router,
        endpoint,
        "CreateRepository",
        json!({"repositoryName": name}),
    )
    .await;
    let published = string_at(
        case,
        &created["repository"]["repositoryUri"],
        "repository.repositoryUri",
    );
    let pushed = call_at(
        &router,
        endpoint,
        "PutImage",
        json!({
            "repositoryName": name,
            "imageManifest": json!({"schemaVersion": 2, "layers": []}).to_string(),
            "imageTag": "latest",
        }),
    )
    .await;
    let digest = string_at(
        case,
        &pushed["image"]["imageId"]["imageDigest"],
        "image.imageId.imageDigest",
    );

    for reference in [
        format!("{published}:latest"),
        published.clone(),
        format!("{published}@{digest}"),
        format!("{GALLERY_HOST}/{}/{name}:latest", registry_alias()),
        // The fixed public-gallery labels written over this emulator's own zone: a form no
        // answer of this registry carries, which a client may still hold or a container
        // definition spell. Reading it is unchanged by what is published, so such a reference
        // keeps resolving to this gallery.
        format!(
            "{}.{}.{}/{}/{name}:latest",
            PUBLIC_REGISTRY_LABELS[0],
            PUBLIC_REGISTRY_LABELS[1],
            service_common::data_plane_addressing::LOOPBACK_ZONE,
            registry_alias(),
        ),
    ] {
        let parsed = gallery_pull::parse_gallery_reference(&reference).unwrap_or_else(|| {
            panic!("case {reference:?}: expected a reference into this gallery")
        });
        assert_eq!(
            parsed.registry_alias,
            registry_alias(),
            "case {reference:?}: expected the alias the URI was published with, got {:?}",
            parsed.registry_alias
        );
        assert_eq!(
            parsed.repository_name, name,
            "case {reference:?}: expected the repository the URI names, got {:?}",
            parsed.repository_name
        );
        assert!(
            gallery_pull::serves_registry_alias(&*engine, &parsed.registry_alias),
            "case {reference:?}: expected this registry to serve the alias it published"
        );
        let served = gallery_pull::serve_pull(&*engine, &parsed);
        assert_eq!(
            served,
            Ok(Some(digest.clone())),
            "case {reference:?}: expected the pushed manifest digest, got {served:?}"
        );
    }

    // A reference on another registry's authority is not this gallery's to answer, however
    // the one this registry published is spelled.
    for foreign in [
        format!("quay.io/{}/{name}:latest", registry_alias()),
        format!("{REGISTRY_ID}.dkr.ecr.{SIGNED_REGION}.amazonaws.com/{name}:latest"),
    ] {
        assert!(
            gallery_pull::parse_gallery_reference(&foreign).is_none(),
            "case {foreign:?}: expected no reference into this gallery"
        );
    }
}

/// The page sizes a paginated read of the repositories is driven at.
///
/// `DescribeRepositories$maxResults` is modelled `range 1..1000` (source:
/// `smithy_query(query="operation", operation="DescribeRepositories")`), so the rows span its
/// published lower bound, sizes that split the stored repositories unevenly, the size that is
/// exactly the number held, and the published upper bound, which holds them all in one page.
const PAGE_SIZES: [usize; 5] = [1, 2, 3, REPOSITORY_NAMES.len(), 1000];

/// Every `(repositoryName, repositoryUri)` pair one `DescribeRepositories` page carries, in
/// the order the page carries them — the two members a client has to read TOGETHER, since the
/// URI is the address of the repository the same element names.
fn page_pairs(case: &str, answered: &Value) -> Vec<(String, String)> {
    answered["repositories"]
        .as_array()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected a page of repositories, got {answered}")
        })
        .iter()
        .map(|repository| {
            (
                string_at(case, &repository["repositoryName"], "repositoryName"),
                string_at(case, &repository["repositoryUri"], "repositoryUri"),
            )
        })
        .collect()
}

/// Assert that each pair of `page` publishes the URI of its OWN repository under
/// `registry_uri`, and that the page names exactly `expected`, in that order.
fn assert_page_publishes_each_repositorys_own_uri(
    case: &str,
    registry_uri: &str,
    expected: &[&str],
    page: &[(String, String)],
) {
    assert_eq!(
        page.len(),
        expected.len(),
        "case {case:?}: expected {} repositories on the page, got {page:?}",
        expected.len()
    );
    for (position, (wanted, (listed_name, listed_uri))) in
        expected.iter().zip(page.iter()).enumerate()
    {
        assert_eq!(
            listed_name, wanted,
            "case {case:?}: expected {wanted:?} at index {position} of the page, got \
             {listed_name:?}"
        );
        assert_eq!(
            listed_uri,
            &format!("{registry_uri}/{listed_name}"),
            "case {case:?}: expected index {position} to publish the registry URI followed by \
             its own repository name, got {listed_uri:?}"
        );
        // The authority half is still an address this emulator answers on, and never one AWS
        // serves — read element by element, because a page is a list of addresses.
        dialled(case, listed_uri);
    }
}

#[tokio::test]
async fn every_element_of_a_repository_page_publishes_its_own_repositorys_uri() {
    // RULE read element by element. A page is a list of ADDRESSES, so element i carries the
    // registry's own URI followed by element i's `repositoryName` — never a neighbour's —
    // whatever endpoint the read was answered at, however many repositories the registry
    // holds, however the page is split, and whichever of them are still there. The rows span
    // the endpoint forms a caller reaches this emulator by, crossed with the repository-name
    // forms the modelled `RepositoryName` pattern admits, the page sizes `maxResults` admits,
    // and the three read shapes a client enumerates push targets through (the whole page, a
    // `maxResults` walk, a named subset). No row is the recorded request.
    for endpoint in endpoints() {
        let router = emulator();
        // The registry's own URI, taken from `DescribeRegistries` on this very endpoint, is
        // what every element of every page below has to extend.
        let registry_uri = published_registry_uri(&router, &endpoint).await;
        for name in REPOSITORY_NAMES {
            call_at(
                &router,
                &endpoint,
                "CreateRepository",
                json!({"repositoryName": name}),
            )
            .await;
        }
        // The listing walks the order the repositories were CREATED — which is what a client
        // that built the catalogue correlates its own page against, and what makes a page
        // token resume exactly after the page it came with — so that is the order a page
        // carries its elements in. The table's names are deliberately not in name order, so a
        // listing that fell back to the store's key order would fail here.
        let ordered: Vec<&str> = REPOSITORY_NAMES.to_vec();

        let whole_case = format!("{}, the whole page", endpoint.case);
        let whole = page_pairs(
            &whole_case,
            &call_at(&router, &endpoint, "DescribeRepositories", json!({})).await,
        );
        assert_page_publishes_each_repositorys_own_uri(
            &whole_case,
            &registry_uri,
            &ordered,
            &whole,
        );

        for page_size in PAGE_SIZES {
            let case = format!("{}, maxResults {page_size}", endpoint.case);
            let mut walked: Vec<(String, String)> = Vec::new();
            let mut next_token: Option<String> = None;
            // One request per repository at the smallest page size, plus the request that
            // finds the walk already finished: a token that fails to advance ends the loop
            // with repositories still unseen, which the comparison below then reports, rather
            // than spinning here.
            for _ in 0..=ordered.len() {
                let mut request = json!({"maxResults": page_size});
                if let Some(token) = next_token.as_deref() {
                    request["nextToken"] = json!(token);
                }
                let answered =
                    call_at(&router, &endpoint, "DescribeRepositories", request).await;
                let pairs = page_pairs(&case, &answered);
                assert!(
                    pairs.len() <= page_size,
                    "case {case:?}: expected at most {page_size} elements on a page, got {}",
                    pairs.len()
                );
                for (name, uri) in &pairs {
                    assert_eq!(
                        uri,
                        &format!("{registry_uri}/{name}"),
                        "case {case:?}: expected the page element {name:?} to publish its own \
                         URI, got {uri:?}"
                    );
                    dialled(&case, uri);
                }
                walked.extend(pairs);
                next_token = answered["nextToken"].as_str().map(str::to_string);
                if next_token.is_none() {
                    break;
                }
            }
            assert!(
                next_token.is_none(),
                "case {case:?}: expected the walk to end, got the token {next_token:?} after \
                 {walked:?}"
            );
            // Split into pages or served whole, the walk hands back the same repositories in
            // the same order, each with the same address: nothing is published twice and
            // nothing is dropped at a page boundary.
            assert_eq!(
                walked, whole,
                "case {case:?}: expected the paginated walk to publish every repository \
                 exactly once in the page's order, got {walked:?}"
            );
        }

        // A named subset is answered for exactly the repositories asked for, each carrying
        // its own URI, in the registry's own creation order whatever order the request listed
        // them in.
        let requested: Vec<&str> = ordered.iter().rev().copied().take(3).collect();
        let wanted: Vec<&str> = ordered
            .iter()
            .copied()
            .filter(|name| requested.contains(name))
            .collect();
        let named_case = format!("{}, a named subset", endpoint.case);
        let named = page_pairs(
            &named_case,
            &call_at(
                &router,
                &endpoint,
                "DescribeRepositories",
                json!({"repositoryNames": requested}),
            )
            .await,
        );
        assert_page_publishes_each_repositorys_own_uri(
            &named_case,
            &registry_uri,
            &wanted,
            &named,
        );

        // The repository a delete echoes carries its own URI, and the page that is left
        // publishes each remaining repository's own URI — the address does not shift onto a
        // neighbour when the registry's contents change.
        let removed = ordered
            .first()
            .copied()
            .unwrap_or_else(|| panic!("case {:?}: the table names repositories", endpoint.case));
        let deleted_case = format!("{}, after deleting {removed}", endpoint.case);
        let deleted = call_at(
            &router,
            &endpoint,
            "DeleteRepository",
            json!({"repositoryName": removed}),
        )
        .await;
        let deleted_uri = string_at(
            &deleted_case,
            &deleted["repository"]["repositoryUri"],
            "repository.repositoryUri",
        );
        assert_eq!(
            deleted_uri,
            format!("{registry_uri}/{removed}"),
            "case {deleted_case:?}: expected the echoed repository to publish its own URI, got \
             {deleted_uri:?}"
        );
        let remaining: Vec<&str> = ordered
            .iter()
            .copied()
            .filter(|name| *name != removed)
            .collect();
        let left = page_pairs(
            &deleted_case,
            &call_at(&router, &endpoint, "DescribeRepositories", json!({})).await,
        );
        assert_page_publishes_each_repositorys_own_uri(
            &deleted_case,
            &registry_uri,
            &remaining,
            &left,
        );
    }
}

/// One address this emulator is served at: the base it reports as its own endpoint, and the
/// authority every URI it publishes then carries.
struct ServedAt {
    case: &'static str,
    /// The base this emulator is served at, or `None` for a process served on no port at all,
    /// which reports the unserved base (`smithy_server_runtime::UNSERVED_URL_BASE`, a name RFC
    /// 6761 reserves so that nothing resolves it).
    base: Option<&'static str>,
    /// The authority published to every call that address answers. Spelled out per row rather
    /// than derived, so what is asserted is the value itself.
    published: &'static str,
}

/// The addresses this emulator is served at, one row each: the class the published authority
/// generalises over.
///
/// The core publishes the data port's own socket as that base
/// (`emulator_server`'s serve path reports `host:port` of the listener it bound), so the rows
/// span the sockets it can bind — the loopback IPv4 socket, another loopback address and port,
/// the IPv6 loopback socket, that interface with no port stated — plus the zone RFC 6761
/// reserves for it, which is how an operator may spell the same socket, and a process served
/// on no port at all. Each publishes the universal prefix over the zone that address is
/// announced in, port included.
fn served_addresses() -> Vec<ServedAt> {
    vec![
        ServedAt {
            case: "served on the loopback IPv4 socket the core binds",
            base: Some(SERVED_URL_BASE),
            published: PUBLISHED_SERVED_AUTHORITY,
        },
        ServedAt {
            // Another address of the same interface, on a port a caller cannot predict: the
            // port is kept, because that is what a client dials.
            case: "served on another loopback address and port",
            base: Some("https://127.3.2.1:34427"),
            published: "public.ecr.localhost:34427",
        },
        ServedAt {
            case: "served on the loopback IPv6 socket",
            base: Some("https://[::1]:38001"),
            published: "public.ecr.localhost:38001",
        },
        ServedAt {
            case: "served under the zone RFC 6761 reserves for that interface",
            base: Some("https://localhost:39355"),
            published: "public.ecr.localhost:39355",
        },
        ServedAt {
            // A base that names no port at all: `https` fixes it at 443, so the authority
            // carries no port either rather than one invented for it.
            case: "served on the loopback interface with no port stated",
            base: Some("https://127.0.0.1"),
            published: "public.ecr.localhost",
        },
        ServedAt {
            case: "served on no port at all",
            base: None,
            published: "public.ecr.emulator.invalid",
        },
    ]
}

/// One emulator carrying only this service over one shared engine, served at `base` — and the
/// engine it keeps its registry in, so a pull decided in process reads the registry the wire
/// calls wrote.
fn emulator_served_at(base: Option<&str>) -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The signature itself is not what these cases are about; the credential scope still
    // routes the request to `ecr-public`.
    router.set_request_authentication(false);
    if let Some(base) = base {
        router.set_url_base(
            ::smithy_server_runtime::EndpointUrl::parse(base).expect("the base URL must parse"),
        );
    }
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// One `awsJson1_1` call that must answer 200 and states no endpoint of its own, so what the
/// answer publishes is read off the address this emulator is served at.
async fn call_unaddressed(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: Value,
) -> Value {
    call_addressed(router, case, None, None, operation, body).await
}

#[tokio::test]
async fn every_published_uri_names_the_address_this_emulator_is_served_at() {
    // RULE's other side: the authority published to a call that states no endpoint of its own
    // is the address this emulator is SERVED at, port included. The rows span that address — a
    // loopback socket, another loopback address and port, the IPv6 loopback socket, the zone
    // RFC 6761 reserves for that interface in two spellings, and a process served on no port
    // at all — crossed with the repository-name forms the modelled `RepositoryName` pattern
    // admits and the four operations that publish such a URI.
    for served in served_addresses() {
        let (router, _engine) = emulator_served_at(served.base);
        let case = served.case;
        let registries = call_unaddressed(&router, case, "DescribeRegistries", json!({})).await;
        let registry_uri = string_at(
            case,
            &registries["registries"][0]["registryUri"],
            "registries[0].registryUri",
        );
        assert_eq!(
            registry_uri,
            format!("{}/{}", served.published, registry_alias()),
            "case {case:?}: expected the served address scoped by the registry's \
             alias, got {registry_uri:?}"
        );
        // Every property at once, for every row: an address and nothing else, never one AWS
        // serves, and one this emulator reads back as its own.
        assert_published_authority(case, served.published);

        for name in REPOSITORY_NAMES {
            let case = format!("{case}, repository {name}");
            let expected = format!("{registry_uri}/{name}");
            let created = call_unaddressed(
                &router,
                &case,
                "CreateRepository",
                json!({"repositoryName": name}),
            )
            .await;
            let listed = call_unaddressed(&router, &case, "DescribeRepositories", json!({})).await;
            let named = call_unaddressed(
                &router,
                &case,
                "DescribeRepositories",
                json!({"repositoryNames": [name]}),
            )
            .await;
            let deleted = call_unaddressed(
                &router,
                &case,
                "DeleteRepository",
                json!({"repositoryName": name}),
            )
            .await;
            let published = [
                ("CreateRepository", created["repository"].clone()),
                (
                    "DescribeRepositories",
                    listed["repositories"]
                        .as_array()
                        .and_then(|page| {
                            page.iter()
                                .find(|repository| repository["repositoryName"] == json!(name))
                                .cloned()
                        })
                        .unwrap_or_else(|| {
                            panic!("case {case:?}: expected it listed, got {listed}")
                        }),
                ),
                (
                    "DescribeRepositories by name",
                    named["repositories"][0].clone(),
                ),
                ("DeleteRepository", deleted["repository"].clone()),
            ];
            for (operation, repository) in published {
                let uri = string_at(&case, &repository["repositoryUri"], "repositoryUri");
                assert_eq!(
                    uri, expected,
                    "case {case:?}: expected {operation} to publish {expected:?}, got {uri:?}"
                );
                let (authority, path) = uri
                    .split_once('/')
                    .unwrap_or_else(|| panic!("case {case:?}: {uri:?} names no path"));
                assert_published_authority(&case, authority);
                assert_eq!(
                    authority, served.published,
                    "case {case:?}: expected {operation} to publish the authority this \
                     emulator is served at, got {authority:?}"
                );
                // The path is the alias that says which public registry holds the repository,
                // then the repository's name exactly as the request spelled it — a
                // slash-nested name included.
                assert_eq!(
                    path,
                    format!("{}/{name}", registry_alias()),
                    "case {case:?}: expected {operation} to publish the alias-scoped \
                     repository path, got {path:?}"
                );
                assert!(
                    !uri.contains(REGISTRY_ID) && !uri.contains(SIGNED_REGION),
                    "case {case:?}: the account is reported in registryId and a public \
                     registry is global, so neither belongs in {uri:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_published_uri_names_the_port_and_interface_this_emulator_is_served_on() {
    // What the rule buys a client: under the universal prefix, the URI it is handed names the
    // interface and the PORT this emulator is served on — whichever socket of this machine that
    // is, and whatever endpoint the caller itself stated. The rows are one emulator per socket
    // of the same host, ports a caller cannot predict included, each asked once on a socket of
    // its own and once with no endpoint stated.
    let name = "answered/at-this-address";
    let reached = "127.0.0.1:35093";
    for (base, published_served) in [
        ("https://127.0.0.1:9297", PUBLISHED_SERVED_AUTHORITY),
        ("https://127.0.0.1:35093", "public.ecr.localhost:35093"),
        ("https://127.0.0.1:34427", "public.ecr.localhost:34427"),
        ("https://localhost:40831", "public.ecr.localhost:40831"),
        ("https://[::1]:44001", "public.ecr.localhost:44001"),
    ] {
        let (router, _engine) = emulator_served_at(Some(base));
        let created = call_addressed(
            &router,
            base,
            Some(reached),
            None,
            "CreateRepository",
            json!({"repositoryName": name}),
        )
        .await;
        let repository_uri = string_at(
            base,
            &created["repository"]["repositoryUri"],
            "repository.repositoryUri",
        );
        assert_eq!(
            repository_uri,
            format!("{published_served}/{}/{name}", registry_alias()),
            "case {base:?}: expected the universal prefix over the socket this emulator is \
             served on, whatever endpoint the caller stated"
        );
        assert_published_authority(base, published_served);

        // And a call that states no endpoint of its own is published the same address, which
        // is the one address such a caller can reach.
        let registries = call_unaddressed(&router, base, "DescribeRegistries", json!({})).await;
        let registry_uri = string_at(
            base,
            &registries["registries"][0]["registryUri"],
            "registries[0].registryUri",
        );
        assert_eq!(
            registry_uri,
            format!("{published_served}/{}", registry_alias()),
            "case {base:?}: expected the registry URI over the address this emulator is served at"
        );
        assert_published_authority(base, published_served);
    }
}

#[tokio::test]
async fn a_reference_composed_on_a_published_uri_names_this_gallery_at_every_served_address() {
    // The reading side of the rule, over every address this emulator can be served at: a
    // client
    // pushes to the URI the API handed it and a container runtime pulls the reference it
    // composed on that URI, so the address this registry publishes and the address it answers
    // for are the same one. The rows cross the served address with the reference forms a
    // runtime writes (a tag, the implicit tag, and a digest).
    let name = "team/app";
    for served in served_addresses() {
        let (router, engine) = emulator_served_at(served.base);
        let created = call_unaddressed(
            &router,
            served.case,
            "CreateRepository",
            json!({"repositoryName": name}),
        )
        .await;
        let published = string_at(
            served.case,
            &created["repository"]["repositoryUri"],
            "repository.repositoryUri",
        );
        let pushed = call_unaddressed(
            &router,
            served.case,
            "PutImage",
            json!({
                "repositoryName": name,
                "imageManifest": json!({"schemaVersion": 2, "layers": []}).to_string(),
                "imageTag": "latest",
            }),
        )
        .await;
        let digest = string_at(
            served.case,
            &pushed["image"]["imageId"]["imageDigest"],
            "image.imageId.imageDigest",
        );

        for reference in [
            format!("{published}:latest"),
            published.clone(),
            format!("{published}@{digest}"),
        ] {
            let case = format!("{}, reference {reference}", served.case);
            let parsed = gallery_pull::parse_gallery_reference(&reference).unwrap_or_else(|| {
                panic!("case {case:?}: expected a reference into this gallery")
            });
            assert_eq!(
                parsed.registry_alias,
                registry_alias(),
                "case {case:?}: expected the alias the URI was published with, got {:?}",
                parsed.registry_alias
            );
            assert_eq!(
                parsed.repository_name, name,
                "case {case:?}: expected the repository the URI names, got {:?}",
                parsed.repository_name
            );
            assert!(
                gallery_pull::serves_registry_alias(&*engine, &parsed.registry_alias),
                "case {case:?}: expected this registry to serve the alias it published"
            );
            let answered = gallery_pull::serve_pull(&*engine, &parsed);
            assert_eq!(
                answered,
                Ok(Some(digest.clone())),
                "case {case:?}: expected the pushed manifest digest, got {answered:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_published_uri_keeps_the_port_this_emulator_is_served_on() {
    // RULE pinned on the one part of the address a registry client cannot guess: this emulator
    // answers on the port the core bound, never on the port a container client would assume for
    // a bare host, so the published authority carries that port — and carries it whatever port
    // the caller claims to have dialled, since a port a caller states is a port nothing here
    // need be bound on. The rows span the endpoints a call can state: this emulator's own
    // socket, the same interface on ports a caller cannot predict, the zone RFC 6761 reserves
    // for that interface, the IPv6 loopback literal, another address of the same interface, and
    // no endpoint at all. No row is the recorded request.
    let name = "ported/push-target";
    let rows: [Option<&str>; 6] = [
        Some(SERVED_ENDPOINT),
        Some("127.0.0.1:35093"),
        Some("localhost:39355"),
        Some("[::1]:38001"),
        Some("127.3.2.1:34427"),
        None,
    ];
    let expected = PUBLISHED_SERVED_AUTHORITY;
    for reached in rows {
        let router = emulator();
        let case = format!("reached at {reached:?}");
        let created = call_addressed(
            &router,
            &case,
            reached,
            None,
            "CreateRepository",
            json!({"repositoryName": name}),
        )
        .await;
        let repository_uri = string_at(
            &case,
            &created["repository"]["repositoryUri"],
            "repository.repositoryUri",
        );
        assert_eq!(
            repository_uri,
            format!("{expected}/{}/{name}", registry_alias()),
            "case {case:?}: expected the alias-scoped repository path on {expected:?}, got \
             {repository_uri:?}"
        );
        let (authority, _path) = dialled(&case, &repository_uri);
        // The port is the half of the address a client cannot assume, so it is the half this
        // case is about: the published authority carries the one this process is served on.
        assert_eq!(
            service_common::data_plane_addressing::addressed_port(Some(&authority)),
            service_common::data_plane_addressing::addressed_port(Some(expected)),
            "case {case:?}: expected the port this emulator is served on, got {authority:?}"
        );

        // The registry's own URI is the same address, and `DescribeRegistries` answers it on
        // the same endpoint — so a client that composes `<registryUri>/<repo>` reaches the
        // same socket as one that was handed the repository's URI.
        let registries = call_addressed(
            &router,
            &case,
            reached,
            None,
            "DescribeRegistries",
            json!({}),
        )
        .await;
        let registry_uri = string_at(
            &case,
            &registries["registries"][0]["registryUri"],
            "registries[0].registryUri",
        );
        assert_eq!(
            registry_uri,
            format!("{expected}/{}", registry_alias()),
            "case {case:?}: expected the registry URI on {expected:?}, got {registry_uri:?}"
        );
        assert_eq!(
            repository_uri,
            format!("{registry_uri}/{name}"),
            "case {case:?}: expected the repository URI under the registry URI, got \
             {repository_uri:?}"
        );
    }
}

/// Assert that the four operations publishing a URI all publish it on `published_authority` —
/// the authority this emulator publishes while it is served where this case serves it, spelled
/// out by the caller rather than recomputed from the implementation's own reading — for a call
/// addressed as `host` and `uri_authority` state, and that a repository's URI is the registry's
/// URI followed by that repository's own name.
async fn assert_published_uris_name_the_published_authority(
    router: &MultiServiceRouter,
    case: &str,
    published_authority: &str,
    host: Option<&str>,
    uri_authority: Option<&str>,
) {
    let registries = call_addressed(
        router,
        case,
        host,
        uri_authority,
        "DescribeRegistries",
        json!({}),
    )
    .await;
    let registry_uri = string_at(
        case,
        &registries["registries"][0]["registryUri"],
        "registries[0].registryUri",
    );
    let (registry_authority, _alias) = registry_uri
        .split_once('/')
        .unwrap_or_else(|| panic!("case {case:?}: {registry_uri:?} names no registry alias"));
    assert_eq!(
        registry_authority, published_authority,
        "case {case:?}: expected registryUri on the authority this emulator publishes \
         ({published_authority:?}), got {registry_uri:?}"
    );

    for name in REPOSITORY_NAMES {
        let case = format!("{case}, repository {name}");
        let created = call_addressed(
            router,
            &case,
            host,
            uri_authority,
            "CreateRepository",
            json!({"repositoryName": name}),
        )
        .await;
        let listed = call_addressed(
            router,
            &case,
            host,
            uri_authority,
            "DescribeRepositories",
            json!({"repositoryNames": [name]}),
        )
        .await;
        let page = call_addressed(
            router,
            &case,
            host,
            uri_authority,
            "DescribeRepositories",
            json!({}),
        )
        .await;
        let deleted = call_addressed(
            router,
            &case,
            host,
            uri_authority,
            "DeleteRepository",
            json!({"repositoryName": name}),
        )
        .await;
        let published = [
            ("CreateRepository", created["repository"].clone()),
            (
                "DescribeRepositories by name",
                listed["repositories"][0].clone(),
            ),
            (
                "DescribeRepositories",
                page["repositories"]
                    .as_array()
                    .and_then(|page| {
                        page.iter()
                            .find(|repository| repository["repositoryName"] == json!(name))
                            .cloned()
                    })
                    .unwrap_or_else(|| panic!("case {case:?}: expected it listed, got {page}")),
            ),
            ("DeleteRepository", deleted["repository"].clone()),
        ];
        for (operation, repository) in published {
            let uri = string_at(&case, &repository["repositoryUri"], "repositoryUri");
            let (authority, path) = uri
                .split_once('/')
                .unwrap_or_else(|| panic!("case {case:?}: {uri:?} names no path"));
            assert_eq!(
                authority, published_authority,
                "case {case:?}: expected {operation} to publish \
                 <the published authority>/<alias>/<name>, got {uri:?}"
            );
            // The address is the only thing this case adds: the path is still the registry's
            // alias and then this repository's own name, so the whole URI is the registry's URI
            // extended by the name the request spelled.
            assert_eq!(
                uri,
                format!("{registry_uri}/{name}"),
                "case {case:?}: expected {operation} to publish the registry URI followed by \
                 the repository name, got {uri:?}"
            );
            assert!(
                path.ends_with(&format!("/{name}")),
                "case {case:?}: expected {operation} to publish a URI ending in the repository \
                 name, got {uri:?}"
            );
        }
    }
}

#[tokio::test]
async fn every_published_uri_leads_with_the_universal_prefix_over_the_served_address() {
    // RULE: every URI this service publishes leads with the universal prefix AWS leads a
    // public-registry authority with, written over the zone and the port this emulator is
    // served at — so a client reads the value as a public registry AND anything that DIALS what
    // was handed back (a `docker pull` reference composed on it, a gallery link, a policy keyed
    // on the authority) reaches this process.
    // The rows span the endpoint forms a
    // caller reaches this emulator by, crossed with the repository-name forms the modelled
    // `RepositoryName` pattern admits and the four operations that publish such a URI. No row
    // is the recorded request, and the authority expected is spelled out above rather than
    // taken from the crate.
    for endpoint in endpoints() {
        let router = emulator();
        assert_published_uris_name_the_published_authority(
            &router,
            endpoint.case,
            endpoint.published,
            endpoint.host,
            endpoint.uri_authority,
        )
        .await;
    }
}

#[tokio::test]
async fn every_uri_published_at_a_served_address_names_that_address() {
    // RULE over the address this emulator is SERVED at, whichever address that is. The
    // rows span those addresses — the sockets the core can bind, the zone RFC 6761 reserves for
    // that interface, and a process served on no port at all — crossed with the same repository
    // names and operations.
    for served in served_addresses() {
        let (router, _engine) = emulator_served_at(served.base);
        assert_published_uris_name_the_published_authority(
            &router,
            served.case,
            served.published,
            None,
            None,
        )
        .await;
    }
}

/// The seed the cases below are DRAWN with, named in every assertion they make so a failure
/// is reproducible from its message alone. Thirty-two bytes, which is what the generator's
/// RNG takes.
const DRAWN_SEED: &str = "ecr-public gallery address seed.";

/// How many drawn cases the composition property is driven over, and how many the re-dialling
/// property is: bounded, because each case stands an emulator up and drives several calls
/// through it.
const DRAWN_COMPOSITION_CASES: usize = 16;
const DRAWN_DIALLING_CASES: usize = 8;

/// The hosts a drawn endpoint is built on: the loopback interface in each spelling the core
/// binds, the unspecified address a wildcard bind answers on, a routable literal, the gallery
/// AWS serves, a host AWS publishes an endpoint at, a host whose first label the front door
/// reads as a service, names an operator may point a client at, and the public-registry form
/// this registry itself publishes — written over this emulator's own zone once and twice, which
/// is what a client that dials what it was handed arrives on.
///
/// Every one is URI-safe, because a drawn endpoint travels either on the `Host` field or as the
/// authority of an absolute-form request target.
const DRAWN_HOSTS: &[&str] = &[
    "127.0.0.1",
    "localhost",
    "[::1]",
    "0.0.0.0",
    "10.1.2.3",
    GALLERY_HOST,
    "api.ecr-public.us-east-1.amazonaws.com",
    "ecr.localhost",
    "emulator.internal",
    "gallery.example.test",
    "public.ecr.localhost",
    "public.ecr.public.ecr.localhost",
];

/// The ports a drawn endpoint may carry: the bounds of the port range, the port this suite's
/// emulator is served on, and values either side of it. A drawn endpoint may also carry none,
/// which is how a client that assumes the implicit HTTPS port states one.
const DRAWN_PORTS: &[u16] = &[1, 443, 8443, 9297, 39355, 65535];

/// The characters a drawn repository name is spelled with, and the separators it may carry
/// inside a segment: a sample of the classes the modelled `RepositoryName` pattern
/// `^(?:[a-z0-9]+(?:[._-][a-z0-9]+)*/)*[a-z0-9]+(?:[._-][a-z0-9]+)*$` admits. Source: the
/// model, via `smithy_query(query="shape", shape="Repository")`.
const DRAWN_NAME_CHARACTERS: &[char] = &['a', 'm', 'z', '0', '7', '9'];
const DRAWN_NAME_SEPARATORS: &[char] = &['.', '_', '-'];

/// One drawn case: the endpoint a caller states, where that endpoint travels, and the name it
/// asks a repository for.
#[derive(Debug, Clone)]
struct DrawnCase {
    host: Option<String>,
    uri_authority: Option<String>,
    name: String,
}

impl DrawnCase {
    /// How this case reads in an assertion: the seed it was drawn with and everything the
    /// request states, so the case can be reproduced and told from its neighbours.
    fn described(&self) -> String {
        format!(
            "seed {DRAWN_SEED:?}, Host {:?}, request-URI authority {:?}, repository {:?}",
            self.host, self.uri_authority, self.name
        )
    }
}

/// Repository names the modelled `RepositoryName` pattern admits: one to three `/`-separated
/// namespace segments, each one to three atoms of two to five characters joined by the
/// separators the pattern allows. Every drawn name is therefore at least the two characters
/// the modelled length floor asks for and far inside its 205-character ceiling.
fn drawn_name_strategy() -> impl proptest::strategy::Strategy<Value = String> {
    use proptest::strategy::Strategy;

    let atom = proptest::collection::vec(proptest::sample::select(DRAWN_NAME_CHARACTERS), 2..=5)
        .prop_map(|characters| characters.into_iter().collect::<String>());
    let segment = (
        atom.clone(),
        proptest::collection::vec(
            (proptest::sample::select(DRAWN_NAME_SEPARATORS), atom),
            0..=2,
        ),
    )
        .prop_map(|(head, tail)| {
            let mut segment = head;
            for (separator, atom) in tail {
                segment.push(separator);
                segment.push_str(&atom);
            }
            segment
        });
    proptest::collection::vec(segment, 1..=3).prop_map(|segments| segments.join("/"))
}

/// Cases over [`DRAWN_HOSTS`] crossed with [`DRAWN_PORTS`] (or no port), the two places a
/// request states the endpoint it reached, and [`drawn_name_strategy`].
fn drawn_case_strategy() -> impl proptest::strategy::Strategy<Value = DrawnCase> {
    use proptest::strategy::Strategy;

    (
        proptest::sample::select(DRAWN_HOSTS),
        proptest::option::of(proptest::sample::select(DRAWN_PORTS)),
        proptest::bool::ANY,
        drawn_name_strategy(),
    )
        .prop_map(|(host, port, on_the_request_uri, name)| {
            let endpoint = match port {
                Some(port) => format!("{host}:{port}"),
                None => host.to_string(),
            };
            match on_the_request_uri {
                true => DrawnCase {
                    host: None,
                    uri_authority: Some(endpoint),
                    name,
                },
                false => DrawnCase {
                    host: Some(endpoint),
                    uri_authority: None,
                    name,
                },
            }
        })
}

/// `count` cases from [`drawn_case_strategy`], drawn with [`DRAWN_SEED`]. Nothing is written
/// to disk: failure persistence is off and the drawn cases are values.
fn drawn_cases(count: usize) -> Vec<DrawnCase> {
    use proptest::strategy::{Strategy, ValueTree};
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};

    assert_eq!(
        DRAWN_SEED.len(),
        32,
        "the generator's seed is 32 bytes, got {}",
        DRAWN_SEED.len()
    );
    let mut runner = TestRunner::new_with_rng(
        Config {
            cases: count as u32,
            failure_persistence: None,
            ..Config::default()
        },
        TestRng::from_seed(RngAlgorithm::ChaCha, DRAWN_SEED.as_bytes()),
    );
    let strategy = drawn_case_strategy();
    (0..count)
        .map(|case| {
            strategy
                .new_tree(&mut runner)
                .unwrap_or_else(|error| {
                    panic!("seed {DRAWN_SEED:?}: case {case} could not be drawn: {error}")
                })
                .current()
        })
        .collect()
}

/// The registry URI published to a call stating `host` and `uri_authority`, with the authority
/// it names asserted to be the one this emulator publishes while it is served at
/// [`SERVED_URL_BASE`] and the path to be the registry's own alias.
async fn drawn_registry_uri(
    router: &MultiServiceRouter,
    case: &str,
    host: Option<&str>,
    uri_authority: Option<&str>,
) -> String {
    let registries = call_addressed(
        router,
        case,
        host,
        uri_authority,
        "DescribeRegistries",
        json!({}),
    )
    .await;
    let uri = string_at(
        case,
        &registries["registries"][0]["registryUri"],
        "registries[0].registryUri",
    );
    let (authority, path) = uri
        .split_once('/')
        .unwrap_or_else(|| panic!("case {case:?}: {uri:?} names no registry alias"));
    assert_eq!(
        authority, PUBLISHED_SERVED_AUTHORITY,
        "case {case:?}: expected registryUri on the authority this emulator publishes while it \
         is served at {SERVED_URL_BASE:?} ({PUBLISHED_SERVED_AUTHORITY:?}), got {uri:?}"
    );
    assert_eq!(
        path,
        registry_alias(),
        "case {case:?}: expected the registry's own alias after the authority, got {uri:?}"
    );
    uri
}

#[tokio::test]
async fn every_drawn_endpoint_and_repository_name_publishes_the_served_composition() {
    // RULE, over DRAWN inputs rather than a written list: whatever endpoint a caller states and
    // whichever name the modelled `RepositoryName` pattern admits, `registryUri` is the address
    // this emulator is served at scoped by the registry's alias, and every `repositoryUri` is
    // that registryUri followed by that repository's own name, on the create, on both read
    // shapes and on the delete. No drawn case is the recorded request.
    for case in drawn_cases(DRAWN_COMPOSITION_CASES) {
        let described = case.described();
        let router = emulator();
        let host = case.host.as_deref();
        let uri_authority = case.uri_authority.as_deref();
        let registry_uri = drawn_registry_uri(&router, &described, host, uri_authority).await;

        let name = case.name.as_str();
        let created = call_addressed(
            &router,
            &described,
            host,
            uri_authority,
            "CreateRepository",
            json!({"repositoryName": name}),
        )
        .await;
        let listed = call_addressed(
            &router,
            &described,
            host,
            uri_authority,
            "DescribeRepositories",
            json!({"repositoryNames": [name]}),
        )
        .await;
        let page = call_addressed(
            &router,
            &described,
            host,
            uri_authority,
            "DescribeRepositories",
            json!({}),
        )
        .await;
        let deleted = call_addressed(
            &router,
            &described,
            host,
            uri_authority,
            "DeleteRepository",
            json!({"repositoryName": name}),
        )
        .await;
        for (operation, repository) in [
            ("CreateRepository", &created["repository"]),
            ("DescribeRepositories by name", &listed["repositories"][0]),
            ("DescribeRepositories", &page["repositories"][0]),
            ("DeleteRepository", &deleted["repository"]),
        ] {
            let uri = string_at(&described, &repository["repositoryUri"], "repositoryUri");
            assert_eq!(
                uri,
                format!("{registry_uri}/{name}"),
                "case {described:?}: expected {operation} to publish the registry URI followed \
                 by the repository name, got {uri:?}"
            );
        }
    }
}

#[tokio::test]
async fn re_dialling_a_published_authority_publishes_that_very_authority() {
    // The RULE's FIXPOINT, over drawn endpoints: the authority this registry publishes is
    // itself an address this gallery answers at, so a client that DIALS what it was handed —
    // stating it on the `Host` field or as the authority of the request target, as a container
    // client composing a pull on a published URI does — is published that same authority again
    // rather than a name composed over it, and the repository URI it is handed is unchanged.
    // Without that, publishing and reading would disagree and a reference composed on a
    // published URI would name an address this registry no longer recognises as its own.
    for case in drawn_cases(DRAWN_DIALLING_CASES) {
        let described = case.described();
        let router = emulator();
        let published = drawn_registry_uri(
            &router,
            &described,
            case.host.as_deref(),
            case.uri_authority.as_deref(),
        )
        .await;
        let (authority, _alias) = published
            .split_once('/')
            .unwrap_or_else(|| panic!("case {described:?}: {published:?} names no alias"));

        let name = case.name.as_str();
        for (stated_on, host, uri_authority) in [
            ("the Host field", Some(authority), None),
            ("the request target", None, Some(authority)),
        ] {
            let case = format!("{described}, dialled on {stated_on}");
            let again = drawn_registry_uri(&router, &case, host, uri_authority).await;
            assert_eq!(
                again, published,
                "case {case:?}: expected a call that dialled {authority:?} to be published that \
                 very authority again, got {again:?}"
            );
            let created = call_addressed(
                &router,
                &case,
                host,
                uri_authority,
                "CreateRepository",
                json!({"repositoryName": name}),
            )
            .await;
            let uri = string_at(
                &case,
                &created["repository"]["repositoryUri"],
                "repository.repositoryUri",
            );
            assert_eq!(
                uri,
                format!("{published}/{name}"),
                "case {case:?}: expected the repository URI under the authority dialled, got \
                 {uri:?}"
            );
            // Freed again, so the next statement of the same endpoint creates the same name.
            call_addressed(
                &router,
                &case,
                host,
                uri_authority,
                "DeleteRepository",
                json!({"repositoryName": name}),
            )
            .await;
        }
    }
}

/// Read `uri` the way a client of ECR Public reads one — split the authority off at the first
/// `/`, then the authority's own DNS labels — and assert the form the model documents: the
/// universal prefix is the two FIXED labels `public` and `ecr`, a non-empty name follows them,
/// and the path is the registry `alias` then the repository's own `name`.
///
/// Spelled out here from `Registry$registryUri` ("The URI of a public registry. The URI contains
/// a universal prefix and the registry alias") and `RegistryAlias$primaryRegistryAlias` ("is
/// displayed in both the repository URL and the image URI used in the `docker pull` commands")
/// rather than taken from the crate, so a published authority that drops the prefix, or writes
/// the labels anywhere but in front, fails this suite whatever the implementation reads. The
/// `port` the emulator is served on is asserted too: the labels name the registry, and the port
/// is what a client dials.
fn assert_reads_as_an_ecr_public_reference(
    case: &str,
    uri: &str,
    alias: &str,
    name: &str,
    port: Option<i32>,
) {
    let (authority, path) = uri
        .split_once('/')
        .unwrap_or_else(|| panic!("case {case:?}: {uri:?} names no path"));
    let [public, ecr] = PUBLIC_REGISTRY_LABELS;
    let host = service_common::data_plane_addressing::host_only(authority);
    let labels: Vec<&str> = host.split('.').collect();
    assert!(
        labels.len() > 2
            && labels[0].eq_ignore_ascii_case(public)
            && labels[1].eq_ignore_ascii_case(ecr)
            && labels[2..].iter().all(|label| !label.is_empty()),
        "case {case:?}: expected an authority of {public}.{ecr}.<name>, got {authority:?} in \
         {uri:?}"
    );
    assert_ne!(
        host.to_ascii_lowercase(),
        GALLERY_HOST,
        "case {case:?}: {authority:?} names the gallery AWS serves, which this emulator does \
         not answer on"
    );
    assert_eq!(
        service_common::data_plane_addressing::addressed_port(Some(authority)),
        port,
        "case {case:?}: expected the port this emulator is served on, got {authority:?}"
    );
    assert_eq!(
        path,
        format!("{alias}/{name}"),
        "case {case:?}: expected the registry alias and then the repository name, got {uri:?}"
    );
}

#[tokio::test]
async fn every_published_uri_is_read_as_an_ecr_public_reference() {
    // RULE read from the OTHER side, as a client of this API does: every URI published carries
    // the universal prefix `public.ecr.` ahead of a non-empty name — which is how anything that
    // parses such a value tells this public registry from a private
    // `<account>.dkr.ecr.<region>` one or from any other registry — then the registry's alias
    // and the repository's own name, on the port this emulator is served on.
    //
    // The rows span the class the rule generalises over without a per-row literal to compare
    // against: the address this emulator is SERVED at (the sockets the core can bind, the zone
    // RFC 6761 reserves for that interface, an address with no port at all, and a process
    // served on no port) crossed with the repository-name forms the modelled `RepositoryName`
    // pattern admits and the four operations that publish a URI. No row is the recorded
    // request.
    for served in served_addresses() {
        let (router, _engine) = emulator_served_at(served.base);
        let case = served.case;
        let port = service_common::data_plane_addressing::addressed_port(Some(
            served
                .base
                .map_or(::smithy_server_runtime::UNSERVED_URL_BASE, |base| base),
        ));
        let registries = call_unaddressed(&router, case, "DescribeRegistries", json!({})).await;
        let alias = string_at(
            case,
            &registries["registries"][0]["registryUri"],
            "registries[0].registryUri",
        )
        .split_once('/')
        .map(|(_authority, alias)| alias.to_string())
        .unwrap_or_else(|| panic!("case {case:?}: the registry URI names no alias"));
        assert_eq!(
            alias,
            registry_alias(),
            "case {case:?}: expected the alias this registry was assigned, got {alias:?}"
        );

        for name in REPOSITORY_NAMES {
            let case = format!("{case}, repository {name}");
            let created = call_unaddressed(
                &router,
                &case,
                "CreateRepository",
                json!({"repositoryName": name}),
            )
            .await;
            let listed = call_unaddressed(
                &router,
                &case,
                "DescribeRepositories",
                json!({"repositoryNames": [name]}),
            )
            .await;
            let page =
                call_unaddressed(&router, &case, "DescribeRepositories", json!({})).await;
            let deleted = call_unaddressed(
                &router,
                &case,
                "DeleteRepository",
                json!({"repositoryName": name}),
            )
            .await;
            for (operation, repository) in [
                ("CreateRepository", created["repository"].clone()),
                (
                    "DescribeRepositories by name",
                    listed["repositories"][0].clone(),
                ),
                (
                    "DescribeRepositories",
                    page["repositories"]
                        .as_array()
                        .and_then(|page| {
                            page.iter()
                                .find(|repository| repository["repositoryName"] == json!(name))
                                .cloned()
                        })
                        .unwrap_or_else(|| {
                            panic!("case {case:?}: expected it listed, got {page}")
                        }),
                ),
                ("DeleteRepository", deleted["repository"].clone()),
            ] {
                let case = format!("{case}, {operation}");
                let uri = string_at(&case, &repository["repositoryUri"], "repositoryUri");
                assert_reads_as_an_ecr_public_reference(&case, &uri, &alias, name, port);
            }
        }
    }
}
