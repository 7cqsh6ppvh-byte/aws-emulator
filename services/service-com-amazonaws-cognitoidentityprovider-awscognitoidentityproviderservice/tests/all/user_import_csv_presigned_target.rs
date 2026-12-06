// SPDX-License-Identifier: CC0-1.0

//! The upload target a user import job publishes: `UserImportJobType.PreSignedUrl`,
//! driven through the router exactly as an SDK and an uploading client drive it
//! (`POST /` with `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`, then an
//! anonymous `PUT` of the CSV file to the locator the create answered).
//!
//! The rule under test: the member carries "the Amazon S3 pre-signed URL for CSV
//! upload" — an https URL whose path addresses THIS job's file in the OBJECT STORE
//! and whose query carries the SigV4 presigning parameters `X-Amz-Algorithm`,
//! `X-Amz-Credential`, `X-Amz-Date`, `X-Amz-Expires`, `X-Amz-SignedHeaders` and
//! `X-Amz-Signature`, signed for that store and binding the encryption header the
//! upload carries — so a client can write the file to it with no credential of its
//! own, and can read `X-Amz-Expires` to learn how long it may. The locator is minted
//! once and stored with the job, so every later read reports the same one, and each
//! job gets a target of its own. A `PUT` of the file to the address exactly as
//! published, carrying that header, is taken and becomes the file the job imports;
//! one that rewrites any part the signature covers, or leaves that header out, is
//! refused and stores nothing.
//!
//! Each table row names the case it asserts and every assertion reports the value
//! it actually saw. A row that writes to a target writes to a job of its OWN, because
//! the only operation that reads an uploaded file also moves the job on: sharing one
//! job between rows would leave each row's answer resting on how far earlier rows had
//! already moved that job, and so on how fast the host ran.

use std::collections::BTreeSet;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

/// A request's SigV4 credential scope is what routes it to this service. The
/// signature is never checked here: the suite turns request authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/cognito-idp/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0000";

/// A CloudWatch Logs role in the account every emulated resource reports.
const IMPORT_ROLE: &str = "arn:aws:iam::000000000000:role/cognito-import";

/// The query parameters a SigV4 QUERY-PRESIGNED request carries, which are the
/// fixed part of the form of a pre-signed URL (AWS Signature Version 4,
/// "Authenticating requests: using query parameters"). A URL missing any of them
/// is not pre-signed and no S3-compatible target accepts it.
pub(crate) const PRESIGNING_PARAMETERS: [&str; 6] = [
    "X-Amz-Algorithm",
    "X-Amz-Credential",
    "X-Amz-Date",
    "X-Amz-Expires",
    "X-Amz-SignedHeaders",
    "X-Amz-Signature",
];

/// The header a client must send with the CSV upload, which the published address
/// binds into its own signature: the import bucket holds the file under an Amazon
/// Web Services KMS key, which Amazon S3 names `aws:kms`, and AWS's own import
/// procedure is a `PUT` carrying exactly this header.
pub(crate) const ENCRYPTION_HEADER: (&str, &str) = ("x-amz-server-side-encryption", "aws:kms");

/// The object path the upload address of the job `job_id` of `user_pool_id`
/// addresses: the import bucket of this account and Region, and the key of that
/// one job's file.
///
/// Written out here rather than read off the service, so what the suite requires of
/// a published address is stated independently of how the address is built. The
/// bucket name satisfies Amazon S3's own naming
/// (`::service_common::s3_bucket_name::is_well_formed`), which is what makes it a
/// bucket a client can really write to.
pub(crate) fn upload_object_path(user_pool_id: &str, job_id: &str) -> String {
    format!(
        "/cognito-idp-user-import-{account}-us-east-1/{user_pool_id}/{job_id}.csv",
        account = ::engine::emulator_account_id(),
    )
}

/// The path and query of `url`, which is what a client sends when it follows the
/// locator: everything after the `https://<authority>` the URL is rooted at. The
/// authority is where this emulator is reachable and is not part of the form under
/// test.
pub(crate) fn locator_target(case: &str, url: &str) -> String {
    let rest = url
        .strip_prefix("https://")
        .unwrap_or_else(|| panic!("case {case:?}: {url} must be an https locator"));
    let at = rest
        .find('/')
        .unwrap_or_else(|| panic!("case {case:?}: {url} must carry a path"));
    rest[at..].to_string()
}

/// The decoded query fields of `url`, keyed by name, as a client parses them. The decoding
/// is the framework's own ([`smithy_server_runtime::percent_decode`]), so a presigning
/// parameter is read back exactly as the emulator's verifier reads it.
pub(crate) fn query_fields(case: &str, url: &str) -> Vec<(String, String)> {
    let target = locator_target(case, url);
    let (_, query) = target
        .split_once('?')
        .unwrap_or_else(|| panic!("case {case:?}: {url} must carry a query string"));
    query
        .split('&')
        .map(|field| {
            let (name, value) = field.split_once('=').unwrap_or((field, ""));
            (
                name.to_string(),
                smithy_server_runtime::percent_decode(value),
            )
        })
        .collect()
}

/// One emulator with this service and the OBJECT STORE its pre-signed CSV upload
/// addresses name: `UserImportJobType.PreSignedUrl` is "the Amazon S3 pre-signed URL
/// for CSV upload", so the store is the service that serves and holds those uploads.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(cognito_idp::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        engine,
    ));
    router.set_request_authentication(false);
    router
}

/// Call `operation` with `body` at `host` and return its status and JSON body. A
/// `host` of `None` sends no `Host` header at all, which is a request that names
/// no endpoint of its own.
async fn call(
    router: &MultiServiceRouter,
    host: Option<&str>,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let mut request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("AWSCognitoIdentityProviderService.{operation}"),
        )
        .header("authorization", AUTHORIZATION);
    if let Some(host) = host {
        request = request.header("host", host);
    }
    let request = request
        .body(Bytes::from(body.to_string()))
        .expect("the request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or_else(|error| {
            panic!(
                "{operation} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(response.body())
            )
        })
    };
    (status, payload)
}

/// Call `operation` at the usual endpoint, requiring success.
async fn ok(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let (status, payload) = call(router, Some(ENDPOINT_HOST), operation, body).await;
    assert_eq!(
        status, 200,
        "{operation} must succeed, got {status} with {payload}"
    );
    payload
}

/// The endpoint most of the suite's requests address.
const ENDPOINT_HOST: &str = "cognito-idp.us-east-1.amazonaws.com";

/// Create a pool and return its minted `UserPoolId`.
async fn pool(router: &MultiServiceRouter, name: &str) -> String {
    ok(router, "CreateUserPool", &json!({ "PoolName": name })).await["UserPool"]["Id"]
        .as_str()
        .expect("a minted pool id")
        .to_string()
}

/// One row of the table: the endpoint the create arrives at and the job it asks
/// for. The rows differ along what the rule generalises over — the host the
/// request names (including a request that names none, and one that names an
/// address with a port), the form and length of the `JobName`, and whether a
/// `PasswordHashingAlgorithm` is submitted.
struct Case {
    case: &'static str,
    host: Option<&'static str>,
    job_name: String,
    algorithm: Option<&'static str>,
}

/// The table.
fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "a create at this service's AWS endpoint",
            host: Some(ENDPOINT_HOST),
            job_name: "import-alpha".to_string(),
            algorithm: None,
        },
        Case {
            case: "a create at a host:port address",
            host: Some("127.0.0.1:9297"),
            job_name: "import-beta".to_string(),
            algorithm: Some("BCRYPT"),
        },
        Case {
            case: "a create that names no endpoint of its own",
            host: None,
            job_name: "import-gamma".to_string(),
            algorithm: Some("ARGON2ID"),
        },
        Case {
            case: "the shortest JobName the model admits",
            host: Some(ENDPOINT_HOST),
            job_name: "j".to_string(),
            algorithm: None,
        },
        Case {
            // `UserImportJobNameType` is modelled len 1..128
            // (`smithy_query(query="shape",shape="UserImportJobNameType")`).
            case: "a JobName at the modelled length maximum",
            host: Some(ENDPOINT_HOST),
            job_name: "n".repeat(128),
            algorithm: None,
        },
    ]
}

/// A `CreateUserImportJob` request body; an unset algorithm is left OUT.
fn create_request(user_pool_id: &str, row: &Case) -> Value {
    let mut body = Map::new();
    body.insert("UserPoolId".to_string(), json!(user_pool_id));
    body.insert("JobName".to_string(), json!(row.job_name));
    body.insert("CloudWatchLogsRoleArn".to_string(), json!(IMPORT_ROLE));
    if let Some(algorithm) = row.algorithm {
        body.insert("PasswordHashingAlgorithm".to_string(), json!(algorithm));
    }
    Value::Object(body)
}

#[tokio::test]
async fn every_created_job_publishes_a_pre_signed_upload_target() {
    let router = router();
    let mut seen: BTreeSet<String> = BTreeSet::new();

    for (index, row) in cases().into_iter().enumerate() {
        let case = row.case;
        let user_pool_id = pool(&router, &format!("presigned-{index}-pool")).await;
        let (status, payload) = call(
            &router,
            row.host,
            "CreateUserImportJob",
            &create_request(&user_pool_id, &row),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the create must succeed, got {status} with {payload}"
        );
        let job = &payload["UserImportJob"];
        let job_id = job["JobId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a minted job id, got {job}"))
            .to_string();
        let url = job["PreSignedUrl"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a created job publishes its target: {job}"))
            .to_string();

        // The modelled length maximum of `PreSignedUrlType`
        // (`smithy_query(query="shape",shape="PreSignedUrlType")`) is 2048.
        assert!(
            url.len() <= 2048,
            "case {case:?}: the locator must fit PreSignedUrlType, got {} characters",
            url.len()
        );
        // The path addresses THIS job's upload, whatever host the URL is rooted
        // at: the host is per-environment, the path is this job's.
        let target = locator_target(case, &url);
        let (path, _) = target
            .split_once('?')
            .unwrap_or_else(|| panic!("case {case:?}: {url} must carry a query string"));
        assert_eq!(
            path,
            upload_object_path(&user_pool_id, &job_id),
            "case {case:?}: the target must address this job's upload object, got {path}"
        );

        // Every presigning parameter is there, each with a value.
        let fields = query_fields(case, &url);
        for name in PRESIGNING_PARAMETERS {
            let value = fields
                .iter()
                .find(|(field, _)| field == name)
                .map(|(_, value)| value.as_str());
            assert!(
                value.is_some_and(|value| !value.is_empty()),
                "case {case:?}: a pre-signed URL carries {name}, got {value:?} in {target}"
            );
        }
        // A client parses `X-Amz-Expires` to decide whether to re-create the job,
        // so it is a whole number of seconds: the span the upload target stays
        // signed for, which is the window the job it belongs to can still be
        // started in — "you created a job, but did not start the job within 24-48
        // hours ... the job can't be started"
        // (`smithy_query(query="doc",shape="UserImportJobType",member="Status")`),
        // whose earliest documented bound is 24 hours. Stated here as that span
        // rather than read off the implementation's own constant.
        let expires = fields
            .iter()
            .find(|(field, _)| field == "X-Amz-Expires")
            .map(|(_, value)| value.clone())
            .unwrap_or_default();
        assert_eq!(
            expires.parse::<u64>().ok(),
            Some(24 * 60 * 60),
            "case {case:?}: X-Amz-Expires states the span the target stays signed for, \
             got {expires:?}"
        );
        // The credential names the scope the signature was made under, and the
        // signed headers name what the client must send.
        let credential = fields
            .iter()
            .find(|(field, _)| field == "X-Amz-Credential")
            .map(|(_, value)| value.clone())
            .unwrap_or_default();
        assert!(
            credential.contains("/s3/aws4_request"),
            "case {case:?}: the credential names the object store's scope, got {credential:?}"
        );
        let signed_headers = fields
            .iter()
            .find(|(field, _)| field == "X-Amz-SignedHeaders")
            .map(|(_, value)| value.clone())
            .unwrap_or_default();
        for bound in ["host", ENCRYPTION_HEADER.0] {
            assert!(
                signed_headers.split(';').any(|header| header == bound),
                "case {case:?}: the signature covers {bound}, got {signed_headers:?}"
            );
        }

        // Each job gets a target of its own.
        assert!(
            seen.insert(target.clone()),
            "case {case:?}: each job must get an upload target of its own, got the repeat \
             {target}"
        );

        // The locator is minted once and STORED: every later read reports it.
        let read = ok(
            &router,
            "DescribeUserImportJob",
            &json!({ "UserPoolId": user_pool_id, "JobId": job_id }),
        )
        .await;
        assert_eq!(
            read["UserImportJob"]["PreSignedUrl"],
            json!(url),
            "case {case:?}: a read reports the stored locator, got {read}"
        );
    }
}

#[tokio::test]
async fn the_published_target_accepts_the_csv_the_job_then_imports() {
    let router = router();
    let user_pool_id = pool(&router, "presigned-upload-pool").await;

    // The rows differ along the file written to the target: a header row alone,
    // a header row with one user, and one with several.
    let rows: [(&str, &str, u64); 3] = [
        ("a header row alone", "cognito:username,email\n", 0),
        (
            "a header row and one user",
            "cognito:username,email\nalice,alice@example.com\n",
            1,
        ),
        (
            "a header row and three users",
            "cognito:username,email\na,a@example.com\nb,b@example.com\nc,c@example.com\n",
            3,
        ),
    ];

    for (case, file, users) in rows {
        let created = ok(
            &router,
            "CreateUserImportJob",
            &json!({
                "UserPoolId": user_pool_id,
                "JobName": format!("upload-{users}"),
                "CloudWatchLogsRoleArn": IMPORT_ROLE,
            }),
        )
        .await;
        let job = &created["UserImportJob"];
        let job_id = job["JobId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a minted job id, got {job}"))
            .to_string();
        let url = job["PreSignedUrl"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a created job publishes its target: {job}"))
            .to_string();

        // The ANONYMOUS `PUT` a client writes a pre-signed target with: no
        // credential of its own and no `X-Amz-Target`, only the locator this
        // service handed out, query parameters and all, plus the header the
        // signature binds into itself.
        let request = http::Request::builder()
            .method("PUT")
            .uri(locator_target(case, &url))
            .header("host", ENDPOINT_HOST)
            .header("content-type", "text/csv")
            .header(ENCRYPTION_HEADER.0, ENCRYPTION_HEADER.1)
            .body(Bytes::from(file))
            .expect("the request is well formed");
        let response = router.dispatch(request).await;
        assert_eq!(
            response.status().as_u16(),
            200,
            "case {case:?}: the pre-signed target must accept the CSV, got {:?}",
            String::from_utf8_lossy(response.body())
        );

        // The file really reached the job: it is what the import then reads, so
        // the start the empty-handed job is refused now succeeds.
        let (status, payload) = call(
            &router,
            Some(ENDPOINT_HOST),
            "StartUserImportJob",
            &json!({ "UserPoolId": user_pool_id, "JobId": job_id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a job whose file arrived can be started, got {status} with {payload}"
        );
    }
}

// ---------------------------------------------------------------------------
// The target is a CREDENTIAL: the emulator verifies it before storing anything
// ---------------------------------------------------------------------------

/// The base URL the authenticating router of the test below publishes and signs for; its
/// host is what the presigned signature covers.
const SIGNED_BASE: &str = "https://cognito-idp-presigned.invalid";

/// The signing name this service verifies a request under (OPERATIONS.md, "Wire protocol").
const SIGNING_NAME: &str = "cognito-idp";

/// The Region the suite's signed calls are made in.
const REGION: &str = "us-east-1";

/// The keys this emulator process publishes, which a caller signs with and the emulator
/// verifies against.
fn published_keys() -> (String, String) {
    let keys = ::emulator_server::request_authentication::SigV4Authenticator::for_this_process();
    (keys.access_key_id.clone(), keys.secret_access_key.clone())
}

/// One emulator that VERIFIES every request signature, publishing [`SIGNED_BASE`].
///
/// `pub(crate)`: the suite that pins the ENVELOPE a refusal of this plane is answered in
/// (`crate::user_import_csv_refusal_envelope`) drives the same authenticating emulator, so
/// both read one setup rather than two that could drift.
pub(crate) fn authenticating_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(true);
    router.set_url_base(
        smithy_server_runtime::EndpointUrl::parse(SIGNED_BASE).expect("the base URL parses"),
    );
    router.register_service(cognito_idp::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        engine,
    ));
    router
}

/// One control-plane call, SigV4-signed with the emulator's published keys by the
/// workspace's own signer, so the authenticating router serves it.
///
/// Signed for [`REGION`]; [`signed_call_in`] is the same call signed for another Region.
pub(crate) async fn signed_call(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    signed_call_in(router, REGION, operation, body).await
}

/// The same call, signed for `region`: the Region a request is signed for is the Region its
/// resources — the import bucket among them — belong to, so a suite that drives more than one
/// Region signs each call for the Region it is about.
pub(crate) async fn signed_call_in(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let mut request = http::Request::builder()
        .method("POST")
        .uri(format!("{SIGNED_BASE}/"))
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("AWSCognitoIdentityProviderService.{operation}"),
        )
        .body(body.to_string().into_bytes())
        .expect("the request is well formed");
    let (key_id, secret) = published_keys();
    ::service_common::in_process_sigv4::sign_in_process_request_as(
        &mut request,
        SIGNING_NAME,
        region,
        &key_id,
        &secret,
    )
    .await
    .expect("the test request must sign");
    let (parts, body) = request.into_parts();
    let response = router
        .dispatch(http::Request::from_parts(parts, Bytes::from(body)))
        .await;
    let status = response.status().as_u16();
    let payload = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, payload)
}

/// Follow `url` with a `PUT` of `file`, the way a client follows a pre-signed address: at
/// the address it names, carrying `headers` and no credential of its own beyond the
/// presigned query the URL already holds.
///
/// The status and the body as text, for a row that asserts only those; [`put`] is the same
/// write with the whole answer a client reads.
async fn follow(
    router: &MultiServiceRouter,
    url: &str,
    file: &str,
    headers: &[(&str, &str)],
) -> (u16, String) {
    let answer = put(router, url, headers, file.as_bytes().to_vec()).await;
    (answer.status, answer.text())
}

/// Whether the job `job_id` of `user_pool_id` holds a file to import, read through the
/// operation that reads one: a start succeeds only for a job whose file arrived.
pub(crate) async fn can_start(
    router: &MultiServiceRouter,
    user_pool_id: &str,
    job_id: &str,
) -> bool {
    can_start_in(router, REGION, user_pool_id, job_id).await.0
}

/// The same question, asked in `region`, with the answer the start gave beside it: a start
/// reads the file through the Region it is signed for, so the job of a Region is asked about
/// there.
pub(crate) async fn can_start_in(
    router: &MultiServiceRouter,
    region: &str,
    user_pool_id: &str,
    job_id: &str,
) -> (bool, Value) {
    let (status, payload) = signed_call_in(
        router,
        region,
        "StartUserImportJob",
        &json!({ "UserPoolId": user_pool_id, "JobId": job_id }),
    )
    .await;
    (status == 200, payload)
}

/// One import job of the suite below, with the upload target its create published.
pub(crate) struct Target {
    pub(crate) job_id: String,
    pub(crate) url: String,
}

impl Target {
    /// The locator split where a client splits it: the address a write is sent to, and the
    /// presigned query that is its credential.
    pub(crate) fn parts(&self, case: &str) -> (String, String) {
        let (path, query) = self.url.split_once('?').unwrap_or_else(|| {
            panic!(
                "case {case:?}: the published target carries a presigned query, got {}",
                self.url
            )
        });
        (path.to_string(), query.to_string())
    }
}

/// Create a pool in `region` through the signed control plane and answer its minted
/// `UserPoolId`.
///
/// [`signed_pool`] is the same create in [`REGION`].
pub(crate) async fn signed_pool_in(
    router: &MultiServiceRouter,
    region: &str,
    name: &str,
) -> String {
    let (status, created) =
        signed_call_in(router, region, "CreateUserPool", &json!({ "PoolName": name })).await;
    assert_eq!(
        status, 200,
        "the pool {name:?} must be created, got {status} with {created}"
    );
    created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("the pool {name:?} carries a minted id, got {created}"))
        .to_string()
}

/// Create a pool in [`REGION`] through the signed control plane and answer its minted
/// `UserPoolId`.
pub(crate) async fn signed_pool(router: &MultiServiceRouter, name: &str) -> String {
    signed_pool_in(router, REGION, name).await
}

/// Create one import job of `user_pool_id` and answer the target its create published.
///
/// Each row of the suite below gets its OWN job through this, so what one write earns rests
/// on a job and a locator nothing else in the test has touched.
pub(crate) async fn signed_job(router: &MultiServiceRouter, user_pool_id: &str, name: &str) -> Target {
    signed_job_in(router, REGION, user_pool_id, name).await
}

/// The same job, created in `region`, so the address it publishes is signed for that Region's
/// own import bucket.
pub(crate) async fn signed_job_in(
    router: &MultiServiceRouter,
    region: &str,
    user_pool_id: &str,
    name: &str,
) -> Target {
    let (status, created) = signed_call_in(
        router,
        region,
        "CreateUserImportJob",
        &json!({
            "UserPoolId": user_pool_id,
            "JobName": name,
            "CloudWatchLogsRoleArn": IMPORT_ROLE,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "job {name:?}: the create must be served, got {status} with {created}"
    );
    let job = &created["UserImportJob"];
    Target {
        job_id: job["JobId"]
            .as_str()
            .unwrap_or_else(|| panic!("job {name:?}: a minted job id, got {job}"))
            .to_string(),
        url: job["PreSignedUrl"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("job {name:?}: a created job publishes its target, got {job}")
            })
            .to_string(),
    }
}

// ---------------------------------------------------------------------------
// The ANSWER a write to a published upload target earns, read as a client reads one
// ---------------------------------------------------------------------------

/// The media type an object store's REST error document travels in.
pub(crate) const XML_MEDIA_TYPE: &str = "application/xml";

/// The header such a store names the request a response answers in.
pub(crate) const REQUEST_ID_HEADER: &str = "x-amz-request-id";

/// The header a response reports the server-side encryption of what it stored in
/// (`ServerSideEncryption: {httpHeader: "x-amz-server-side-encryption"}` in the Amazon S3
/// model). A REFUSED write may never report it: nothing was stored, so nothing was encrypted.
pub(crate) const ENCRYPTION_RESPONSE_HEADER: &str = "x-amz-server-side-encryption";

/// The header it reports the Amazon Web Services KMS key that encryption named in
/// (`SSEKMSKeyId: {httpHeader: "x-amz-server-side-encryption-aws-kms-key-id"}`, same model).
pub(crate) const KEY_ID_RESPONSE_HEADER: &str = "x-amz-server-side-encryption-aws-kms-key-id";

/// One answer the upload plane gave, read the way a client following the address reads one.
pub(crate) struct Answer {
    pub(crate) status: u16,
    pub(crate) body: Vec<u8>,
    pub(crate) content_type: Option<String>,
    pub(crate) request_id: Option<String>,
    pub(crate) encryption: Option<String>,
    pub(crate) key_id: Option<String>,
}

impl Answer {
    /// The body as text, for a message that states what was answered.
    pub(crate) fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
}

/// `PUT` `file` to `address`, carrying `headers` and nothing else of its own — the anonymous
/// write a client makes to a pre-signed address, whose presigned query IS its credential.
///
/// The ONE write path of this crate's upload-plane suites, so what each of them sends is the
/// same request a client sends.
pub(crate) async fn put(
    router: &MultiServiceRouter,
    address: &str,
    headers: &[(&str, &str)],
    file: Vec<u8>,
) -> Answer {
    let authority = address
        .split_once("://")
        .and_then(|(_, rest)| rest.split('/').next())
        .unwrap_or_default()
        .to_string();
    let mut request = http::Request::builder()
        .method("PUT")
        .uri(address)
        .header("host", authority);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = request
        .body(Bytes::from(file))
        .expect("the request is well formed");
    let response = router.dispatch(request).await;
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    };
    Answer {
        status: response.status().as_u16(),
        content_type: header("content-type"),
        request_id: header(REQUEST_ID_HEADER),
        encryption: header(ENCRYPTION_RESPONSE_HEADER),
        key_id: header(KEY_ID_RESPONSE_HEADER),
        body: response.body().to_vec(),
    }
}

/// The `<Code>` and `<Message>` of the REST error document `answer` carries, with the
/// document read through this tree's one reading of an XML document.
///
/// Every assertion about the FORM of the document is made here, because the form is what a
/// client's classification of the failure rests on: the very first byte is `<` (a body that is
/// not XML at all is exactly what a client's parse fails on), the root element is `<Error>`,
/// the document names the request it answers under the id the response header carries, and a
/// refused write reports no encryption, nothing having been stored.
pub(crate) fn store_error(case: &str, answer: &Answer) -> (String, String) {
    assert_eq!(
        answer.body.first().copied(),
        Some(b'<'),
        "case {case:?}: the refusal must be an XML document, got {:?}",
        answer.text()
    );
    assert!(
        ::serde_json::from_slice::<Value>(&answer.body).is_err(),
        "case {case:?}: the refusal must not be a JSON body, got {:?}",
        answer.text()
    );
    assert_eq!(
        answer.content_type.as_deref(),
        Some(XML_MEDIA_TYPE),
        "case {case:?}: expected the {XML_MEDIA_TYPE} media type, got {:?}",
        answer.content_type
    );
    assert_eq!(
        answer.encryption, None,
        "case {case:?}: a refused write stores nothing, so it reports no encryption, got {:?}",
        answer.encryption
    );
    let root = ::service_common::xml_document::read(&answer.body)
        .unwrap_or_else(|error| panic!("case {case:?}: {error}, reading {:?}", answer.text()));
    assert_eq!(
        root.name, "Error",
        "case {case:?}: expected the <Error> root an S3 REST error document carries, got <{}> \
         in {:?}",
        root.name,
        answer.text()
    );
    let request_id = root
        .text_of("RequestId")
        .unwrap_or_else(|| panic!("case {case:?}: the document names its request, got {root:?}"));
    assert!(
        !request_id.is_empty() && answer.request_id.as_deref() == Some(request_id),
        "case {case:?}: expected the {REQUEST_ID_HEADER} header to mirror the <RequestId> \
         {request_id:?}, got {:?}",
        answer.request_id
    );
    let code = root
        .text_of("Code")
        .unwrap_or_else(|| panic!("case {case:?}: the document carries a <Code>, got {root:?}"));
    let message = root
        .text_of("Message")
        .unwrap_or_else(|| panic!("case {case:?}: the document carries a <Message>, got {root:?}"));
    (code.to_string(), message.to_string())
}

/// What a write presents on a job's upload path INSTEAD of the signature the service
/// published for it.
enum Presented {
    /// Nothing at all: the path alone, with no presigned query.
    NoSignature,
    /// The published query with one hexadecimal digit of its signature changed.
    AlteredSignature,
    /// The whole presigned query of ANOTHER target, put on this job's path.
    AnotherTargetsQuery,
    /// The published address exactly as it was handed out, written WITHOUT the header its
    /// signature binds: a request the published signature was not made over.
    WithoutTheSignedHeader,
}

impl Presented {
    /// The address such a write is sent to, for the job `target`, with `donor` as the other
    /// published target whose credential may be borrowed.
    fn address(&self, case: &str, target: &Target, donor: &Target) -> String {
        let (path, query) = target.parts(case);
        match self {
            Self::NoSignature => path,
            Self::AlteredSignature => format!("{path}?{}", altered_signature(&query)),
            Self::AnotherTargetsQuery => {
                let (_, donor_query) = donor.parts(case);
                format!("{path}?{donor_query}")
            }
            Self::WithoutTheSignedHeader => target.url.clone(),
        }
    }

    /// The headers such a write carries: the ones the published address binds, except where
    /// the row is about leaving one of them out.
    fn headers(&self) -> Vec<(&'static str, &'static str)> {
        match self {
            Self::WithoutTheSignedHeader => Vec::new(),
            _ => vec![ENCRYPTION_HEADER],
        }
    }
}

/// `query` with one hexadecimal digit of its `X-Amz-Signature` changed — to a DIFFERENT
/// digit than the published signature carries there, whichever digit that is, so what the
/// write presents is a signature of nothing rather than the one that was handed out:
/// writing `0` over a digit that is already `0` would leave the address exactly as it was
/// minted, and the emulator would be right to honour it.
pub(crate) fn altered_signature(query: &str) -> String {
    query
        .split('&')
        .map(|field| match field.strip_prefix("X-Amz-Signature=") {
            Some(value) => {
                // Split on a CHARACTER boundary, so the helper is total whatever the
                // query carries rather than only for the hexadecimal a signature is.
                let mut digits = value.chars();
                let altered = match digits.next() {
                    Some('0') => format!("1{}", digits.as_str()),
                    Some(_) => format!("0{}", digits.as_str()),
                    None => "0".to_string(),
                };
                format!("X-Amz-Signature={altered}")
            }
            None => field.to_string(),
        })
        .collect::<Vec<String>>()
        .join("&")
}

/// The published upload target is itself the CREDENTIAL for the write it admits, so an
/// emulator that verifies request signatures honours the address it minted and refuses a
/// write that presents no signature of that address — which is what keeps the file this
/// job will import from being written by anyone who can reach the port.
///
/// Every verdict asserted here is decided by the ADDRESS presented and by the state of the
/// job that address names, so each row writes to a job of its OWN. The question "did this
/// write reach the job?" is put through `StartUserImportJob`, the operation that reads the
/// uploaded file — which therefore CONSUMES it and moves the job off `Created` onto the
/// statuses the clock owes a started import. Asking it repeatedly about one shared job
/// would leave each row's answer resting on how far that job had already been moved, and so
/// on how long the host took to get there, rather than on the write the row made. The last
/// two assertions pin that independence directly: the same addresses are presented a second
/// time, after a start has moved a job on, and earn exactly what they earned first.
#[tokio::test]
async fn only_a_write_presenting_the_published_signature_reaches_the_job() {
    let router = authenticating_router();
    let (status, created_pool) =
        signed_call(&router, "CreateUserPool", &json!({ "PoolName": "signed-pool" })).await;
    assert_eq!(
        status, 200,
        "a signed control call must be served, got {status} with {created_pool}"
    );
    let user_pool_id = created_pool["UserPool"]["Id"]
        .as_str()
        .expect("a minted pool id")
        .to_string();
    let file = "cognito:username,email\nalice,alice@example.com\n";

    // The target whose credential a row borrows, on a job nothing ever writes to: it is
    // also the job that proves a write to one target leaves every other empty-handed.
    let donor = signed_job(&router, &user_pool_id, "signed-job-donor").await;

    // The rows differ along what the write presents: nothing of the signature at all, a
    // signature altered in flight, the signature of ANOTHER target put on this job's path,
    // and the published address followed without the header its signature binds. None of
    // them may store a byte.
    let rows: [(&str, Presented); 4] = [
        (
            "a write presenting no signature at all",
            Presented::NoSignature,
        ),
        (
            "a write whose signature was altered in flight",
            Presented::AlteredSignature,
        ),
        (
            "a write presenting another target's signature",
            Presented::AnotherTargetsQuery,
        ),
        (
            "a write omitting the header the published signature binds",
            Presented::WithoutTheSignedHeader,
        ),
    ];
    /// One refused write, kept so the same address can be presented again once the clock has
    /// moved another job on.
    struct Refused {
        case: &'static str,
        address: String,
        headers: Vec<(&'static str, &'static str)>,
        status: u16,
    }
    let mut refusals: Vec<Refused> = Vec::new();
    for (index, (case, presented)) in rows.into_iter().enumerate() {
        let target = signed_job(&router, &user_pool_id, &format!("signed-job-{index}")).await;
        let address = presented.address(case, &target, &donor);
        let headers = presented.headers();
        let (status, body) = follow(&router, &address, file, &headers).await;
        assert!(
            (400..500).contains(&status),
            "case {case:?}: the emulator must refuse it, got {status} with {body}"
        );
        assert!(
            !can_start(&router, &user_pool_id, &target.job_id).await,
            "case {case:?}: a refused write must leave the job with nothing to import"
        );
        refusals.push(Refused {
            case,
            address,
            headers,
            status,
        });
    }

    // The address as it was handed out is honoured, and the file it carried is the one the
    // job then imports.
    let honoured = signed_job(&router, &user_pool_id, "signed-job-honoured").await;
    let (status, body) = follow(&router, &honoured.url, file, &[ENCRYPTION_HEADER]).await;
    assert_eq!(
        status, 200,
        "the published target must accept the write it was minted for, got {status} with {body}"
    );
    assert!(
        can_start(&router, &user_pool_id, &honoured.job_id).await,
        "the job whose file arrived must be startable"
    );
    // The write reached the job the ADDRESS named and no other.
    assert!(
        !can_start(&router, &user_pool_id, &donor.job_id).await,
        "a write to one target must leave the other job with nothing to import"
    );

    // The verdict is the ADDRESS's, not the clock's. The start above has moved the honoured
    // job onto whichever of the statuses the clock owes a started import it has reached by
    // now, and the very same address is still honoured; and each refused address, presented
    // again, is refused with exactly the status it was refused with the first time.
    let (again, body) = follow(&router, &honoured.url, file, &[ENCRYPTION_HEADER]).await;
    assert_eq!(
        again, 200,
        "the published target stays honoured however far the clock has moved its job, \
         got {again} with {body}"
    );
    for refused in refusals {
        let Refused {
            case,
            address,
            headers,
            status: first,
        } = refused;
        let (again, body) = follow(&router, &address, file, &headers).await;
        assert_eq!(
            again, first,
            "case {case:?}: the same address must earn the same refusal as before, \
             got {again} with {body} where {first} was answered first"
        );
    }
}
