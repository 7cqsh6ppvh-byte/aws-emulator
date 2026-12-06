// SPDX-License-Identifier: CC0-1.0

//! The address a repository is published at is one a client OPENS A CONNECTION TO — driven by
//! connecting to it, with nothing but the value the API handed back.
//!
//! The rule under test: **an address this service publishes for a client to use —
//! `Repository$repositoryUri`, "The URI for the repository. You can use this URI for container
//! image `push` and `pull` operations" — is an authority this emulator ANSWERS at: that
//! repository's own registry's documented labels over the zone and the PORT of the socket the
//! core opened for it, with the repository's name as the path.** A client splits the value on
//! the first `/`, RESOLVES the authority, dials it and asks that registry for the path, so a
//! value whose authority resolves nowhere — a name AWS serves its own registries under, or a
//! name in a zone nothing on the machine a client runs on resolves — is a successful call that
//! hands back an unusable address.
//!
//! What the sibling suites assert by driving the router in process
//! (`crate::repository_uri_registry_layout`, `crate::published_registry_address`,
//! `crate::repository_uri_is_served`), this one asserts by RESOLVING AND CONNECTING: each row
//! takes the URI the create reported, resolves the authority it carries through the machine's
//! own resolver, opens a TCP connection to what that answered and speaks the Docker Registry v2
//! requests a container client speaks — the version check every client makes first, and the
//! manifest pull the push it just made should answer. Nothing but the published value is used
//! to reach the socket, so a value that leads nowhere fails to connect at all.
//!
//! The rows differ along what the rule generalises over: the Region whose registry holds the
//! repository — crossed, in the last test, with a second Region, because each registry is
//! published at an authority of its OWN and a pull at one must answer that registry's image
//! rather than the other's — and the repository-name forms `RepositoryName`'s pattern admits,
//! which become the path a client asks for.

use std::net::{Ipv4Addr, SocketAddr};

use serde_json::{json, Value};

use crate::wire::{
    assert_published_registry_authority, at, emulator_with_engine, given_layer_in_region,
    ok_in_region, published_registry_authority,
};

/// The media type a Docker v2 manifest is pushed and served under.
const DOCKER_V2_MANIFEST: &str = "application/vnd.docker.distribution.manifest.v2+json";

/// The media type of the config blob a Docker v2 manifest references.
const DOCKER_CONFIG_MEDIA_TYPE: &str = "application/vnd.docker.container.image.v1+json";

/// The tag every image of these rows is pushed under.
const TAG: &str = "v1";

/// The Regions the rows hold repositories in: two commercial Regions and one of a partition
/// with a DNS suffix of its own, none of them the Region this crate's harness signs for by
/// default — the Region keys the stored record, and each Region's registry is published at an
/// address of its own.
const HOLDING_REGIONS: [&str; 3] = ["us-west-2", "ap-southeast-2", "cn-north-1"];

/// The repository names the rows span, which are the forms `RepositoryName`'s pattern allows —
/// `^[a-z0-9]+((\.|_|__|-+)[a-z0-9]+)*(\/[a-z0-9]+((\.|_|__|-+)[a-z0-9]+)*)*$` with
/// `@length(min: 2, max: 256)` — the shortest it admits, a plain name, a namespaced one and one
/// carrying the punctuation it allows:
///
/// ```text
/// smithy_query(query="shape",shape="RepositoryName",model_path="services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921/smithy-model/com-amazonaws-ecr-amazonec2containerregistry-v20150921.json")
/// ```
const REPOSITORY_NAMES: [&str; 4] = ["ab", "dialled", "team/dialled", "a.b_c--d"];

/// The string at `pointer`, or a panic naming the case and the body that carried none.
fn text(case: &str, body: &Value, pointer: &str) -> String {
    at(body, pointer)
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a string at {pointer}, got {body}"))
        .to_string()
}

/// One answer read off a connection a client OPENED: the status line's status and the body
/// after the fields.
struct Dialled {
    status: u16,
    body: String,
}

/// OPEN A CONNECTION to `authority` — the address a published `repositoryUri` carries — and
/// speak ONE HTTP/1.1 request on it, presenting `token` the way a container client presents a
/// `docker login` credential (HTTP Basic, which is what an authorization token decodes to).
///
/// The authority is RESOLVED the way a container client resolves one, through the machine's own
/// resolver, and the connection is opened on what that answered — so nothing but what the API
/// handed back decides where this request goes. Every answer the resolver gives is asserted to
/// be the loopback interface the core binds its listeners on, and the connection is then opened
/// on that interface — `Ipv4Addr::LOCALHOST` — at the port the resolved address carries, which
/// is what keeps the connection on this machine. `Connection: close` makes the answer readable
/// to end of stream rather than framed here.
async fn dial_registry(case: &str, authority: &str, target: &str, token: &str) -> Dialled {
    use ::tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let resolved: Vec<SocketAddr> = ::tokio::net::lookup_host(authority)
        .await
        .unwrap_or_else(|error| {
            panic!(
                "case {case:?}: the published authority {authority:?} must resolve for a client \
                 that holds it: {error}"
            )
        })
        .collect();
    let answered = resolved.first().copied().unwrap_or_else(|| {
        panic!("case {case:?}: the published authority {authority:?} resolved to no address")
    });
    assert!(
        resolved.iter().all(|address| address.ip().is_loopback()),
        "case {case:?}: expected the published authority {authority:?} to resolve to the loopback \
         interface this emulator binds its listeners on, got {resolved:?}"
    );
    let mut stream = ::tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, answered.port()))
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: nothing answers at the published address {authority:?}: {error}")
        });
    let request = format!(
        "GET {target} HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Basic {token}\r\n\
         Accept: {DOCKER_V2_MANIFEST}\r\nConnection: close\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: cannot write to {authority:?}: {error}"));
    let mut answered = Vec::new();
    stream
        .read_to_end(&mut answered)
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: cannot read from {authority:?}: {error}"));
    let answered = String::from_utf8_lossy(&answered).into_owned();
    let (head, body) = answered
        .split_once("\r\n\r\n")
        .unwrap_or((answered.as_str(), ""));
    let status = head
        .split("\r\n")
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or_else(|| {
            panic!("case {case:?}: no status line in the answer from {authority:?}: {answered:?}")
        });
    Dialled {
        status,
        body: body.to_string(),
    }
}

/// Push one image into `repository` of `region`'s registry through the documented sequence, and
/// answer the manifest that push stored — so what a pull answers is what the push put there
/// rather than anything this suite composed.
async fn given_image(
    router: &::smithy_server_runtime::MultiServiceRouter,
    case: &str,
    region: &str,
    repository: &str,
) -> String {
    let config_bytes = format!("config of {repository} in {region}").into_bytes();
    let config = given_layer_in_region(router, case, region, repository, &config_bytes).await;
    let manifest = json!({
        "schemaVersion": 2,
        "mediaType": DOCKER_V2_MANIFEST,
        "config": {
            "mediaType": DOCKER_CONFIG_MEDIA_TYPE,
            "digest": config,
            "size": config_bytes.len(),
        },
        "layers": [],
    })
    .to_string();
    ok_in_region(
        router,
        case,
        region,
        "PutImage",
        &json!({
            "repositoryName": repository,
            "imageManifest": manifest,
            "imageTag": TAG,
        }),
    )
    .await;
    manifest
}

/// The `docker login` credential this registry issues a caller in `region`, as the token
/// decodes for HTTP Basic.
async fn login_token(
    router: &::smithy_server_runtime::MultiServiceRouter,
    case: &str,
    region: &str,
) -> String {
    let issued = ok_in_region(router, case, region, "GetAuthorizationToken", &json!({})).await;
    text(case, &issued, "/authorizationData/0/authorizationToken")
}

/// RULE: a client that holds nothing but the published `repositoryUri` opens a connection to
/// the authority it carries and is served the registry API there — the version check, and the
/// manifest the repository holds under the path the value named.
#[tokio::test]
async fn a_client_dials_the_published_repository_address_and_is_served_the_registry_api() {
    for region in HOLDING_REGIONS {
        let (router, engine) = emulator_with_engine();
        for name in REPOSITORY_NAMES {
            let case = format!("{region}, repository {name}");

            let created = ok_in_region(
                &router,
                &case,
                region,
                "CreateRepository",
                &json!({"repositoryName": name}),
            )
            .await;
            let uri = text(&case, &created, "/repository/repositoryUri");
            let (authority, path) = uri
                .split_once('/')
                .unwrap_or_else(|| panic!("case {case:?}: {uri:?} names no repository path"));
            assert_eq!(
                path, name,
                "case {case:?}: expected the path of {uri:?} to be the repository's own name, \
                 got {path:?}"
            );
            // The published authority is this registry's own, as the engine recorded it.
            assert_eq!(
                authority,
                published_registry_authority(&engine, region),
                "case {case:?}: expected the authority publishing the registry holding {name:?}, \
                 got {authority:?}"
            );
            assert_published_registry_authority(&case, authority);

            let manifest = given_image(&router, &case, region, name).await;
            let token = login_token(&router, &case, region).await;

            // The version check every registry client makes before anything else, dialled at
            // the published authority itself.
            let version = dial_registry(&case, authority, "/v2/", &token).await;
            assert_eq!(
                version.status, 200,
                "case {case:?}: the registry API must answer the version check at the published \
                 address {authority:?}, got HTTP {} with {:?}",
                version.status, version.body
            );

            // And the pull the published value is FOR: the path it named, under the tag the
            // push used.
            let pulled =
                dial_registry(&case, authority, &format!("/v2/{path}/manifests/{TAG}"), &token)
                    .await;
            assert_eq!(
                pulled.status, 200,
                "case {case:?}: a pull at the published address {uri:?} must reach the \
                 repository it names, got HTTP {} with {:?}",
                pulled.status, pulled.body
            );
            assert_eq!(
                pulled.body, manifest,
                "case {case:?}: expected the manifest the push stored, got {:?}",
                pulled.body
            );
        }
    }
}

/// RULE: each registry is published at an authority of its OWN, so one repository name held in
/// two Regions is published at two authorities, and a client that dials each is served THAT
/// registry's image.
#[tokio::test]
async fn one_name_in_two_registries_is_dialled_at_two_addresses_serving_two_images() {
    // The pairs span what the rule generalises over: two commercial Regions, and a commercial
    // Region beside one of a partition with a DNS suffix of its own.
    let pairs: [(&str, &str, &str); 2] = [
        ("two commercial Regions", "us-east-1", "eu-west-1"),
        ("two partitions", "us-west-2", "cn-north-1"),
    ];
    let name = "shared/by-two-registries";
    for (what, home, other) in pairs {
        let (router, engine) = emulator_with_engine();
        let mut published: Vec<(&str, String, String)> = Vec::new();
        for region in [home, other] {
            let case = format!("{what}, {region}");
            let created = ok_in_region(
                &router,
                &case,
                region,
                "CreateRepository",
                &json!({"repositoryName": name}),
            )
            .await;
            let uri = text(&case, &created, "/repository/repositoryUri");
            let manifest = given_image(&router, &case, region, name).await;
            published.push((region, uri, manifest));
        }

        let addresses: Vec<&str> = published
            .iter()
            .map(|(_region, uri, _manifest)| {
                uri.split_once('/')
                    .map(|(authority, _path)| authority)
                    .unwrap_or_default()
            })
            .collect();
        assert_ne!(
            addresses[0], addresses[1],
            "case {what:?}: expected one name in two registries to be published at each \
             registry's own authority, got {:?} for both",
            addresses[0]
        );

        for (region, uri, manifest) in &published {
            let case = format!("{what}, {region}");
            let (authority, path) = uri
                .split_once('/')
                .unwrap_or_else(|| panic!("case {case:?}: {uri:?} names no repository path"));
            assert_eq!(
                authority,
                published_registry_authority(&engine, region),
                "case {case:?}: expected the authority publishing {region:?}'s registry, got \
                 {authority:?}"
            );
            let token = login_token(&router, &case, region).await;
            let pulled =
                dial_registry(&case, authority, &format!("/v2/{path}/manifests/{TAG}"), &token)
                    .await;
            assert_eq!(
                pulled.status, 200,
                "case {case:?}: a pull at {uri:?} must reach that registry, got HTTP {} with \
                 {:?}",
                pulled.status, pulled.body
            );
            assert_eq!(
                &pulled.body, manifest,
                "case {case:?}: expected the manifest pushed in {region:?}, got {:?}",
                pulled.body
            );
        }
    }
}
