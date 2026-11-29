// SPDX-License-Identifier: CC0-1.0

//! WHETHER a build may put its output where its artifacts say — read back from the object
//! store that would hold it.
//!
//! RULE under test: CodeBuild puts a build's output artifacts at their destination AS the
//! build's service role, so the write of each artifact object is authorized against the
//! permissions in force on that role: its own identity-based documents together with the
//! destination bucket's policy, because within one account either of them can allow the write
//! and an explicit deny in either refuses it. An object those documents withhold is one the
//! object store would refuse, so nothing of the upload is written, the `UPLOAD_ARTIFACTS`
//! phase ends `phaseStatus` FAILED carrying the refusal — the principal the build acts as, the
//! action withheld, the object it was withheld on and which rule withheld it — and the build
//! ends `buildStatus` FAILED with no artifact location to report. The otherwise identical
//! build whose role allows the write ends SUCCEEDED, with the object really at the destination.
//!
//! Three services have to agree for that to hold — IAM holds the role's policies, Amazon S3
//! holds the bucket and its own policy, CloudWatch Logs holds the group a build's output is
//! delivered to — so this suite mounts all three beside CodeBuild on ONE engine, the way the
//! assembled emulator does, and reads what arrived through Amazon S3's own reads rather than
//! out of CodeBuild.
//!
//! The rows differ along what the rule generalises over: whether the role's documents allow the
//! write, deny it outright or say nothing about it; whether the grant's resource covers the
//! object the artifact really lands at; what the destination bucket's own policy says about the
//! role; the packaging that decides whether the upload is one object or a folder of them; and a
//! role this account's IAM holds no record of at all.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::build_log_delivery::{
    codebuild, project_body, role_stating, settled_build, LOG_ACTIONS,
};
use super::project_build_lifecycle::REGION;

/// The spelling a row's statement names this suite's bucket by, replaced with the row's own
/// bucket name: each row gets a bucket of its own, so one row's policy and objects say nothing
/// about another's.
const BUCKET_PLACEHOLDER: &str = "BUCKET";

/// The file every row's build writes, and the one path its `artifacts` section declares.
const PRODUCED_FILE: &str = "built.txt";

/// The `name` every row's artifacts carry — "the name of the output artifact object" — stated
/// rather than left out, so the key the destination composes is the row's own and not the
/// project name CodeBuild falls back to.
const OUTPUT_NAME: &str = "out";

/// What that file holds, so an object at the destination can be told from an empty one.
const PRODUCED_CONTENTS: &str = "produced";

/// The IAM action an artifact object's upload performs, as the refusal names it.
const PUT_OBJECT: &str = "s3:PutObject";

/// What CodeBuild names the session it assumes a project's service role in, which is the
/// principal a refused upload is refused as.
const SESSION_PREFIX: &str = "AWSCodeBuild-";

/// An account that is not this emulator's: a role ARN of another account names no role this
/// emulator's IAM can be asked about, which is the shape of a service role nothing here
/// establishes anything about.
const OTHER_ACCOUNT: &str = "123456789012";

/// One emulator carrying IAM, CloudWatch Logs, Amazon S3 and CodeBuild over ONE shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_codebuild_codebuild_20161006::EmulatedService::new(engine),
    );
    router
}

/// An Amazon S3 client over this emulator's own in-process callback — the very seam a build's
/// upload travels over, so what this suite reads back is what the build really put there.
fn s3(router: &MultiServiceRouter) -> aws_sdk_s3::Client {
    let callback = smithy_server_runtime::EmbeddedEmulator::from_router(router.clone());
    let config = aws_sdk_s3::Config::builder()
        .behavior_version(aws_sdk_s3::config::BehaviorVersion::latest())
        .region(aws_sdk_s3::config::Region::new(REGION))
        .endpoint_url(format!("https://s3.{REGION}.amazonaws.com"))
        // The in-process transport routes on the request's own path, and a virtual-host bucket
        // name is not a host this emulator resolves.
        .force_path_style(true)
        .credentials_provider(callback.aws_credentials_provider())
        .http_client(callback.http_client())
        .retry_config(aws_sdk_s3::config::retry::RetryConfig::disabled())
        .timeout_config(aws_sdk_s3::config::timeout::TimeoutConfig::disabled())
        .identity_cache(aws_sdk_s3::config::IdentityCache::no_cache())
        .stalled_stream_protection(aws_sdk_s3::config::StalledStreamProtectionConfig::disabled())
        .build();
    aws_sdk_s3::Client::from_conf(config)
}

/// Create the bucket one row's artifacts are bound for.
async fn create_bucket(case: &str, router: &MultiServiceRouter, bucket: &str) {
    s3(router)
        .create_bucket()
        .bucket(bucket)
        // A create addressed to a Region's own endpoint states that Region as its location
        // constraint, which is what Amazon S3 admits outside its default Region.
        .create_bucket_configuration(
            aws_sdk_s3::types::CreateBucketConfiguration::builder()
                .location_constraint(aws_sdk_s3::types::BucketLocationConstraint::from(REGION))
                .build(),
        )
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: the bucket {bucket} must be created, got {error:?}")
        });
}

/// Put `document` on `bucket` as its resource-based policy.
async fn put_bucket_policy(case: &str, router: &MultiServiceRouter, bucket: &str, document: &str) {
    s3(router)
        .put_bucket_policy()
        .bucket(bucket)
        .policy(document)
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: the policy of {bucket} must be stored, got {error:?}")
        });
}

/// The body of the object `key` of `bucket`, or `None` when the store serves no such object.
async fn object_body(router: &MultiServiceRouter, bucket: &str, key: &str) -> Option<Vec<u8>> {
    let object = s3(router)
        .get_object()
        .bucket(bucket)
        .key(key)
        .send()
        .await
        .ok()?;
    Some(object.body.collect().await.ok()?.into_bytes().to_vec())
}

/// Every key `bucket` holds, as Amazon S3's own listing reports them.
async fn keys_held(case: &str, router: &MultiServiceRouter, bucket: &str) -> Vec<String> {
    let listed = s3(router)
        .list_objects_v2()
        .bucket(bucket)
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: the listing of {bucket} must answer, got {error:?}")
        });
    listed
        .contents()
        .iter()
        .filter_map(|object| object.key().map(str::to_string))
        .collect()
}

/// The buildspec every row runs: one command writing one file, and an `artifacts` section
/// declaring exactly that file.
fn buildspec() -> String {
    format!(
        "version: 0.2\nphases:\n  build:\n    commands:\n      - echo {PRODUCED_CONTENTS} > \
         {PRODUCED_FILE}\nartifacts:\n  files:\n    - {PRODUCED_FILE}\n"
    )
}

/// One statement of a role's inline policy.
fn statement(effect: &str, action: &str, resource: &str) -> Value {
    json!({"Effect": effect, "Action": action, "Resource": resource})
}

/// A one-statement bucket policy naming `role_arn` as its principal.
fn bucket_document(effect: &str, role_arn: &str, resource: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": effect,
            "Principal": {"AWS": role_arn},
            "Action": PUT_OBJECT,
            "Resource": resource,
        }],
    })
    .to_string()
}

/// One row: what the documents in force say about the write, and what the build must then come
/// to.
struct Row {
    /// What every assertion of the row reports.
    case: &'static str,
    /// The statements the row's role carries besides the log-delivery grant every build needs,
    /// as (effect, action, resource) with [`BUCKET_PLACEHOLDER`] standing for the row's bucket.
    grants: Vec<(&'static str, &'static str, &'static str)>,
    /// The bucket policy the destination carries, as (effect, resource) over the row's role —
    /// `None` for a bucket carrying none.
    bucket_policy: Option<(&'static str, &'static str)>,
    /// The `artifacts` members beside the type and the bucket: the path, name and packaging
    /// that compose where the output goes.
    artifacts: Value,
    /// The key the DESTINATION composes, which is what the build reports as its artifacts'
    /// location.
    destination_key: &'static str,
    /// The key the object the build produced really lands at.
    object_key: &'static str,
    /// Whether the whole output goes into ONE archive object, whose bytes are not the file's.
    zipped: bool,
    /// Whether this account's IAM holds the role at all: a value naming no role of this
    /// account is one nothing can be established about, and nothing withholds its upload.
    holds_role: bool,
    /// Whether the upload must be performed.
    uploads: bool,
    /// Which of IAM's rules the refusal must name, for a row whose upload is withheld.
    reason: Option<&'static str>,
}

/// The reason clause a refusal names when no statement of the role's documents allows the
/// write (IAM's default deny), as the shared wording states it.
fn no_allow() -> &'static str {
    "because no identity-based policy allows the s3:PutObject action"
}

/// The rows: every shape the documents in force can take over an artifact object's write.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a role allowed to put every object of the bucket",
            grants: vec![("Allow", PUT_OBJECT, "arn:aws:s3:::BUCKET/*")],
            bucket_policy: None,
            artifacts: json!({"name": OUTPUT_NAME}),
            destination_key: "out",
            object_key: "out/built.txt",
            zipped: false,
            holds_role: true,
            uploads: true,
            reason: None,
        },
        Row {
            // The issue's own arm: a role granted the log delivery and nothing of the object
            // store, which is what a least-privilege role is missing when its build publishes
            // nothing.
            case: "a role that states permissions and allows no object write",
            grants: Vec::new(),
            bucket_policy: None,
            artifacts: json!({"name": OUTPUT_NAME}),
            destination_key: "out",
            object_key: "out/built.txt",
            zipped: false,
            holds_role: true,
            uploads: false,
            reason: Some(no_allow()),
        },
        Row {
            case: "a role allowed everything and denied the object write",
            grants: vec![
                ("Allow", "s3:*", "*"),
                ("Deny", PUT_OBJECT, "arn:aws:s3:::BUCKET/*"),
            ],
            bucket_policy: None,
            artifacts: json!({"name": OUTPUT_NAME}),
            destination_key: "out",
            object_key: "out/built.txt",
            zipped: false,
            holds_role: true,
            uploads: false,
            reason: Some("with an explicit deny in an identity-based policy"),
        },
        Row {
            case: "a write scoped to another prefix than the artifacts name",
            grants: vec![("Allow", PUT_OBJECT, "arn:aws:s3:::BUCKET/elsewhere/*")],
            bucket_policy: None,
            artifacts: json!({"path": "built", "name": OUTPUT_NAME}),
            destination_key: "built/out",
            object_key: "built/out/built.txt",
            zipped: false,
            holds_role: true,
            uploads: false,
            reason: Some(no_allow()),
        },
        Row {
            case: "a write scoped to the very prefix the artifacts name",
            grants: vec![("Allow", PUT_OBJECT, "arn:aws:s3:::BUCKET/built/*")],
            bucket_policy: None,
            artifacts: json!({"path": "built", "name": OUTPUT_NAME}),
            destination_key: "built/out",
            object_key: "built/out/built.txt",
            zipped: false,
            holds_role: true,
            uploads: true,
            reason: None,
        },
        Row {
            // The bucket's own policy can allow the write by itself: within one account an
            // `Allow` from either document is enough.
            case: "a bucket whose policy shares the write with the build's role",
            grants: Vec::new(),
            bucket_policy: Some(("Allow", "arn:aws:s3:::BUCKET/*")),
            artifacts: json!({"name": OUTPUT_NAME}),
            destination_key: "out",
            object_key: "out/built.txt",
            zipped: false,
            holds_role: true,
            uploads: true,
            reason: None,
        },
        Row {
            // And it can refuse it by itself: an explicit deny on either side is final, so the
            // role's own grant lifts nothing.
            case: "a bucket whose policy denies the write the role allows",
            grants: vec![("Allow", PUT_OBJECT, "arn:aws:s3:::BUCKET/*")],
            bucket_policy: Some(("Deny", "arn:aws:s3:::BUCKET/*")),
            artifacts: json!({"name": OUTPUT_NAME}),
            destination_key: "out",
            object_key: "out/built.txt",
            zipped: false,
            holds_role: true,
            uploads: false,
            reason: Some("with an explicit deny in a resource-based policy"),
        },
        Row {
            // The packaging that puts the whole output in ONE object: the write the grant has
            // to cover is that object, not a folder of files.
            case: "the one archive a ZIP packaging puts there, which the grant covers",
            grants: vec![("Allow", PUT_OBJECT, "arn:aws:s3:::BUCKET/built.zip")],
            bucket_policy: None,
            artifacts: json!({"name": "built.zip", "packaging": "ZIP"}),
            destination_key: "built.zip",
            object_key: "built.zip",
            zipped: true,
            holds_role: true,
            uploads: true,
            reason: None,
        },
        Row {
            case: "a ZIP packaging whose archive object no grant covers",
            grants: vec![("Allow", PUT_OBJECT, "arn:aws:s3:::BUCKET/other.zip")],
            bucket_policy: None,
            artifacts: json!({"name": "built.zip", "packaging": "ZIP"}),
            destination_key: "built.zip",
            object_key: "built.zip",
            zipped: true,
            holds_role: true,
            uploads: false,
            reason: Some(no_allow()),
        },
        Row {
            // A service role is routinely provisioned out of band, and a value naming no role
            // of this account is one this emulator's IAM cannot be asked about: nothing is
            // established, so nothing withholds the upload — refusing on evidence this
            // emulator does not have would deny an upload AWS performs.
            case: "a role this emulator's IAM holds nothing about",
            grants: Vec::new(),
            bucket_policy: None,
            artifacts: json!({"name": OUTPUT_NAME}),
            destination_key: "out",
            object_key: "out/built.txt",
            zipped: false,
            holds_role: false,
            uploads: true,
            reason: None,
        },
    ]
}

/// RULE: a build's artifact upload is authorized against the role the build runs as, so an
/// artifact object the permissions in force withhold is not written and the build FAILS at
/// `UPLOAD_ARTIFACTS`, while the build whose role may write it SUCCEEDS with the object at the
/// destination.
#[tokio::test]
async fn an_artifact_upload_is_authorized_against_the_builds_service_role() {
    let router = emulator();
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let bucket = format!("codebuild-artifact-authorization-{index}");
        create_bucket(case, &router, &bucket).await;
        let role = if row.holds_role {
            // The log-delivery grant every build needs to run at all, as the sibling suite
            // that owns that rule names those actions, and then the row's own statements.
            let mut statements =
                vec![json!({"Effect": "Allow", "Action": LOG_ACTIONS, "Resource": "*"})];
            for (effect, action, resource) in &row.grants {
                statements.push(statement(
                    effect,
                    action,
                    &resource.replace(BUCKET_PLACEHOLDER, &bucket),
                ));
            }
            role_stating(
                &router,
                &format!("codebuild-artifact-role-{index}"),
                Value::Array(statements),
            )
            .await
        } else {
            format!(
                "arn:aws:iam::{OTHER_ACCOUNT}:role/service-role/codebuild-out-of-band-{index}"
            )
        };
        if let Some((effect, resource)) = row.bucket_policy {
            let document = bucket_document(
                effect,
                &role,
                &resource.replace(BUCKET_PLACEHOLDER, &bucket),
            );
            put_bucket_policy(case, &router, &bucket, &document).await;
        }

        let mut artifacts = json!({"type": "S3", "location": bucket.clone()});
        if let (Value::Object(target), Value::Object(members)) = (&mut artifacts, row.artifacts) {
            target.extend(members);
        }
        let project = format!("artifact-authorization-proj-{index}");
        codebuild(
            &router,
            case,
            "CreateProject",
            &project_body(
                &project,
                &role,
                &buildspec(),
                json!({"artifacts": artifacts}),
            ),
        )
        .await;
        let build = settled_build(&router, case, &project).await;

        let expected_status = if row.uploads { "SUCCEEDED" } else { "FAILED" };
        assert_eq!(
            build["buildStatus"],
            json!(expected_status),
            "case {case:?}: expected the build to end {expected_status}, got {build}"
        );
        let phase = build["phases"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .find(|phase| phase["phaseType"] == json!("UPLOAD_ARTIFACTS"))
            .unwrap_or_else(|| panic!("case {case:?}: an UPLOAD_ARTIFACTS phase, got {build}"));
        assert_eq!(
            phase["phaseStatus"],
            json!(expected_status),
            "case {case:?}: expected the upload phase to be {expected_status}, got {phase}"
        );

        let held = keys_held(case, &router, &bucket).await;
        let Some(reason) = row.reason else {
            // The object is really at the destination, and the build reports where it put it.
            let body = object_body(&router, &bucket, row.object_key).await;
            assert!(
                body.is_some(),
                "case {case:?}: expected the object {} at {bucket}, which holds {held:?}",
                row.object_key
            );
            if !row.zipped {
                let text = body
                    .as_deref()
                    .map(|bytes| String::from_utf8_lossy(bytes).trim().to_string());
                assert_eq!(
                    text.as_deref(),
                    Some(PRODUCED_CONTENTS),
                    "case {case:?}: expected the file the build wrote, got {text:?}"
                );
            }
            assert_eq!(
                build["artifacts"]["location"],
                json!(format!("arn:aws:s3:::{bucket}/{}", row.destination_key)),
                "case {case:?}: expected the build to report where its output went, got {build}"
            );
            continue;
        };

        // Nothing of the upload was written, so a client reading the bucket finds it as it
        // was, and the build reports no artifact location at all.
        assert!(
            held.is_empty(),
            "case {case:?}: a withheld upload writes nothing, got {held:?}"
        );
        assert_ne!(
            build["artifacts"]["location"],
            json!(format!("arn:aws:s3:::{bucket}/{}", row.destination_key)),
            "case {case:?}: a build that published nothing reports no artifact ARN, got {build}"
        );
        let context = phase["contexts"][0].clone();
        assert_eq!(
            context["statusCode"],
            json!("CLIENT_ERROR"),
            "case {case:?}: expected CodeBuild's client error, got {context}"
        );
        let message = context["message"].as_str().unwrap_or_default();
        // The object store's own refusal: its error class and status, around the sentence
        // naming the session the build acts in, the action withheld, the object it was
        // withheld on and which of IAM's rules withheld it.
        for named in [
            "AccessDenied: ".to_string(),
            "status code: 403".to_string(),
            SESSION_PREFIX.to_string(),
            format!(
                "is not authorized to perform: {PUT_OBJECT} on resource: \
                 arn:aws:s3:::{bucket}/{}",
                row.object_key
            ),
            reason.to_string(),
        ] {
            assert!(
                message.contains(&named),
                "case {case:?}: expected {named:?} in the phase context, got {message:?}"
            );
        }
    }
}
