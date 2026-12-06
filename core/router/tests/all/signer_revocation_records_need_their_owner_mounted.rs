// SPDX-License-Identifier: CC0-1.0

//! What makes AWS Signer's revocation records REACHABLE, pinned from both sides.
//!
//! RULE under test: Signer's DATA plane (`data-signer`) holds no revocation of its own —
//! a revocation enters this emulator only through the CONTROL plane's
//! `RevokeSigningProfile` / `RevokeSignature` — so its revocation check may report those
//! records only while the service that OWNS them is answering on the engine the read runs
//! on. A store of that service EXISTING on the engine is not that fact: the engine creates
//! a service's store on first touch, initialising it with `Default`, so a store that
//! exists says nothing about whether anyone ever mounted its writer. A read that cannot
//! establish the owner is answering therefore reports that it could not reach the records
//! (the modelled `InternalServiceErrorException`, HTTP 500), never a 200 saying nothing the
//! request named is revoked — which on a revocation check is a fail-open answer — and as
//! soon as the owner IS mounted on that same engine, the same read at the same endpoint
//! reports that owner's records.
//!
//! Only a cross-service suite can pin this as a client meets it: the two views of the one
//! API are two mounted services over one engine, and the fact under test is which of them
//! is mounted there. The rows vary what has touched the owner's store when the read
//! arrives (nothing, one plain accessor touch, a touch after a read was already answered),
//! the request form (its instant, its identifiers and how many certificate hashes it
//! carries) and how many times the read is repeated, because none of those may change the
//! answer; the last phase then mounts the owner on the same engine and asks every one of
//! those requests again.

use std::sync::Arc;

use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_signer_wallabyservice::state as signer_control_plane;
use service_com_amazonaws_signer_wallabyservice::EmulatedService as SignerControlPlane;
use service_com_amazonaws_signerdata_signerdataplane::state::NO_REVOCATION_RECORDS;
use service_com_amazonaws_signerdata_signerdataplane::EmulatedService as SignerDataPlane;

/// The region every request below is signed for, and the one whose resources it addresses.
const REGION: &str = "us-east-1";

/// AWS Signer's signing name, which is also its CONTROL plane's endpoint prefix.
const SIGNER: &str = "signer";

/// The endpoint prefix of Signer's DATA plane, which publishes the same `/revocations`
/// route behind its own endpoint.
const DATA_SIGNER: &str = "data-signer";

/// A platform AWS Signer publishes, whose signatures can be revoked: the one the model's
/// own `GetRevocationStatus` example carries.
const PLATFORM: &str = "Notation-OCI-SHA384-ECDSA";

/// An ACM certificate ARN for a seeded profile's `signingMaterial`.
const CERTIFICATE_ARN: &str = "arn:aws:acm:us-east-1:000000000000:certificate/abc";

/// The signing profile the last phase records a revocation on, inside `ProfileName`'s own
/// pattern (`^[a-zA-Z0-9_]{2,}$`).
const PROFILE: &str = "mounted_later";

/// The epoch second the request forms hang their instants off: the one Signer's own
/// `GetRevocationStatus` example carries for `signatureTimestamp`.
const SIGNED_AT_EPOCH_SECS: i64 = 1_700_000_000;

/// One day in seconds, the offset the rows move a request's instant by.
const ONE_DAY_SECS: i64 = 86_400;

/// The status a revoking call answers with: its modelled output is `smithy.api#Unit`, so
/// the reply has nothing to report.
const NO_CONTENT_STATUS: u16 = 204;

/// A SigV4 `Authorization` header whose credential scope names `signing_name` in
/// [`REGION`]: the router resolves which service serves a request from that scope, and
/// each endpoint reads the region it answers for from it. The signature itself is never
/// checked — request authentication is off on these routers.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

/// One restJson1 call at the endpoint `signing_name` names, as the status, the
/// `x-amzn-errortype` the answer names (the header restJson1 resolves an error shape
/// from) and the body parsed as JSON (`Null` for an empty body).
async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Option<String>, Value) {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let payload = match body {
        Some(value) => bytes::Bytes::from(value.to_string()),
        None => bytes::Bytes::new(),
    };
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", &host)
        .header("authorization", authorization(signing_name));
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(payload)
        .expect("a well-formed restJson1 request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let answered = response.into_body();
    let parsed = if answered.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&answered).unwrap_or_else(|error| {
            panic!(
                "{method} {path} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&answered)
            )
        })
    };
    (status, error_type, parsed)
}

/// A string member of an answer, so an identifier a case uses is the one the SERVICE
/// minted rather than one built here.
fn string_member(body: &Value, member: &str, case: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case}: the answer must carry {member}, got {body}"))
        .to_string()
}

/// The error code (`__type`) and message of a modelled error answer.
fn error_of(body: &Value, case: &str) -> (String, String) {
    let code = body
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case}: an error body must carry __type, got {body}"))
        // `__type` may be namespaced (`com.amazonaws.signerdata#Name`).
        .rsplit('#')
        .next()
        .expect("a non-empty __type")
        .to_string();
    let message = body
        .get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case}: an error body must carry a message, got {body}"))
        .to_string();
    (code, message)
}

/// The `revokedEntities` of a 200 answer.
fn revoked_entities(status: u16, body: &Value, case: &str) -> Vec<String> {
    assert_eq!(
        status, 200,
        "case {case}: expected HTTP 200, got {status} with {body}"
    );
    body.get("revokedEntities")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case}: the answer must carry revokedEntities, got {body}"))
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case}: every revoked entity must be a string, got {body}")
                })
                .to_string()
        })
        .collect()
}

/// A well-formed signing-profile version ARN, built the way every emulated service builds
/// one of its own ARNs.
fn profile_version_arn(name: &str) -> String {
    engine::emulator_arn("signer", REGION, &format!("/signing-profiles/{name}/v1"))
}

/// A well-formed signing-job ARN.
fn job_arn(job_id: &str) -> String {
    engine::emulator_arn("signer", REGION, &format!("/signing-jobs/{job_id}"))
}

/// A certificate identifier, as `certificateHashes` documents one: the subject
/// certificate's TBS hash in hex followed by its parent CA's.
fn certificate_hash(name: &str) -> String {
    use sha2::Digest;
    format!(
        "{}{}",
        hex::encode(sha2::Sha384::digest(name.as_bytes())),
        hex::encode(sha2::Sha384::digest(format!("{name}-parent").as_bytes()))
    )
}

/// One `GET /revocations` request, as the query string the model binds: every member is
/// `@required` and `@httpQuery`, and a query carries `:` and `/` unescaped, which is how
/// an SDK sends an ARN and an ISO 8601 instant.
fn revocations_path(
    signature_timestamp_secs: i64,
    profile_version: &str,
    job: &str,
    certificate_hashes: &[String],
) -> String {
    let signature_timestamp = DateTime::from_secs(signature_timestamp_secs)
        .fmt(Format::DateTime)
        .expect("an epoch-based instant renders as date-time");
    let mut query = format!(
        "signatureTimestamp={signature_timestamp}&platformId={PLATFORM}\
         &profileVersionArn={profile_version}&jobArn={job}"
    );
    for hash in certificate_hashes {
        query.push_str(&format!("&certificateHashes={hash}"));
    }
    format!("/revocations?{query}")
}

/// A router carrying ONE service, on an engine the test holds: the data plane's endpoint
/// is reachable at every stage of that engine's life, and mounting the control plane
/// changes nothing about the router the reads go through.
fn router_with_data_plane(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(SignerDataPlane::new(Arc::clone(engine)));
    router
}

/// RULE: the revocation records a read reports are reachable exactly while the service
/// that writes them is mounted on the engine — not when its store merely exists there,
/// however it came to exist — so until then the read answers the modelled 500, and from
/// then on it reports that service's records.
#[tokio::test]
async fn signer_revocation_records_are_absent_until_their_writer_is_mounted() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let data_plane = router_with_data_plane(&engine);

    // (case, how many plain accessor touches the control plane's store has had when the
    // read arrives, the read's request)
    let rows: Vec<(&str, usize, String)> = vec![
        (
            "no accessor has touched the writer's store",
            0,
            revocations_path(
                SIGNED_AT_EPOCH_SECS,
                &profile_version_arn("mounting_untouched"),
                &job_arn("mounting_untouched"),
                &[certificate_hash("mounting-a")],
            ),
        ),
        (
            "the writer's store default-created by one plain accessor touch",
            1,
            revocations_path(
                SIGNED_AT_EPOCH_SECS - ONE_DAY_SECS,
                &profile_version_arn("mounting_touched_once"),
                &job_arn("mounting_touched_once"),
                &[
                    certificate_hash("mounting-b"),
                    certificate_hash("mounting-c"),
                    certificate_hash("mounting-d"),
                ],
            ),
        ),
        (
            "the writer's store touched again after a read was already answered",
            2,
            revocations_path(
                SIGNED_AT_EPOCH_SECS + ONE_DAY_SECS,
                &profile_version_arn("mounting_touched_again"),
                &job_arn("mounting_touched_again"),
                &[
                    certificate_hash("mounting-e"),
                    certificate_hash("mounting-f"),
                ],
            ),
        ),
    ];

    for (case, touches, request) in &rows {
        // The touches this row stands for. Each one is the plain accessor a cross-service
        // read must NOT decide on, and each one default-creates the writer's store if it
        // is not there yet — which is exactly why it cannot answer whether anyone mounted
        // the service that writes the records.
        for touch in 0..*touches {
            assert!(
                signer_control_plane::service_state(&*engine).is_some(),
                "case {case:?}: touch {touch} of the plain accessor must hand back a store, \
                 which is why it cannot say whether the writer is mounted"
            );
        }
        assert!(
            signer_control_plane::mounted_service_state(&*engine).is_none(),
            "case {case:?}: with the writer never mounted on this engine, its records must \
             read as absent whatever has touched its store"
        );

        // Asked twice, because a read may not bring the records into reach: the second
        // answer has to be the first one again.
        for attempt in 1..=2 {
            let (status, error_type, body) =
                call(&data_plane, DATA_SIGNER, "GET", request, None).await;
            assert_eq!(
                status, 500,
                "case {case:?} attempt {attempt}: a read that cannot reach the records must \
                 answer HTTP 500, got {status} with {body}"
            );
            assert_eq!(
                error_type.as_deref(),
                Some("InternalServiceErrorException"),
                "case {case:?} attempt {attempt}: expected the modelled \
                 InternalServiceErrorException, got {error_type:?} with {body}"
            );
            let (code, message) = error_of(&body, case);
            assert_eq!(
                code, "InternalServiceErrorException",
                "case {case:?} attempt {attempt}: expected the modelled error shape, got {body}"
            );
            assert_eq!(
                message, NO_REVOCATION_RECORDS,
                "case {case:?} attempt {attempt}: the 500 must say the revocation records are \
                 not on this engine, got {message:?}"
            );
            assert!(
                body.get("revokedEntities").is_none(),
                "case {case:?} attempt {attempt}: a read that could not reach the records must \
                 report no revokedEntities at all, got {body}"
            );
        }

        assert!(
            signer_control_plane::mounted_service_state(&*engine).is_none(),
            "case {case:?}: answering the read must not have mounted anything on this engine"
        );
    }

    // The writer, mounted on the SAME engine the reads above ran on — the one fact that
    // was missing. The router the reads go through is not touched: it still carries only
    // the data plane.
    let control_plane = {
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(SignerControlPlane::new(Arc::clone(&engine)));
        router
    };
    assert!(
        signer_control_plane::mounted_service_state(&*engine).is_some(),
        "mounting the service that writes the revocations must make its records reachable"
    );

    // Every request that could not be answered above now reads those records, which hold
    // no revocation of the entities those requests name.
    for (case, _, request) in &rows {
        let (status, _, body) = call(&data_plane, DATA_SIGNER, "GET", request, None).await;
        assert_eq!(
            revoked_entities(status, &body, case),
            Vec::<String>::new(),
            "case {case:?}: with the writer mounted, the read must report its records, got {body}"
        );
    }

    // And a revocation the writer records is reported through that very same data-plane
    // router: what the read reports are the writer's records, read live.
    let (status, _, created) = call(
        &control_plane,
        SIGNER,
        "PUT",
        &format!("/signing-profiles/{PROFILE}"),
        Some(json!({
            "platformId": PLATFORM,
            "signingMaterial": { "certificateArn": CERTIFICATE_ARN },
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "creating the signing profile: got {status} with {created}"
    );
    let profile_version = string_member(&created, "profileVersion", "the profile");
    let version_arn = string_member(&created, "profileVersionArn", "the profile");

    let (status, _, body) = call(
        &control_plane,
        SIGNER,
        "PUT",
        &format!("/signing-profiles/{PROFILE}/revoke"),
        Some(json!({
            "profileVersion": profile_version,
            "reason": "the profile's material is no longer trusted",
            "effectiveTime": SIGNED_AT_EPOCH_SECS - ONE_DAY_SECS,
        })),
    )
    .await;
    assert_eq!(
        status, NO_CONTENT_STATUS,
        "revoking the signing profile: got {status} with {body}"
    );

    let case = "a revocation recorded after the writer was mounted";
    let request = revocations_path(
        SIGNED_AT_EPOCH_SECS,
        &version_arn,
        &job_arn("mounting_untouched"),
        &[certificate_hash("mounting-g")],
    );
    let (status, _, body) = call(&data_plane, DATA_SIGNER, "GET", &request, None).await;
    assert_eq!(
        revoked_entities(status, &body, case),
        vec![version_arn.clone()],
        "case {case:?}: the read must report the profile version the writer revoked, got {body}"
    );
}
