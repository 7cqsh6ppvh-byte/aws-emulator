// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `GetRevocationStatus`, this service's only operation.
//!
//! The rule under test: this endpoint reports the revocations AWS SIGNER RECORDED. A
//! revocation enters the emulator only through the Signer CONTROL plane
//! (`RevokeSigningProfile` on a signing profile, `RevokeSignature` on a signing job's
//! signature), and this endpoint holds none of its own — so the answer lists, of the
//! entities the request names, exactly those whose records leave a signature made at
//! the request's `signatureTimestamp` untrusted, each reported by the identifier the
//! REQUEST carried for it and in the order the input names them, and the list is
//! present and empty when none of them is revoked. The two endpoints of the one route
//! therefore answer one request alike.
//!
//! Every revocation below is created the way a client creates one: a call at the control
//! plane's own endpoint, over the same router. Every assertion is driven over a TABLE so
//! nothing here can pass against an answer built for one shape: the rows vary which
//! entity is revoked and how many, how many certificate hashes the request carries,
//! where the signature's timestamp falls relative to the instant a profile's revocation
//! became effective (including on it, and one millisecond either side), and which member
//! of the request carries a revoked identifier.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_signer_wallabyservice::EmulatedService as SignerControlPlane;
use service_com_amazonaws_signerdata_signerdataplane::state::NO_REVOCATION_RECORDS;
use service_com_amazonaws_signerdata_signerdataplane::EmulatedService;

/// The region every request below is signed for: the region whose endpoint is addressed,
/// and the one whose resources the control plane's calls create and this endpoint reports
/// on.
pub(crate) const REGION: &str = "us-east-1";

/// A platform id that satisfies the model's `^[a-zA-Z0-9_-]+$` pattern. Taken from the
/// `GetRevocationStatus` example embedded in the service's Smithy model, and a platform
/// AWS Signer publishes whose signatures can be revoked.
pub(crate) const PLATFORM: &str = "Notation-OCI-SHA384-ECDSA";

/// The platform a seeded SIGNING JOB is started on: a published platform that signs
/// through the signing-job workflow (`StartSigningJob`) and whose signatures can be
/// revoked, which the container-image platform above does not.
const JOB_PLATFORM: &str = "AWSLambda-SHA384-ECDSA";

/// The ACM certificate ARN a seeded profile names as its `signingMaterial`.
const CERTIFICATE_ARN: &str = "arn:aws:acm:us-east-1:000000000000:certificate/abc";

/// The status a revoking call at the control plane answers with: its modelled output is
/// `smithy.api#Unit`, so the reply has nothing to report and is `204 No Content`.
const NO_CONTENT_STATUS: u16 = 204;

/// The instant the tables hang their offsets off: the epoch second the model's own
/// example uses for `signatureTimestamp`.
pub(crate) fn base_instant() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_700_000_000)
}

/// `base_instant()` shifted by `millis`, which may be negative.
fn at_offset_millis(millis: i64) -> SystemTime {
    let magnitude = Duration::from_millis(millis.unsigned_abs());
    if millis < 0 {
        base_instant()
            .checked_sub(magnitude)
            .expect("an instant before the base is representable")
    } else {
        base_instant()
            .checked_add(magnitude)
            .expect("an instant after the base is representable")
    }
}

/// The epoch second of `at`, as a revoking call's `effectiveTime` carries it.
fn epoch_secs(at: SystemTime) -> i64 {
    let since = at
        .duration_since(UNIX_EPOCH)
        .expect("the test's instants are after the epoch");
    i64::try_from(since.as_secs()).expect("seconds fit in i64")
}

/// A well-formed signing-profile version ARN (model shape `Arn`, length 20..2048) that
/// names no profile version anything created — for the rows about an entity no record
/// covers. The ARN of a version that EXISTS is read back off the control plane's own
/// answer ([`SeededProfile::version_arn`]).
pub(crate) fn profile_version_arn(name: &str) -> String {
    engine::emulator_arn("signer", REGION, &format!("/signing-profiles/{name}/v1"))
}

/// A signing-job ARN (model shape `Arn`, length 20..2048) — the form a `jobArn` carries,
/// built from a job id: `arn:aws:signer:<region>:<account>:/signing-jobs/<jobId>`.
pub(crate) fn job_arn(job_id: &str) -> String {
    engine::emulator_arn("signer", REGION, &format!("/signing-jobs/{job_id}"))
}

/// A signing-job ARN of exactly `total` characters, padded in its id segment, so a case
/// can carry a value of a chosen length whose SHAPE this member admits.
pub(crate) fn job_arn_of_length(total: usize) -> String {
    let fixed = job_arn("").len();
    assert!(
        total >= fixed,
        "a well-formed job ARN is at least {fixed} characters, so {total} cannot be one"
    );
    let arn = job_arn(&"j".repeat(total - fixed));
    assert_eq!(
        arn.len(),
        total,
        "the built job ARN must be {total} characters"
    );
    arn
}

/// A signing-profile version ARN of exactly `total` characters, padded in its name
/// segment, so a case can carry a value of a chosen length whose SHAPE that member
/// admits.
pub(crate) fn profile_version_arn_of_length(total: usize) -> String {
    let fixed = profile_version_arn("").len();
    assert!(
        total >= fixed,
        "a well-formed profile version ARN is at least {fixed} characters, so {total} cannot \
         be one"
    );
    let arn = profile_version_arn(&"n".repeat(total - fixed));
    assert_eq!(
        arn.len(),
        total,
        "the built profile version ARN must be {total} characters"
    );
    arn
}

/// A certificate hash of the size this endpoint admits: two hex digests end to end,
/// which is the composite the control plane's model documents an entry as (the subject
/// certificate's TBS hash followed by its parent CA's). `CertificateHash` is
/// `@length(1, 2048)` in THIS model, which the value also satisfies.
pub(crate) fn certificate_hash(name: &str) -> String {
    use sha2::Digest;
    format!(
        "{}{}",
        hex::encode(sha2::Sha384::digest(name.as_bytes())),
        hex::encode(sha2::Sha384::digest(format!("{name}-parent").as_bytes()))
    )
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name` in
/// [`REGION`]: the router resolves which service a request is for from that scope, and
/// each endpoint reads the region it answers for from it. The signature itself is never
/// checked — request authentication is off on this router.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

/// One signing profile the control plane created, as its own answer reported it.
pub(crate) struct SeededProfile {
    /// The `profileName` it was created under.
    pub(crate) name: String,
    /// The version the service minted for it, which a revoking call names.
    pub(crate) version: String,
    /// The `profileVersionArn` the service minted — the identifier a revocation check
    /// names that version by, and the one an answer reports.
    pub(crate) version_arn: String,
}

/// The emulator under test: the shared engine (the only store), plus a router carrying
/// BOTH views of AWS Signer's one API — the control plane that records a revocation and
/// this data plane that reports it — driven through the same `dispatch` the production
/// front door uses.
pub(crate) struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    pub(crate) fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        // Mounted on ONE engine, exactly as `core/router/src/lib.rs` mounts them: the
        // control plane holds the profiles and jobs its revoke operations write, and
        // this endpoint reports those records.
        router.register_service(SignerControlPlane::new(Arc::clone(&engine)));
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    /// One restJson1 call at the Signer CONTROL plane's endpoint, as the status and the
    /// body it answered — the way a client records a revocation.
    async fn control_plane(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let host = format!("signer.{REGION}.amazonaws.com");
        let payload = match body {
            Some(value) => bytes::Bytes::from(value.to_string()),
            None => bytes::Bytes::new(),
        };
        let mut builder = http::Request::builder()
            .method(method)
            .uri(format!("https://{host}{path}"))
            .header("host", &host)
            .header("authorization", authorization("signer"));
        if !payload.is_empty() {
            builder = builder.header("content-type", "application/json");
        }
        let request = builder
            .body(payload)
            .expect("build the control-plane request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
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
        (status, parsed)
    }

    /// `PutSigningProfile` at the control plane: a signing profile of `name` on
    /// `platform_id`, with the version and the version ARN read back off the service's
    /// own answer rather than built here.
    pub(crate) async fn put_profile(&self, name: &str, platform_id: &str) -> SeededProfile {
        let (status, body) = self
            .control_plane(
                "PUT",
                &format!("/signing-profiles/{name}"),
                Some(json!({
                    "platformId": platform_id,
                    "signingMaterial": { "certificateArn": CERTIFICATE_ARN },
                })),
            )
            .await;
        assert_eq!(
            status, 200,
            "seeding the profile {name} on {platform_id}: got {status} with {body}"
        );
        SeededProfile {
            name: name.to_string(),
            version: string_member(&body, "profileVersion", name),
            version_arn: string_member(&body, "profileVersionArn", name),
        }
    }

    /// `RevokeSigningProfile` at the control plane: the signatures the profile's version
    /// produced at or after `effective` stop being trusted.
    pub(crate) async fn revoke_profile(&self, profile: &SeededProfile, effective: SystemTime) {
        let (status, body) = self
            .control_plane(
                "PUT",
                &format!("/signing-profiles/{}/revoke", profile.name),
                Some(json!({
                    "profileVersion": profile.version,
                    "reason": "the profile's material is no longer trusted",
                    "effectiveTime": epoch_secs(effective),
                })),
            )
            .await;
        assert_eq!(
            status, NO_CONTENT_STATUS,
            "revoking the profile {}: got {status} with {body}",
            profile.name
        );
    }

    /// `StartSigningJob` at the control plane, answering the `jobId` the service minted.
    pub(crate) async fn start_job(&self, profile: &SeededProfile) -> String {
        let (status, body) = self
            .control_plane(
                "POST",
                "/signing-jobs",
                Some(json!({
                    "source": { "s3": { "bucketName": "src", "key": "code.bin", "version": "1" } },
                    "destination": { "s3": { "bucketName": "dst" } },
                    "profileName": profile.name,
                    "clientRequestToken": format!("token-{}", profile.name),
                })),
            )
            .await;
        assert_eq!(
            status, 200,
            "starting a signing job from {}: got {status} with {body}",
            profile.name
        );
        string_member(&body, "jobId", &profile.name)
    }

    /// `RevokeSignature` at the control plane: the signature that job produced is no
    /// longer trusted, whenever it was made.
    pub(crate) async fn revoke_signature(&self, job_id: &str) {
        let (status, body) = self
            .control_plane(
                "PUT",
                &format!("/signing-jobs/{job_id}/revoke"),
                Some(json!({ "reason": "the signing key was compromised" })),
            )
            .await;
        assert_eq!(
            status, NO_CONTENT_STATUS,
            "revoking the signature of job {job_id}: got {status} with {body}"
        );
    }

    /// The whole catalog of signing platforms this emulator PUBLISHES, as the control
    /// plane's own `ListSigningPlatforms` reports it: every page of the listing, walked
    /// to the end, so a test holds the published ids without writing one of them down.
    pub(crate) async fn published_platform_ids(&self) -> Vec<String> {
        let mut ids = Vec::new();
        let mut next: Option<String> = None;
        // The listing is bounded (`maxResults` is at most 25 per page), so a catalog
        // this walk cannot finish inside this many pages means the listing is looping
        // rather than paging.
        for page in 1..=32 {
            let path = match &next {
                Some(token) => format!("/signing-platforms?nextToken={token}"),
                None => "/signing-platforms".to_string(),
            };
            let (status, body) = self.control_plane("GET", &path, None).await;
            assert_eq!(
                status, 200,
                "case page={page}: listing the published signing platforms must be served, \
                 got {status} with {body}"
            );
            let platforms = body
                .get("platforms")
                .and_then(Value::as_array)
                .unwrap_or_else(|| {
                    panic!("case page={page}: the listing must carry platforms, got {body}")
                });
            for entry in platforms {
                ids.push(string_member(entry, "platformId", &format!("page={page}")));
            }
            next = body
                .get("nextToken")
                .and_then(Value::as_str)
                .map(str::to_string);
            if next.is_none() {
                assert!(
                    !ids.is_empty(),
                    "the emulator must publish at least one signing platform, got {body}"
                );
                return ids;
            }
        }
        panic!("the signing-platform listing never reached its last page");
    }

    /// `GetSigningProfile` at the control plane, so a test can read back the profile a
    /// revocation check asked about.
    pub(crate) async fn get_profile(&self, name: &str) -> (u16, Value) {
        self.control_plane("GET", &format!("/signing-profiles/{name}"), None)
            .await
    }

    /// The same `GET /revocations` read, at the CONTROL plane's endpoint: one request,
    /// asked at the other endpoint of the one route.
    pub(crate) async fn get_at_control_plane(&self, params: &[(&str, String)]) -> (u16, Value) {
        let query = params
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("&");
        let path = if query.is_empty() {
            "/revocations".to_string()
        } else {
            format!("/revocations?{query}")
        };
        self.control_plane("GET", &path, None).await
    }

    /// `GET /revocations?…`, returning the whole response — the one wire form every
    /// read below is sent in ([`revocation_read`]).
    async fn send(&self, params: &[(&str, String)]) -> http::Response<bytes::Bytes> {
        revocation_read(&self.router, params).await
    }

    /// The same read, as the status and the raw body bytes.
    async fn get_raw(&self, params: &[(&str, String)]) -> (u16, bytes::Bytes) {
        let response = self.send(params).await;
        let status = response.status().as_u16();
        (status, response.into_body())
    }

    /// The same read, as the status, the `x-amzn-errortype` the response names (the
    /// header restJson1 resolves an error shape from) and the body parsed as JSON.
    pub(crate) async fn get_with_error_type(
        &self,
        params: &[(&str, String)],
    ) -> (u16, Option<String>, Value) {
        answered(params, self.send(params).await)
    }

    /// The same read, with the body parsed as JSON (restJson1).
    pub(crate) async fn get(&self, params: &[(&str, String)]) -> (u16, Value) {
        let (status, body) = self.get_raw(params).await;
        (status, parse_body(params, &body))
    }
}

/// One `GET /revocations?…` at this data plane's own endpoint, dispatched through
/// `router`.
///
/// Names and values go onto the query string EXACTLY as the caller gives them: this is
/// the wire, so a test row states the wire form it wants (every value the tables below
/// use is query-legal as written — RFC 3986 lets a query carry `:` and `/` unescaped,
/// which is how an SDK sends an ARN — and the rows that need an escape write it, `%20`,
/// themselves). No codec here, hand-rolled or otherwise.
///
/// A free function over the router rather than a method, because the tables below drive
/// the same read against routers carrying DIFFERENT services (see [`NoControlPlane`]),
/// and one request form has to reach every one of them.
async fn revocation_read(
    router: &MultiServiceRouter,
    params: &[(&str, String)],
) -> http::Response<bytes::Bytes> {
    let query = params
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("&");
    let mut uri = format!("https://data-signer.{REGION}.amazonaws.com/revocations");
    if !query.is_empty() {
        uri.push('?');
        uri.push_str(&query);
    }
    let request = http::Request::builder()
        .method("GET")
        .uri(&uri)
        .header("host", format!("data-signer.{REGION}.amazonaws.com"))
        // Signed for THIS endpoint's own name, which is the key the router resolves the
        // data plane from and the scope this endpoint reads its region off.
        .header("authorization", authorization("data-signer"))
        .body(bytes::Bytes::new())
        .expect("build the GetRevocationStatus request");
    router.dispatch(request).await
}

/// One answer, as the status, the `x-amzn-errortype` it names (the header restJson1
/// resolves an error shape from) and its body parsed as JSON.
fn answered(
    params: &[(&str, String)],
    response: http::Response<bytes::Bytes>,
) -> (u16, Option<String>, Value) {
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    (status, error_type, parse_body(params, &response.into_body()))
}

/// One response body, as the JSON a restJson1 answer carries (`Null` for an empty body).
fn parse_body(params: &[(&str, String)], body: &[u8]) -> Value {
    if body.is_empty() {
        return Value::Null;
    }
    serde_json::from_slice(body).unwrap_or_else(|e| {
        panic!(
            "params {params:?}: response body must be JSON, got {:?} ({e})",
            String::from_utf8_lossy(body)
        )
    })
}

/// A string member of an answer the control plane gave while seeding, so a seed reads
/// the identifiers the SERVICE minted rather than building them here.
fn string_member(body: &Value, member: &str, case: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case}: the answer must carry {member}, got {body}"))
        .to_string()
}


/// A `signatureTimestamp` query value: the ISO 8601 (`date-time`) rendering a
/// `@httpQuery`-bound timestamp carries by default.
pub(crate) fn timestamp_param(at: SystemTime) -> String {
    let since_epoch = at
        .duration_since(UNIX_EPOCH)
        .expect("the test's instants are after the epoch");
    DateTime::from_secs_and_nanos(
        i64::try_from(since_epoch.as_secs()).expect("seconds fit in i64"),
        since_epoch.subsec_nanos(),
    )
    .fmt(Format::DateTime)
    .expect("an epoch-based instant renders as date-time")
}

/// The full, valid query of one request.
pub(crate) fn params(
    signature_timestamp: SystemTime,
    platform_id: &str,
    profile: &str,
    job: &str,
    hashes: &[String],
) -> Vec<(&'static str, String)> {
    let mut out = vec![
        ("signatureTimestamp", timestamp_param(signature_timestamp)),
        ("platformId", platform_id.to_string()),
        ("profileVersionArn", profile.to_string()),
        ("jobArn", job.to_string()),
    ];
    for hash in hashes {
        out.push(("certificateHashes", hash.clone()));
    }
    out
}

/// The `revokedEntities` of a 200 response.
pub(crate) fn revoked_entities(status: u16, body: &Value, case: &str) -> Vec<String> {
    assert_eq!(
        status, 200,
        "case {case}: expected HTTP 200, got {status} with {body}"
    );
    let list = body
        .get("revokedEntities")
        .unwrap_or_else(|| {
            panic!("case {case}: the response must carry revokedEntities, got {body}")
        })
        .as_array()
        .unwrap_or_else(|| panic!("case {case}: revokedEntities must be a list, got {body}"));
    list.iter()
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

/// The error code (`__type`) and message of a modelled error response.
fn error_of(body: &Value, case: &str) -> (String, String) {
    let code = body
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case}: error body must carry __type, got {body}"))
        // `__type` may be namespaced (`com.amazonaws.signerdata#Name`).
        .rsplit('#')
        .next()
        .expect("a non-empty __type")
        .to_string();
    let message = body
        .get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case}: error body must carry a message, got {body}"))
        .to_string();
    (code, message)
}

// ---------------------------------------------------------------------------
// The tests
// ---------------------------------------------------------------------------

/// Every subset of the two entities AWS Signer records a revocation on: the response
/// lists exactly the identifiers of the entities whose records leave this signature
/// untrusted, in the order the request names them (the profile version, then the signing
/// job), and is empty when neither is revoked — however many certificate hashes the
/// request carries along.
///
/// No certificate hash is ever reported: Signer revokes signing profiles and signing
/// jobs' signatures and models no revocation of a certificate, so there is no record one
/// of the hashes could resolve to. Every row seeds its own profile and job through the
/// control plane, so an answer built from anything but those records cannot pass.
#[tokio::test]
async fn revoked_entities_are_the_revoked_entities_and_only_those() {
    let emulator = Emulator::new();
    let effective = at_offset_millis(-3_600_000);
    let signed_at = base_instant();

    // Four rows, one per subset of {profile version, signing job}, each carrying a
    // different number of certificate hashes: the rule generalises over WHICH entities
    // are revoked, HOW MANY, and how many hashes the request asks about beside them.
    for mask in 0_u8..4 {
        let profile_revoked = mask & 1 != 0;
        let job_revoked = mask & 2 != 0;
        let hash_count = usize::from(mask) + 1;

        let profile = emulator
            .put_profile(&format!("subset_{mask}"), JOB_PLATFORM)
            .await;
        let job_id = emulator.start_job(&profile).await;
        let job = job_arn(&job_id);
        let hashes: Vec<String> = (0..hash_count)
            .map(|index| certificate_hash(&format!("subset-{mask}-{index}")))
            .collect();

        if profile_revoked {
            emulator.revoke_profile(&profile, effective).await;
        }
        if job_revoked {
            emulator.revoke_signature(&job_id).await;
        }

        let mut expected: Vec<String> = Vec::new();
        if profile_revoked {
            expected.push(profile.version_arn.clone());
        }
        if job_revoked {
            expected.push(job.clone());
        }

        let case = format!(
            "profile_revoked={profile_revoked} job_revoked={job_revoked} \
             certificate_hashes={hash_count}"
        );
        let (status, body) = emulator
            .get(&params(
                signed_at,
                PLATFORM,
                &profile.version_arn,
                &job,
                &hashes,
            ))
            .await;
        assert_eq!(
            revoked_entities(status, &body, &case),
            expected,
            "case {case}: revokedEntities must be exactly the entities the control plane \
             recorded a revocation on, got {body}"
        );
    }
}

/// `revokedEntities` is always present — an empty list, never an absent member — when
/// nothing is revoked, whatever the request carries. Rows vary the number of
/// certificate hashes, since that is what the list-shaped input generalises over.
#[tokio::test]
async fn nothing_revoked_is_an_empty_list_not_an_absent_member() {
    let emulator = Emulator::new();
    // Revoke a profile and a signature the requests below never name, so the control
    // plane's records are non-empty and an empty answer cannot come from an empty store.
    let unrelated = emulator.put_profile("unrelated", JOB_PLATFORM).await;
    let unrelated_job = emulator.start_job(&unrelated).await;
    emulator
        .revoke_profile(&unrelated, at_offset_millis(-1))
        .await;
    emulator.revoke_signature(&unrelated_job).await;

    for hash_count in [1_usize, 2, 5] {
        let case = format!("certificateHashes count={hash_count}");
        let hashes: Vec<String> = (0..hash_count)
            .map(|i| certificate_hash(&format!("clean-{hash_count}-{i}")))
            .collect();
        let (status, body) = emulator
            .get(&params(
                base_instant(),
                PLATFORM,
                &profile_version_arn("clean"),
                &job_arn("clean"),
                &hashes,
            ))
            .await;
        assert_eq!(
            status, 200,
            "case {case}: expected HTTP 200, got {status} with {body}"
        );
        assert_eq!(
            body,
            json!({ "revokedEntities": [] }),
            "case {case}: the response must carry an empty revokedEntities list"
        );
    }
}

/// A signing profile's revocation takes effect at the `effectiveTime` the revoking call
/// named: a signature made AT or AFTER that instant is revoked, one made before it keeps
/// its validity. Rows straddle the effective instant, including one millisecond either
/// side of it and the instant itself.
#[tokio::test]
async fn a_profile_revocation_applies_only_from_its_effective_time() {
    let emulator = Emulator::new();
    let effective = base_instant();
    let profile = emulator.put_profile("timed", PLATFORM).await;
    emulator.revoke_profile(&profile, effective).await;
    // A job ARN nothing started and a hash naming no record, so what the rows move is
    // the profile version alone.
    let job = job_arn("timed-nothing-started");
    let hash = certificate_hash("timed");

    // (description, signature offset from the effective time in ms, revoked?)
    let cases: &[(&str, i64, bool)] = &[
        ("a year before the effective time", -31_536_000_000, false),
        ("an hour before", -3_600_000, false),
        ("a second before", -1_000, false),
        ("a millisecond before", -1, false),
        ("exactly at the effective time", 0, true),
        ("a millisecond after", 1, true),
        ("an hour after", 3_600_000, true),
        ("a year after", 31_536_000_000, true),
    ];

    for (what, offset_millis, expected_revoked) in cases {
        let case = format!("signature {what} (offset {offset_millis}ms)");
        let (status, body) = emulator
            .get(&params(
                at_offset_millis(*offset_millis),
                PLATFORM,
                &profile.version_arn,
                &job,
                std::slice::from_ref(&hash),
            ))
            .await;
        let expected: Vec<String> = if *expected_revoked {
            vec![profile.version_arn.clone()]
        } else {
            Vec::new()
        };
        assert_eq!(
            revoked_entities(status, &body, &case),
            expected,
            "case {case}: a profile's revocation must apply from its effective time \
             onward, got {body}"
        );
    }
}

/// A signing job's signature, once `RevokeSignature` has revoked it, is untrusted
/// whenever it was made: its record names no instant from which the revocation takes
/// effect, so no `signatureTimestamp` leaves it trusted. The rows walk the signature's
/// instant decades either side of the signing, cross each platform id the request may
/// carry, and ask about a job whose signature nobody revoked beside the revoked one.
#[tokio::test]
async fn a_revoked_signature_is_untrusted_whenever_it_was_made() {
    let emulator = Emulator::new();
    let profile = emulator.put_profile("signature", JOB_PLATFORM).await;
    let revoked_job_id = emulator.start_job(&profile).await;
    let revoked_job = job_arn(&revoked_job_id);
    emulator.revoke_signature(&revoked_job_id).await;

    // A second job, of a second profile, whose signature nobody revoked — so a row that
    // reported every job the store holds cannot pass. Neither profile is revoked, so the
    // job's record is the only one the answers below can come from.
    let other = emulator.put_profile("untouched", JOB_PLATFORM).await;
    let trusted_job = job_arn(&emulator.start_job(&other).await);

    let hash = certificate_hash("signature");
    for (what, offset_millis) in [
        ("decades before the signing", -1_600_000_000_000_i64),
        ("a year before the signing", -31_536_000_000),
        ("at the base instant", 0),
    ] {
        for platform in [PLATFORM, JOB_PLATFORM] {
            for (named, job, expected) in [
                ("the revoked job", &revoked_job, vec![revoked_job.clone()]),
                ("a job nobody revoked", &trusted_job, Vec::new()),
            ] {
                let case =
                    format!("{named}, signature {what} (offset {offset_millis}ms), {platform}");
                let (status, body) = emulator
                    .get(&params(
                        at_offset_millis(offset_millis),
                        platform,
                        &profile.version_arn,
                        job,
                        std::slice::from_ref(&hash),
                    ))
                    .await;
                assert_eq!(
                    revoked_entities(status, &body, &case),
                    expected,
                    "case {case}: a revoked signature must be untrusted whenever it was \
                     made, and one nobody revoked must not be reported, got {body}"
                );
            }
        }
    }
}

/// An identifier is reported only when it is the ARN the stored record itself carries:
/// an ARN of another account, another region or another partition names a resource this
/// endpoint holds no record of, so it is answered as one nothing revoked. (A value that
/// is no ARN of the kind its own member names is refused instead — see
/// `a_profile_version_or_job_arn_that_is_no_signer_arn_is_refused`.)
#[tokio::test]
async fn an_identifier_is_reported_only_where_it_names_a_record() {
    let emulator = Emulator::new();
    let profile = emulator.put_profile("placement", JOB_PLATFORM).await;
    let job_id = emulator.start_job(&profile).await;
    let job = job_arn(&job_id);
    emulator
        .revoke_profile(&profile, at_offset_millis(-1_000))
        .await;
    emulator.revoke_signature(&job_id).await;
    let hash = certificate_hash("placement");

    // The same two revoked identifiers, with one field of an ARN changed per row: the
    // resource a field names is another one, which this endpoint holds no record of.
    let elsewhere = |arn: &str, field: &str, replacement: &str| -> String {
        let moved = arn.replace(field, replacement);
        assert_ne!(moved, arn, "the row must change the ARN it moves elsewhere");
        moved
    };
    let account = engine::emulator_account_id().to_string();
    let both = vec![profile.version_arn.clone(), job.clone()];

    // (case, profileVersionArn, jobArn, the identifiers the answer must list)
    let rows: Vec<(String, String, String, Vec<String>)> = vec![
        (
            "each identifier in the member that names it".to_string(),
            profile.version_arn.clone(),
            job.clone(),
            both.clone(),
        ),
        (
            "a profile version of another account".to_string(),
            elsewhere(&profile.version_arn, &account, "210987654321"),
            job.clone(),
            vec![job.clone()],
        ),
        (
            "a profile version of another region".to_string(),
            elsewhere(&profile.version_arn, REGION, "eu-west-1"),
            job.clone(),
            vec![job.clone()],
        ),
        (
            "a profile version of another partition".to_string(),
            elsewhere(&profile.version_arn, "arn:aws:", "arn:aws-cn:"),
            job.clone(),
            vec![job.clone()],
        ),
        (
            "a job of another account".to_string(),
            profile.version_arn.clone(),
            elsewhere(&job, &account, "210987654321"),
            vec![profile.version_arn.clone()],
        ),
        (
            "a job of another region".to_string(),
            profile.version_arn.clone(),
            elsewhere(&job, REGION, "eu-west-1"),
            vec![profile.version_arn.clone()],
        ),
    ];

    for (case, named_profile_version, named_job, expected) in &rows {
        let (status, body) = emulator
            .get(&params(
                base_instant(),
                PLATFORM,
                named_profile_version,
                named_job,
                std::slice::from_ref(&hash),
            ))
            .await;
        assert_eq!(
            &revoked_entities(status, &body, case),
            expected,
            "case {case}: only an identifier naming a record this endpoint holds may be \
             reported, got {body}"
        );
    }
}

/// The read reports what the control plane RECORDED, and changes nothing: a revocation
/// the control plane records after the first read becomes visible to the next one, the
/// identical request answers byte-identically, and the profile the question named reads
/// back as the control plane left it.
///
/// Every answer is asked of BOTH endpoints of the one route — this endpoint, which holds
/// no records of its own, and the control plane, which wrote them — so one request gets
/// one list wherever it is sent.
#[tokio::test]
async fn the_read_follows_the_records_the_control_plane_wrote() {
    let emulator = Emulator::new();
    let profile = emulator.put_profile("followed", JOB_PLATFORM).await;
    let job_id = emulator.start_job(&profile).await;
    let job = job_arn(&job_id);
    let hash = certificate_hash("followed");
    let request = params(
        base_instant(),
        PLATFORM,
        &profile.version_arn,
        &job,
        std::slice::from_ref(&hash),
    );

    // Nothing is revoked yet, so the documented empty list is the answer.
    assert_answers_alike(&emulator, &request, &[], "nothing revoked yet").await;

    // The control plane revokes the signature: the next read reports it.
    emulator.revoke_signature(&job_id).await;
    assert_answers_alike(
        &emulator,
        &request,
        std::slice::from_ref(&job),
        "the signature revoked",
    )
    .await;

    // Repeating the read answers identically, three times over: the asking consumes
    // nothing.
    let (first_status, first) = emulator.get_raw(&request).await;
    for attempt in 2..=3 {
        let (status, body) = emulator.get_raw(&request).await;
        assert_eq!(
            (status, &body),
            (first_status, &first),
            "case attempt={attempt}: an identical read must answer identically"
        );
    }

    // The profile is revoked as well: both records are reported, in the order the request
    // names them.
    emulator
        .revoke_profile(&profile, at_offset_millis(-1_000))
        .await;
    assert_answers_alike(
        &emulator,
        &request,
        &[profile.version_arn.clone(), job.clone()],
        "the profile revoked too",
    )
    .await;

    // And the profile the question named reads back as the control plane left it: the
    // reads reported its revocation without touching the record.
    let (status, body) = emulator.get_profile(&profile.name).await;
    assert_eq!(
        status, 200,
        "the profile must read back at the control plane, got {status} with {body}"
    );
    assert_eq!(
        body.get("status").and_then(Value::as_str),
        Some("Revoked"),
        "the profile must still carry the revocation the control plane recorded, got {body}"
    );
    assert_eq!(
        body.get("profileVersionArn").and_then(Value::as_str),
        Some(profile.version_arn.as_str()),
        "the profile's version must be the one the reads asked about, got {body}"
    );
}

/// Both endpoints of the one route answer `request` with `expected`: this endpoint, which
/// holds no revocation of its own, and the control plane, which recorded them.
async fn assert_answers_alike(
    emulator: &Emulator,
    request: &[(&str, String)],
    expected: &[String],
    case: &str,
) {
    let (status, body) = emulator.get(request).await;
    assert_eq!(
        revoked_entities(status, &body, case).as_slice(),
        expected,
        "case {case}: the data plane must report the revocations the control plane \
         recorded, got {body}"
    );
    let (status, body) = emulator.get_at_control_plane(request).await;
    assert_eq!(
        revoked_entities(status, &body, case).as_slice(),
        expected,
        "case {case}: the control plane must answer the same request alike, got {body}"
    );
}

/// A request that leaves out a required query parameter is refused with 400
/// `ValidationException` naming that parameter — never a 501 (which would claim the
/// operation is unimplemented) and never a 200. One row per required parameter, plus
/// the row that omits all of them.
#[tokio::test]
async fn a_missing_required_query_parameter_is_a_validation_error() {
    let emulator = Emulator::new();
    let profile = profile_version_arn("required");
    let job = job_arn("required");
    let hash = certificate_hash("required");
    let complete = params(
        base_instant(),
        PLATFORM,
        &profile,
        &job,
        std::slice::from_ref(&hash),
    );

    // The model marks all five input members `@required` + `@httpQuery`
    // (smithy_query(query="operation",operation="GetRevocationStatus")).
    let required = [
        "signatureTimestamp",
        "platformId",
        "profileVersionArn",
        "jobArn",
        "certificateHashes",
    ];

    // The complete request is accepted, so each row below differs from an accepted
    // request in exactly the one parameter it drops.
    let (status, body) = emulator.get(&complete).await;
    assert_eq!(
        status, 200,
        "the complete request must be accepted, got {status} with {body}"
    );

    for omitted in required {
        let case = format!("omitted={omitted}");
        let partial: Vec<(&str, String)> = complete
            .iter()
            .filter(|(name, _)| *name != omitted)
            .cloned()
            .collect();
        let (status, body) = emulator.get(&partial).await;
        assert_eq!(
            status, 400,
            "case {case}: expected HTTP 400, got {status} with {body}"
        );
        let (code, message) = error_of(&body, &case);
        assert_eq!(
            code, "ValidationException",
            "case {case}: expected ValidationException, got {body}"
        );
        assert!(
            message.contains(omitted),
            "case {case}: the message must name the missing parameter, got {message:?}"
        );
    }

    // Nothing at all on the query string: still a 400 naming every parameter.
    let (status, body) = emulator.get(&[]).await;
    assert_eq!(
        status, 400,
        "case omitted=all: expected HTTP 400, got {status} with {body}"
    );
    let (code, message) = error_of(&body, "omitted=all");
    assert_eq!(
        code, "ValidationException",
        "case omitted=all: expected ValidationException, got {body}"
    );
    for name in required {
        assert!(
            message.contains(name),
            "case omitted=all: the message must name {name}, got {message:?}"
        );
    }
}

/// A value outside a constraint the model declares is refused with 400
/// `ValidationException`. The rows walk each published bound — the `platformId` pattern
/// `^[a-zA-Z0-9_-]+$` and the `Arn` length range 20..2048 — on the bound itself and one
/// step past it, each row asserting the CLAUSE its refusal carries, so a row written for
/// one bound cannot be satisfied by a refusal for something else.
///
/// The two rows whose `platformId` falls INSIDE the pattern are here for that reason:
/// they prove the pattern admits the underscore and the digits it declares by earning the
/// refusal of a DIFFERENT rule — this route's signing-platform catalog, pinned by
/// `an_unpublished_platform_id_is_refused_alike_at_both_endpoints` — rather than the
/// pattern's.
///
/// A `signatureTimestamp` that names no instant is NOT one of these: it never becomes a
/// modelled input, so it is refused by the protocol rather than for a modelled constraint
/// (`tests/all/signature_timestamp_forms.rs`).
#[tokio::test]
async fn a_value_outside_a_modelled_constraint_is_a_validation_error() {
    let emulator = Emulator::new();
    let good_profile = profile_version_arn("bounds");
    let good_job = job_arn("bounds");
    let good_hash = certificate_hash("bounds");

    // The `Arn` length range is 20..2048 inclusive, so 2048 is accepted and 19 and 2049
    // are not. Each row on a bound carries a value of exactly that length whose SHAPE
    // the member it is sent on admits, so the only rule it can break is the length one
    // — a value the band admits that is no ARN of the kind the member names is refused
    // for its shape instead, which
    // `a_profile_version_or_job_arn_that_is_no_signer_arn_is_refused` pins.
    //
    // The band's LOWER bound has no such row: the shortest well-formed ARN of either
    // kind is longer than 20 characters, so no 20-character value can isolate that
    // bound here.
    // 19 characters: shorter than the minimum, and too short for a real ARN prefix.
    let too_short = "arn:aws:signer:us-e".to_string();
    assert_eq!(too_short.len(), 19, "the too-short ARN must be 19 characters");

    // The clause the framework's own walk writes for a value outside a MODELLED
    // constraint, which every row below that violates one must be refused for: a row
    // refused for anything else is not exercising the bound it was written for.
    let modelled = "failed to satisfy constraint".to_string();

    // (description, parameter, value, expected status, the clause the refusal must carry
    // — unused by a row the endpoint serves)
    let cases: Vec<(&str, &str, String, u16, String)> = vec![
        // `platformId` pattern rows. The first carries its space as the `%20` the wire
        // spells it with, so it also proves the value is percent-decoded before the
        // pattern is applied.
        ("platformId with a space", "platformId", "bad%20id".to_string(), 400, modelled.clone()),
        ("platformId with a bang", "platformId", "AWSLambda!".to_string(), 400, modelled.clone()),
        (
            "platformId with a dot",
            "platformId",
            "AWSLambda.SHA384".to_string(),
            400,
            modelled.clone(),
        ),
        ("platformId empty", "platformId", String::new(), 400, modelled.clone()),
        // Pattern-valid, including the underscore and digits the pattern admits and the
        // issue did not cite — so the pattern is NOT what refuses these. They name no
        // platform this service publishes, which the route's own catalog rule refuses by
        // naming the member and the value; the clause each row expects is what keeps the
        // two rules apart.
        (
            "platformId with an underscore",
            "platformId",
            "Notation_OCI_2".to_string(),
            400,
            "Invalid platformId: Notation_OCI_2".to_string(),
        ),
        (
            "platformId all digits",
            "platformId",
            "384".to_string(),
            400,
            "Invalid platformId: 384".to_string(),
        ),
        // `Arn` length rows, on the maximum and one past it, for both ARN members.
        (
            "jobArn one under the minimum length",
            "jobArn",
            too_short.clone(),
            400,
            modelled.clone(),
        ),
        ("jobArn at the maximum length", "jobArn", job_arn_of_length(2048), 200, String::new()),
        (
            "jobArn one over the maximum length",
            "jobArn",
            job_arn_of_length(2049),
            400,
            modelled.clone(),
        ),
        (
            "profileVersionArn one under the minimum length",
            "profileVersionArn",
            too_short.clone(),
            400,
            modelled.clone(),
        ),
        (
            "profileVersionArn at the maximum length",
            "profileVersionArn",
            profile_version_arn_of_length(2048),
            200,
            String::new(),
        ),
        (
            "profileVersionArn one over the maximum length",
            "profileVersionArn",
            profile_version_arn_of_length(2049),
            400,
            modelled.clone(),
        ),
    ];

    for (what, parameter, value, expected_status, expected_clause) in cases {
        let case = format!("{what} ({parameter}={value:.40?})");
        let request: Vec<(&str, String)> = params(
            base_instant(),
            PLATFORM,
            &good_profile,
            &good_job,
            std::slice::from_ref(&good_hash),
        )
        .into_iter()
        .map(|(name, original)| {
            if name == parameter {
                (name, value.clone())
            } else {
                (name, original)
            }
        })
        .collect();

        let (status, body) = emulator.get(&request).await;
        assert_eq!(
            status, expected_status,
            "case {case}: expected HTTP {expected_status}, got {status} with {body}"
        );
        if expected_status == 400 {
            let (code, message) = error_of(&body, &case);
            assert_eq!(
                code, "ValidationException",
                "case {case}: expected ValidationException, got {body}"
            );
            assert!(
                message.contains(&expected_clause),
                "case {case}: expected the refusal to carry {expected_clause:?}, got {message:?}"
            );
        } else {
            assert_eq!(
                revoked_entities(status, &body, &case),
                Vec::<String>::new(),
                "case {case}: an accepted request with nothing revoked must answer an \
                 empty list, got {body}"
            );
        }
    }
}

/// A required member the request supplied nothing for is refused for the
/// constraint it ACTUALLY violated, named together with the member.
///
/// For the LIST member that constraint is "must not be null or empty": a
/// query-bound list that is absent and one that is empty are the SAME request —
/// an SDK serializing an empty list emits no parameter at all — so the refusal
/// cannot assert the value was null. For a single-value member absence IS null,
/// so those keep the framework's own wording, which says exactly that.
///
/// One row per required member (the model marks all five `@required` +
/// `@httpQuery`), plus the row that omits every one of them, plus the row where
/// the member is present and its VALUE is what fails — a different constraint,
/// which keeps its own wording.
#[tokio::test]
async fn a_missing_required_member_is_refused_for_the_constraint_it_violated() {
    let emulator = Emulator::new();
    let profile = profile_version_arn("constraint");
    let job = job_arn("constraint");
    let hash = certificate_hash("constraint");
    let complete = params(
        base_instant(),
        PLATFORM,
        &profile,
        &job,
        std::slice::from_ref(&hash),
    );

    // The one LIST member: `certificateHashes` targets `CertificateHashes`
    // (smithy_query(query="shape",shape="CertificateHashes") — type "list");
    // every other required member targets a single value.
    let list_member = "certificateHashes";
    let required = [
        "signatureTimestamp",
        "platformId",
        "profileVersionArn",
        "jobArn",
        list_member,
    ];

    for omitted in required {
        let case = format!("omitted={omitted}");
        let partial: Vec<(&str, String)> = complete
            .iter()
            .filter(|(name, _)| *name != omitted)
            .cloned()
            .collect();
        let (status, body) = emulator.get(&partial).await;
        assert_eq!(
            status, 400,
            "case {case}: expected HTTP 400, got {status} with {body}"
        );
        let (code, message) = error_of(&body, &case);
        assert_eq!(
            code, "ValidationException",
            "case {case}: expected ValidationException, got {body}"
        );
        if omitted == list_member {
            assert_eq!(
                message,
                format!("{omitted} must not be null or empty"),
                "case {case}: expected the refusal to name the member and the empty-or-null \
                 constraint it violated, got {message:?}"
            );
        } else {
            assert!(
                message.contains(omitted) && message.contains("must not be null"),
                "case {case}: expected the refusal to name the member and that it must not be \
                 null, got {message:?}"
            );
            assert!(
                !message.contains("or empty"),
                "case {case}: a single-value member has no empty form, so the refusal must not \
                 claim one, got {message:?}"
            );
        }
    }

    // Nothing on the query string: a mixed refusal, which keeps the framework's
    // wording naming every member.
    let (status, body) = emulator.get(&[]).await;
    assert_eq!(
        status, 400,
        "case omitted=all: expected HTTP 400, got {status} with {body}"
    );
    let (_, message) = error_of(&body, "omitted=all");
    for member in required {
        assert!(
            message.contains(member),
            "case omitted=all: expected the message to name {member}, got {message:?}"
        );
    }

    // A member that IS supplied, with a value that fails a bound, is a different
    // refusal: it keeps the wording that echoes the offending value, and must not
    // claim the member was absent. `CertificateHash` is `@length(1, 2048)`, so an
    // empty hash is a value violation rather than an empty list.
    let empty_hash: Vec<(&str, String)> = complete
        .iter()
        .map(|(name, value)| {
            if *name == list_member {
                (*name, String::new())
            } else {
                (*name, value.clone())
            }
        })
        .collect();
    let (status, body) = emulator.get(&empty_hash).await;
    assert_eq!(
        status, 400,
        "case certificateHashes=<empty value>: expected HTTP 400, got {status} with {body}"
    );
    let (code, message) = error_of(&body, "certificateHashes=<empty value>");
    assert_eq!(
        code, "ValidationException",
        "case certificateHashes=<empty value>: expected ValidationException, got {body}"
    );
    assert!(
        message.contains(list_member),
        "case certificateHashes=<empty value>: the refusal must name the member, got {message:?}"
    );
}

/// RULE: a `certificateHashes` entry IDENTIFIES a certificate — the subject
/// certificate's TBS hash followed by its parent CA's, each rendered in hex — so an entry
/// that is not hexadecimal, or that carries fewer than 128 or more than 256 characters,
/// identifies none and the read is refused for that entry; and one request asks about at
/// most five entries.
///
/// The rows differ along what the rule generalises over: the LENGTH of the entry (each
/// published bound, one step inside it and one step past it), WHICH character class puts
/// it outside the band, WHERE in a batch the offending entry sits, and HOW MANY entries
/// the batch carries (the cap, one past it, and far past it).
#[tokio::test]
async fn a_certificate_hash_that_identifies_no_certificate_is_refused() {
    let emulator = Emulator::new();
    let profile = profile_version_arn("hash-band");
    let job = job_arn("hash-band");

    // The published band, written out here so the bytes a client reads are pinned
    // independently of the service's own constants.
    const MIN: usize = 128;
    const MAX: usize = 256;
    const CAP: usize = 5;

    let hex_of_length = |length: usize| "a".repeat(length);
    let well_formed = hex_of_length(192);

    // (case, the entries the request carries, the refusal — or None for an answer)
    let mut rows: Vec<(String, Vec<String>, Option<String>)> = Vec::new();
    for (case, entry, refused) in [
        ("one character short of the floor", hex_of_length(MIN - 1), true),
        ("exactly on the floor", hex_of_length(MIN), false),
        ("inside the band", hex_of_length(192), false),
        ("exactly on the ceiling", hex_of_length(MAX), false),
        ("one character past the ceiling", hex_of_length(MAX + 1), true),
        ("far past the ceiling", hex_of_length(MAX * 4), true),
        // In-band lengths whose characters are not hexadecimal: a letter past `f`,
        // uppercase hex (which IS hexadecimal), punctuation, and a space.
        ("a letter outside the hex alphabet", "g".repeat(192), true),
        ("uppercase hex digits", "AB".repeat(96), false),
        ("mixed-case hex digits", "aF0".repeat(64), false),
        ("a hyphen inside the value", format!("{}-{}", "a".repeat(95), "b".repeat(96)), true),
    ] {
        let refusal = refused.then(|| {
            format!("Certificate hash {entry} must be hexadecimal and between {MIN} and {MAX} bits long")
        });
        rows.push((format!("one entry, {case}"), vec![entry], refusal));
    }

    // The same rule applied to a BATCH: the offending entry is found wherever it sits,
    // and a batch of well-formed entries is answered.
    let malformed = hex_of_length(MIN - 1);
    for position in 0..CAP {
        let mut entries = vec![well_formed.clone(); CAP];
        entries[position] = malformed.clone();
        rows.push((
            format!("a batch of {CAP} whose entry {position} is malformed"),
            entries,
            Some(format!(
                "Certificate hash {malformed} must be hexadecimal and between {MIN} and {MAX} \
                 bits long"
            )),
        ));
    }
    for count in 1..=CAP {
        rows.push((
            format!("a batch of {count} well-formed entries"),
            vec![well_formed.clone(); count],
            None,
        ));
    }
    for count in [CAP + 1, CAP * 4] {
        rows.push((
            format!("a batch of {count} well-formed entries"),
            vec![well_formed.clone(); count],
            Some(format!("certificateHashes must not contain more than {CAP} hashes")),
        ));
    }

    for (case, entries, refusal) in &rows {
        let request = params(base_instant(), PLATFORM, &profile, &job, entries);
        let (status, body) = emulator.get(&request).await;
        match refusal {
            None => {
                assert_eq!(
                    revoked_entities(status, &body, case),
                    Vec::<String>::new(),
                    "case {case}: an admitted request with nothing revoked must answer an \
                     empty list, got {body}"
                );
            }
            Some(expected) => {
                assert_eq!(
                    status, 400,
                    "case {case}: expected HTTP 400, got {status} with {body}"
                );
                let (code, message) = error_of(&body, case);
                assert_eq!(
                    code, "ValidationException",
                    "case {case}: expected ValidationException, got {body}"
                );
                assert_eq!(
                    &message, expected,
                    "case {case}: expected {expected:?}, got {message:?}"
                );
            }
        }
    }
}

/// RULE: `signatureTimestamp` names when the artifact WAS signed, so an instant the
/// service's present time has not reached names no signature that can exist and the read
/// is refused for that value; the rule is one-sided, so no instant is too early.
///
/// The rows differ along how far from the present the instant falls, on both sides of it:
/// decades back, one day back, a minute ahead, a day ahead, and decades ahead.
#[tokio::test]
async fn a_signature_timestamp_the_present_has_not_reached_is_refused() {
    let emulator = Emulator::new();
    let profile = profile_version_arn("present-time");
    let job = job_arn("present-time");
    let hash = certificate_hash("present-time");

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the present is after the epoch")
        .as_secs();
    let now = i64::try_from(now).expect("seconds fit in i64");

    // (case, the instant's epoch second, whether the read is refused for it)
    let rows: [(&str, i64, bool); 7] = [
        ("decades before the present", 315_532_800, false),
        ("a day before the present", now - 86_400, false),
        ("a minute before the present", now - 60, false),
        ("a minute after the present", now + 60, true),
        ("an hour after the present", now + 3_600, true),
        ("a day after the present", now + 86_400, true),
        ("decades after the present", 3_031_908_245, true),
    ];

    for (case, epoch_secs, refused) in rows {
        let at = UNIX_EPOCH + Duration::from_secs(epoch_secs.unsigned_abs());
        let request = params(at, PLATFORM, &profile, &job, std::slice::from_ref(&hash));
        let (status, body) = emulator.get(&request).await;
        if !refused {
            assert_eq!(
                revoked_entities(status, &body, case),
                Vec::<String>::new(),
                "case {case}: an instant at or before the present is answered, got {status} \
                 with {body}"
            );
            continue;
        }
        assert_eq!(
            status, 400,
            "case {case}: expected HTTP 400, got {status} with {body}"
        );
        let (code, message) = error_of(&body, case);
        assert_eq!(
            code, "ValidationException",
            "case {case}: expected ValidationException, got {body}"
        );
        // The instant as a clause states it: ISO 8601 UTC, to the whole second.
        let stated = DateTime::from_secs(epoch_secs)
            .fmt(Format::DateTime)
            .expect("an epoch-based instant renders as date-time");
        let expected = format!("Invalid signatureTimestamp: {stated} must be earlier than present time");
        assert_eq!(
            message, expected,
            "case {case}: expected {expected:?}, got {message:?}"
        );
    }
}

/// RULE: each ARN-carrying member of this read names a resource of ONE kind, so a value
/// that is not a well-formed AWS Signer ARN of that kind addresses no such resource and
/// the read is refused with the modelled 400 `Invalid <member>: <value>` — naming the
/// member the caller has to correct and stating the value it sent — instead of being
/// answered as a signature nothing revoked. Only the SHAPE is judged: an ARN-shaped
/// value naming a resource no revocation was recorded for is answered.
///
/// The rows differ along which member carries the value and HOW the value misses the
/// shape: not an ARN at all, a value exactly on the modelled minimum length, an ARN of
/// another service, one missing the partition, region or account field, one whose
/// resource names nothing of this service, one naming the OTHER kind of Signer resource,
/// and (per kind) a missing, empty or over-long resource form. The positive controls
/// walk what the shape rule must still admit: another region, another account, another
/// partition, segments outside the bounds the model puts on the members that carry a
/// name or a version directly, and a value on the modelled maximum length.
#[tokio::test]
async fn a_profile_version_or_job_arn_that_is_no_signer_arn_is_refused() {
    let emulator = Emulator::new();
    let account = engine::emulator_account_id();
    let hash = certificate_hash("arn-shape");

    // Every refused value is INSIDE the modelled 20..2048 length band, so the boundary
    // validator admits it and this endpoint's own rule is what answers.
    let not_an_arn = "a".repeat(68);
    let on_minimum_length = "a".repeat(20);
    let other_service = format!("arn:aws:lambda:{REGION}:{account}:function:not-signer");
    let no_partition = format!("arn::signer:{REGION}:{account}:/signing-profiles/Name/v1");
    let no_region = format!("arn:aws:signer::{account}:/signing-profiles/Name/v1");
    let no_account = format!("arn:aws:signer:{REGION}::/signing-profiles/Name/v1");
    let other_resource_kind = format!("arn:aws:signer:{REGION}:{account}:/widgets/Name/v1");
    let profile_without_version = engine::emulator_arn("signer", REGION, "/signing-profiles/Name");
    let empty_name_segment = engine::emulator_arn("signer", REGION, "/signing-profiles//v1");
    let empty_version_segment = engine::emulator_arn("signer", REGION, "/signing-profiles/Name/");
    let segment_past_the_version =
        engine::emulator_arn("signer", REGION, "/signing-profiles/Name/v1/extra");
    let job_no_region = format!("arn:aws:signer::{account}:/signing-jobs/id");
    let job_no_account = format!("arn:aws:signer:{REGION}::/signing-jobs/id");
    let empty_job_id = engine::emulator_arn("signer", REGION, "/signing-jobs/");
    let segment_past_the_job_id =
        engine::emulator_arn("signer", REGION, "/signing-jobs/id/extra");
    let well_formed_profile = profile_version_arn("arn-shape");
    let well_formed_job = job_arn("arn-shape");

    // (case, the member carrying the value, the value)
    let refused: Vec<(&str, &str, &str)> = vec![
        (
            "a profileVersionArn that is no ARN at all",
            "profileVersionArn",
            &not_an_arn,
        ),
        (
            "a profileVersionArn exactly on the modelled minimum length",
            "profileVersionArn",
            &on_minimum_length,
        ),
        (
            "a profileVersionArn of another service",
            "profileVersionArn",
            &other_service,
        ),
        (
            "a profileVersionArn carrying no partition",
            "profileVersionArn",
            &no_partition,
        ),
        (
            "a profileVersionArn carrying no region",
            "profileVersionArn",
            &no_region,
        ),
        (
            "a profileVersionArn carrying no account",
            "profileVersionArn",
            &no_account,
        ),
        (
            "a profileVersionArn whose resource names nothing of this service",
            "profileVersionArn",
            &other_resource_kind,
        ),
        (
            "a profileVersionArn carrying no version",
            "profileVersionArn",
            &profile_without_version,
        ),
        (
            "a profileVersionArn whose name segment is empty",
            "profileVersionArn",
            &empty_name_segment,
        ),
        (
            "a profileVersionArn whose version segment is empty",
            "profileVersionArn",
            &empty_version_segment,
        ),
        (
            "a profileVersionArn carrying a segment past the version",
            "profileVersionArn",
            &segment_past_the_version,
        ),
        (
            "a profileVersionArn carrying a signing job's ARN",
            "profileVersionArn",
            &well_formed_job,
        ),
        ("a jobArn that is no ARN at all", "jobArn", &not_an_arn),
        (
            "a jobArn exactly on the modelled minimum length",
            "jobArn",
            &on_minimum_length,
        ),
        ("a jobArn of another service", "jobArn", &other_service),
        ("a jobArn carrying no region", "jobArn", &job_no_region),
        ("a jobArn carrying no account", "jobArn", &job_no_account),
        (
            "a jobArn whose resource names nothing of this service",
            "jobArn",
            &other_resource_kind,
        ),
        ("a jobArn whose id segment is empty", "jobArn", &empty_job_id),
        (
            "a jobArn carrying a segment past the id",
            "jobArn",
            &segment_past_the_job_id,
        ),
        (
            "a jobArn carrying a signing profile version's ARN",
            "jobArn",
            &well_formed_profile,
        ),
    ];

    for (case, member, value) in refused {
        let request = arn_request(member, value, &well_formed_profile, &well_formed_job, &hash);
        let (status, body) = emulator.get(&request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {body}"
        );
        let (code, message) = error_of(&body, case);
        assert_eq!(
            code, "ValidationException",
            "case {case:?}: expected ValidationException, got {body}"
        );
        let expected = format!("Invalid {member}: {value}");
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }

    // What the SHAPE rule must still admit: an ARN of the right kind naming a resource
    // this registry holds nothing for is answered as a resource that is simply not
    // revoked. The identifiers inside such an ARN are not held to the bounds the model
    // puts on the members that carry a profile name or a version directly, so a name
    // with dots and a long version segment are answered too.
    let long_profile = profile_version_arn_of_length(2048);
    let long_job = job_arn_of_length(2048);
    let other_region_profile =
        engine::emulator_arn("signer", "eu-west-3", "/signing-profiles/Elsewhere/v9");
    let other_partition_profile =
        format!("arn:aws-cn:signer:cn-north-1:{account}:/signing-profiles/Name/v1");
    let other_account_profile =
        format!("arn:aws:signer:{REGION}:111122223333:/signing-profiles/Name/v1");
    let unbounded_segments_profile = engine::emulator_arn(
        "signer",
        REGION,
        "/signing-profiles/name.with.dots/a-version-far-longer-than-ten",
    );
    let other_region_job = engine::emulator_arn("signer", "eu-west-3", "/signing-jobs/elsewhere");
    let other_account_job = format!("arn:aws:signer:{REGION}:111122223333:/signing-jobs/id");
    let unbounded_segment_job =
        engine::emulator_arn("signer", REGION, "/signing-jobs/id.with.dots");
    let admitted: Vec<(&str, &str, &str)> = vec![
        (
            "a profileVersionArn of another region",
            "profileVersionArn",
            &other_region_profile,
        ),
        (
            "a profileVersionArn of another partition",
            "profileVersionArn",
            &other_partition_profile,
        ),
        (
            "a profileVersionArn of another account",
            "profileVersionArn",
            &other_account_profile,
        ),
        (
            "a profileVersionArn whose segments are outside the direct members' bounds",
            "profileVersionArn",
            &unbounded_segments_profile,
        ),
        (
            "a profileVersionArn on the modelled maximum length",
            "profileVersionArn",
            &long_profile,
        ),
        (
            "a jobArn of another region",
            "jobArn",
            &other_region_job,
        ),
        ("a jobArn of another account", "jobArn", &other_account_job),
        (
            "a jobArn whose id is outside the direct member's bounds",
            "jobArn",
            &unbounded_segment_job,
        ),
        (
            "a jobArn on the modelled maximum length",
            "jobArn",
            &long_job,
        ),
    ];

    for (case, member, value) in admitted {
        let request = arn_request(member, value, &well_formed_profile, &well_formed_job, &hash);
        let (status, body) = emulator.get(&request).await;
        assert_eq!(
            revoked_entities(status, &body, case),
            Vec::<String>::new(),
            "case {case:?}: an ARN-shaped value naming nothing revoked must be answered, \
             got {status} with {body}"
        );
    }

    // The refusal is not an answer dressed up: a request whose OTHER identifier IS
    // revoked is still refused for the malformed one, so no caller reads "nothing you
    // named is revoked" out of a request this endpoint could not resolve. The revocation
    // is the one the control plane recorded, which is where this endpoint reads them.
    let revoked = emulator.put_profile("arn_shape", JOB_PLATFORM).await;
    let revoked_job_id = emulator.start_job(&revoked).await;
    emulator.revoke_signature(&revoked_job_id).await;
    let revoked_job = job_arn(&revoked_job_id);
    let (status, body) = emulator
        .get(&arn_request(
            "profileVersionArn",
            &not_an_arn,
            &well_formed_profile,
            &revoked_job,
            &hash,
        ))
        .await;
    assert_eq!(
        status, 400,
        "case \"a revoked job beside a malformed profileVersionArn\": expected HTTP 400, \
         got {status} with {body}"
    );
    assert_eq!(
        error_of(&body, "a revoked job beside a malformed profileVersionArn").1,
        format!("Invalid profileVersionArn: {not_an_arn}"),
        "case \"a revoked job beside a malformed profileVersionArn\": the refusal must name \
         the malformed member, got {body}"
    );
}

/// The full query of one request, with `member` carrying `value` and every other member
/// carrying a value nothing refuses.
fn arn_request(
    member: &str,
    value: &str,
    profile: &str,
    job: &str,
    hash: &str,
) -> Vec<(&'static str, String)> {
    let hashes = vec![hash.to_string()];
    params(base_instant(), PLATFORM, profile, job, &hashes)
        .into_iter()
        .map(|(name, carried)| {
            if name == member {
                (name, value.to_string())
            } else {
                (name, carried)
            }
        })
        .collect()
}

/// RULE: the values of a request are judged in the order the model declares the members,
/// so a request that miswrites several of them is refused for the first one — and the two
/// ARN members take their place in that order rather than preempting the rules before
/// them or being preempted by the rules after them.
///
/// The rows differ along which members are miswritten together and therefore which one
/// the refusal names.
#[tokio::test]
async fn an_arn_refusal_takes_its_place_in_the_order_the_model_declares_the_members() {
    let emulator = Emulator::new();
    let not_an_arn = "a".repeat(68);
    let good_profile = profile_version_arn("ordering");
    let good_job = job_arn("ordering");
    let good_hash = certificate_hash("ordering");
    let bad_hash = "not-a-digest".to_string();

    let present = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the present is after the epoch")
        .as_secs();
    let future = UNIX_EPOCH + Duration::from_secs(present + 3_600);

    // (case, the timestamp, the profileVersionArn, the jobArn, the certificate hashes,
    // the text the refusal must carry — the member at fault, or, for a `certificateHashes`
    // entry, the entry the rule names)
    type Row<'a> = (
        &'static str,
        SystemTime,
        &'a str,
        &'a str,
        Vec<String>,
        &'static str,
    );
    let rows: Vec<Row<'_>> = vec![
        (
            "a future timestamp beside two malformed ARNs",
            future,
            &not_an_arn,
            &not_an_arn,
            vec![good_hash.clone()],
            "signatureTimestamp",
        ),
        (
            "an empty certificateHashes beside a malformed jobArn",
            base_instant(),
            &good_profile,
            &not_an_arn,
            Vec::new(),
            "certificateHashes",
        ),
        (
            "two malformed ARNs",
            base_instant(),
            &not_an_arn,
            &not_an_arn,
            vec![good_hash.clone()],
            "profileVersionArn",
        ),
        (
            "a malformed jobArn beside a malformed certificate hash",
            base_instant(),
            &good_profile,
            &not_an_arn,
            vec![bad_hash.clone()],
            "jobArn",
        ),
        (
            "a malformed certificate hash beside two well-formed ARNs",
            base_instant(),
            &good_profile,
            &good_job,
            vec![bad_hash.clone()],
            "not-a-digest",
        ),
    ];

    for (case, at, profile, job, hashes, named) in rows {
        let (status, body) = emulator
            .get(&params(at, PLATFORM, profile, job, &hashes))
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {body}"
        );
        let (code, message) = error_of(&body, case);
        assert_eq!(
            code, "ValidationException",
            "case {case:?}: expected ValidationException, got {body}"
        );
        assert!(
            message.contains(named),
            "case {case:?}: the refusal must name {named}, got {message:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// The records this read reports belong to the service that writes them
// ---------------------------------------------------------------------------

/// An emulator carrying ONLY this data plane: one engine, this service mounted on it,
/// and NO AWS Signer control plane — the only writer of a Signer revocation — anywhere
/// on it.
///
/// Every other harness in this file mounts both views of the one API on one engine, the
/// way the assembled emulator does, so on that engine the revocation records always
/// exist. This one is the engine on which they do not exist at all, which is the only
/// shape that can ask the read what it answers when it cannot reach them.
struct NoControlPlane {
    router: MultiServiceRouter,
}

impl NoControlPlane {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    /// The same `GET /revocations` read the mounted emulator answers, sent in the same
    /// wire form: the status, the error type the answer names and its body.
    async fn get_with_error_type(
        &self,
        params: &[(&str, String)],
    ) -> (u16, Option<String>, Value) {
        answered(params, revocation_read(&self.router, params).await)
    }
}

/// RULE: what this read reports are the records of ANOTHER service — the one whose
/// operations write them — so on an engine that service is not mounted on there are no
/// such records to report: the read answers the modelled `InternalServiceErrorException`
/// (HTTP 500) saying it could not reach them, and never a 200 reporting that nothing the
/// request named is revoked, which would be an answer about records nobody holds.
///
/// The rows span what the answer generalises over: which of the two entities a request
/// names has a record, how many certificate hashes it carries beside them, and whether
/// the signature's instant falls inside a revocation's effect. Each row is asked TWICE,
/// once on an engine carrying only this endpoint and once on one carrying both views of
/// the API, so every row shows the two engines answering the SAME request differently —
/// and no row can pass against a read that answers out of whatever store the engine
/// happens to create for it.
#[tokio::test]
async fn the_records_of_an_unmounted_control_plane_are_absent_not_empty() {
    let mounted = Emulator::new();
    let unmounted = NoControlPlane::new();

    // Seeded through the control plane's own endpoint, the only writer of a Signer
    // revocation — so the engine that carries it holds records to report, and the engine
    // that does not carry it can hold none.
    let revoked = mounted.put_profile("absent_records", JOB_PLATFORM).await;
    let revoked_job_id = mounted.start_job(&revoked).await;
    mounted
        .revoke_profile(&revoked, at_offset_millis(-3_600_000))
        .await;
    mounted.revoke_signature(&revoked_job_id).await;
    let revoked_job = job_arn(&revoked_job_id);

    // A profile whose revocation takes effect an hour AFTER the instant the requests
    // below were signed at, so its record exists and leaves that signature trusted.
    let later = mounted.put_profile("later_effect", JOB_PLATFORM).await;
    mounted
        .revoke_profile(&later, at_offset_millis(3_600_000))
        .await;

    // (case, signatureTimestamp, profileVersionArn, jobArn, certificateHashes, what an
    // engine carrying the records reports)
    type Row = (
        &'static str,
        SystemTime,
        String,
        String,
        Vec<String>,
        Vec<String>,
    );
    let rows: Vec<Row> = vec![
        (
            "both entities revoked",
            base_instant(),
            revoked.version_arn.clone(),
            revoked_job.clone(),
            vec![certificate_hash("absent-a")],
            vec![revoked.version_arn.clone(), revoked_job.clone()],
        ),
        (
            "only the profile version revoked",
            base_instant(),
            revoked.version_arn.clone(),
            job_arn("absent_records_no_job"),
            vec![certificate_hash("absent-b"), certificate_hash("absent-c")],
            vec![revoked.version_arn.clone()],
        ),
        (
            "only the signature revoked",
            base_instant(),
            profile_version_arn("absent_records_no_profile"),
            revoked_job.clone(),
            vec![
                certificate_hash("absent-d"),
                certificate_hash("absent-e"),
                certificate_hash("absent-f"),
            ],
            vec![revoked_job.clone()],
        ),
        (
            "identifiers nothing was created under",
            base_instant(),
            profile_version_arn("absent_records_nowhere"),
            job_arn("absent_records_nowhere"),
            vec![certificate_hash("absent-g")],
            Vec::new(),
        ),
        (
            "a signature made before its profile's revocation takes effect",
            base_instant(),
            later.version_arn.clone(),
            job_arn("absent_records_nowhere"),
            vec![certificate_hash("absent-h")],
            Vec::new(),
        ),
    ];

    for (case, signed_at, profile, job, hashes, reported) in rows {
        let request = params(signed_at, PLATFORM, &profile, &job, &hashes);

        // The engine carrying no writer of these records: the read says so.
        let (status, error_type, body) = unmounted.get_with_error_type(&request).await;
        assert_eq!(
            status, 500,
            "case {case:?}: an engine carrying no Signer control plane must answer HTTP \
             500, got {status} with {body}"
        );
        assert_eq!(
            error_type.as_deref(),
            Some("InternalServiceErrorException"),
            "case {case:?}: expected the modelled InternalServiceErrorException, got \
             {error_type:?} with {body}"
        );
        let (code, message) = error_of(&body, case);
        assert_eq!(
            code, "InternalServiceErrorException",
            "case {case:?}: expected the modelled error shape, got {body}"
        );
        assert_eq!(
            message, NO_REVOCATION_RECORDS,
            "case {case:?}: the 500 must say the revocation records are not on this \
             engine, got {message:?}"
        );
        assert!(
            body.get("revokedEntities").is_none(),
            "case {case:?}: a read that could not reach the records must report no \
             revokedEntities at all, got {body}"
        );

        // The engine carrying both views of the one API: the read answers from the
        // records, for the very same request.
        let (status, body) = mounted.get(&request).await;
        assert_eq!(
            revoked_entities(status, &body, case),
            reported,
            "case {case:?}: an engine carrying the records must report exactly the \
             entities whose records leave this signature untrusted, got {body}"
        );
    }
}

/// Whether `value` falls inside the character class the member publishes:
/// `GetRevocationStatusRequest$platformId` is `@pattern("^[a-zA-Z0-9_-]+$")`
/// (`smithy_query(query="operation", operation="GetRevocationStatus")`). A value outside
/// it is refused for the PATTERN, which is a different rule
/// (`a_value_outside_a_modelled_constraint_is_a_validation_error`), so every value the
/// catalog rows below rest on has to fall inside it.
fn pattern_admits(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// RULE: a `platformId` inside the class the member publishes that names no platform in
/// the catalog of signing platforms this service publishes names no platform a signature
/// could have been produced on, so the read is refused 400 `ValidationException` naming
/// the member and quoting the value it carried — and refused that way at BOTH endpoints
/// of the one `/revocations` route, which publishes one contract.
///
/// The catalog itself is read off the service's own `ListSigningPlatforms`, so no id is
/// written down twice. The rows span what the rule generalises over: a published id with
/// a suffix, one case-folded, one with its last character dropped, digits only, the
/// underscore the class admits, one character, a lone hyphen, and a value far longer than
/// any published id.
#[tokio::test]
async fn an_unpublished_platform_id_is_refused_alike_at_both_endpoints() {
    let emulator = Emulator::new();
    let published = emulator.published_platform_ids().await;
    let known = published
        .first()
        .expect("the emulator publishes at least one signing platform")
        .clone();
    assert!(
        known.is_ascii() && known.len() > 1,
        "a published platform id is an ASCII identifier the rows below can vary, got \
         {known:?}"
    );

    // A profile, a job and a REVOKED signature, so a row this endpoint wrongly served
    // would answer a non-empty list rather than the empty one an unseeded store gives.
    let profile = emulator.put_profile("catalog", JOB_PLATFORM).await;
    let job_id = emulator.start_job(&profile).await;
    emulator.revoke_signature(&job_id).await;
    let job = job_arn(&job_id);
    let hash = certificate_hash("catalog");

    let rows: Vec<(String, String)> = vec![
        // Built off the catalog itself: a near miss of a published id is no published id.
        (
            "a published id with a suffix".to_string(),
            format!("{known}-2"),
        ),
        ("a published id case-folded".to_string(), known.to_lowercase()),
        (
            "a published id with its last character dropped".to_string(),
            known[..known.len() - 1].to_string(),
        ),
        // Built off the published character class.
        ("digits only".to_string(), "384".to_string()),
        (
            "the underscore the class admits".to_string(),
            "Notation_OCI_2".to_string(),
        ),
        ("one character".to_string(), "a".to_string()),
        ("a lone hyphen".to_string(), "-".to_string()),
        (
            "far longer than any published id".to_string(),
            "P".repeat(200),
        ),
    ];

    for (what, value) in &rows {
        let case = format!("{what} (platformId={value:.40?})");
        assert!(
            pattern_admits(value),
            "case {case}: the row's value must fall inside the published character class, \
             or it would be refused for the pattern instead"
        );
        assert!(
            !published.contains(value),
            "case {case}: the row's value must name no published platform, but the catalog \
             publishes it"
        );

        let request = params(
            base_instant(),
            value,
            &profile.version_arn,
            &job,
            std::slice::from_ref(&hash),
        );

        let (status, error_type, body) = emulator.get_with_error_type(&request).await;
        assert_eq!(
            status, 400,
            "case {case}: expected HTTP 400, got {status} with {body}"
        );
        assert_eq!(
            error_type.as_deref(),
            Some("ValidationException"),
            "case {case}: expected the modelled ValidationException, got {error_type:?} with \
             {body}"
        );
        let (code, message) = error_of(&body, &case);
        assert_eq!(
            message,
            format!("Invalid platformId: {value}"),
            "case {case}: expected the refusal to name the member and quote the value the \
             request carried, got {message:?}"
        );

        // The other endpoint of the one route answers the identical request identically.
        let (other_status, other_body) = emulator.get_at_control_plane(&request).await;
        let (other_code, other_message) = error_of(&other_body, &case);
        assert_eq!(
            (other_status, other_code.as_str(), other_message.as_str()),
            (status, code.as_str(), message.as_str()),
            "case {case}: both endpoints of the route must refuse one request alike, got \
             {other_status} with {other_body}"
        );
    }
}

/// RULE: a request outside this route's published contract is refused for the value it
/// carried, whatever state the engine holds — the request's own values are judged before
/// any record is reached, so being unable to reach the records never turns a 400 about
/// the request into a 500 about the emulator.
///
/// The rows span the classes of value this route refuses (the timestamp, the list that
/// carries nothing, each ARN member, an entry that identifies no certificate), each
/// asked on the engine that carries no records at all; the last row is a request the
/// route admits, which is the one that reaches the records and cannot.
#[tokio::test]
async fn a_request_outside_the_contract_is_refused_before_the_records_are_reached() {
    let unmounted = NoControlPlane::new();
    let not_an_arn = "a".repeat(68);
    let good_profile = profile_version_arn("unreached");
    let good_job = job_arn("unreached");
    let good_hash = certificate_hash("unreached");

    let present = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the present is after the epoch")
        .as_secs();
    let future = UNIX_EPOCH + Duration::from_secs(present + 3_600);

    // (case, signatureTimestamp, profileVersionArn, jobArn, certificateHashes, the
    // status this engine answers, the error shape it names)
    type Row<'a> = (
        &'static str,
        SystemTime,
        &'a str,
        &'a str,
        Vec<String>,
        u16,
        &'static str,
    );
    let rows: Vec<Row<'_>> = vec![
        (
            "a signatureTimestamp the present has not reached",
            future,
            &good_profile,
            &good_job,
            vec![good_hash.clone()],
            400,
            "ValidationException",
        ),
        (
            "a certificateHashes carrying nothing",
            base_instant(),
            &good_profile,
            &good_job,
            Vec::new(),
            400,
            "ValidationException",
        ),
        (
            "a profileVersionArn that is no Signer ARN",
            base_instant(),
            &not_an_arn,
            &good_job,
            vec![good_hash.clone()],
            400,
            "ValidationException",
        ),
        (
            "a jobArn that is no Signer ARN",
            base_instant(),
            &good_profile,
            &not_an_arn,
            vec![good_hash.clone()],
            400,
            "ValidationException",
        ),
        (
            "a certificate hash that identifies no certificate",
            base_instant(),
            &good_profile,
            &good_job,
            vec!["not-a-digest".to_string()],
            400,
            "ValidationException",
        ),
        (
            "a request this route admits",
            base_instant(),
            &good_profile,
            &good_job,
            vec![good_hash.clone()],
            500,
            "InternalServiceErrorException",
        ),
    ];

    for (case, signed_at, profile, job, hashes, expected_status, expected_shape) in rows {
        let request = params(signed_at, PLATFORM, profile, job, &hashes);
        let (status, error_type, body) = unmounted.get_with_error_type(&request).await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected HTTP {expected_status}, got {status} with {body}"
        );
        assert_eq!(
            error_type.as_deref(),
            Some(expected_shape),
            "case {case:?}: expected {expected_shape}, got {error_type:?} with {body}"
        );
    }
}

/// Every platform the catalog publishes is SERVED, at both endpoints, with the same
/// answer: the revocations the control plane recorded on the profile version and the
/// signing job the request names, which no platform id changes — Signer records a
/// revocation on a profile or on a job's signature and never on a platform.
#[tokio::test]
async fn every_published_platform_id_is_served_alike_at_both_endpoints() {
    let emulator = Emulator::new();
    let published = emulator.published_platform_ids().await;
    let profile = emulator.put_profile("published", JOB_PLATFORM).await;
    let job_id = emulator.start_job(&profile).await;
    emulator.revoke_signature(&job_id).await;
    let job = job_arn(&job_id);
    let hash = certificate_hash("published");

    // The signature the request names is revoked, so every row's answer is that one
    // identifier — reported whichever platform the request names.
    let expected = vec![job.clone()];

    for platform in &published {
        let case = format!("platformId={platform}");
        let request = params(
            base_instant(),
            platform,
            &profile.version_arn,
            &job,
            std::slice::from_ref(&hash),
        );

        let (status, body) = emulator.get(&request).await;
        assert_eq!(
            revoked_entities(status, &body, &case),
            expected,
            "case {case}: a published platform is served the revocations the control plane \
             recorded, got {body}"
        );

        let (other_status, other_body) = emulator.get_at_control_plane(&request).await;
        assert_eq!(
            revoked_entities(other_status, &other_body, &case),
            expected,
            "case {case}: both endpoints of the route must answer one request alike, got \
             {other_status} with {other_body}"
        );
    }
}

/// RULE: the `platformId` rule takes its place in the order the model declares the
/// members — after `signatureTimestamp` and before the two ARNs and the certificate
/// hashes, with the empty-list refusal of `certificateHashes` ahead of it, because an
/// absent list and an empty one are the same request. A request that miswrites several
/// values is therefore refused for the same one at either endpoint of the route.
///
/// The rows differ along which other member is miswritten beside the unpublished
/// platform, and therefore which member the refusal names.
#[tokio::test]
async fn the_platform_rule_takes_its_place_in_the_order_the_model_declares_the_members() {
    let emulator = Emulator::new();
    let unpublished = "Notation_OCI_2";
    let not_an_arn = "a".repeat(68);
    let good_profile = profile_version_arn("platform_order");
    let good_job = job_arn("platform_order");
    let good_hash = certificate_hash("platform_order");
    let bad_hash = "not-a-digest".to_string();

    let present = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the present is after the epoch")
        .as_secs();
    let future = UNIX_EPOCH + Duration::from_secs(present + 3_600);

    // (case, the timestamp, the profileVersionArn, the jobArn, the certificate hashes,
    // the text the refusal must carry) — every row carries the unpublished platform.
    type Row<'a> = (
        &'static str,
        SystemTime,
        &'a str,
        &'a str,
        Vec<String>,
        &'static str,
    );
    let rows: Vec<Row<'_>> = vec![
        (
            "a future timestamp beside the unpublished platform",
            future,
            &good_profile,
            &good_job,
            vec![good_hash.clone()],
            "signatureTimestamp",
        ),
        (
            "an empty certificateHashes beside the unpublished platform",
            base_instant(),
            &good_profile,
            &good_job,
            Vec::new(),
            "certificateHashes",
        ),
        (
            "the unpublished platform beside two malformed ARNs",
            base_instant(),
            &not_an_arn,
            &not_an_arn,
            vec![good_hash.clone()],
            "Invalid platformId: Notation_OCI_2",
        ),
        (
            "the unpublished platform beside a malformed certificate hash",
            base_instant(),
            &good_profile,
            &good_job,
            vec![bad_hash.clone()],
            "Invalid platformId: Notation_OCI_2",
        ),
    ];

    for (case, at, profile, job, hashes, named) in rows {
        let request = params(at, unpublished, profile, job, &hashes);
        let (status, body) = emulator.get(&request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {body}"
        );
        let (code, message) = error_of(&body, case);
        assert_eq!(
            code, "ValidationException",
            "case {case:?}: expected ValidationException, got {body}"
        );
        assert!(
            message.contains(named),
            "case {case:?}: the refusal must carry {named:?}, got {message:?}"
        );

        let (other_status, other_body) = emulator.get_at_control_plane(&request).await;
        let (other_code, other_message) = error_of(&other_body, case);
        assert_eq!(
            (other_status, other_code.as_str(), other_message.as_str()),
            (status, code.as_str(), message.as_str()),
            "case {case:?}: both endpoints of the route must refuse one request alike, got \
             {other_status} with {other_body}"
        );
    }
}
