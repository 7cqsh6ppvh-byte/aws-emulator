// SPDX-License-Identifier: CC0-1.0

//! The WORDING of the refusal `AssociateIdentityProviderConfig` answers an OIDC
//! configuration whose issuer URL is not served over `https`.
//!
//! The RULE under test: the service refuses such a configuration with
//! `InvalidParameterException` (HTTP 400) and ONE fixed sentence about the member's
//! own rule — `IssuerURL must use https:// scheme.` — which interpolates nothing of
//! the request. The URL that was sent is the caller's own, so the diagnosis a client
//! matches on is the same sentence whichever URL it was, and a client that matches
//! the service's wording matches this emulator's.
//!
//! The suite drives that over a TABLE whose rows differ along what the rule
//! generalises over: the scheme the URL names (`http`, one no client speaks, one the
//! model's own wording is a prefix of), whether it has a scheme at all, and the host,
//! port and path after it — because the sentence is about the member rather than
//! about any one URL. The configuration name differs per row too, so no row is
//! refused for a reason another row already stored.

use smithy_server_runtime::MultiServiceRouter;

use crate::cluster_lifecycle::{create, describe_when_active, minimal_request, REGION};
use crate::wire::{call, emulator, encode_label, error_code, Answer};

/// The one sentence the service words this refusal in — entirely fixed text,
/// carrying nothing of the request.
const ISSUER_URL_SCHEME_MESSAGE: &str = "IssuerURL must use https:// scheme.";

/// Associate the `oidc` object `oidc` with the cluster `cluster`.
async fn associate(
    router: &MultiServiceRouter,
    cluster: &str,
    oidc: &serde_json::Value,
) -> Answer {
    call(
        router,
        REGION,
        "POST",
        &format!(
            "/clusters/{}/identity-provider-configs/associate",
            encode_label(cluster)
        ),
        &serde_json::json!({ "oidc": oidc }).to_string(),
    )
    .await
}

/// A cluster whose control plane is running, which is what takes an identity
/// provider configuration at all. The wait is for the CONDITION, so a loaded host
/// only makes it slower.
async fn active_cluster(router: &MultiServiceRouter, name: &str) {
    let created = create(router, &minimal_request(name)).await;
    assert_eq!(
        created.status, 200,
        "cluster {name:?}: expected 200 from CreateCluster, got {created:?}"
    );
    let described = describe_when_active(router, name).await;
    assert_eq!(
        described.status, 200,
        "cluster {name:?}: expected 200 from DescribeCluster, got {described:?}"
    );
}

/// RULE: every issuer URL that is not served over `https` is refused with the one
/// fixed sentence, whatever it names after the scheme.
#[tokio::test]
async fn a_non_https_issuer_url_is_refused_in_the_services_own_wording() {
    let router = emulator();
    let cluster = "idp-issuer-scheme";
    active_cluster(&router, cluster).await;

    // (the case, the issuer URL the request carries) — the rows differ in the scheme
    // and in everything after it, because the refusal is about the member's rule.
    let rows: [(&str, &str); 6] = [
        ("plain http", "http://oidc.example.com"),
        (
            "http with a port and a path",
            "http://oidc.example.com:8443/realms/eks",
        ),
        ("no scheme at all", "oidc.example.com/realms/eks"),
        // A scheme the required one is a prefix OF: the rule is on the scheme, not
        // on whether the text contains `https`.
        ("a scheme no client speaks", "ftp://oidc.example.com"),
        ("the scheme in the wrong case is still not https", "HTTP://oidc.example.com"),
        (
            "an https host named inside an http URL",
            "http://oidc.example.com/https://oidc.example.com",
        ),
    ];
    for (index, (case, issuer_url)) in rows.into_iter().enumerate() {
        let name = format!("scheme-{index}");
        let answer = associate(
            &router,
            cluster,
            &serde_json::json!({
                "identityProviderConfigName": name,
                "issuerUrl": issuer_url,
                "clientId": "kubernetes",
            }),
        )
        .await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected HTTP 400, got {answer:?}"
        );
        assert_eq!(
            error_code(&answer),
            "InvalidParameterException",
            "case {case:?}: expected InvalidParameterException, got {answer:?}"
        );
        assert_eq!(
            answer.message(),
            ISSUER_URL_SCHEME_MESSAGE,
            "case {case:?}: expected the fixed sentence {ISSUER_URL_SCHEME_MESSAGE:?}, got {:?}",
            answer.message()
        );
        // The sentence carries nothing of the request: neither the URL that was
        // sent nor the name it was sent under appears in it.
        assert!(
            !answer.message().contains(issuer_url) && !answer.message().contains(&name),
            "case {case:?}: the sentence must interpolate nothing of the request, got {:?}",
            answer.message()
        );
    }
}

/// RULE: the refusal is the SCHEME's, so an `https` issuer URL is not refused for it
/// — the same requests with the scheme corrected are accepted.
#[tokio::test]
async fn an_https_issuer_url_is_accepted_where_the_same_url_over_http_is_not() {
    let router = emulator();
    let cluster = "idp-issuer-accepted";
    active_cluster(&router, cluster).await;

    // The host, port and path of a refused row above, served over `https`. The
    // refused request goes FIRST: it stores nothing and starts no update, while an
    // accepted association starts one and a cluster takes one update at a time.
    let accepted = "https://oidc.example.com:8443/realms/eks";
    let refused = associate(
        &router,
        cluster,
        &serde_json::json!({
            "identityProviderConfigName": "refused",
            "issuerUrl": accepted.replacen("https://", "http://", 1),
            "clientId": "kubernetes",
        }),
    )
    .await;
    assert_eq!(
        refused.status, 400,
        "case \"the same URL over http\": expected HTTP 400, got {refused:?}"
    );
    assert_eq!(
        refused.message(),
        ISSUER_URL_SCHEME_MESSAGE,
        "case \"the same URL over http\": expected the fixed sentence, got {:?}",
        refused.message()
    );

    let answer = associate(
        &router,
        cluster,
        &serde_json::json!({
            "identityProviderConfigName": "accepted",
            "issuerUrl": accepted,
            "clientId": "kubernetes",
        }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case \"https\": the scheme rule must not refuse an https URL, got {answer:?}"
    );
}
