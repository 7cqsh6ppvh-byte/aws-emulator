// SPDX-License-Identifier: CC0-1.0

//! WHAT a bearer token presented at a cluster's Kubernetes API IS, and what the
//! cluster does with one it cannot verify.
//!
//! The RULE under test: a credential presented at a cluster's Kubernetes API
//! authenticates there only if the service that owns its secret accepts it as
//! issued FOR that cluster. A kubeconfig's credential plugin signs the cluster's
//! name into the presigned `sts:GetCallerIdentity` request the token carries as the
//! `x-k8s-aws-id` HEADER of that request — so the name travels in the SIGNATURE and
//! in neither the URL nor the token — and the cluster therefore does what Amazon
//! EKS's own authenticator does: it sends that request to the token service with
//! that header set to its own name, and that service computes one signature over
//! the request as sent. A credential this emulator never issued and a request
//! signed for another cluster are both refused there, and a cluster name a CLIENT
//! writes as plain text (into the token's own URL, or into the header it sends
//! beside the token) is read only as a rejection of a token whose text names
//! another cluster, never as a claim that a token was built for this one.
//!
//! The rows differ along what the rule generalises over: which cluster the token
//! was signed for and which one is asking, whether the credential behind it is one
//! this emulator issued, whether the name is in the signature or only in text a
//! client wrote, whether the presigned window still covers now, and whether the
//! emulator verifies signatures at all.
//!
//! Every token here is minted the way a credential plugin mints one — the
//! workspace's own presigner (`emulator_server::request_authentication::presign_url`,
//! the form this emulator's authenticator reads back), with the cluster's name
//! signed in as a header — so what these cases drive is a real signature over a
//! real presigned request rather than a token shaped like one.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use emulator_server::request_authentication::{
    presign_url, presigned_payload_header, PresignTarget, SigV4Authenticator,
};
use service_com_amazonaws_eks_awswesleyfrontend::state::kubernetes_authentication::{
    presented_token, token_verdict, TokenVerdict,
};
use service_com_amazonaws_eks_awswesleyfrontend::EmulatedService;
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

use crate::kubernetes_anonymous_requests::assert_unauthorized;
use crate::kubernetes_api::{dial_with, kubeconfig_of, Kubeconfig};
use crate::wire::Answer;

/// The Region every request of this suite is signed for.
const REGION: &str = "us-west-2";

/// The host a token's presigned request names, which is the token service's own
/// published host: a plugin presigns a call to that service, and this emulator
/// serves it in process by the credential scope the URL carries.
const TOKEN_SERVICE_ENDPOINT: &str = "https://sts.us-west-2.amazonaws.com";

/// The host the control-plane calls of this suite are signed for. One address
/// serves every service of this emulator; the request is routed by its credential
/// scope.
const CONTROL_PLANE_ENDPOINT: &str = "https://eks.us-west-2.amazonaws.com";

/// How long a presigned request this suite mints is valid for: the window a
/// credential plugin states on an EKS bearer token.
const TOKEN_WINDOW_SECONDS: u64 = 60;

/// The signing name a token's presigned request is signed for.
const TOKEN_SERVICE_SIGNING_NAME: &str = "sts";

/// The signing name this service's own control-plane calls are signed for.
const SIGNING_NAME: &str = "eks";

/// An emulator that VERIFIES SIGNATURES — the default a developer gets — mounting
/// this service beside the token service a bearer token's presigned request is a
/// call to, over one shared engine.
///
/// Authentication is ON here, unlike the rest of this crate's harness: the binding
/// a token carries in its signature can only be established by something that
/// verifies one, and that is the emulator's own authenticator.
fn authenticating_emulator() -> (MultiServiceRouter, EmbeddedEmulator) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(true);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(engine),
    );
    let callback = EmbeddedEmulator::from_router(router.clone());
    (router, callback)
}

/// The same emulator with authentication OFF, which is what the rest of this
/// crate's harness builds: it verifies no signature on any surface.
fn unauthenticating_emulator() -> EmbeddedEmulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(engine),
    );
    EmbeddedEmulator::from_router(router)
}

/// The credential this emulator publishes at start, which is the one a client of it
/// signs with.
fn published_credential() -> (String, String) {
    let keys = SigV4Authenticator::for_this_process();
    (
        keys.access_key_id.clone(),
        keys.secret_access_key.clone(),
    )
}

/// The bearer token a kubeconfig's credential plugin builds: `k8s-aws-v1.` followed
/// by the base64url form of a presigned `sts:GetCallerIdentity` request.
fn plugin_token(
    cluster: Option<&str>,
    stated: Option<&str>,
    key_id: &str,
    secret: &str,
    signed_at: SystemTime,
) -> String {
    token_of(&presigned_request(cluster, stated, key_id, secret, signed_at))
}

/// The same token with a SIGNATURE NOTHING COMPUTED in place of the one the plugin
/// produced: the token a client assembles out of the shape of a presigned request —
/// complete algorithm, credential scope, window and signature field — rather than
/// by signing one with a credential's secret.
fn assembled_token(
    cluster: Option<&str>,
    key_id: &str,
    secret: &str,
    signed_at: SystemTime,
) -> String {
    let signed = presigned_request(cluster, None, key_id, secret, signed_at);
    let unsigned = signed
        .split_once("&X-Amz-Signature=")
        .map(|(before, _)| before.to_string())
        .unwrap_or(signed);
    token_of(&format!("{unsigned}&X-Amz-Signature=0000"))
}

/// The presigned `sts:GetCallerIdentity` request a token carries.
///
/// `cluster` is the cluster the plugin builds it FOR, signed in as the
/// `x-k8s-aws-id` header of that request — `None` for a token bound to no cluster at
/// all. `stated` is a name written into the URL's own query as plain text, which is
/// not how a plugin carries it and is here to drive the rows that do.
fn presigned_request(
    cluster: Option<&str>,
    stated: Option<&str>,
    key_id: &str,
    secret: &str,
    signed_at: SystemTime,
) -> String {
    let headers: Vec<(&str, &str)> = cluster
        .map(|cluster| vec![("x-k8s-aws-id", cluster)])
        .unwrap_or_default();
    let mut query: Vec<(&str, &str)> = vec![
        ("Action", "GetCallerIdentity"),
        ("Version", "2011-06-15"),
    ];
    if let Some(stated) = stated {
        query.push(("x-k8s-aws-id", stated));
    }
    presign_url(
        &PresignTarget {
            endpoint: TOKEN_SERVICE_ENDPOINT,
            method: "GET",
            signing_name: TOKEN_SERVICE_SIGNING_NAME,
            region: REGION,
            path: "/",
            query: &query,
            headers: &headers,
        },
        key_id,
        secret,
        signed_at,
        TOKEN_WINDOW_SECONDS,
    )
    .unwrap_or_else(|| panic!("the plugin's presigned request for {cluster:?}"))
}

/// `url` as the `Authorization` header a client presents it in.
fn token_of(url: &str) -> String {
    format!("Bearer k8s-aws-v1.{}", base64url(url))
}

/// The base64url form of `text` (the two alphabet substitutions and the dropped
/// padding of RFC 7515 §2), which is how a bearer token carries its presigned URL.
fn base64url(text: &str) -> String {
    aws_smithy_types::base64::encode(text.as_bytes())
        .replace('+', "-")
        .replace('/', "_")
        .replace('=', "")
}

/// RULE: what a token IS is what the service owning its credential says about the
/// presigned request it carries, sent with this cluster's name bound into it; a name
/// a client wrote as text can only rule this cluster out.
#[tokio::test]
async fn a_tokens_verdict_is_the_token_services_own() {
    let (_router, callback) = authenticating_emulator();
    let (key_id, secret) = published_credential();
    let now = SystemTime::now();
    let cluster = "bound-cluster";

    // (the case, the token, the cluster asking, the verdict it gets).
    let rows: Vec<(&str, String, &str, TokenVerdict)> = vec![
        (
            "the token the plugin built for this cluster",
            plugin_token(Some(cluster), None, &key_id, &secret, now),
            cluster,
            TokenVerdict::Verified,
        ),
        (
            "a token the plugin built for another cluster",
            plugin_token(
                Some("bound-cluster-not-this-cluster"),
                None,
                &key_id,
                &secret,
                now,
            ),
            cluster,
            TokenVerdict::Refused,
        ),
        (
            "a token built for a cluster of a similar name",
            plugin_token(Some("bound-cluster-2"), None, &key_id, &secret, now),
            cluster,
            TokenVerdict::Refused,
        ),
        (
            "the same token at the cluster it was built for",
            plugin_token(Some("another-cluster"), None, &key_id, &secret, now),
            "another-cluster",
            TokenVerdict::Verified,
        ),
        (
            "a token signed with a secret this emulator never issued",
            plugin_token(Some(cluster), None, &key_id, "not-the-secret", now),
            cluster,
            TokenVerdict::Refused,
        ),
        (
            "a token signed with a credential this emulator holds none of",
            plugin_token(Some(cluster), None, "AKIANOTISSUED00000000", &secret, now),
            cluster,
            TokenVerdict::Refused,
        ),
        (
            // A token that binds no cluster is verified for its CREDENTIAL alone:
            // the header is no part of what it signed, so nothing says it was built
            // for another cluster.
            "a token that binds no cluster at all",
            plugin_token(None, None, &key_id, &secret, now),
            cluster,
            TokenVerdict::Verified,
        ),
        (
            // The same, with the name written into the URL by the client: text is
            // not a signature over it, so it adds nothing.
            "a token whose URL names this cluster as plain text only",
            plugin_token(None, Some(cluster), &key_id, &secret, now),
            cluster,
            TokenVerdict::Verified,
        ),
        (
            // That same text naming ANOTHER cluster settles it: a token whose own
            // text says it was built elsewhere is not for this cluster.
            "a token whose URL names another cluster as plain text",
            plugin_token(None, Some("some-other-cluster"), &key_id, &secret, now),
            cluster,
            TokenVerdict::Refused,
        ),
        (
            // A presigned request authorizes nothing outside the window it states,
            // so a token presented past its own is refused rather than served.
            "a token whose presigned window has passed",
            plugin_token(
                Some(cluster),
                None,
                &key_id,
                &secret,
                now - Duration::from_secs(2 * 60 * 60),
            ),
            cluster,
            TokenVerdict::Refused,
        ),
        (
            // And one whose window has not opened yet: a stamp a client put in the
            // future is not a window this request is in.
            "a token signed for a window that has not opened",
            plugin_token(
                Some(cluster),
                None,
                &key_id,
                &secret,
                now + Duration::from_secs(2 * 60 * 60),
            ),
            cluster,
            TokenVerdict::Refused,
        ),
    ];

    for (case, token, asking, expected) in rows {
        let presented = presented_token(Some(&token))
            .unwrap_or_else(|| panic!("case {case:?}: the token presents a credential"));
        let verdict = token_verdict(&presented, None, asking, &callback, now).await;
        assert_eq!(
            verdict, expected,
            "case {case:?}: expected the verdict {expected:?} at cluster {asking:?}, got \
             {verdict:?}"
        );
    }
}

/// RULE: the cluster a client names BESIDE the token is read the same way — it can
/// rule this cluster out, and never rules it in.
#[tokio::test]
async fn a_cluster_named_beside_the_token_can_only_rule_this_cluster_out() {
    let (_router, callback) = authenticating_emulator();
    let (key_id, secret) = published_credential();
    let now = SystemTime::now();
    let cluster = "beside-the-token";
    let token = plugin_token(Some(cluster), None, &key_id, &secret, now);
    let presented = presented_token(Some(&token)).expect("the token presents a credential");

    // (the case, the name the client sent beside the token, the verdict).
    let rows = [
        ("no name beside the token", None, TokenVerdict::Verified),
        (
            "the name of this cluster beside the token",
            Some(cluster),
            TokenVerdict::Verified,
        ),
        (
            "the name of another cluster beside the token",
            Some("some-other-cluster"),
            TokenVerdict::Refused,
        ),
    ];
    for (case, beside, expected) in rows {
        let verdict = token_verdict(&presented, beside, cluster, &callback, now).await;
        assert_eq!(
            verdict, expected,
            "case {case:?}: expected the verdict {expected:?}, got {verdict:?}"
        );
    }
}

/// RULE: an emulator that verifies no signature anywhere has nothing to ask about a
/// token either — this surface is not the single exception to its own setting.
#[tokio::test]
async fn an_emulator_that_verifies_nothing_verifies_no_token() {
    let callback = unauthenticating_emulator();
    let (key_id, secret) = published_credential();
    let now = SystemTime::now();
    let cluster = "unverified-cluster";
    // The rows differ along what the token says, including one presented outside
    // its own window: an emulator that checks no signature answers the same for
    // every one of them, except the one whose own TEXT names another cluster —
    // which needs nothing verified to be ruled out.
    let rows = [
        (
            "a token built for this cluster",
            plugin_token(Some(cluster), None, &key_id, &secret, now),
        ),
        (
            "a token built for another cluster",
            plugin_token(Some("some-other-cluster"), None, &key_id, &secret, now),
        ),
        (
            "a token whose window has passed",
            plugin_token(
                Some(cluster),
                None,
                &key_id,
                &secret,
                now - Duration::from_secs(2 * 60 * 60),
            ),
        ),
    ];
    for (case, token) in rows {
        let presented = presented_token(Some(&token))
            .unwrap_or_else(|| panic!("case {case:?}: the token presents a credential"));
        let verdict = token_verdict(&presented, None, cluster, &callback, now).await;
        assert_eq!(
            verdict,
            TokenVerdict::Unverified,
            "case {case:?}: an emulator that checks no signature verifies nothing, got \
             {verdict:?}"
        );
    }

    // And the one reading that needs nothing verified holds there too: a token
    // whose own TEXT names another cluster is refused by an emulator that verifies
    // no signature, exactly as it is by one that does.
    let named_elsewhere = plugin_token(None, Some("some-other-cluster"), &key_id, &secret, now);
    let presented =
        presented_token(Some(&named_elsewhere)).expect("the token presents a credential");
    let verdict = token_verdict(&presented, None, cluster, &callback, now).await;
    assert_eq!(
        verdict,
        TokenVerdict::Refused,
        "a token whose own text names another cluster is refused whatever is verified, got \
         {verdict:?}"
    );
}

/// One control-plane call to this emulator, SIGNED the way a client of an emulator
/// that verifies signatures signs one: a SigV4 query-presigned request, through the
/// workspace's own presigner.
async fn signed_call(
    router: &MultiServiceRouter,
    case: &str,
    method: &str,
    path: &str,
    body: &str,
) -> Answer {
    let (key_id, secret) = published_credential();
    let url = presign_url(
        &PresignTarget {
            endpoint: CONTROL_PLANE_ENDPOINT,
            method,
            signing_name: SIGNING_NAME,
            region: REGION,
            path,
            query: &[],
            headers: &[],
        },
        &key_id,
        &secret,
        SystemTime::now(),
        300,
    )
    .unwrap_or_else(|| panic!("case {case:?}: a presigned {method} of {path}"));
    let mut request = ::http::Request::builder()
        .method(method)
        .uri(url)
        .header("content-type", "application/json");
    // A presigned request that carries a body declares the payload unsigned, which
    // the presigner signed in and the verifier reads back.
    if let Some((name, value)) = presigned_payload_header(SIGNING_NAME, method) {
        request = request.header(name, value);
    }
    let request = request
        .body(::bytes::Bytes::from(body.to_owned()))
        .unwrap_or_else(|error| panic!("case {case:?}: a well-formed request: {error}"));
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.body();
    let body = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(bytes).unwrap_or(serde_json::Value::Null)
    };
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    Answer {
        status,
        error_type,
        body,
    }
}

/// A cluster of an emulator that verifies signatures, created and waited for
/// through signed calls, with the kubeconfig members a client dials it with.
async fn published_cluster(router: &MultiServiceRouter, name: &str) -> Kubeconfig {
    let created = signed_call(
        router,
        "the cluster",
        "POST",
        "/clusters",
        &serde_json::json!({
            "name": name,
            "roleArn": "arn:aws:iam::000000000000:role/eksClusterRole",
            "resourcesVpcConfig": { "subnetIds": ["subnet-11111111", "subnet-22222222"] },
        })
        .to_string(),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "cluster {name:?}: expected 200 from CreateCluster, got {created:?}"
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        let described = signed_call(
            router,
            "the cluster",
            "GET",
            &format!("/clusters/{name}"),
            "",
        )
        .await;
        assert_eq!(
            described.status, 200,
            "cluster {name:?}: expected 200 from DescribeCluster, got {described:?}"
        );
        if described.cluster()["status"] == serde_json::json!("ACTIVE")
            && described.cluster()["endpoint"].is_string()
        {
            return kubeconfig_of(name, &described);
        }
        assert!(
            std::time::Instant::now() < deadline,
            "cluster {name:?}: the clock owes it ACTIVE with a published endpoint, got \
             {described:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// RULE, end to end at the published endpoint: the API server serves a request
/// whose token the token service verified for this cluster, and refuses every other
/// one with the `401 Unauthorized` it refuses an unusable credential with — a token
/// built for another cluster, and one nothing signed at all.
#[tokio::test]
async fn the_api_server_refuses_a_token_it_cannot_verify() {
    let cluster = "signature-bound-cluster";
    let (router, _callback) = authenticating_emulator();
    let config = published_cluster(&router, cluster).await;
    let (key_id, secret) = published_credential();
    let now = SystemTime::now();

    // (the case, the token, whether it is served) — the rows differ along WHY the
    // token service accepts or refuses the presigned request it carries.
    let rows = [
        (
            "a token built for this cluster",
            plugin_token(Some(cluster), None, &key_id, &secret, now),
            true,
        ),
        (
            "a token built for another cluster",
            plugin_token(
                Some("signature-bound-cluster-not-this-cluster"),
                None,
                &key_id,
                &secret,
                now,
            ),
            false,
        ),
        (
            "a token built for an unrelated cluster",
            plugin_token(Some("elsewhere"), None, &key_id, &secret, now),
            false,
        ),
        (
            // The shape of a presigned request with a signature nothing computed:
            // the surface the framework does not authenticate must not serve one.
            "a token nothing signed, naming this cluster",
            assembled_token(Some(cluster), &key_id, &secret, now),
            false,
        ),
        (
            "a token nothing signed, binding no cluster",
            assembled_token(None, &key_id, &secret, now),
            false,
        ),
        (
            // The same, BACKDATED past its own window: there is no window in which
            // this address serves a token whose signature nothing produced.
            "a token nothing signed, backdated past its window",
            assembled_token(
                Some(cluster),
                &key_id,
                &secret,
                now - Duration::from_secs(2 * 60 * 60),
            ),
            false,
        ),
        (
            // And a token the plugin really signed for ANOTHER cluster, backdated
            // the same way: still not a credential at this one.
            "a token built for another cluster, backdated past its window",
            plugin_token(
                Some("signature-bound-cluster-not-this-cluster"),
                None,
                &key_id,
                &secret,
                now - Duration::from_secs(2 * 60 * 60),
            ),
            false,
        ),
    ];
    for (case, token, served) in rows {
        let answered = dial_with(
            &config,
            case,
            "GET",
            "/version",
            "application/json",
            Some(&token),
            None,
        )
        .await;
        if served {
            assert_eq!(
                answered.status, 200,
                "case {case:?}: a token verified for this cluster authenticates, got {answered:?}"
            );
            assert!(
                answered.body["gitVersion"].is_string(),
                "case {case:?}: the served answer is the version document, got {answered:?}"
            );
        } else {
            assert_unauthorized(case, &answered);
            assert!(
                answered.body.get("items").is_none(),
                "case {case:?}: the refusal carries no data, got {answered:?}"
            );
        }
    }
}
