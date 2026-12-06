// SPDX-License-Identifier: CC0-1.0

//! What a consumer that holds NOTHING BUT the published value can do with it: read the registry
//! out of the authority's own labels, and reach that registry at the same authority.
//!
//! The rule under test: **the authority of `Repository$repositoryUri` is an Amazon ECR registry
//! authority for the registry that HOLDS the repository — the owning account's id, the fixed
//! `dkr` and `ecr` labels, the Region, then the zone and the port this emulator answers that
//! registry at — and the path behind the first `/` is exactly the repository's name.** Both
//! halves are what the member is for: `Repository$repositoryUri` is "The URI for the repository.
//! You can use this URI for container image `push` and `pull` operations", and everything that
//! derives a container-image reference, a repository-policy condition or a cross-account
//! decision from it reads the account and the Region back out of those labels, while a client
//! that pushes or pulls resolves the authority and opens a connection to it.
//!
//! The documented sources the rows are read against:
//!
//! ```text
//! smithy_query(query="doc",shape="Repository",member="repositoryUri",model_path="services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921/smithy-model/com-amazonaws-ecr-amazonec2containerregistry-v20150921.json")
//! smithy_query(query="doc",shape="AuthorizationData",member="proxyEndpoint",model_path="services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921/smithy-model/com-amazonaws-ecr-amazonec2containerregistry-v20150921.json")
//! smithy_query(query="shape",shape="RepositoryName",model_path="services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921/smithy-model/com-amazonaws-ecr-amazonec2containerregistry-v20150921.json")
//! ```
//!
//! `AuthorizationData$proxyEndpoint` is where the registry authority's layout is written down —
//! "The Amazon ECR registry URL format is `https://aws_account_id.dkr.ecr.region.amazonaws.com`"
//! — and this suite reads an answered authority against that template BY HAND, label by label,
//! rather than through the implementation's own reader, so a layout both sides agree on but the
//! documented one still fails here. Two parts of the template are this emulator's: the ZONE,
//! because a name in the zone AWS serves its registries in resolves at genuine Amazon ECR and
//! would take the next push out of the emulated environment carrying the credential its `docker
//! login` was issued with, and the PORT, because this process answers on the port the core bound
//! rather than on the port a bare registry host is dialled on. Both are held to what a client
//! can use: the zone has to resolve to the interface this emulator's listeners are bound on
//! (RFC 6761 reserves `localhost` and every name under it for exactly that), which each row
//! checks through the machine's OWN resolver, and the port has to be one the registry API
//! answers on, which each row checks by asking for the manifest it pushed at that authority.
//!
//! What this adds to its siblings: `crate::repository_uri_registry_layout` and
//! `crate::repository_registry_uri` assert the value against the authority the engine recorded
//! for that registry, and `crate::published_repository_address_is_dialable` dials it over a real
//! socket. Neither reads the AUTHORITY apart into the labels a consumer of the member depends
//! on, nor holds those labels against the identity the same response reports beside the URI.
//! That is this suite's question: the value is only usable if the registry it names is the
//! registry that answers for it.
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
    at, emulator_with_engine, given_layer_in_region, ok_in_region, published_registry_authority,
    registry_get,
};

/// The media type a Docker v2 manifest is pushed and served under.
const DOCKER_V2_MANIFEST: &str = "application/vnd.docker.distribution.manifest.v2+json";

/// The media type of the config blob a Docker v2 manifest references.
const DOCKER_CONFIG_MEDIA_TYPE: &str = "application/vnd.docker.container.image.v1+json";

/// The two fixed labels every Amazon ECR registry authority carries between the owning account's
/// id and the Region, as the registry URL format `AuthorizationData$proxyEndpoint` documents it
/// (`https://aws_account_id.dkr.ecr.region.amazonaws.com`). Spelled out here rather than
/// imported, so an authority that lost them, or ordered them differently, fails these rows.
const REGISTRY_LABELS: [&str; 2] = ["dkr", "ecr"];

/// The DNS zone a resolver answers with the LOOPBACK interface, which RFC 6761 reserves
/// `localhost` and "any names falling within `.localhost.`" for. It is the interface the core
/// binds its listeners on, so a registry authority written over it leads back to this process.
const LOOPBACK_ZONE: &str = "localhost";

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

/// What a consumer reads out of a published authority, by the documented registry URL template
/// and nothing else.
struct ReadAuthority {
    /// The first label: the id of the account that owns the registry.
    registry_id: String,
    /// The label behind the two fixed ones: the Region that registry serves.
    region: String,
    /// Everything behind the Region: the zone the registry is served in.
    zone: String,
    /// The port the authority names, which is the port a client dials.
    port: u16,
}

/// Read `authority` apart the way a consumer of the member does, against the template
/// `AuthorizationData$proxyEndpoint` documents (`aws_account_id.dkr.ecr.region.<dns suffix>`)
/// with this emulator's own port behind it — panicking with the case when the value is no such
/// authority.
fn read_authority(case: &str, authority: &str) -> ReadAuthority {
    let (host, port) = authority.rsplit_once(':').unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected the port this emulator answers that registry on in \
             {authority:?}"
        )
    });
    let port: u16 = port.parse().unwrap_or_else(|error| {
        panic!("case {case:?}: expected a port in {authority:?}, got {port:?}: {error}")
    });
    // Four labels ahead of the zone, which carries labels of its own.
    let mut labels = host.splitn(5, '.');
    let mut label = |position: &str| {
        labels
            .next()
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected {position} in the registry authority \
                     <registryId>.dkr.ecr.<region>.<zone>, got {authority:?}"
                )
            })
            .to_string()
    };
    let registry_id = label("the registry id");
    let [dkr, ecr] = REGISTRY_LABELS;
    let fixed = [label("the dkr label"), label("the ecr label")];
    assert_eq!(
        (fixed[0].as_str(), fixed[1].as_str()),
        (dkr, ecr),
        "case {case:?}: expected the fixed labels {dkr:?} and {ecr:?} behind the registry id of \
         {authority:?}, got {fixed:?}"
    );
    let region = label("the Region label");
    let zone = label("the zone");
    ReadAuthority {
        registry_id,
        region,
        zone,
        port,
    }
}

/// Assert that the authority of `uri` names the registry that holds `row`'s repository, and
/// answer the authority — so a caller then uses the very value the assertions were made on.
///
/// `reported` is the response that carried the URI: the account and the Region are asserted
/// against what that same response says about the repository (`registryId`, and the Region its
/// ARN names), so an authority whose labels name another registry fails even though it parses.
fn assert_names_its_registry(case: &str, row: &Row, reported: &Value, pointer: &str) -> String {
    let uri = text(case, reported, &format!("{pointer}/repositoryUri"));
    let (authority, path) = uri
        .split_once('/')
        .unwrap_or_else(|| panic!("case {case:?}: expected <authority>/<name>, got {uri:?}"));
    assert_eq!(
        path, row.repository,
        "case {case:?}: expected the repository's own name as the path of {uri:?}, got {path:?}"
    );

    let read = read_authority(case, authority);
    let registry_id = text(case, reported, &format!("{pointer}/registryId"));
    assert!(
        registry_id.len() == ACCOUNT_ID_DIGITS
            && registry_id.bytes().all(|digit| digit.is_ascii_digit()),
        "case {case:?}: expected a {ACCOUNT_ID_DIGITS}-digit registry id beside {uri:?}, got \
         {registry_id:?}"
    );
    assert_eq!(
        read.registry_id, registry_id,
        "case {case:?}: expected the authority of {uri:?} to name the account the response \
         reports ({registry_id:?}), got {:?}",
        read.registry_id
    );
    // The Region the same response names: an ARN is `arn:<partition>:ecr:<region>:<account>:…`,
    // so the Region is its fourth field.
    let arn = text(case, reported, &format!("{pointer}/repositoryArn"));
    let arn_region = arn.split(':').nth(3).unwrap_or_default();
    assert_eq!(
        (read.region.as_str(), arn_region),
        (row.region, row.region),
        "case {case:?}: expected the authority of {uri:?} and the ARN {arn:?} to name the Region \
         holding the repository ({:?})",
        row.region
    );

    // The zone is one that leads back to this process, and never one AWS serves its own
    // endpoints in.
    let lowered = read.zone.to_ascii_lowercase();
    assert!(
        lowered == LOOPBACK_ZONE || lowered.ends_with(&format!(".{LOOPBACK_ZONE}")),
        "case {case:?}: expected the registry authority of {uri:?} to be served in the zone \
         reserved for the interface this emulator binds its listeners on, got the zone {:?}",
        read.zone
    );
    for suffix in AWS_ENDPOINT_DNS_SUFFIXES {
        assert!(
            !format!(".{lowered}").ends_with(suffix),
            "case {case:?}: expected a zone this emulator answers in, got {:?} in {uri:?}, which \
             AWS publishes its own endpoints in",
            read.zone
        );
    }
    assert!(
        read.port > 0,
        "case {case:?}: expected the port the registry API answers on in {uri:?}, got {}",
        read.port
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

/// RULE: every response that reports a repository publishes it at an authority that names the
/// registry holding it — the account the same response reports, the fixed labels, that
/// repository's own Region — over a zone that resolves to the interface this emulator binds its
/// listeners on, with the port serving that registry.
#[tokio::test]
async fn a_published_authority_names_the_registry_that_holds_the_repository() {
    for row in ROWS {
        let case = format!("{} ({}, {})", row.case, row.region, row.repository);
        let (router, engine) = emulator_with_engine();

        let created = given_repository(&router, &case, row).await;
        let authority = assert_names_its_registry(&case, row, &created, "/repository");
        // The same authority the engine recorded for that registry, so the labels are not a
        // second spelling of it composed per response.
        assert_eq!(
            authority,
            published_registry_authority(&engine, row.region),
            "case {case:?}: expected the authority serving the registry of {:?}",
            row.region
        );

        // And every other operation that reports the repository publishes it at the same
        // authority.
        let described = ok_in_region(
            &router,
            &case,
            row.region,
            "DescribeRepositories",
            &json!({"repositoryNames": [row.repository]}),
        )
        .await;
        let read_back = assert_names_its_registry(&case, row, &described, "/repositories/0");
        assert_eq!(
            read_back, authority,
            "case {case:?}: expected the read to publish the repository at the authority the \
             create announced ({authority:?}), got {read_back:?}"
        );
    }
}

/// RULE: the authority a repository is published at is one a client RESOLVES and reaches that
/// registry at — the zone answers with the interface this emulator's listeners are bound on, and
/// the registry API serves the repository the path names at that authority and port.
#[tokio::test]
async fn a_client_reaches_the_registry_at_the_authority_it_was_published_on() {
    for row in ROWS {
        let case = format!("{} ({}, {})", row.case, row.region, row.repository);
        let (router, _engine) = emulator_with_engine();

        let created = given_repository(&router, &case, row).await;
        let authority = assert_names_its_registry(&case, row, &created, "/repository");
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
