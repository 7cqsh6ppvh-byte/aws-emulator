// SPDX-License-Identifier: CC0-1.0

//! The authority a repository is published at both IDENTIFIES its registry and is ANSWERED by
//! this emulator — read across the address this emulator is served at.
//!
//! The rule under test: **`Repository$repositoryUri` is the authority its own registry is
//! published at, followed by the repository's own name as the path: the ADDRESS of the socket
//! answering for that registry — a host of the interface the core binds its listeners on and
//! the port that socket was bound on — and that authority is one this emulator answers the
//! registry API at, while WHICH registry holds the repository is reported beside the value.**
//!
//! ```text
//! smithy_query(query="doc",shape="Repository",member="repositoryUri",model_path="services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921/smithy-model/com-amazonaws-ecr-amazonec2containerregistry-v20150921.json")
//! ```
//!
//! "The URI for the repository. You can use this URI for container image `push` and `pull`
//! operations": a client splits the value on the first `/`, RESOLVES what is ahead of that `/`
//! and opens a connection to it for the repository the path names — so the value has to be an
//! address that resolves for the client holding it, which is the socket this emulator answers
//! that registry on. It is never a name in the zone AWS publishes its own registries in (a name
//! there resolves at genuine Amazon ECR, so a client handed one would leave the emulated
//! environment carrying the credential its `docker login` was issued), and never a name only a
//! reserved-zone reading resolves. Which account's and which Region's registry holds the
//! repository is what the same response reports beside the address (`Repository$registryId` and
//! the Region `Repository$repositoryArn` names), which is what a consumer joining a container
//! reference to a registry decides on.
//!
//! What this suite adds to its siblings is the two halves TOGETHER on one value, over a table:
//! `crate::repository_uri_registry_layout` reads the layout off every response that carries a
//! repository, and `crate::published_repository_address_is_dialable` resolves and dials the one
//! authority of the harness's own emulator. Here each row varies the address this emulator is
//! SERVED at — which the published authority does not move with, since the zone and the port
//! are the SOCKET's that answers for the registry — the Region whose registry holds the
//! repository and the repository-name form, and for each row reads BOTH that the authority
//! names that registry and that the registry API answers there: at the emulator's own front
//! door with that authority in the request's host, and on a connection an in-process client
//! opens to that authority, which is how code this emulator itself runs reaches a published
//! address (`crate::wire::registry_connect_and_get`, over
//! `service_common::dialable_data_planes`).
//!
//! The rows differ along what the rule generalises over: the address this emulator is served at
//! (a loopback literal, an IPv6 literal, the loopback name with a port, and a name an operator
//! serves it at); the Region, and so the partition, whose registry
//! holds the repository; and the repository-name forms `RepositoryName`'s pattern admits — the
//! shortest it allows, a plain name, a namespaced one and one carrying its punctuation:
//!
//! ```text
//! smithy_query(query="shape",shape="RepositoryName",model_path="services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921/smithy-model/com-amazonaws-ecr-amazonec2containerregistry-v20150921.json")
//! ```

use serde_json::{json, Value};

use crate::wire::{
    assert_published_registry_authority, at, emulator_served_at_with_engine,
    given_layer_in_region, ok_in_region, published_registry_authority, registry_connect_and_get,
    registry_get,
};

/// The media type a Docker v2 manifest is pushed and served under.
const DOCKER_V2_MANIFEST: &str = "application/vnd.docker.distribution.manifest.v2+json";

/// The media type of the config blob a Docker v2 manifest references.
const DOCKER_CONFIG_MEDIA_TYPE: &str = "application/vnd.docker.container.image.v1+json";

/// The tag every image of these rows is pushed under.
const TAG: &str = "v1";

/// Where this emulator is SERVED for one row, and the zone the registry address it publishes
/// sits in: the loopback interface the core binds a registry's socket on — so the published
/// address does not move with the address this emulator's own API is reached at.
struct Served {
    case: &'static str,
    base: &'static str,
    zone: &'static str,
}

/// The served addresses the rows span.
const SERVED: &[Served] = &[
    Served {
        case: "a loopback literal",
        base: "https://127.0.0.1:9297",
        zone: "localhost",
    },
    Served {
        case: "an IPv6 literal",
        base: "https://[::1]:9443",
        zone: "localhost",
    },
    Served {
        case: "the loopback name with a port",
        base: "https://localhost:41181",
        zone: "localhost",
    },
    Served {
        case: "a name an operator serves it at",
        base: "https://registry.emulator.test:8443",
        zone: "localhost",
    },
];

/// The Regions the rows hold repositories in: the Region the harness signs its own calls for is
/// deliberately not among them, so a value that took the Region from the caller rather than from
/// the record fails every row. Two commercial Regions and one of a partition with a DNS suffix
/// of its own, because the zone a registry is published in here is this emulator's rather than
/// the partition's.
const HOLDING_REGIONS: [&str; 3] = ["us-west-2", "ap-southeast-2", "cn-north-1"];

/// The repository names the rows span — the forms `RepositoryName`'s pattern allows: the
/// shortest it admits, a plain name, a namespaced one and one carrying its punctuation.
const REPOSITORY_NAMES: [&str; 4] = ["ab", "published", "team/published", "a.b_c--d"];

/// The string at `pointer`, or a panic naming the case and the body that carried none.
fn text(case: &str, body: &Value, pointer: &str) -> String {
    at(body, pointer)
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a string at {pointer}, got {body}"))
        .to_string()
}

/// The host and the port of `authority`, split on the LAST colon — the two halves a client
/// resolves and dials. A port is required: a published authority carries the one the socket
/// answering for that registry was bound on.
fn host_and_port(case: &str, authority: &str) -> (String, u16) {
    let (host, port) = authority.rsplit_once(':').unwrap_or_else(|| {
        panic!("case {case:?}: expected a published authority carrying a port, got {authority:?}")
    });
    let port = port.parse::<u16>().unwrap_or_else(|error| {
        panic!("case {case:?}: {authority:?} carries no port a client can dial: {error}")
    });
    (host.to_string(), port)
}

/// Assert that `authority` is the authority this emulator publishes the registry `REGISTRY_ID`
/// owns in `region` at: the ADDRESS of the socket answering for that registry — a host of the
/// interface the core binds its listeners on, over a port a client can dial.
///
/// `zone` is the zone the row's served base is reached in, kept with the row because what a
/// published authority may NOT be is a name under a zone AWS serves; which registry holds the
/// repository is reported beside the address rather than spelled into it, which the rows below
/// read off `registryId` and the ARN.
fn assert_names_the_registry(case: &str, authority: &str, region: &str, zone: &str) {
    let (host, port) = host_and_port(case, authority);
    let named = host.trim_start_matches('[').trim_end_matches(']');
    let dialable = named == zone
        || named.ends_with(&format!(".{zone}"))
        || named
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback());
    assert!(
        dialable,
        "case {case:?}: expected the address of the socket answering for the registry of \
         {region:?} — a host of the interface this emulator binds its listeners on — got \
         {authority:?}"
    );
    assert!(
        port > 0,
        "case {case:?}: expected the port the socket serving that registry answers on, got \
         {authority:?}"
    );
    // The form the shared harness pins for every published authority.
    assert_published_registry_authority(case, authority);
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

/// The `docker login` credential this registry issues a caller in `region`, as the token decodes
/// for HTTP Basic.
async fn login_token(
    router: &::smithy_server_runtime::MultiServiceRouter,
    case: &str,
    region: &str,
) -> String {
    let issued = ok_in_region(router, case, region, "GetAuthorizationToken", &json!({})).await;
    text(case, &issued, "/authorizationData/0/authorizationToken")
}

/// RULE: the authority of `Repository$repositoryUri` names the registry that HOLDS the
/// repository — this account's registry id, the fixed labels, the record's Region — over the
/// zone and the port of the socket answering for that registry, and the path behind it is
/// exactly the repository's own name, on the create, on every read and on the delete's echo.
#[tokio::test]
async fn every_published_uri_names_the_registry_that_holds_the_repository() {
    for served in SERVED {
        let (router, engine) = emulator_served_at_with_engine(served.base);
        for region in HOLDING_REGIONS {
            for name in REPOSITORY_NAMES {
                let case =
                    format!("{} ({}), {region}, repository {name}", served.case, served.base);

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
                    "case {case:?}: expected the path of {uri:?} to be the repository's own \
                     name, got {path:?}"
                );
                assert_names_the_registry(&case, authority, region, served.zone);
                // The one authority the engine recorded for that registry, so no reader of the
                // member composes a second one.
                assert_eq!(
                    authority,
                    published_registry_authority(&engine, region),
                    "case {case:?}: expected the authority the engine recorded for {region:?}'s \
                     registry, got {authority:?}"
                );

                // Every read of the same repository reports that one authority, and the delete
                // that echoes the removed record does too.
                let described = ok_in_region(
                    &router,
                    &case,
                    region,
                    "DescribeRepositories",
                    &json!({"repositoryNames": [name]}),
                )
                .await;
                assert_eq!(
                    text(&case, &described, "/repositories/0/repositoryUri"),
                    uri,
                    "case {case:?}: expected the read to report the URI the create announced"
                );
                let removed = ok_in_region(
                    &router,
                    &case,
                    region,
                    "DeleteRepository",
                    &json!({"repositoryName": name, "force": true}),
                )
                .await;
                assert_eq!(
                    text(&case, &removed, "/repository/repositoryUri"),
                    uri,
                    "case {case:?}: expected the delete to echo the URI the create announced"
                );
            }
        }
    }
}

/// RULE: the authority a repository is published at is one this emulator ANSWERS the registry
/// API at — both for a request that reaches its own endpoint carrying that authority as its
/// host, and on a connection an in-process client opens to that authority — so a client holding
/// nothing but the published value reaches the repository it names.
#[tokio::test]
async fn the_published_authority_answers_the_registry_api() {
    for served in SERVED {
        let (router, engine) = emulator_served_at_with_engine(served.base);
        for region in HOLDING_REGIONS {
            // One name per Region is enough for the reachability half: the name forms are
            // spanned by the test above, and what varies here is the authority.
            let name = "team/answered";
            let case = format!("{} ({}), {region}", served.case, served.base);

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
            assert_names_the_registry(&case, authority, region, served.zone);

            let manifest = given_image(&router, &case, region, name).await;
            let token = login_token(&router, &case, region).await;

            // The request a client makes to this emulator's own endpoint, carrying the published
            // authority as the host it addressed: the registry those labels name answers it.
            let (status, served_body) = registry_get(
                &router,
                authority,
                &format!("/v2/{path}/manifests/{TAG}"),
                &token,
                Some(DOCKER_V2_MANIFEST),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: a pull addressed to the published authority {authority:?} must \
                 reach the repository it names, got HTTP {status} with {served_body:?}"
            );
            assert_eq!(
                served_body, manifest,
                "case {case:?}: expected the manifest the push stored, got {served_body:?}"
            );

            // And the connection an in-process client OPENS to that authority: the version check
            // every registry client makes first, and the same pull.
            let (status, body) = registry_connect_and_get(
                &engine,
                &case,
                authority,
                "/v2/",
                &token,
                Some(DOCKER_V2_MANIFEST),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the registry API must answer the version check on a connection \
                 opened to {authority:?}, got HTTP {status} with {body:?}"
            );
            let (status, body) = registry_connect_and_get(
                &engine,
                &case,
                authority,
                &format!("/v2/{path}/manifests/{TAG}"),
                &token,
                Some(DOCKER_V2_MANIFEST),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: a pull on a connection opened to {authority:?} must reach the \
                 repository it names, got HTTP {status} with {body:?}"
            );
            assert_eq!(
                body, manifest,
                "case {case:?}: expected the manifest the push stored, got {body:?}"
            );
        }
    }
}
