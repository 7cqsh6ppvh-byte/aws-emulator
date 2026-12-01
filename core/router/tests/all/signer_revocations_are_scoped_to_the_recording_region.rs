// SPDX-License-Identifier: CC0-1.0

//! A revocation AWS Signer recorded is reported at the endpoints of the REGION it was
//! recorded in, and at no other region's.
//!
//! RULE under test: AWS Signer is a regional service, so each of the two views of its one
//! `/revocations` route answers for the region the request's credential scope names, out of
//! the records that region holds — the revocations `RevokeSigningProfile` and
//! `RevokeSignature` wrote there — and an identifier naming another region's signing
//! profile version or signing job resolves to no record at all. The route models no
//! not-found (`smithy_query(query="operation", operation="GetRevocationStatus",
//! model_path="services/service-com-amazonaws-signer-wallabyservice/smithy-model/com-amazonaws-signer-wallabyservice.json")`
//! declares `AccessDeniedException`, `InternalServiceErrorException`,
//! `TooManyRequestsException` and `ValidationException` only), so such an entity is
//! reported as one nothing revoked rather than refused.
//!
//! Only a cross-service suite can pin this as a client meets it: the control plane
//! (`services/service-com-amazonaws-signer-wallabyservice`) is the only writer of a
//! revocation and the data plane
//! (`services/service-com-amazonaws-signerdata-signerdataplane`) holds no record of its
//! own, so one store is read through two mounted services, and which of them serves a
//! request is resolved from that request's credential scope — the same scope each endpoint
//! reads the region it answers for from.
//!
//! The rows vary what the rule generalises over: which region recorded the revocations,
//! which region the read is signed for (its own and each of the others), and which of the
//! two endpoints answers it. Every region carries a signing profile of the SAME name, so a
//! cross-region row is answered by a store that does hold a profile under the name the
//! identifier carries — the answer therefore turns on the record the identifier names, not
//! on the name being unknown.
//!
//! What the two endpoints report for ONE region is
//! `all/signer_revocation_reaches_the_data_plane_endpoint.rs`'s subject, and which service
//! claims a `/revocations` request is `all/signer_data_plane_endpoint_claim.rs`'s.

use std::sync::Arc;

use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The regions a revocation is recorded in, each a well-formed region label and each the
/// region of its own endpoint host and credential scope. Three, so every row has two other
/// regions to be asked at rather than one.
const REGIONS: [&str; 3] = ["us-east-1", "eu-west-1", "ap-southeast-2"];

/// AWS Signer's signing name, which is also its CONTROL plane's endpoint prefix: the key
/// every revoking call below is signed for.
const SIGNER: &str = "signer";

/// The endpoint prefix of Signer's DATA plane, which publishes the same `/revocations`
/// route behind its own endpoint.
const DATA_SIGNER: &str = "data-signer";

/// The signing profile every region creates, inside `ProfileName`'s own pattern
/// (`^[a-zA-Z0-9_]{2,}$`). One name in every region, so a read signed for another region
/// meets a store that holds that name too.
const PROFILE: &str = "release_profile";

/// A platform AWS Signer publishes that signs through the signing-job workflow
/// (`StartSigningJob`) and whose signatures can be revoked, so one profile carries both
/// kinds of revocation. The control plane refuses a `platformId` outside its published
/// catalog, so this is a published one.
const PLATFORM: &str = "AWSLambda-SHA384-ECDSA";

/// The instant the signature asked about was made, and the instant each profile's
/// revocation is made effective from — so the revocation covers that signature.
const SIGNED_AT_EPOCH_SECS: i64 = 1_700_000_000;

/// The status a revoking call answers with: its modelled output is `smithy.api#Unit`, so
/// the reply has nothing to report.
const NO_CONTENT_STATUS: u16 = 204;

/// A SigV4 `Authorization` header whose credential scope names `signing_name` in `region`:
/// the router resolves which service serves a request from that scope's service field, and
/// each endpoint reads the region it answers for from its region field. No signature is
/// verified — request authentication is off on this router.
fn authorization(signing_name: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One restJson1 call at the endpoint `signing_name` names in `region`, as
/// `(status, body)`.
async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    region: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let host = format!("{signing_name}.{region}.amazonaws.com");
    let payload = match body {
        Some(value) => bytes::Bytes::from(value.to_string()),
        None => bytes::Bytes::new(),
    };
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", &host)
        .header("authorization", authorization(signing_name, region));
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

/// A certificate identifier, as `certificateHashes` documents one: the subject
/// certificate's TBS hash in hex followed by its parent CA's. No record can ever cover one
/// — Signer revokes profiles and signatures and models no revocation of a certificate — so
/// every read below carries one to prove it is answered rather than refused.
fn certificate_hash(child: &str, parent: &str) -> String {
    use sha2::Digest;
    format!(
        "{}{}",
        hex::encode(sha2::Sha384::digest(child.as_bytes())),
        hex::encode(sha2::Sha384::digest(parent.as_bytes()))
    )
}

/// One `GET /revocations` request, as the query string the model binds: every member is
/// `@required` and `@httpQuery`, and a query carries `:` and `/` unescaped, which is how an
/// SDK sends an ARN and an ISO 8601 instant.
fn revocations_path(profile_version_arn: &str, job_arn: &str) -> String {
    let signature_timestamp = DateTime::from_secs(SIGNED_AT_EPOCH_SECS)
        .fmt(Format::DateTime)
        .expect("an epoch-based instant renders as date-time");
    format!(
        "/revocations?signatureTimestamp={signature_timestamp}&platformId={PLATFORM}\
         &profileVersionArn={profile_version_arn}&jobArn={job_arn}&certificateHashes={}",
        certificate_hash("childCert", "parentCert")
    )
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

/// What one region's control plane recorded: the identifiers of the two revoked entities,
/// as that region's own answers reported them.
struct Recorded {
    /// The region whose endpoint recorded them.
    region: &'static str,
    /// The revoked signing profile version, by the ARN the control plane minted.
    profile_version_arn: String,
    /// The signing job whose signature was revoked, by the ARN of the job id it minted.
    job_arn: String,
}

/// Create a signing profile in `region`, start a signing job on it, and revoke both — each
/// through the control plane's own API at that region's endpoint, the way a client records
/// a revocation.
async fn record_revocations(router: &MultiServiceRouter, region: &'static str) -> Recorded {
    let case = format!("recording in {region}");
    let (status, created) = call(
        router,
        SIGNER,
        region,
        "PUT",
        &format!("/signing-profiles/{PROFILE}"),
        Some(json!({
            "platformId": PLATFORM,
            "signingMaterial": {
                "certificateArn": format!("arn:aws:acm:{region}:000000000000:certificate/abc"),
            },
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case}: creating the signing profile must succeed, got {status} with {created}"
    );
    let profile_version = string_member(&created, "profileVersion", &case);
    let profile_version_arn = string_member(&created, "profileVersionArn", &case);
    // The ARN the control plane minted names the region that holds the profile, which is
    // what makes one region's identifier distinguishable from another's.
    assert!(
        profile_version_arn.contains(&format!(":{region}:")),
        "case {case}: the minted profile version ARN must name the region it was created \
         in, got {profile_version_arn:?}"
    );

    let (status, started) = call(
        router,
        SIGNER,
        region,
        "POST",
        "/signing-jobs",
        Some(json!({
            "source": { "s3": { "bucketName": "src", "key": "code.bin", "version": "1" } },
            "destination": { "s3": { "bucketName": "dst" } },
            "profileName": PROFILE,
            "clientRequestToken": format!("token-{region}"),
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case}: starting the signing job must succeed, got {status} with {started}"
    );
    let job_id = string_member(&started, "jobId", &case);
    let job_arn = engine::emulator_arn("signer", region, &format!("/signing-jobs/{job_id}"));

    let (status, body) = call(
        router,
        SIGNER,
        region,
        "PUT",
        &format!("/signing-jobs/{job_id}/revoke"),
        Some(json!({ "reason": "the signing key was compromised" })),
    )
    .await;
    assert_eq!(
        status, NO_CONTENT_STATUS,
        "case {case}: revoking the signature must succeed, got {status} with {body}"
    );

    let (status, body) = call(
        router,
        SIGNER,
        region,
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
        "case {case}: revoking the signing profile must succeed, got {status} with {body}"
    );

    Recorded {
        region,
        profile_version_arn,
        job_arn,
    }
}

#[tokio::test]
async fn a_revocation_is_reported_only_at_the_region_that_recorded_it() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These cases exercise operation behaviour, not request signing.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_signer_wallabyservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_signerdata_signerdataplane::EmulatedService::new(Arc::clone(&engine)),
    );

    let mut recorded: Vec<Recorded> = Vec::with_capacity(REGIONS.len());
    for region in REGIONS {
        recorded.push(record_revocations(&router, region).await);
    }

    for record in &recorded {
        let path = revocations_path(&record.profile_version_arn, &record.job_arn);
        for asking in REGIONS {
            // At the region that recorded them both entities are reported, each by the
            // identifier the request carried and in the order the input names them; at
            // every other region the same identifiers name no record that region holds,
            // so nothing is reported for them.
            let expected: Vec<String> = if asking == record.region {
                vec![record.profile_version_arn.clone(), record.job_arn.clone()]
            } else {
                Vec::new()
            };
            // And the two endpoints of the one route read the one store the same way, so
            // the region a request is answered for does not depend on which of them
            // serves it.
            for endpoint in [SIGNER, DATA_SIGNER] {
                let case =
                    format!("recorded in {}, read at {endpoint}.{asking}", record.region);
                let (status, body) = call(&router, endpoint, asking, "GET", &path, None).await;
                let reported = revoked_entities(status, &body, &case);
                assert_eq!(
                    reported, expected,
                    "case {case}: expected {expected:?}, got {reported:?} ({body})"
                );
            }
        }
    }
}
