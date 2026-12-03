// SPDX-License-Identifier: CC0-1.0

//! A SNOMED CT inference job's analysis lands in this emulator's own Amazon S3 only when the
//! data-access role its submission names is one this emulator's own IAM lets Amazon
//! Comprehend Medical assume.
//!
//! RULE: `StartSNOMEDCTInferenceJob$DataAccessRoleArn` is "the ARN of the IAM role that
//! grants Amazon Comprehend Medical read access to your input data"
//! (`smithy_query(query="operation",operation="StartSNOMEDCTInferenceJob")`), so the role is
//! resolved against the account's own IAM records BEFORE a `JobId` is minted: a role this
//! account holds nothing under, or one whose trust policy admits another service, backs no
//! job at all — the submission is refused with the modelled client error, nothing is
//! recorded, and the listing of the family stays as it was. A role whose trust policy admits
//! this service's principal runs its job, which reads the submitted documents out of the
//! account's object storage and writes the ontology-linked analysis back.
//!
//! This suite lives here rather than in the service's own crate because the rule only holds
//! with THREE services on one engine: the trust document is IAM's own record, read over the
//! emulator's in-process callback, and the run reads and writes the object store the same
//! way. That is the shape a client meets on the assembled emulator, and the refusals are
//! grounded in what IAM ANSWERED, so nothing but a real IAM beside the service produces
//! them. What a started job's run writes, and how its id resolves, is the owning crate's own
//! suite
//! (`services/service-com-amazonaws-comprehendmedical-comprehendmedical-20181030/tests/all/snomedct_inference.rs`).
//!
//! The rows span what the rule generalises over: a role trusting this service, a role
//! trusting another service, and a role name IAM holds nothing under.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery form-body encoder and the XML reader this suite needs are the ones
// `all/query_wire.rs` owns for this whole test crate, so neither codec is written again
// here.
use crate::query_wire::{element, form_encode};

/// The Region every call here is signed for, which is the Region the service resolves IAM
/// and the object store in.
const REGION: &str = "us-east-1";

/// The `X-Amz-Target` prefix of this service's wire protocol (awsJson1_1, `POST /`).
const TARGET_PREFIX: &str = "ComprehendMedical_20181030";

/// The service principal a data-access role has to admit for a job of this service to run
/// under it.
const SERVICE_PRINCIPAL: &str = "comprehendmedical.amazonaws.com";

/// A service principal that is NOT this service, for the role no job of this service may run
/// under.
const OTHER_PRINCIPAL: &str = "lambda.amazonaws.com";

/// What a submission is refused with when this account's IAM answers that the role it names
/// cannot be assumed by this service: fixed text, pointing at the trust policy an
/// asynchronous job's role needs rather than at the value the request carried.
const ROLE_NOT_TRUSTED: &str =
    "The provided IAM role does not trust Comprehend Medical service principle. See: \
     https://docs.aws.amazon.com/comprehend-medical/latest/dev/textanalysis-batchapi.html#batch-iam";

/// The bucket the documents are staged in and the output written to.
const BUCKET: &str = "snomedct-role-documents";

/// The statuses the model's `JobStatus` enum calls finished, for the poll below.
const TERMINAL_STATUSES: &[&str] = &["COMPLETED", "PARTIAL_SUCCESS", "FAILED", "STOPPED"];

/// How long a poll waits for a job to finish before the test concludes it is wedged.
/// Deliberately generous: the job's own spans are fractions of a second, and this bound is
/// here so a stuck run fails the test instead of hanging it.
const POLL_BUDGET: Duration = Duration::from_secs(60);

/// How long a poll waits between two looks at one job.
const POLL_STEP: Duration = Duration::from_millis(50);

/// Amazon S3, IAM and Amazon Comprehend Medical over ONE shared engine, as
/// `router/src/lib.rs` mounts them — so the service's in-process callback reaches this very
/// object store and this very IAM.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_comprehendmedical_comprehendmedical_20181030::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// A SigV4 `Authorization` header scoped to `service` in [`REGION`], which is what routes
/// the request and what a service reads the caller's Region from.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

/// One raw request to the emulator's Amazon S3 front door: path-style, so the bucket and
/// key live in the URI and the body is the object's own bytes.
async fn s3(router: &MultiServiceRouter, method: &str, path: &str, body: &[u8]) -> (u16, String) {
    let request = http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", authorization("s3"))
        .header("content-type", "text/plain")
        .body(Bytes::copy_from_slice(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (
        status,
        String::from_utf8_lossy(response.into_body().as_ref()).to_string(),
    )
}

/// One awsQuery call to IAM: `POST /` with the parameters in the form body.
async fn iam(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-08");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", "iam.amazonaws.com")
        .header("authorization", authorization("iam"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (
        status,
        String::from_utf8_lossy(response.into_body().as_ref()).to_string(),
    )
}

/// One call to Amazon Comprehend Medical over the wire it speaks.
async fn comprehend_medical(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("comprehendmedical.{REGION}.amazonaws.com"))
        .header("authorization", authorization("comprehendmedical"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{TARGET_PREFIX}.{operation}"))
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the test body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed: Value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// Create `role_name` with a trust policy admitting `principal`, through IAM's own
/// `CreateRole`, and answer the ARN IAM reports for it — the value a client then passes.
async fn given_role(router: &MultiServiceRouter, role_name: &str, principal: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": principal},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let (status, body) = iam(
        router,
        "CreateRole",
        &[
            ("RoleName", role_name),
            ("AssumeRolePolicyDocument", &trust),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: the role {role_name:?} must be created, got {status} with {body:?}"
    );
    let permissions = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": ["s3:GetObject", "s3:ListBucket", "s3:PutObject"],
            "Resource": "*",
        }],
    })
    .to_string();
    let (status, body) = iam(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", role_name),
            ("PolicyName", "batch-documents"),
            ("PolicyDocument", &permissions),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: the role policy of {role_name:?} must be written, got {status} with {body:?}"
    );
    // `GetRole`, which is where a client reads the ARN it then passes.
    let (status, document) = iam(router, "GetRole", &[("RoleName", role_name)]).await;
    assert_eq!(
        status, 200,
        "setup: the role {role_name:?} must be readable, got {status} with {document:?}"
    );
    element(&document, "Arn")
}

/// A start body carrying everything the model requires — `InputDataConfig`,
/// `OutputDataConfig`, `DataAccessRoleArn` and `LanguageCode`.
fn start_body(role_arn: &str, job_name: &str) -> Value {
    json!({
        "InputDataConfig": {"S3Bucket": BUCKET, "S3Key": "input/"},
        "OutputDataConfig": {"S3Bucket": BUCKET, "S3Key": "output/"},
        "DataAccessRoleArn": role_arn,
        "LanguageCode": "en",
        "JobName": job_name,
    })
}

/// Every `JobId` the family's listing reports, which is what says whether a submission was
/// recorded at all.
async fn listed_job_ids(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let (status, answer) =
        comprehend_medical(router, "ListSNOMEDCTInferenceJobs", &json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the listing must be answered, got {status} with {answer}"
    );
    answer["ComprehendMedicalAsyncJobPropertiesList"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|job| job["JobId"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// Look at the job until it reports a terminal status, or the budget passes.
///
/// Waits for the CONDITION rather than for a span: the job finishes when the clock owes it
/// its terminal status, and the loop simply looks again until it does.
async fn poll_until_terminal(router: &MultiServiceRouter, case: &str, job_id: &str) -> Value {
    let started = Instant::now();
    loop {
        let (status, answer) = comprehend_medical(
            router,
            "DescribeSNOMEDCTInferenceJob",
            &json!({"JobId": job_id}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: describing {job_id} must be answered, got {status} with {answer}"
        );
        let properties = answer["ComprehendMedicalAsyncJobProperties"].clone();
        let reported = properties["JobStatus"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if TERMINAL_STATUSES.contains(&reported.as_str()) {
            return properties;
        }
        assert!(
            started.elapsed() < POLL_BUDGET,
            "case {case:?}: the job never reached a terminal status, last seen {reported:?} in \
             {properties}"
        );
        std::thread::sleep(POLL_STEP);
    }
}

/// One row of the role table: which role a submission names, and whether a job runs under
/// it.
struct RoleCase {
    case: &'static str,
    /// The role IAM holds, with the principal its trust policy admits — `None` for a row
    /// whose submission names a role IAM holds nothing under.
    held: Option<(&'static str, &'static str)>,
    /// The role name the submission passes, which for the unheld row is a name IAM has no
    /// record of.
    submitted: &'static str,
    runs: bool,
}

/// A submission's data-access role is resolved against this account's own IAM BEFORE a
/// `JobId` is minted: only a role whose trust policy admits this service's principal backs a
/// job, and a submission naming any other role is refused with the modelled client error,
/// recording nothing.
#[tokio::test]
async fn a_snomedct_submission_runs_only_under_a_role_iam_lets_this_service_assume() {
    let rows = [
        RoleCase {
            case: "a role whose trust policy admits this service",
            held: Some(("snomedct-trusted-role", SERVICE_PRINCIPAL)),
            submitted: "snomedct-trusted-role",
            runs: true,
        },
        RoleCase {
            case: "a role whose trust policy admits another service",
            held: Some(("snomedct-other-role", OTHER_PRINCIPAL)),
            submitted: "snomedct-other-role",
            runs: false,
        },
        RoleCase {
            case: "a role name this account holds nothing under",
            held: None,
            submitted: "snomedct-absent-role",
            runs: false,
        },
    ];

    let router = emulator();
    let (status, body) = s3(&router, "PUT", &format!("/{BUCKET}"), &[]).await;
    assert_eq!(
        status, 200,
        "setup: the bucket {BUCKET:?} must be created, got {status} with {body:?}"
    );
    let (status, body) = s3(
        &router,
        "PUT",
        &format!("/{BUCKET}/input/note.txt"),
        b"The patient has known hypertension and reports chest pain.",
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: the input document must be written, got {status} with {body:?}"
    );

    let mut started = Vec::new();
    for row in &rows {
        let case = row.case;
        let role_arn = match row.held {
            Some((role_name, principal)) => given_role(&router, role_name, principal).await,
            // A well-formed ARN of this account naming a role IAM has no record of: the
            // value fits the modelled shape, so what refuses it is IAM's answer, not the
            // request walk.
            None => format!(
                "arn:aws:iam::{}:role/{}",
                ::emulator_server::emulator_account_id(),
                row.submitted
            ),
        };
        let before = listed_job_ids(&router, case).await;
        let (status, answer) = comprehend_medical(
            &router,
            "StartSNOMEDCTInferenceJob",
            &start_body(&role_arn, case),
        )
        .await;

        if !row.runs {
            assert_eq!(
                status, 400,
                "case {case:?}: a role this service cannot assume backs no job, got {status} \
                 with {answer}"
            );
            assert_eq!(
                answer["__type"].as_str(),
                Some("InvalidRequestException"),
                "case {case:?}: expected the modelled client error, got {answer}"
            );
            assert_eq!(
                answer["Message"].as_str(),
                Some(ROLE_NOT_TRUSTED),
                "case {case:?}: expected {ROLE_NOT_TRUSTED:?}, got {answer}"
            );
            assert!(
                answer["JobId"].is_null(),
                "case {case:?}: a refused submission mints no JobId, got {answer}"
            );
            let after = listed_job_ids(&router, case).await;
            assert_eq!(
                after, before,
                "case {case:?}: a refused submission records nothing, got {after:?}"
            );
            continue;
        }

        assert_eq!(
            status, 200,
            "case {case:?}: a role this service may assume starts a job, got {status} with \
             {answer}"
        );
        let job_id = answer["JobId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a JobId, got {answer}"))
            .to_string();
        let properties = poll_until_terminal(&router, case, &job_id).await;
        assert_eq!(
            properties["JobStatus"].as_str(),
            Some("COMPLETED"),
            "case {case:?}: the job runs under the role it named, got {properties}"
        );
        assert_eq!(
            properties["DataAccessRoleArn"].as_str(),
            Some(role_arn.as_str()),
            "case {case:?}: the job reports the role it ran as, got {properties}"
        );
        // The run really wrote its output where the submission said: the manifest the job
        // reports is an object a client can read back out of the object store.
        let manifest = properties["ManifestFilePath"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a completed job reports a manifest, got {properties}"));
        let key = manifest
            .strip_prefix(&format!("s3://{BUCKET}/"))
            .unwrap_or_else(|| panic!("case {case:?}: the manifest lives in {BUCKET:?}, got {manifest:?}"));
        let (status, written) = s3(&router, "GET", &format!("/{BUCKET}/{key}"), &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the reported manifest must be readable, got {status} with {written:?}"
        );
        started.push(job_id);
    }

    // Exactly the submissions IAM answered for are the jobs the family holds.
    let listed = listed_job_ids(&router, "the whole table").await;
    assert_eq!(
        listed, started,
        "expected only the submissions IAM answered for to be recorded, got {listed:?}"
    );
}
