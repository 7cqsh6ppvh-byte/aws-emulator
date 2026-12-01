// SPDX-License-Identifier: CC0-1.0

//! A revocation AWS Signer RECORDED is reported at BOTH endpoints of its one
//! `/revocations` route, on the assembled emulator.
//!
//! RULE under test: a revocation check is answered from the revocations Signer recorded —
//! `RevokeSigningProfile` on a signing profile and `RevokeSignature` on a signing job's
//! signature are the only calls that create one — so the endpoint that holds no records
//! of its own, Signer's DATA plane (`data-signer`), reports the records the control plane
//! wrote, each by the identifier the request carried for it, and the two endpoints answer
//! one request alike.
//!
//! Only a cross-service suite can pin this as a client meets it: the two views of the API
//! are two mounted services, and which of them serves a request is resolved from that
//! request's credential scope — so the same `GET /revocations`, signed for one endpoint
//! and then for the other, is answered by two different services over one store.
//!
//! Assembling the router costs stack (see `boot_serve.rs`), so it is built — and the
//! requests driven — on an explicitly sized thread.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The region every request below is signed for, and the one whose resources it addresses.
const REGION: &str = "us-west-2";

/// AWS Signer's signing name, which is also its CONTROL plane's endpoint prefix.
const SIGNER: &str = "signer";

/// The endpoint prefix of Signer's DATA plane, which publishes the same `/revocations`
/// route behind its own endpoint.
const DATA_SIGNER: &str = "data-signer";

/// The account id every generated emulator presents, spelled out here so a wrong account
/// in the ARNs a handler resolves fails this suite.
const ACCOUNT_ID: &str = "000000000000";

/// A platform AWS Signer publishes that signs through the signing-job workflow
/// (`StartSigningJob`) and whose signatures can be revoked, so one profile carries both
/// kinds of revocation.
const PLATFORM: &str = "AWSLambda-SHA384-ECDSA";

/// An ACM certificate ARN for the profile's `signingMaterial`.
const CERTIFICATE_ARN: &str = "arn:aws:acm:us-west-2:000000000000:certificate/abc";

/// The signing profile the cases address, inside `ProfileName`'s own pattern
/// (`^[a-zA-Z0-9_]{2,}$`).
const PROFILE: &str = "release_profile";

/// The instant the signature asked about was made, and the one the profile's revocation
/// is made effective from: the epoch second Signer's own `GetRevocationStatus` example
/// carries.
const SIGNED_AT_EPOCH_SECS: i64 = 1_700_000_000;

/// The status a revoking call answers with: its modelled output is `smithy.api#Unit`, so
/// the reply has nothing to report.
const NO_CONTENT_STATUS: u16 = 204;

/// A SigV4 `Authorization` header whose credential scope names `signing_name` in
/// [`REGION`]: the router resolves which service serves a request from that scope, and
/// each endpoint reads the region it answers for from it. The signature itself is never
/// checked — request authentication is off on this router.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

/// One restJson1 call at the endpoint `signing_name` names, as `(status, body)`.
async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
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
    let answered = response.into_body();
    let parsed = if answered.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&answered).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// A string member of an answer, so an identifier a case uses is the one the SERVICE
/// minted rather than one built here.
fn string_member(body: &Value, member: &str, case: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case}: the answer must carry {member}, got {body}"))
        .to_string()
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

/// One `GET /revocations` request, as the query string the model binds: every member is
/// `@required` and `@httpQuery`, and a query carries `:` and `/` unescaped, which is how
/// an SDK sends an ARN and an ISO 8601 instant.
fn revocations_path(
    signature_timestamp_secs: i64,
    profile_version_arn: &str,
    job_arn: &str,
    certificate_hashes: &[String],
) -> String {
    let signature_timestamp = DateTime::from_secs(signature_timestamp_secs)
        .fmt(Format::DateTime)
        .expect("an epoch-based instant renders as date-time");
    let mut query = format!(
        "signatureTimestamp={signature_timestamp}&platformId={PLATFORM}\
         &profileVersionArn={profile_version_arn}&jobArn={job_arn}"
    );
    for hash in certificate_hashes {
        query.push_str(&format!("&certificateHashes={hash}"));
    }
    format!("/revocations?{query}")
}

/// A certificate identifier, as `certificateHashes` documents one: the subject
/// certificate's TBS hash in hex followed by its parent CA's. No record can ever cover
/// one — Signer revokes profiles and signatures and models no revocation of a
/// certificate — so the cases carry it to prove it is answered rather than refused.
fn certificate_hash(child: &str, parent: &str) -> String {
    use sha2::Digest;
    format!(
        "{}{}",
        hex::encode(sha2::Sha384::digest(child.as_bytes())),
        hex::encode(sha2::Sha384::digest(parent.as_bytes()))
    )
}

#[test]
fn a_recorded_revocation_is_reported_at_both_endpoints_of_the_revocations_route() {
    std::thread::Builder::new()
        .name("signer-revocation-endpoints".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            // These cases exercise operation behaviour, not request signing.
            router.set_request_authentication(false);

            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a current-thread runtime");

            runtime.block_on(async move {
                // The control plane creates the profile and starts the signing job whose
                // signature the cases ask about, and the identifiers below are the ones
                // its own answers reported.
                let (status, created) = call(
                    &router,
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
                let profile_version_arn =
                    string_member(&created, "profileVersionArn", "the profile");

                let (status, started) = call(
                    &router,
                    SIGNER,
                    "POST",
                    "/signing-jobs",
                    Some(json!({
                        "source": { "s3": { "bucketName": "src", "key": "code.bin", "version": "1" } },
                        "destination": { "s3": { "bucketName": "dst" } },
                        "profileName": PROFILE,
                        "clientRequestToken": "token-release-1",
                    })),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "starting the signing job: got {status} with {started}"
                );
                let job_id = string_member(&started, "jobId", "the job");
                let job_arn =
                    format!("arn:aws:signer:{REGION}:{ACCOUNT_ID}:/signing-jobs/{job_id}");

                let hashes = vec![certificate_hash("childCert", "parentCert")];
                let request = revocations_path(
                    SIGNED_AT_EPOCH_SECS,
                    &profile_version_arn,
                    &job_arn,
                    &hashes,
                );

                // Nothing is revoked yet, so the documented empty list is the answer at
                // both endpoints — and an endpoint answering the empty list for a revoked
                // entity below could not be told from this one if it were not checked.
                for endpoint in [SIGNER, DATA_SIGNER] {
                    let case = format!("nothing revoked yet, at {endpoint}");
                    let (status, body) = call(&router, endpoint, "GET", &request, None).await;
                    assert_eq!(
                        revoked_entities(status, &body, &case),
                        Vec::<String>::new(),
                        "case {case}: an unrevoked signature must be reported as such, got \
                         {body}"
                    );
                }

                // The control plane records both revocations: the signature's, which names
                // no instant it takes effect from, and the profile's, effective at the
                // instant the signature was made.
                let (status, body) = call(
                    &router,
                    SIGNER,
                    "PUT",
                    &format!("/signing-jobs/{job_id}/revoke"),
                    Some(json!({ "reason": "the signing key was compromised" })),
                )
                .await;
                assert_eq!(
                    status, NO_CONTENT_STATUS,
                    "revoking the signature: got {status} with {body}"
                );
                let (status, body) = call(
                    &router,
                    SIGNER,
                    "PUT",
                    &format!("/signing-profiles/{PROFILE}/revoke"),
                    Some(json!({
                        "profileVersion": profile_version,
                        "reason": "the profile's material is no longer trusted",
                        "effectiveTime": SIGNED_AT_EPOCH_SECS,
                    })),
                )
                .await;
                assert_eq!(
                    status, NO_CONTENT_STATUS,
                    "revoking the signing profile: got {status} with {body}"
                );

                // Both endpoints now report both entities, each by the identifier the
                // request carried for it and in the order the input names them.
                let expected = vec![profile_version_arn.clone(), job_arn.clone()];
                for endpoint in [SIGNER, DATA_SIGNER] {
                    let case = format!("both entities revoked, at {endpoint}");
                    let (status, body) = call(&router, endpoint, "GET", &request, None).await;
                    assert_eq!(
                        revoked_entities(status, &body, &case),
                        expected,
                        "case {case}: both endpoints must report the revocations the control \
                         plane recorded, got {body}"
                    );
                }

                // A signature made one second BEFORE the profile's revocation became
                // effective is covered by the signature's revocation alone — the same
                // answer at both endpoints, so neither reads the records its own way.
                let earlier = revocations_path(
                    SIGNED_AT_EPOCH_SECS - 1,
                    &profile_version_arn,
                    &job_arn,
                    &hashes,
                );
                for endpoint in [SIGNER, DATA_SIGNER] {
                    let case = format!("signed before the effective instant, at {endpoint}");
                    let (status, body) = call(&router, endpoint, "GET", &earlier, None).await;
                    assert_eq!(
                        revoked_entities(status, &body, &case),
                        vec![job_arn.clone()],
                        "case {case}: a profile revocation must not reach a signature made \
                         before its effective instant, got {body}"
                    );
                }
            });
        })
        .expect("spawn the sized thread")
        .join()
        .expect("the suite thread must not panic");
}
