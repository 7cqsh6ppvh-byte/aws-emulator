// SPDX-License-Identifier: CC0-1.0

//! Which of the two emulated AWS Signer services claims a `GET /revocations`, with both
//! mounted on one engine.
//!
//! The rule is stated in ONE place, the data-plane crate's `Service::can_handle`
//! (`services/service-com-amazonaws-signerdata-signerdataplane/src/service.rs`), and this
//! suite asks the code for it rather than restating it: a request is claimed by exactly one
//! of the two services, the one whose own endpoint its resolved routing key names and whose
//! own model publishes its first URI path segment. It needs BOTH services, because "how many
//! services claim this request" cannot be asked of one — the condition the router turns into
//! `500 AmbiguousService` — so it lives here rather than in either crate.
//!
//! The rows vary what that rule generalises over: which signal resolves the routing key (a
//! SigV4 credential scope, the `Host` label of an anonymous request), which endpoint host the
//! request is addressed to, which service the key names (each endpoint prefix, and one
//! neither owns), and whether the path is one the data plane's model publishes
//! (`smithy_query(query="operation", operation="GetRevocationStatus",
//! model_path="services/service-com-amazonaws-signerdata-signerdataplane/smithy-model/com-amazonaws-signerdata-signerdataplane.json")`
//! binds the one route `GET /revocations`).
//!
//! WHICH service claims a request is all this suite asks. What either endpoint ANSWERS is one
//! reading of one registry — the revocations the Signer CONTROL plane recorded, the only writer
//! of one (`services/service-com-amazonaws-signerdata-signerdataplane/src/state.rs` says why the
//! data plane keeps none of its own) — so a revocation is reported at both endpoints alike, which
//! is `all/signer_revocation_reaches_the_data_plane_endpoint.rs`'s subject.

use std::sync::Arc;

use serde_json::Value;
use smithy_server_runtime::{MultiServiceRouter, Service};

/// AWS Signer's control plane, and the data plane that publishes its own endpoint behind the
/// same signing name.
type ControlPlane = service_com_amazonaws_signer_wallabyservice::EmulatedService<
    engine::InMemoryEngine,
>;
type DataPlane = service_com_amazonaws_signerdata_signerdataplane::EmulatedService<
    engine::InMemoryEngine,
>;

/// One row of the claim table: the case, the endpoint host, the path-and-query, the service
/// the credential scope names (`None` for an anonymous request), and the services that must
/// claim it.
type ClaimRow<'a> = (
    &'a str,
    &'a str,
    &'a str,
    Option<&'a str>,
    Vec<&'static str>,
);

/// The region every request below is signed for and addressed to.
const REGION: &str = "us-east-1";

/// The SigV4 signing name both Signer models carry (`sigv4Name: signer` in each), and the
/// control plane's own endpoint prefix.
const SIGNING_NAME: &str = "signer";

/// The data plane's own endpoint prefix, as its model gives it (`endpointPrefix:
/// data-signer`) — the one key it claims.
const DATA_PLANE_KEY: &str = "data-signer";

/// The one URI path the data plane's model publishes, and a path it does not (the control
/// plane's profile space), for the rows that must reach nobody.
const MODELLED_PATH: &str = "/revocations";
const UNPUBLISHED_PATH: &str = "/signing-profiles/Claim_Probe";

/// The instant every request's `signatureTimestamp` names, in the ISO 8601 `date-time` form
/// an `@httpQuery`-bound timestamp travels in.
const SIGNATURE_TIMESTAMP: &str = "2023-11-14T22:13:20Z";

/// A platform id inside `PlatformId`'s own pattern (`^[a-zA-Z0-9_-]+$`).
const PLATFORM: &str = "Notation-OCI-SHA384-ECDSA";

/// The signing profile every request's `profileVersionArn` names, and the version of it — the
/// two segments of [`profile_version_arn`].
const PROFILE_NAME: &str = "Claim_Probe";
const PROFILE_VERSION: &str = "v1";

/// The access key every signed row carries. No signature is verified: this router runs with
/// request authentication off, and a claim seam reads only the credential scope.
const ACCESS_KEY_ID: &str = "AKIDEXAMPLE";

/// The endpoint host of the service `endpoint_prefix` names.
fn host(endpoint_prefix: &str) -> String {
    format!("{endpoint_prefix}.{REGION}.amazonaws.com")
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={ACCESS_KEY_ID}/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=not-verified"
    )
}

/// A signing-profile version ARN of this emulator's own account (`Arn`, length 20..2048),
/// shaped as the control plane writes one. These rows need a well-formed value and no resource
/// behind it: nothing of a claim decision reads the store.
fn profile_version_arn() -> String {
    engine::emulator_arn(
        "signer",
        REGION,
        &format!("/signing-profiles/{PROFILE_NAME}/{PROFILE_VERSION}"),
    )
}

/// A signing-job ARN, in the same resource form.
fn job_arn() -> String {
    engine::emulator_arn("signer", REGION, "/signing-jobs/claim-probe")
}

/// The `GET /revocations` query string: every one of the five `@required` `@httpQuery` members
/// of `GetRevocationStatus`.
fn revocations_query() -> String {
    format!(
        "{MODELLED_PATH}?signatureTimestamp={SIGNATURE_TIMESTAMP}&platformId={PLATFORM}\
         &profileVersionArn={}&jobArn={}&certificateHashes={}",
        profile_version_arn(),
        job_arn(),
        "ab".repeat(96),
    )
}

/// One request: the host it is addressed to, its path-and-query, and the service its
/// credential scope names (`None` for an anonymous request, whose host label resolves the
/// key).
fn request(
    endpoint_prefix: &str,
    path_and_query: &str,
    signed_for: Option<&str>,
) -> http::Request<bytes::Bytes> {
    let host = host(endpoint_prefix);
    let mut builder = http::Request::builder()
        .method("GET")
        .uri(format!("https://{host}{path_and_query}"))
        .header("host", &host);
    if let Some(signing_name) = signed_for {
        builder = builder.header("authorization", authorization(signing_name));
    }
    builder
        .body(bytes::Bytes::new())
        .expect("a well-formed request")
}

/// The two services, over one engine exactly as `core/router/src/lib.rs` mounts them.
fn signer_services(engine: &Arc<engine::InMemoryEngine>) -> (ControlPlane, DataPlane) {
    (
        service_com_amazonaws_signer_wallabyservice::EmulatedService::new(Arc::clone(engine)),
        service_com_amazonaws_signerdata_signerdataplane::EmulatedService::new(Arc::clone(engine)),
    )
}

/// Which of the two services claim `request`, named for the assertion message. The claim
/// seam is asked DIRECTLY, because a router answers only "who served it".
fn claimants(
    control_plane: &ControlPlane,
    data_plane: &DataPlane,
    request: http::Request<bytes::Bytes>,
) -> Vec<&'static str> {
    let (parts, _body) = request.into_parts();
    [
        ("the control plane", control_plane.can_handle(&parts)),
        ("the data plane", data_plane.can_handle(&parts)),
    ]
    .into_iter()
    .filter_map(|(name, claimed)| claimed.then_some(name))
    .collect()
}

/// The status and JSON body of one dispatched request.
async fn answer(router: &MultiServiceRouter, request: http::Request<bytes::Bytes>) -> (u16, Value) {
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    let body = if text.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&text).unwrap_or(Value::String(text))
    };
    (status, body)
}

/// The `revokedEntities` of a 200 answer.
fn revoked_entities(status: u16, body: &Value, case: &str) -> Vec<String> {
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {body}"
    );
    body["revokedEntities"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a revokedEntities list, got {body}"))
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected every revoked entity to be a string, got {body}")
                })
                .to_string()
        })
        .collect()
}

/// RULE: the data plane claims the key of its own endpoint on its own modelled path, and the
/// shared signing name's traffic belongs to the control plane — so no request of this surface
/// has two claimants and none has none.
#[test]
fn each_revocation_request_has_exactly_one_claimant() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let (control_plane, data_plane) = signer_services(&engine);
    let query = revocations_query();

    let rows: Vec<ClaimRow<'_>> = vec![
        (
            "signed for the shared name, at the control plane's host",
            SIGNING_NAME,
            query.as_str(),
            Some(SIGNING_NAME),
            vec!["the control plane"],
        ),
        (
            "signed for the shared name, at the data plane's host",
            DATA_PLANE_KEY,
            query.as_str(),
            Some(SIGNING_NAME),
            vec!["the control plane"],
        ),
        (
            "anonymous, addressed at the control plane's host",
            SIGNING_NAME,
            query.as_str(),
            None,
            vec!["the control plane"],
        ),
        (
            "signed for the data plane's own endpoint",
            DATA_PLANE_KEY,
            query.as_str(),
            Some(DATA_PLANE_KEY),
            vec!["the data plane"],
        ),
        (
            "anonymous, addressed at the data plane's host",
            DATA_PLANE_KEY,
            query.as_str(),
            None,
            vec!["the data plane"],
        ),
        (
            // The data plane's key is narrowed to the path space its model publishes: a path
            // it does not bind reaches the router's own 404 instead.
            "the data plane's key on a path its model does not publish",
            DATA_PLANE_KEY,
            UNPUBLISHED_PATH,
            Some(DATA_PLANE_KEY),
            vec![],
        ),
        (
            "the data plane's key on the root path",
            DATA_PLANE_KEY,
            "/",
            None,
            vec![],
        ),
        (
            // A key neither service owns: the request is nobody's, whichever path it names.
            "the modelled path signed for another service entirely",
            DATA_PLANE_KEY,
            query.as_str(),
            Some("s3"),
            vec![],
        ),
    ];

    for (case, endpoint_prefix, path_and_query, signed_for, expected) in rows {
        let claimed = claimants(
            &control_plane,
            &data_plane,
            request(endpoint_prefix, path_and_query, signed_for),
        );
        assert_eq!(
            claimed, expected,
            "case {case:?} (GET {path_and_query} at {}, signed for {signed_for:?}): expected \
             {expected:?} to claim it, got {claimed:?}",
            host(endpoint_prefix)
        );
    }
}

/// And end to end through the router: every request a service claims is SERVED by it — the
/// one modelled read answers 200 with the `revokedEntities` list the Signer records hold (an
/// empty one while nothing is revoked, which the model documents as "Empty if no revocations
/// found") — while a request no service claims is the ROUTER's own 404 and not either
/// service's answer.
///
/// What a recorded revocation makes that list carry is one reading of one registry, so it is
/// the same at both endpoints: `all/signer_revocation_reaches_the_data_plane_endpoint.rs`
/// records one through the control plane's own API and reads it back at each endpoint.
///
/// The rows differ along the same signals the claim table varies: the endpoint host, and
/// whether the routing key comes from a credential scope or from the host label.
#[tokio::test]
async fn every_claimed_request_is_served_and_an_unclaimed_one_is_the_routers_own_404() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let (control_plane, data_plane) = signer_services(&engine);
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(control_plane);
    router.register_service(data_plane);

    let query = revocations_query();

    // (case, the endpoint host, the service the credential scope names)
    let rows: Vec<(&str, &str, Option<&str>)> = vec![
        (
            "anonymous, addressed at the data plane's host",
            DATA_PLANE_KEY,
            None,
        ),
        (
            "signed for the data plane's own endpoint",
            DATA_PLANE_KEY,
            Some(DATA_PLANE_KEY),
        ),
        (
            "signed for the shared name, at the data plane's host",
            DATA_PLANE_KEY,
            Some(SIGNING_NAME),
        ),
        (
            "signed for the shared name, at the control plane's host",
            SIGNING_NAME,
            Some(SIGNING_NAME),
        ),
        (
            "anonymous, addressed at the control plane's host",
            SIGNING_NAME,
            None,
        ),
    ];

    for (case, endpoint_prefix, signed_for) in rows {
        let (status, body) = answer(&router, request(endpoint_prefix, &query, signed_for)).await;
        let reported = revoked_entities(status, &body, case);
        assert_eq!(
            reported,
            Vec::<String>::new(),
            "case {case:?}: nothing is revoked in these records, so the claiming service \
             answers an empty list, got {reported:?} ({body})"
        );
    }

    // And a request neither service claims is the router's own refusal, not either
    // service's: the data plane's key on a path its model does not publish, on the root
    // path, and the modelled path signed for a service neither of them is.
    for (case, path_and_query, signed_for) in [
        (
            "the data plane's key on a path its model does not publish",
            UNPUBLISHED_PATH,
            Some(DATA_PLANE_KEY),
        ),
        ("the data plane's key on the root path", "/", None),
        (
            "the modelled path signed for another service entirely",
            query.as_str(),
            Some("s3"),
        ),
    ] {
        let (status, body) =
            answer(&router, request(DATA_PLANE_KEY, path_and_query, signed_for)).await;
        assert_eq!(
            (status, body["__type"].as_str().unwrap_or_default()),
            (404, "UnknownService"),
            "case {case:?}: expected the router's 404 UnknownService, got {status} with {body}"
        );
    }
}
