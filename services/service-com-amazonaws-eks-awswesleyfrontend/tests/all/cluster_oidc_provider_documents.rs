// SPDX-License-Identifier: CC0-1.0

//! The two documents the OIDC provider of a cluster SERVES under the issuer the cluster
//! announces, and the projected token they verify.
//!
//! RULE under test: `Cluster$identity.oidc.issuer` is an address a relying party FETCHES,
//! so the issuer a cluster announces serves its own OpenID Connect provider metadata at
//! `<issuer>/.well-known/openid-configuration` — a 200 JSON document whose `issuer` is that
//! very URL and whose `jwks_uri` sits under it — and that `jwks_uri` answers 200
//! ANONYMOUSLY with the key set whose entry the `kid` of a token the cluster's Kubernetes
//! API server projected names, so such a token verifies offline against it. The document's
//! contents are recorded behaviour: the EKS model types the member as a plain `String`
//! (`smithy_query(query="shape", shape="OIDC")`) and describes neither document.
//!
//! The rows span what the rule generalises over: which cluster (two clusters, in two
//! Regions, so a document and a key are per provider rather than per service), and how the
//! document is addressed — by the path under the announced issuer and by the whole issuer
//! URL, which is what a client that read the member does. Beside them: an id of the same
//! shape no cluster announces, which is a provider that does not exist, and a well-known
//! document no provider publishes, which this endpoint serves nothing for.
//!
//! The harness is the crate's own: the emulator with both EKS planes, the cluster provision
//! and the Kubernetes client that dials the published endpoint (`kubernetes_api.rs`), and
//! the control-plane wire (`wire.rs`). The fetches below are made with NO `Authorization`
//! header at all, because that is how a relying party following an issuer fetches them.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::certificate_authority::str_member;
use crate::kubernetes_api::{
    dial, emulator_with_pod_identity, poll_until_active, provisioned_cluster, Kubeconfig,
};

/// The namespace Kubernetes creates with a cluster, which the projected token is minted in.
const NAMESPACE: &str = "default";

/// The algorithm a cluster's Kubernetes API server signs projected service account tokens
/// with, which is the one its provider advertises and the one its published key carries.
const SIGNING_ALGORITHM: &str = "RS256";

/// One answer from a provider document's address.
#[derive(Debug)]
struct Fetched {
    status: u16,
    content_type: Option<String>,
    body: serde_json::Value,
}

/// GET `target` with no credential of any kind — no `Authorization` header, no
/// `X-Amz-Target`, no service-naming host — which is exactly how a relying party that
/// followed a cluster's announced issuer fetches one of its documents.
async fn fetch(router: &MultiServiceRouter, case: &str, target: &str) -> Fetched {
    let request = http::Request::builder()
        .method("GET")
        .uri(target)
        .body(bytes::Bytes::new())
        .unwrap_or_else(|error| panic!("case {case:?}: {target} must be a request target: {error}"));
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let bytes = response.body();
    let body = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(bytes).unwrap_or(serde_json::Value::Null)
    };
    Fetched {
        status,
        content_type,
        body,
    }
}

/// The path part of `url` — what a request target addressed to this emulator carries when
/// the client dials the host and port out of the URL itself.
fn path_of(case: &str, url: &str) -> String {
    let (_, authority_and_path) = url
        .split_once("://")
        .unwrap_or_else(|| panic!("case {case:?}: the issuer {url} must be an absolute URL"));
    let slash = authority_and_path
        .find('/')
        .unwrap_or_else(|| panic!("case {case:?}: the issuer {url} must carry a path"));
    authority_and_path[slash..].to_string()
}

/// The OIDC issuer URL the cluster `name` in `region` announces, with the kubeconfig the
/// same read hands back.
async fn announced_issuer(
    router: &MultiServiceRouter,
    region: &str,
    name: &str,
) -> (String, Kubeconfig) {
    let described = poll_until_active(router, region, name).await;
    let issuer = str_member(
        name,
        "cluster.identity.oidc.issuer",
        &described.cluster()["identity"]["oidc"]["issuer"],
    );
    (issuer, crate::kubernetes_api::kubeconfig_of(name, &described))
}

/// The string member `member` of a fetched document.
fn member(case: &str, document: &serde_json::Value, member: &str) -> String {
    document[member]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the document must carry {member} as a string, got {document}")
        })
        .to_string()
}

/// Mint a projected service account token over the cluster's OWN Kubernetes API, for the
/// account Kubernetes creates with the cluster — what a pod's kubelet does.
async fn projected_token(config: &Kubeconfig, case: &str, service_account: &str) -> String {
    let created = dial(
        config,
        case,
        "POST",
        &format!("/api/v1/namespaces/{NAMESPACE}/serviceaccounts"),
        Some(&json!({ "metadata": { "name": service_account } })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: expected the service account to be created, got {created:?}"
    );
    let minted = dial(
        config,
        case,
        "POST",
        &format!("/api/v1/namespaces/{NAMESPACE}/serviceaccounts/{service_account}/token"),
        Some(&json!({ "kind": "TokenRequest", "spec": { "audiences": ["sts.amazonaws.com"] } })),
    )
    .await;
    assert_eq!(
        minted.status, 201,
        "case {case:?}: expected the token to be issued, got {minted:?}"
    );
    str_member(case, "status.token", &minted.body["status"]["token"])
}

/// One row: the Region and name of the cluster whose provider is fetched, and whether the
/// documents are addressed by their path under the announced issuer or by the whole issuer
/// URL the member published.
struct Row {
    case: &'static str,
    region: &'static str,
    cluster: &'static str,
    absolute: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "the path under the announced issuer",
        region: "us-west-2",
        cluster: "oidc-provider-west",
        absolute: false,
    },
    Row {
        case: "the whole issuer URL a client read from the member",
        region: "eu-west-1",
        cluster: "oidc-provider-dublin",
        absolute: true,
    },
];

/// RULE: the issuer a cluster announces serves provider metadata describing itself, and the
/// key set that metadata points at verifies a token the cluster projected — both fetched
/// anonymously.
#[tokio::test]
async fn an_announced_issuer_serves_metadata_and_a_key_set_that_verifies_its_tokens() {
    let (router, _engine) = emulator_with_pod_identity();
    // What each provider published, so the documents can be compared ACROSS clusters: one
    // key per provider, and no two providers publishing the same key.
    let mut published: Vec<(&str, String, serde_json::Value)> = Vec::new();

    for row in ROWS {
        let Row {
            case,
            region,
            cluster,
            absolute,
        } = row;
        let config = provisioned_cluster(&router, region, cluster).await;
        let (issuer, read_back) = announced_issuer(&router, region, cluster).await;
        assert_eq!(
            read_back.endpoint, config.endpoint,
            "case {case:?}: the cluster must keep publishing one API server endpoint"
        );

        // The discovery document, at the well-known path under the announced issuer.
        let discovery_url = format!("{issuer}/.well-known/openid-configuration");
        let target = if *absolute {
            discovery_url.clone()
        } else {
            path_of(case, &discovery_url)
        };
        let discovery = fetch(&router, case, &target).await;
        assert_eq!(
            discovery.status, 200,
            "case {case:?}: the advertised OIDC issuer must serve a discovery document at \
             {target}, got {discovery:?}"
        );
        assert_eq!(
            discovery.content_type.as_deref(),
            Some("application/json"),
            "case {case:?}: provider metadata is JSON, got {:?}",
            discovery.content_type
        );
        let document = discovery.body;
        assert_eq!(
            member(case, &document, "issuer"),
            issuer,
            "case {case:?}: the document must name the issuer it was served for, got {document}"
        );
        let jwks_uri = member(case, &document, "jwks_uri");
        assert!(
            jwks_uri.starts_with(&issuer),
            "case {case:?}: the key set must sit under the issuer {issuer}, got {jwks_uri}"
        );
        for (name, expected) in [
            ("id_token_signing_alg_values_supported", json!([SIGNING_ALGORITHM])),
            ("response_types_supported", json!(["id_token"])),
            ("subject_types_supported", json!(["public"])),
            ("claims_supported", json!(["sub", "iss"])),
        ] {
            assert_eq!(
                document[name], expected,
                "case {case:?}: expected {name} to be {expected}, got {document}"
            );
        }
        assert!(
            !member(case, &document, "authorization_endpoint").is_empty(),
            "case {case:?}: the document must state its authorization endpoint, got {document}"
        );

        // A fetch is a READ: the same document comes back, unchanged, however often it is
        // fetched.
        let again = fetch(&router, case, &target).await;
        assert_eq!(
            again.body, document,
            "case {case:?}: fetching the document again must answer the same document, got {:?}",
            again.body
        );

        // The key set the document points at, fetched anonymously as well.
        let key_set_target = if *absolute {
            jwks_uri.clone()
        } else {
            path_of(case, &jwks_uri)
        };
        let fetched = fetch(&router, case, &key_set_target).await;
        assert_eq!(
            fetched.status, 200,
            "case {case:?}: the advertised jwks_uri {jwks_uri} must be served, got {fetched:?}"
        );
        let key_set = fetched.body;
        let keys = key_set["keys"].as_array().cloned().unwrap_or_else(|| {
            panic!("case {case:?}: a key set carries a keys list, got {key_set}")
        });
        assert_eq!(
            keys.len(),
            1,
            "case {case:?}: a cluster signs with one key, got {key_set}"
        );
        let key = &keys[0];
        for (name, expected) in [
            ("kty", "RSA"),
            ("alg", SIGNING_ALGORITHM),
            ("use", "sig"),
        ] {
            assert_eq!(
                key[name],
                json!(expected),
                "case {case:?}: expected the published key's {name} to be {expected}, got {key}"
            );
        }
        for parameter in ["n", "e", "kid"] {
            assert!(
                key[parameter].as_str().is_some_and(|value| !value.is_empty()),
                "case {case:?}: the published key must carry {parameter}, got {key}"
            );
        }
        for private in ["d", "p", "q", "dp", "dq", "qi"] {
            assert!(
                key.get(private).is_none(),
                "case {case:?}: a published key carries no {private}, got {key}"
            );
        }

        // A token this cluster projected verifies OFFLINE against that published set, and
        // its `kid` selects exactly one of its keys.
        let token = projected_token(&config, case, "irsa-verifier").await;
        let header = ::service_common::jwt::read_unsecured(&token)
            .unwrap_or_else(|defect| {
                panic!("case {case:?}: the minted token must be a compact JWS, got {defect:?}")
            })
            .header;
        let kid = header["kid"].as_str().unwrap_or_default();
        let selected = keys
            .iter()
            .filter(|published| published["kid"].as_str() == Some(kid))
            .count();
        assert_eq!(
            selected, 1,
            "case {case:?}: the token's kid {kid:?} must select exactly one published key, got \
             {key_set}"
        );
        let verified = ::service_common::jwt::verify(&token, &key_set).unwrap_or_else(|defect| {
            panic!(
                "case {case:?}: a projected token must verify against the key set its issuer \
                 publishes, got {defect}"
            )
        });
        assert_eq!(
            verified.claim_str("iss"),
            Some(issuer.as_str()),
            "case {case:?}: expected the verified token to name {issuer:?}, got {:?}",
            verified.claim_str("iss")
        );

        // A token one provider's key signed must NOT verify against another provider's set.
        for (other_case, other_issuer, other_set) in &published {
            assert_ne!(
                other_issuer, &issuer,
                "case {case:?}: two clusters must announce two issuers"
            );
            assert!(
                ::service_common::jwt::verify(&token, other_set).is_err(),
                "case {case:?}: the token must not verify against the key set of {other_case:?}"
            );
        }
        published.push((case, issuer, key_set));
    }
}

/// RULE (the same route, for a provider this emulator serves no cluster for): a path of the
/// shape a provider's document is published at, carrying an id no cluster announces, is
/// answered 404 rather than with somebody else's document — and a well-known document no
/// provider publishes is served by nothing at all.
#[tokio::test]
async fn a_provider_no_cluster_announces_is_not_found() {
    let (router, _engine) = emulator_with_pod_identity();
    let cluster = "oidc-provider-absent";
    provisioned_cluster(&router, "us-west-2", cluster).await;
    let (issuer, _) = announced_issuer(&router, "us-west-2", cluster).await;
    let announced_path = path_of("the announced provider", &issuer);

    // (case, the path fetched, whether a provider document may come back) — the rows differ
    // along what is wrong with the address: the id names no cluster, the id is not one this
    // service mints, and the document is one no provider publishes.
    let unannounced = "0123456789ABCDEF0123456789ABCDEF";
    let rows: Vec<(&str, String)> = vec![
        (
            "an id of the right shape no cluster announces",
            format!("/id/{unannounced}/.well-known/openid-configuration"),
        ),
        (
            "that provider's key set",
            format!("/id/{unannounced}/keys"),
        ),
        (
            "a document no provider publishes",
            format!("{announced_path}/.well-known/oauth-authorization-server"),
        ),
        (
            "the issuer itself, which publishes nothing",
            announced_path.clone(),
        ),
    ];
    for (case, path) in rows {
        let answered = fetch(&router, case, &path).await;
        assert_eq!(
            answered.status, 404,
            "case {case:?}: {path} must not be served, got {answered:?}"
        );
        assert!(
            answered.body.get("issuer").is_none() && answered.body.get("keys").is_none(),
            "case {case:?}: {path} must answer no provider document, got {:?}",
            answered.body
        );
    }
}
