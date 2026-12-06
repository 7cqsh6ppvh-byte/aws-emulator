// SPDX-License-Identifier: CC0-1.0

//! What a consumer that holds NOTHING BUT the published value can do with it: RESOLVE the
//! authority it splits off, reach the registry holding the repository at it, and read which
//! registry that is off the response that carried it.
//!
//! The rule under test: **the authority of `Repository$repositoryUri` is an ADDRESS this
//! emulator serves the registry that HOLDS the repository at — a host a client of this emulator
//! resolves to the interface the core binds its listeners on, with the port that socket answers
//! on — the path behind the first `/` is exactly the repository's name, and WHICH registry holds
//! it is reported beside the value (`Repository$registryId`, and the Region
//! `Repository$repositoryArn` names).** Both halves are what the member is for:
//! `Repository$repositoryUri` is "The URI for the repository. You can use this URI for container
//! image `push` and `pull` operations", so a client splits the value on the first `/`, RESOLVES
//! what is ahead of it and opens a connection to it — a value it cannot resolve is a value it
//! cannot push to — while everything that derives a container-image reference, a
//! repository-policy condition or a cross-account decision from the response reads the account
//! and the Region off the members that carry them.
//!
//! The documented sources the rows are read against:
//!
//! ```text
//! smithy_query(query="doc",shape="Repository",member="repositoryUri",model_path="services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921/smithy-model/com-amazonaws-ecr-amazonec2containerregistry-v20150921.json")
//! smithy_query(query="doc",shape="AuthorizationData",member="proxyEndpoint",model_path="services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921/smithy-model/com-amazonaws-ecr-amazonec2containerregistry-v20150921.json")
//! smithy_query(query="shape",shape="RepositoryName",model_path="services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921/smithy-model/com-amazonaws-ecr-amazonec2containerregistry-v20150921.json")
//! ```
//!
//! `AuthorizationData$proxyEndpoint` is where the registry URL's layout is written down — "The
//! Amazon ECR registry URL format is `https://aws_account_id.dkr.ecr.region.amazonaws.com`" —
//! and that is a name AWS serves: it resolves at genuine Amazon ECR, so announcing it would take
//! the next push out of the emulated environment carrying the credential its `docker login` was
//! issued with. Nothing of this emulator is announced under a name no client of it resolves
//! either, which is what these rows check THROUGH THE MACHINE'S OWN RESOLVER rather than through
//! the implementation's reading of a host: the authority has to resolve, and it has to resolve to
//! the interface this emulator's listeners are bound on.
//!
//! What this adds to its siblings: `crate::repository_uri_registry_layout` and
//! `crate::repository_registry_uri` assert the value against the authority the engine recorded
//! for that registry, and `crate::published_repository_address_is_dialable` dials it over a real
//! socket. Neither RESOLVES the authority a client splits off, nor holds the identity the same
//! response reports beside the URI against the registry that answers for it. That is this
//! suite's question: the value is only usable if what a client resolves and dials is the registry
//! that holds the repository.
//!
//! The rows differ along what the rule generalises over: the Region — and so the partition —
//! whose registry holds the repository, the form of the repository's name (the shortest
//! `RepositoryName`'s pattern admits, a plain one, a namespaced one, one carrying the
//! punctuation the pattern allows, and the `<prefix>/<upstream image path>` form a mirroring
//! client creates under a pull through cache rule) and whether the repository was created under
//! such a rule's prefix at all. Each row reads the value back through `DescribeRepositories` as
//! well, so what is asserted is what every operation reporting the repository answers.

use std::net::SocketAddr;

use serde_json::{json, Value};

use crate::wire::{
    assert_published_registry_authority, at, emulator_with_engine, given_layer_in_region,
    ok_in_region, published_registry_authority, registry_get,
};

/// The media type a Docker v2 manifest is pushed and served under.
const DOCKER_V2_MANIFEST: &str = "application/vnd.docker.distribution.manifest.v2+json";

/// The media type of the config blob a Docker v2 manifest references.
const DOCKER_CONFIG_MEDIA_TYPE: &str = "application/vnd.docker.container.image.v1+json";

/// The DNS suffixes AWS publishes its OWN endpoints under: a name in one of them resolves at
/// genuine AWS infrastructure or nowhere near this process. Spelled out here rather than
/// imported, so an authority slipping into one of them fails these rows.
const AWS_ENDPOINT_DNS_SUFFIXES: [&str; 4] =
    [".amazonaws.com", ".amazonaws.com.cn", ".api.aws", ".on.aws"];

/// The upstream a pull through cache rule row registers: the public registry AWS serves, which
/// is what such a rule mirrors from.
const UPSTREAM_REGISTRY_URL: &str = "public.ecr.aws";

/// The tag every row's image is pushed under.
const TAG: &str = "v1";

/// How many digits an account id carries, as `Repository$registryId`'s own pattern bounds it
/// (`^[0-9]{12}$`).
const ACCOUNT_ID_DIGITS: usize = 12;

/// One repository: the Region whose registry holds it, the rule prefix it was created under
/// where it was created under one, and the repository's own name.
struct Row {
    case: &'static str,
    region: &'static str,
    /// The `ecrRepositoryPrefix` of the pull through cache rule registered first, for a row
    /// whose repository is the mirror shape a client creates under one.
    cache_prefix: Option<&'static str>,
    /// The `repositoryName` the create asks for, which is the path the published URI carries.
    repository: &'static str,
}

/// The rows the tests drive.
const ROWS: &[Row] = &[
    Row {
        case: "the shortest name the pattern admits, in a commercial Region",
        region: "us-west-2",
        cache_prefix: None,
        repository: "ab",
    },
    Row {
        case: "a plain name, in another commercial Region",
        region: "ap-southeast-2",
        cache_prefix: None,
        repository: "app",
    },
    Row {
        case: "a namespaced name, in a partition with a DNS suffix of its own",
        region: "cn-north-1",
        cache_prefix: None,
        repository: "team/app",
    },
    Row {
        case: "a name carrying the punctuation the pattern allows, in a GovCloud Region",
        region: "us-gov-east-1",
        cache_prefix: None,
        repository: "a.b_c--d",
    },
    Row {
        case: "the mirror shape created under a pull through cache rule's prefix",
        region: "us-east-1",
        cache_prefix: Some("ptc-mirror"),
        repository: "ptc-mirror/docker/library/busybox",
    },
    Row {
        case: "the same mirror shape under a nested prefix, in another partition's Region",
        region: "cn-northwest-1",
        cache_prefix: Some("team/mirror"),
        repository: "team/mirror/docker/library/alpine",
    },
];

/// The string at `pointer`, or a panic naming the case and the body that carried none.
fn text(case: &str, body: &Value, pointer: &str) -> String {
    at(body, pointer)
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a string at {pointer}, got {body}"))
        .to_string()
}

/// Assert that `reported` publishes `row`'s repository at an address of this emulator and
/// reports the registry holding it beside that address, and answer the authority — so a caller
/// then uses the very value the assertions were made on.
///
/// `reported` is the response that carried the URI: the account and the Region are read off that
/// same response (`registryId`, and the Region its ARN names), because that is where the
/// identity of the registry holding the repository is stated. The ADDRESS is held to being one a
/// client can use: a host that leads back to the interface this emulator's listeners are bound
/// on, with the port the registry API answers on, and never a name in a zone AWS serves its own
/// endpoints in.
fn assert_published_address(case: &str, row: &Row, reported: &Value, pointer: &str) -> String {
    let uri = text(case, reported, &format!("{pointer}/repositoryUri"));
    let (authority, path) = uri
        .split_once('/')
        .unwrap_or_else(|| panic!("case {case:?}: expected <authority>/<name>, got {uri:?}"));
    assert_eq!(
        path, row.repository,
        "case {case:?}: expected the repository's own name as the path of {uri:?}, got {path:?}"
    );
    assert_published_registry_authority(case, authority);
    for suffix in AWS_ENDPOINT_DNS_SUFFIXES {
        assert!(
            !format!(".{}", authority.to_ascii_lowercase()).contains(suffix),
            "case {case:?}: expected an address this emulator answers at in {uri:?}, got \
             {authority:?}, which carries a name AWS publishes its own endpoints under"
        );
    }

    // WHICH registry holds the repository, off the response that carried the address: the
    // owning account, and the Region the record is held in.
    let registry_id = text(case, reported, &format!("{pointer}/registryId"));
    assert!(
        registry_id.len() == ACCOUNT_ID_DIGITS
            && registry_id.bytes().all(|digit| digit.is_ascii_digit()),
        "case {case:?}: expected a {ACCOUNT_ID_DIGITS}-digit registry id beside {uri:?}, got \
         {registry_id:?}"
    );
    // An ARN is `arn:<partition>:ecr:<region>:<account>:…`, so the Region is its fourth field.
    let arn = text(case, reported, &format!("{pointer}/repositoryArn"));
    assert_eq!(
        arn.split(':').nth(3),
        Some(row.region),
        "case {case:?}: expected the ARN beside {uri:?} to name the Region holding the \
         repository ({:?}), got {arn:?}",
        row.region
    );
    authority.to_string()
}

/// Push one image into `row`'s repository through the documented sequence, and answer the
/// manifest that push stored — so what a pull answers is what the push put there rather than
/// anything this suite composed.
async fn given_image(
    router: &::smithy_server_runtime::MultiServiceRouter,
    case: &str,
    row: &Row,
) -> String {
    let config_bytes = format!("config of {} in {}", row.repository, row.region).into_bytes();
    let config =
        given_layer_in_region(router, case, row.region, row.repository, &config_bytes).await;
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
        row.region,
        "PutImage",
        &json!({
            "repositoryName": row.repository,
            "imageManifest": manifest,
            "imageTag": TAG,
        }),
    )
    .await;
    manifest
}

/// Create `row`'s repository — registering its pull through cache rule first where the row has
/// one — and answer what `CreateRepository` reported.
async fn given_repository(
    router: &::smithy_server_runtime::MultiServiceRouter,
    case: &str,
    row: &Row,
) -> Value {
    if let Some(prefix) = row.cache_prefix {
        ok_in_region(
            router,
            case,
            row.region,
            "CreatePullThroughCacheRule",
            &json!({
                "ecrRepositoryPrefix": prefix,
                "upstreamRegistryUrl": UPSTREAM_REGISTRY_URL,
            }),
        )
        .await;
    }
    ok_in_region(
        router,
        case,
        row.region,
        "CreateRepository",
        &json!({"repositoryName": row.repository}),
    )
    .await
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

/// RULE: every response that reports a repository publishes it at the ADDRESS this emulator
/// serves the registry holding it at, and reports that registry beside the value — the account
/// and the Region on the same response — so a consumer holding nothing but the response knows
/// both where to dial and whose registry it is dialling.
#[tokio::test]
async fn a_published_address_comes_with_the_registry_that_holds_the_repository() {
    for row in ROWS {
        let case = format!("{} ({}, {})", row.case, row.region, row.repository);
        let (router, engine) = emulator_with_engine();

        let created = given_repository(&router, &case, row).await;
        let authority = assert_published_address(&case, row, &created, "/repository");
        // The same authority the engine recorded for that registry, so the address is not a
        // second spelling of it composed per response.
        assert_eq!(
            authority,
            published_registry_authority(&engine, row.region),
            "case {case:?}: expected the address serving the registry of {:?}",
            row.region
        );

        // And every other operation that reports the repository publishes it at the same
        // address.
        let described = ok_in_region(
            &router,
            &case,
            row.region,
            "DescribeRepositories",
            &json!({"repositoryNames": [row.repository]}),
        )
        .await;
        let read_back = assert_published_address(&case, row, &described, "/repositories/0");
        assert_eq!(
            read_back, authority,
            "case {case:?}: expected the read to publish the repository at the address the \
             create announced ({authority:?}), got {read_back:?}"
        );
    }
}

/// RULE: the authority a repository is published at is one a client RESOLVES and reaches that
/// registry at — the machine's own resolver answers it with the interface this emulator's
/// listeners are bound on, and the registry API serves the repository the path names at that
/// authority and port.
#[tokio::test]
async fn a_client_resolves_the_published_authority_and_reaches_the_registry() {
    for row in ROWS {
        let case = format!("{} ({}, {})", row.case, row.region, row.repository);
        let (router, _engine) = emulator_with_engine();

        let created = given_repository(&router, &case, row).await;
        let authority = assert_published_address(&case, row, &created, "/repository");
        let manifest = given_image(&router, &case, row).await;
        let token = login_token(&router, &case, row.region).await;

        // What a container client does with the value first: resolve the authority it split off.
        let resolved: Vec<SocketAddr> = ::tokio::net::lookup_host(authority.as_str())
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "case {case:?}: the published authority {authority:?} must resolve for a \
                     client that holds it: {error}"
                )
            })
            .collect();
        assert!(
            !resolved.is_empty() && resolved.iter().all(|address| address.ip().is_loopback()),
            "case {case:?}: expected {authority:?} to resolve to the interface this emulator \
             binds its listeners on, got {resolved:?}"
        );

        // And what it does next: the version check every registry client makes, and the pull the
        // published value is FOR — the path it named, under the tag the push used.
        let (version_status, version_body) =
            registry_get(&router, &authority, "/v2/", &token, None).await;
        assert_eq!(
            version_status, 200,
            "case {case:?}: expected the registry API to answer the version check at \
             {authority:?}, got HTTP {version_status} with {version_body:?}"
        );
        let (pull_status, pulled) = registry_get(
            &router,
            &authority,
            &format!("/v2/{}/manifests/{TAG}", row.repository),
            &token,
            Some(DOCKER_V2_MANIFEST),
        )
        .await;
        assert_eq!(
            pull_status, 200,
            "case {case:?}: expected a pull at {authority:?} to reach the repository the \
             published URI named, got HTTP {pull_status} with {pulled:?}"
        );
        assert_eq!(
            pulled, manifest,
            "case {case:?}: expected the manifest the push stored at {authority:?}, got {pulled:?}"
        );
    }
}
