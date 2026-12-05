// SPDX-License-Identifier: CC0-1.0

//! What `StartExportTask` answers about the EXPORT ROLE's grant on the destination bucket,
//! on a router that VERIFIES request signatures — the configuration the emulator serves
//! traffic in.
//!
//! RULE: Amazon RDS decides whether a snapshot export may run by judging the role
//! `IamRoleArn` names for each call the export makes on the destination `S3BucketName`
//! names, against every identity policy IAM holds for that role (inline and attached
//! alike), in the order the export makes those calls — the bucket-location read first
//! ("include the following required actions ... s3:GetBucketLocation",
//! `StartExportTask$IamRoleArn`). A role no policy allows that call to THAT bucket is
//! refused on the start call with the modelled `IamRoleMissingPermissionsFault` (HTTP 400,
//! awsQueryError code `IamRoleMissingPermissions`) naming the call that failed, nothing is
//! written under the export's prefix and no task is recorded; a role granted those calls on
//! the bucket named is accepted, and the task it started is the one `DescribeExportTasks`
//! reports and whose objects the destination really holds.
//!
//! What this suite adds beside `rds_s3_export_destination_grant_sets.rs`, which pins the
//! policy sets and the key spellings with request authentication OFF, is the axis that suite
//! cannot see: this decision is taken by Amazon RDS asking IAM, AWS KMS and Amazon S3
//! THROUGH THE EMULATOR'S OWN CALLBACK, and those in-process calls are signed with this
//! process's keys. A router that verifies every signature is how the emulator is served, so
//! a refusal that rests on what IAM answered has to be reached there too — on a router that
//! does not verify, a probe whose answer never arrives looks exactly like a role that is
//! granted everything, and the export would be accepted. Every call below — Amazon RDS's,
//! IAM's, AWS KMS's and Amazon S3's — carries the signature this process's keys produce, and
//! the objects a refused export must not have written are read through Amazon S3's own
//! `ListObjectsV2`.
//!
//! The rows span what the rule generalises over: WHERE the role's grant lives (an inline
//! policy, an attached managed policy, no policy at all) and WHICH destination the request
//! names (another bucket that exists, and the one the role is granted on), with the granted
//! export as the control that must be ACCEPTED and must really write its objects.
//!
//! Assembling the whole router costs stack (see `boot_serve.rs`), so it is built — and the
//! requests driven — on an explicitly sized thread. The fixture is this suite's own rather
//! than `rds_s3_export_destination_grant_sets.rs`'s, because every call here has to be SIGNED:
//! that suite's `dispatch` writes an unverified `authorization` header and could not reach an
//! authenticating router at all, and the two suites keep their own tables so neither has to
//! carry a flag deciding whether its answers mean anything.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use aws_credential_types::Credentials;
use aws_emulator_router::{build_router, InMemoryEngine};
use aws_sigv4::http_request::{sign, SignableBody, SignableRequest, SigningSettings};
use aws_sigv4::sign::v4::SigningParams;
use bytes::Bytes;
use serde_json::Value;
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::{element, elements, form_encode, opt_element, path_encode};

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The Region every call below is signed for and addressed in.
const REGION: &str = "us-west-2";

/// The destination the export role is granted the export's calls on.
const GRANTED_BUCKET: &str = "rds-export-signed-granted";

/// A destination that EXISTS and that no role below is granted anything on.
const OTHER_BUCKET: &str = "rds-export-signed-elsewhere";

/// The DB instance whose snapshot every export below reads.
const INSTANCE: &str = "rds-export-signed-instance";

/// The snapshot of [`INSTANCE`] that is every export's `SourceArn`.
const SNAPSHOT: &str = "rds-export-signed-snapshot";

/// The role carrying its grant in an INLINE policy.
const INLINE_ROLE: &str = "rds-export-signed-inline";

/// The role carrying the same grant through an ATTACHED managed policy.
const MANAGED_ROLE: &str = "rds-export-signed-managed";

/// A role IAM holds that carries no identity policy at all, so nothing allows it any call.
const BARE_ROLE: &str = "rds-export-signed-bare";

/// The S3 action an export's FIRST call on its destination is authorized by, which is the
/// call a refusal of that destination names ("s3:GetBucketLocation",
/// `StartExportTask$IamRoleArn`), spelled out here so the table pins the wording rather than
/// the code under test.
const BUCKET_LOCATION: &str = "s3:GetBucketLocation";

/// A trust policy that admits the export principal — the service that performs a snapshot
/// export ("Provide access to an Amazon S3 bucket using an IAM role", Exporting DB snapshot
/// data to Amazon S3).
const EXPORT_TRUST: &str = concat!(
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","#,
    r#""Principal":{"Service":"export.rds.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#
);

/// The master user the source DB instance is created with, and its password — test
/// credentials, and the only place in this suite they appear.
const MASTER_USER: &str = "signedadmin";
const MASTER_PASSWORD: &str = "signed-Secret-99";

/// How many times a wait looks again before it gives up. The transitions this control plane
/// owes are due on a sub-second clock, so this leaves generous room on a loaded machine while
/// never waiting on something that is not coming.
const POLL_LOOKS: usize = 300;

/// How long one look waits before the next. Inside a poll loop only: nothing here sleeps for
/// a state instead of looking for it.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// The credential every call below signs with: the pair this process publishes once request
/// authentication is on.
struct Signer {
    key_id: String,
    secret: String,
}

impl Signer {
    /// Sign `request` for `signing_name` in [`REGION`], in the `Authorization` header an SDK
    /// request carries.
    fn sign(
        &self,
        mut request: http::Request<Vec<u8>>,
        signing_name: &str,
    ) -> http::Request<Vec<u8>> {
        let identity = Credentials::new(&self.key_id, &self.secret, None, None, "test").into();
        let params = SigningParams::builder()
            .identity(&identity)
            .region(REGION)
            .name(signing_name)
            .time(SystemTime::now())
            .settings(SigningSettings::default())
            .build()
            .expect("the signing parameters are complete")
            .into();
        let (method, uri) = (request.method().to_string(), request.uri().to_string());
        let headers: Vec<(String, String)> = request
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_string(),
                    value.to_str().expect("a text header").to_string(),
                )
            })
            .collect();
        let signable = SignableRequest::new(
            &method,
            &uri,
            headers
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str())),
            SignableBody::Bytes(request.body()),
        )
        .expect("the request is signable");
        let (instructions, _) = sign(signable, &params)
            .expect("the request signs")
            .into_parts();
        instructions.apply_to_request_http1x(&mut request);
        request
    }
}

/// What one call answered.
struct Answer {
    status: u16,
    body: String,
}

impl Answer {
    /// Assert the call was served, and hand back its body.
    fn served(self, case: &str) -> String {
        assert_eq!(
            self.status, 200,
            "case {case:?}: the call must be served, got HTTP {} with {}",
            self.status, self.body
        );
        self.body
    }
}

/// One SIGNED call of `method` to the service `signing_name` at `path`, with `body`.
async fn dispatch(
    router: &MultiServiceRouter,
    signer: &Signer,
    signing_name: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: String,
) -> Answer {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", &host);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let built = builder
        .body(body.into_bytes())
        .expect("a well-formed request");
    let signed = signer.sign(built, signing_name);
    let (parts, payload) = signed.into_parts();
    let request = http::Request::from_parts(parts, Bytes::from(payload));
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        body: String::from_utf8_lossy(&body).to_string(),
    }
}

/// One awsQuery call to the service `signing_name`, as an SDK client sends one.
async fn query(
    router: &MultiServiceRouter,
    signer: &Signer,
    signing_name: &str,
    version: &str,
    action: &str,
    params: &[(&str, String)],
) -> Answer {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in params {
        body.push('&');
        body.push_str(name);
        body.push('=');
        body.push_str(&form_encode(value));
    }
    dispatch(
        router,
        signer,
        signing_name,
        "POST",
        "/",
        &[("content-type", "application/x-www-form-urlencoded")],
        body,
    )
    .await
}

/// One awsQuery call to Amazon RDS.
async fn rds(
    router: &MultiServiceRouter,
    signer: &Signer,
    action: &str,
    params: &[(&str, String)],
) -> Answer {
    query(router, signer, "rds", "2014-10-31", action, params).await
}

/// One awsQuery call to IAM.
async fn iam(
    router: &MultiServiceRouter,
    signer: &Signer,
    action: &str,
    params: &[(&str, String)],
) -> Answer {
    query(router, signer, "iam", "2010-05-08", action, params).await
}

/// One JSON call to AWS KMS.
async fn kms(router: &MultiServiceRouter, signer: &Signer, target: &str, body: Value) -> Answer {
    dispatch(
        router,
        signer,
        "kms",
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.1"),
            ("x-amz-target", &format!("TrentService.{target}")),
        ],
        body.to_string(),
    )
    .await
}

/// The object keys Amazon S3 itself reports under `prefix` in `bucket`.
async fn listed_keys(
    router: &MultiServiceRouter,
    signer: &Signer,
    case: &str,
    bucket: &str,
    prefix: &str,
) -> Vec<String> {
    let listed = dispatch(
        router,
        signer,
        "s3",
        "GET",
        &format!(
            "/{}?list-type=2&prefix={}",
            path_encode(bucket),
            form_encode(prefix)
        ),
        &[],
        String::new(),
    )
    .await
    .served(&format!("case {case:?}: list {bucket}/{prefix}"));
    elements(&listed, "Key")
}

/// `[(name, value.to_string()), ..]` — the parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// The `Message` of an awsQuery error answer.
fn message_of(body: &str) -> String {
    elements(body, "Message")
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("no <Message> element in {body}"))
}

/// The sentence the missing-permissions refusal carries: the role, the call that failed and
/// the destination, written out here so the table pins AWS's wording.
fn missing_permissions(role_arn: &str, action: &str, bucket: &str) -> String {
    format!("The IAM role {role_arn} isn't authorized to call {action} on the S3 bucket {bucket}.")
}

/// An identity policy granting the five calls the user guide's export role carries
/// ("s3:PutObject* s3:GetObject* s3:ListBucket s3:DeleteObject* s3:GetBucketLocation",
/// `StartExportTask$IamRoleArn`) on `bucket` and on the objects in it, which are the two
/// resource forms that member names ("arn:aws:s3:::your-s3-bucket arn:aws:s3:::your-s3-bucket/*").
fn export_policy(bucket: &str) -> String {
    serde_json::json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": [
                "s3:PutObject*",
                "s3:GetObject*",
                "s3:ListBucket",
                "s3:DeleteObject*",
                "s3:GetBucketLocation",
            ],
            "Resource": [
                format!("arn:aws:s3:::{bucket}"),
                format!("arn:aws:s3:::{bucket}/*"),
            ],
        }],
    })
    .to_string()
}

/// What one export of the table is expected to be answered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// Refused before anything is written, for the FIRST call the export makes on its
    /// destination.
    RefusedOnBucketLocation,
    /// Accepted, and the task it started reported on its way.
    Accepted,
}

/// One export this suite starts.
struct Row {
    /// What the row is about, quoted by every assertion of it.
    case: &'static str,
    /// The export task identifier, which is also the task's own folder in the bucket.
    task: &'static str,
    /// Which role the row runs the export as.
    role: &'static str,
    /// The `S3BucketName` the row passes.
    bucket: &'static str,
    /// What it must be answered with.
    outcome: Outcome,
}

/// The rows: where the role's grant lives, crossed with which destination is named, and the
/// granted export as the control.
const ROWS: &[Row] = &[
    Row {
        case: "an inline grant on another bucket",
        task: "signed-inline-elsewhere",
        role: INLINE_ROLE,
        bucket: OTHER_BUCKET,
        outcome: Outcome::RefusedOnBucketLocation,
    },
    Row {
        case: "an attached managed grant on another bucket",
        task: "signed-managed-elsewhere",
        role: MANAGED_ROLE,
        bucket: OTHER_BUCKET,
        outcome: Outcome::RefusedOnBucketLocation,
    },
    Row {
        case: "a role carrying no identity policy at all, on the granted bucket",
        task: "signed-bare-granted",
        role: BARE_ROLE,
        bucket: GRANTED_BUCKET,
        outcome: Outcome::RefusedOnBucketLocation,
    },
    Row {
        case: "the control: an inline grant on the bucket the export names",
        task: "signed-inline-granted",
        role: INLINE_ROLE,
        bucket: GRANTED_BUCKET,
        outcome: Outcome::Accepted,
    },
];

/// The whole table, against ONE assembled, authenticating router.
#[test]
fn an_export_role_without_a_grant_on_its_destination_is_refused_on_a_signing_router() {
    std::thread::Builder::new()
        .name("rds-s3-export-signed".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                // `enable_all`, which is what the emulator's own boot path builds: a DB
                // instance create opens the instance's engine listener through the core, and
                // binding a socket needs the runtime's I/O driver.
                .enable_all()
                .build()
                .expect("a current-thread runtime");
            runtime.block_on(drive());
        })
        .expect("the sized thread starts")
        .join()
        .expect("the suite runs to completion");
}

/// Stand the scenario up on an authenticating router and assert every row of it.
async fn drive() {
    let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
    let mut router = build_router(engine);
    // Request authentication ON, as the emulator serves traffic: every call below carries
    // the signature this process's keys produce, and so does every call Amazon RDS makes to
    // IAM, AWS KMS and Amazon S3 in process while it decides these exports.
    router.set_request_authentication(true);
    let published = ::emulator_server::SigV4Authenticator::minted_credentials()
        .expect("turning authentication on publishes this process's keys");
    let signer = Signer {
        key_id: published.access_key_id.clone(),
        secret: published.secret_access_key.clone(),
    };

    // ---- the two destinations ----
    for bucket in [GRANTED_BUCKET, OTHER_BUCKET] {
        dispatch(
            &router,
            &signer,
            "s3",
            "PUT",
            &format!("/{}", path_encode(bucket)),
            &[],
            format!(
                "<CreateBucketConfiguration><LocationConstraint>{REGION}\
                 </LocationConstraint></CreateBucketConfiguration>"
            ),
        )
        .await
        .served(&format!("create the bucket {bucket}"));
    }

    // ---- the key every export is encrypted under ----
    let key = kms(&router, &signer, "CreateKey", serde_json::json!({}))
        .await
        .served("create the export's KMS key");
    let key: Value = serde_json::from_str(&key).expect("AWS KMS answers JSON");
    let key_arn = key["KeyMetadata"]["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("AWS KMS reports the ARN of the key it minted: {key}"))
        .to_string();

    // ---- the roles: granted inline, granted through an attached policy, granted nothing ----
    let mut role_arns: Vec<(&str, String)> = Vec::new();
    for name in [INLINE_ROLE, MANAGED_ROLE, BARE_ROLE] {
        let created = iam(
            &router,
            &signer,
            "CreateRole",
            &params![
                "RoleName" => name,
                "AssumeRolePolicyDocument" => EXPORT_TRUST,
            ],
        )
        .await
        .served(&format!("create the role {name}"));
        role_arns.push((name, element(&created, "Arn")));
    }
    iam(
        &router,
        &signer,
        "PutRolePolicy",
        &params![
            "RoleName" => INLINE_ROLE,
            "PolicyName" => "export-to-s3",
            "PolicyDocument" => export_policy(GRANTED_BUCKET),
        ],
    )
    .await
    .served("put the inline policy on the inline role");
    let policy = iam(
        &router,
        &signer,
        "CreatePolicy",
        &params![
            "PolicyName" => "rds-export-signed-export-to-s3",
            "PolicyDocument" => export_policy(GRANTED_BUCKET),
        ],
    )
    .await
    .served("create the managed policy the attached role is granted through");
    iam(
        &router,
        &signer,
        "AttachRolePolicy",
        &params![
            "RoleName" => MANAGED_ROLE,
            "PolicyArn" => element(&policy, "Arn"),
        ],
    )
    .await
    .served("attach the managed policy to the attached role");
    let role_arn = |name: &str| -> String {
        role_arns
            .iter()
            .find(|(held, _)| *held == name)
            .map(|(_, arn)| arn.clone())
            .unwrap_or_else(|| panic!("the role {name} was created above"))
    };

    // ---- the source: a DB instance and a snapshot of it ----
    rds(
        &router,
        &signer,
        "CreateDBInstance",
        &params![
            "DBInstanceIdentifier" => INSTANCE,
            "Engine" => "mysql",
            "DBInstanceClass" => "db.t3.micro",
            "AllocatedStorage" => "20",
            "MasterUsername" => MASTER_USER,
            "MasterUserPassword" => MASTER_PASSWORD,
        ],
    )
    .await
    .served("create the source DB instance");
    // The instance is `creating` when the call answers and a snapshot is taken of one that is
    // available: wait for that CONDITION rather than for a span.
    poll_until(
        "the source DB instance becoming available",
        || async {
            let described = rds(
                &router,
                &signer,
                "DescribeDBInstances",
                &params!["DBInstanceIdentifier" => INSTANCE],
            )
            .await
            .served("describe the source DB instance");
            (element(&described, "DBInstanceStatus") == "available").then_some(described)
        },
    )
    .await;
    rds(
        &router,
        &signer,
        "CreateDBSnapshot",
        &params![
            "DBSnapshotIdentifier" => SNAPSHOT,
            "DBInstanceIdentifier" => INSTANCE,
        ],
    )
    .await
    .served("snapshot the source DB instance");
    let snapshot = poll_until("the source snapshot becoming available", || async {
        let described = rds(
            &router,
            &signer,
            "DescribeDBSnapshots",
            &params!["DBSnapshotIdentifier" => SNAPSHOT],
        )
        .await
        .served("describe the source DB snapshot");
        (element(&described, "Status") == "available").then_some(described)
    })
    .await;
    let snapshot_arn = element(&snapshot, "DBSnapshotArn");

    for row in ROWS {
        let case = row.case;
        let role = role_arn(row.role);
        let answered = rds(
            &router,
            &signer,
            "StartExportTask",
            &params![
                "ExportTaskIdentifier" => row.task,
                "SourceArn" => snapshot_arn,
                "S3BucketName" => row.bucket,
                "IamRoleArn" => role,
                "KmsKeyId" => key_arn,
            ],
        )
        .await;

        match row.outcome {
            Outcome::RefusedOnBucketLocation => {
                assert_eq!(
                    answered.status, 400,
                    "case {case:?}: expected HTTP 400, got {} with {}",
                    answered.status, answered.body
                );
                let code = element(&answered.body, "Code");
                assert_eq!(
                    code, "IamRoleMissingPermissions",
                    "case {case:?}: expected IamRoleMissingPermissions, got {code:?} in {}",
                    answered.body
                );
                let expected = missing_permissions(&role, BUCKET_LOCATION, row.bucket);
                let message = message_of(&answered.body);
                assert_eq!(
                    message, expected,
                    "case {case:?}: expected the message {expected:?}, got {message:?}"
                );
                // A refused export records no task …
                let described = rds(
                    &router,
                    &signer,
                    "DescribeExportTasks",
                    &params!["ExportTaskIdentifier" => row.task],
                )
                .await
                .served(&format!("case {case:?}: describe the refused export"));
                assert_eq!(
                    opt_element(&described, "ExportTaskIdentifier"),
                    None,
                    "case {case:?}: a refused export records no task, got {described}"
                );
                // … and writes nothing into the destination it was refused on, which the
                // object store itself is asked about.
                let keys = listed_keys(
                    &router,
                    &signer,
                    case,
                    row.bucket,
                    &format!("{}/", row.task),
                )
                .await;
                assert!(
                    keys.is_empty(),
                    "case {case:?}: a refused export writes no object, got {keys:?}"
                );
            }
            Outcome::Accepted => {
                let started = answered.served(&format!("case {case:?}: start the export"));
                let status = element(&started, "Status");
                assert_eq!(
                    status, "STARTING",
                    "case {case:?}: an export just accepted is STARTING, got {started}"
                );
                // The task the start recorded is the one the reporting call serves, and it
                // runs to COMPLETE.
                let described = poll_until(case, || async {
                    let described = rds(
                        &router,
                        &signer,
                        "DescribeExportTasks",
                        &params!["ExportTaskIdentifier" => row.task],
                    )
                    .await
                    .served(&format!("case {case:?}: describe the export"));
                    (element(&described, "Status") == "COMPLETE").then_some(described)
                })
                .await;
                assert_eq!(
                    element(&described, "S3Bucket"),
                    row.bucket,
                    "case {case:?}: the task names the destination it was started for, got \
                     {described}"
                );
                // And the objects it wrote are objects the destination really holds.
                let keys = listed_keys(
                    &router,
                    &signer,
                    case,
                    row.bucket,
                    &format!("{}/", row.task),
                )
                .await;
                assert!(
                    !keys.is_empty(),
                    "case {case:?}: an export that completed wrote its objects into \
                     {}, got none",
                    row.bucket
                );
            }
        }
    }
}

/// Look again until `probe` answers, so a wait is for the CONDITION rather than for a span.
async fn poll_until<Probe, Fut>(case: &str, mut probe: Probe) -> String
where
    Probe: FnMut() -> Fut,
    Fut: std::future::Future<Output = Option<String>>,
{
    for _ in 0..POLL_LOOKS {
        if let Some(answer) = probe().await {
            return answer;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case {case:?}: the state never arrived over {POLL_LOOKS} looks");
}
