// SPDX-License-Identifier: CC0-1.0

//! The two addresses this registry publishes, read as ONE credential domain: the authority a
//! repository's own URI carries and the authority the URL a `docker login` is pointed at
//! carries.
//!
//! The rule under test: **the credential this registry issues a caller is honoured at every
//! address that caller was published — the URL a `docker login` names and the authority of the
//! repository's own URI alike.** `Repository$repositoryUri` is "The URI for the repository. You
//! can use this URI for container image `push` and `pull` operations" and
//! `AuthorizationData$proxyEndpoint` is "The registry URL to use for this authorization token
//! in a `docker login` command" — one is the resource a client addresses, the other the
//! registry it authenticates to before addressing it, and a client puts them together: it logs
//! in at the URL the token names and then pushes to, or pulls from, the URI the repository
//! names. The two values are deliberately NOT one string: the login URL is DIALLED as it was
//! handed over, so it is the `host[:port]` this emulator is reached at, while a repository's
//! URI is READ for the registry that holds it, so it is that registry's own name over the zone
//! that endpoint announces and carries no port. What must hold across the pair is the thing a
//! client depends on — that one login reaches the repository it was handed — so this registry's
//! `/v2` plane answers at BOTH, for the same credential, and a credential honoured at only one
//! of them would leave the push that follows a login refused the way one carrying no credential
//! is.
//!
//! What this suite adds to its siblings is the row they have no case for. They drive the
//! endpoint a CALL arrived on (`crate::published_registry_address`), the address the emulator
//! is SERVED at (`crate::repository_uri_is_dialable_wherever_served`) and the cross of the two
//! (`crate::repository_uri_is_served`), and every one of their rows serves this emulator
//! SOMEWHERE. The rows here add the case where it is served at no address at all — the router
//! a host process embeds and drives in process — which is exactly the case in which one of the
//! two values used to be substituted and the other not, and they assert the PAIR rather than
//! either value, so the rule holds however each is minted.
//!
//! The rows differ along what the rule generalises over: the address this emulator is served
//! at (a loopback socket, a second port on it, a bracketed IPv6 literal, a host of an
//! operator's own, and no address at all), crossed with the Region whose registry holds the
//! repository (two partitions, whose published DNS suffixes differ) and the repository name
//! forms `RepositoryName`'s pattern allows.
//!
//! Each row then does what the pair is FOR: with the credential `GetAuthorizationToken` issued
//! it pulls, at the login URL's authority AND at the repository URI's authority, the manifest
//! it pushed — so each published address is shown to be one this registry answers on for that
//! one credential, not merely a well-shaped string.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{
    at, emulator_served_at, emulator_unserved, given_layer_in_region, ok_in_region, registry_get,
    REGISTRY_ID,
};

// The zones AWS publishes its own endpoints in are the sibling suite's list, imported rather
// than re-spelled, so the suites cannot drift on what a published address may not name.
use crate::published_registry_address::AWS_ENDPOINT_DNS_SUFFIXES;

/// The media type a Docker v2 manifest is pushed and served under.
const DOCKER_V2_MANIFEST: &str = "application/vnd.docker.distribution.manifest.v2+json";

/// The media type of the config blob a Docker v2 manifest references.
const DOCKER_CONFIG_MEDIA_TYPE: &str = "application/vnd.docker.container.image.v1+json";

/// One address this emulator is served at, and `None` for an emulator served at no address at
/// all — the router a host process embeds, which is reached through no socket of its own.
struct Served {
    case: &'static str,
    base: Option<&'static str>,
}

/// The addresses the rows serve this emulator at: the forms an operator reaches a process on
/// this machine by, and then no address at all.
const SERVED: &[Served] = &[
    Served {
        case: "an IPv4 loopback socket",
        base: Some("https://127.0.0.1:9297"),
    },
    Served {
        case: "another port on that socket",
        base: Some("https://127.0.0.1:41923"),
    },
    Served {
        case: "an IPv6 loopback socket",
        base: Some("https://[::1]:9443"),
    },
    Served {
        case: "a host of an operator's own",
        base: Some("https://registry.emulator.test:8443"),
    },
    Served {
        case: "no address at all",
        base: None,
    },
];

/// The Regions the rows hold repositories in: a commercial Region and one of a partition whose
/// published DNS suffix differs. The Region keys the stored record and names its ARN, so a
/// value that took the Region from the record shows up here.
const HOLDING_REGIONS: [&str; 2] = ["us-west-2", "cn-north-1"];

/// The repository names these rows span, which are forms `RepositoryName`'s pattern allows —
/// `^[a-z0-9]+((\.|_|__|-+)[a-z0-9]+)*(\/[a-z0-9]+((\.|_|__|-+)[a-z0-9]+)*)*$` with
/// `@length(min: 2, max: 256)`:
///
/// ```text
/// smithy_query(query="shape",shape="Repository",model_path="services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921/smithy-model/com-amazonaws-ecr-amazonec2containerregistry-v20150921.json")
/// ```
const REPOSITORY_NAMES: [&str; 2] = ["ab", "team/app"];

/// The emulator one row drives: served where the row says, and served nowhere for the row that
/// says so.
fn emulator(served: &Served) -> MultiServiceRouter {
    match served.base {
        Some(base) => emulator_served_at(base),
        None => emulator_unserved(),
    }
}

/// The string at `pointer`, or a panic naming the case and the body that carried none.
fn text(case: &str, body: &Value, pointer: &str) -> String {
    at(body, pointer)
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a string at {pointer}, got {body}"))
        .to_string()
}

/// The authority of a published repository URI and the path behind it: the value a container
/// client splits on the first `/` — it reads what is ahead of it as the REGISTRY and asks for
/// the repository the path names.
fn split_published(case: &str, uri: &str) -> (String, String) {
    let (authority, path) = uri
        .split_once('/')
        .unwrap_or_else(|| panic!("case {case:?}: {uri:?} names no repository path"));
    (authority.to_string(), path.to_string())
}

/// Assert `authority` names no host AWS publishes its OWN endpoints at, which resolves nowhere
/// near this process — or, worse, at genuine AWS infrastructure.
fn assert_not_an_aws_endpoint(case: &str, authority: &str) {
    let host = authority.rsplit_once(':').map_or(authority, |(host, _)| host);
    let host = host.to_ascii_lowercase();
    for suffix in AWS_ENDPOINT_DNS_SUFFIXES {
        assert!(
            !host.ends_with(suffix),
            "case {case:?}: the published authority {authority:?} names a host under {suffix:?} \
             — a zone AWS publishes its own endpoints in, which this emulator does not answer in"
        );
    }
}

// ---------------------------------------------------------------------------
// RULE: the credential this registry issues is honoured at both addresses it published that
// caller — the login URL and the authority of a repository's own URI — on every operation that
// reports either, wherever this emulator is served, including at no address at all.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn one_credential_is_honoured_at_the_login_url_and_at_every_repository_uri() {
    for served in SERVED {
        for region in HOLDING_REGIONS {
            let router = emulator(served);
            for name in REPOSITORY_NAMES {
                let case = format!("{}, {region}, repository {name}", served.case);

                let created = ok_in_region(
                    &router,
                    &case,
                    region,
                    "CreateRepository",
                    &json!({"repositoryName": name}),
                )
                .await;
                let created_uri = text(&case, &created, "/repository/repositoryUri");
                let (authority, path) = split_published(&case, &created_uri);
                assert_eq!(
                    path, name,
                    "case {case:?}: expected the path of {created_uri:?} to be the repository \
                     name {name:?}, got {path:?}"
                );
                assert_not_an_aws_endpoint(&case, &authority);

                // The registry that HOLDS the repository is reported BESIDE the address, off
                // the stored record: the owning account and the Region.
                let registry_id = text(&case, &created, "/repository/registryId");
                let arn = text(&case, &created, "/repository/repositoryArn");
                assert_eq!(
                    (registry_id.as_str(), arn.as_str()),
                    (
                        REGISTRY_ID,
                        format!("arn:aws:ecr:{region}:{REGISTRY_ID}:repository/{name}").as_str()
                    ),
                    "case {case:?}: expected the owning account and this Region's ARN beside the \
                     address, got {registry_id:?} and {arn:?}"
                );

                // THE PAIR: the URL a `docker login` of that same caller is pointed at is an
                // ADDRESS this emulator is reached at, dialled as given, so it carries a port
                // where the repository's own NAME carries none — and it names no zone AWS
                // publishes its own endpoints in either.
                let issued = ok_in_region(
                    &router,
                    &case,
                    region,
                    "GetAuthorizationToken",
                    &json!({}),
                )
                .await;
                let proxy_endpoint = text(&case, &issued, "/authorizationData/0/proxyEndpoint");
                let login_authority = proxy_endpoint
                    .strip_prefix("https://")
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: expected an https registry URL, got {proxy_endpoint:?}")
                    })
                    .to_string();
                assert_not_an_aws_endpoint(&case, &login_authority);

                // The read a client discovers the push target through publishes the same
                // authority, so a client that logged in once addresses one host.
                let described = ok_in_region(
                    &router,
                    &case,
                    region,
                    "DescribeRepositories",
                    &json!({"repositoryNames": [name]}),
                )
                .await;
                let described_uri = text(&case, &described, "/repositories/0/repositoryUri");
                assert_eq!(
                    described_uri, created_uri,
                    "case {case:?}: expected DescribeRepositories to publish {created_uri:?}, got \
                     {described_uri:?}"
                );

                // What the pair is FOR: one image pushed through the documented sequence, then
                // pulled at EACH address this caller was published — the login URL's own
                // authority and the one the repository's URI carries — with the credential that
                // URL was issued with. An address this registry does not answer on for that
                // credential would fail here.
                let config_bytes = format!("config of {name} in {region}").into_bytes();
                let config =
                    given_layer_in_region(&router, &case, region, name, &config_bytes).await;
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
                    &router,
                    &case,
                    region,
                    "PutImage",
                    &json!({
                        "repositoryName": name,
                        "imageManifest": manifest,
                        "imageTag": "v1",
                    }),
                )
                .await;

                let token = text(&case, &issued, "/authorizationData/0/authorizationToken");
                for dialled in [login_authority.as_str(), authority.as_str()] {
                    let (status, served_body) = registry_get(
                        &router,
                        dialled,
                        &format!("/v2/{name}/manifests/v1"),
                        &token,
                        Some(DOCKER_V2_MANIFEST),
                    )
                    .await;
                    assert_eq!(
                        status, 200,
                        "case {case:?}: a pull at the published address {dialled:?} must reach \
                         this registry with the credential it issued, got HTTP {status} with \
                         {served_body:?}"
                    );
                    assert_eq!(
                        served_body, manifest,
                        "case {case:?}: expected the manifest pushed to {name:?} from \
                         {dialled:?}, got {served_body:?}"
                    );
                }

                // The echoed repository a teardown logs publishes that one authority too.
                let removed = ok_in_region(
                    &router,
                    &case,
                    region,
                    "DeleteRepository",
                    &json!({"repositoryName": name, "force": true}),
                )
                .await;
                let removed_uri = text(&case, &removed, "/repository/repositoryUri");
                assert_eq!(
                    removed_uri, created_uri,
                    "case {case:?}: expected DeleteRepository to publish {created_uri:?}, got \
                     {removed_uri:?}"
                );
            }
        }
    }
}
