// SPDX-License-Identifier: CC0-1.0

//! `CreateFileSystem` resolves the OBJECT VERSIONING of a file system's bucket against S3
//! before it creates anything.
//!
//! The rule under test: **a create whose input names a resource of ANOTHER service by ARN is
//! held to what that service reports about that resource before it persists anything, and
//! answers its own modelled error when what it reports is not a state the create can be
//! carried out in.** A file system keeps its bucket and its own namespace in step by writing
//! every change through as a new object VERSION, so the bucket a file system is scoped to has
//! to be one S3 keeps versions for; a bucket S3 does not report `Enabled` for cannot back one,
//! and the create is the modelled 400 `ValidationException`
//! (`smithy_query(query="operation",operation="CreateFileSystem")`: `ValidationException`,
//! `httpError` 400) with nothing left behind.
//!
//! The bucket's EXISTENCE is the neighbouring half of the same read, and
//! `core/router/tests/all/s3files_create_file_system_bucket.rs` pins that one; this suite
//! varies only the versioning state, over buckets S3 does hold.
//!
//! The rows span the states S3 reports for a bucket's versioning
//! (`smithy_query(query="shape",shape="BucketVersioningStatus",
//! model_path="services/service-com-amazonaws-s3-amazons3/smithy-model/\
//! com-amazonaws-s3-amazons3.json")` -> `Enabled` | `Suspended`), plus the bucket that was
//! never versioned at all — for which that read answers no status — and, since the prefix
//! scopes the file system inside the bucket rather than deciding which bucket is resolved, a
//! prefixed row of each verdict.
//!
//! This suite needs TWO services on one engine, because S3 Files reaches S3 through the
//! in-process callback and the bucket a row names has to be creatable there. The crate's own
//! `create_file_system_bucket_must_exist` suite pins the other reading of the same rule: with
//! no S3 to ask, nothing is known about the bucket and the create is admitted rather than
//! refused on an assumption.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

use crate::file_system_lifecycle::{call, Answer, REGION, ROLE_ARN};

/// The sentence S3 Files refuses a bucket whose object versioning is not enabled with,
/// written out here rather than read from the service, so a change to the implementation's own
/// constant makes this assertion fail.
const VERSIONING_REQUIRED_MESSAGE: &str =
    "Your bucket must have versioning enabled to create a file system.";

/// The modelled error that refusal carries.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// S3 Files and the object store it is a view of, on ONE shared engine, the way the router
/// mounts them.
struct Aws {
    router: MultiServiceRouter,
}

impl Aws {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signature verification is the emulator's own concern and is exercised elsewhere;
        // these cases are about this service's behaviour.
        router.set_request_authentication(false);
        router.register_service(service_com_amazonaws_s3files_s3files::EmulatedService::new(
            Arc::clone(&engine),
        ));
        router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
            engine,
        ));
        Self { router }
    }

    /// An Amazon S3 client over the same in-process seam the handlers reach that service
    /// through, built the one way this tree builds it.
    fn s3(&self) -> ::aws_sdk_s3::Client {
        ::service_common::s3_client::s3_client(
            &EmbeddedEmulator::from_router(self.router.clone()),
            REGION,
        )
    }

    /// A bucket of the object store, created through its own API and left in the versioning
    /// state `versioning` names, and the ARN that names it to a file system.
    async fn bucket(&self, name: &str, versioning: Option<&str>) -> String {
        self.s3()
            .create_bucket()
            .bucket(name)
            .create_bucket_configuration(
                ::aws_sdk_s3::types::CreateBucketConfiguration::builder()
                    .location_constraint(::aws_sdk_s3::types::BucketLocationConstraint::from(
                        REGION,
                    ))
                    .build(),
            )
            .send()
            .await
            .unwrap_or_else(|error| panic!("CreateBucket({name}) must succeed: {error:?}"));
        if let Some(status) = versioning {
            self.s3()
                .put_bucket_versioning()
                .bucket(name)
                .versioning_configuration(
                    ::aws_sdk_s3::types::VersioningConfiguration::builder()
                        .status(::aws_sdk_s3::types::BucketVersioningStatus::from(status))
                        .build(),
                )
                .send()
                .await
                .unwrap_or_else(|error| {
                    panic!("PutBucketVersioning({name}, {status}) must succeed: {error:?}")
                });
        }
        format!("arn:aws:s3:::{name}")
    }

    /// `CreateFileSystem` on `bucket_arn`, with `prefix` when the row carries one.
    async fn create_file_system(&self, bucket_arn: &str, prefix: Option<&str>) -> Answer {
        let mut request = json!({ "bucket": bucket_arn, "roleArn": ROLE_ARN });
        if let Some(prefix) = prefix {
            request["prefix"] = json!(prefix);
        }
        call(&self.router, "PUT", "/file-systems", Some(request)).await
    }

    /// The `fileSystemId`s `ListFileSystems(bucket=…)` reports, which is what says a refused
    /// create persisted nothing.
    async fn file_systems_on(&self, bucket_arn: &str) -> Vec<String> {
        let encoded: String = bucket_arn
            .bytes()
            .map(|byte| match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                    char::from(byte).to_string()
                }
                other => format!("%{other:02X}"),
            })
            .collect();
        let listed = call(
            &self.router,
            "GET",
            &format!("/file-systems?bucket={encoded}"),
            None,
        )
        .await;
        assert_eq!(
            listed.status, 200,
            "ListFileSystems({bucket_arn:?}) must succeed, got {} / {:?}",
            listed.status, listed.body
        );
        listed.body["fileSystems"]
            .as_array()
            .unwrap_or_else(|| panic!("expected a fileSystems list in {:?}", listed.body))
            .iter()
            .map(|entry| {
                entry["fileSystemId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect()
    }
}

/// One row: the bucket to create, the versioning status to leave it in (`None` for a bucket
/// that was never versioned), the prefix the request carries, and whether the create must be
/// admitted.
struct Row {
    case: &'static str,
    bucket: &'static str,
    versioning: Option<&'static str>,
    prefix: Option<&'static str>,
    accepted: bool,
}

/// The table: both statuses `BucketVersioningStatus` publishes, the bucket that was never
/// versioned at all, and a prefixed row of each verdict. (`prefix` is `^(|.*/)$`, hence the
/// trailing slash.)
const ROWS: &[Row] = &[
    Row {
        case: "a versioned bucket",
        bucket: "s3files-versioning-enabled",
        versioning: Some("Enabled"),
        prefix: None,
        accepted: true,
    },
    Row {
        case: "a bucket whose versioning was suspended",
        bucket: "s3files-versioning-suspended",
        versioning: Some("Suspended"),
        prefix: None,
        accepted: false,
    },
    Row {
        case: "a bucket that was never versioned",
        bucket: "s3files-versioning-never-set",
        versioning: None,
        prefix: None,
        accepted: false,
    },
    Row {
        case: "a prefix inside a versioned bucket",
        bucket: "s3files-versioning-enabled-prefixed",
        versioning: Some("Enabled"),
        prefix: Some("data/"),
        accepted: true,
    },
    Row {
        case: "a prefix inside a bucket whose versioning was suspended",
        bucket: "s3files-versioning-suspended-prefixed",
        versioning: Some("Suspended"),
        prefix: Some("data/a/b/"),
        accepted: false,
    },
];

#[tokio::test]
async fn a_file_system_is_created_only_over_a_versioned_bucket() {
    let aws = Aws::new();

    for row in ROWS {
        let bucket_arn = aws.bucket(row.bucket, row.versioning).await;
        let created = aws.create_file_system(&bucket_arn, row.prefix).await;
        let listed = aws.file_systems_on(&bucket_arn).await;

        if row.accepted {
            assert_eq!(
                created.status, 201,
                "case {:?}: a versioned bucket must back a file system, got {} / {:?}",
                row.case, created.status, created.body
            );
            assert_eq!(
                listed,
                vec![created.text("fileSystemId")],
                "case {:?}: the accepted create must be the one file system on that bucket",
                row.case
            );
            assert_eq!(
                created.field("bucket"),
                &Value::String(bucket_arn.clone()),
                "case {:?}: the file system must be scoped to the declared bucket, got {:?}",
                row.case,
                created.body
            );
        } else {
            assert_eq!(
                (created.status, created.error_type.as_str()),
                (400, VALIDATION_EXCEPTION),
                "case {:?}: a bucket S3 does not report Enabled for must be refused 400 \
                 ValidationException, got {} / {:?}",
                row.case,
                created.status,
                created.body
            );
            assert_eq!(
                created.field("message"),
                &Value::String(VERSIONING_REQUIRED_MESSAGE.to_string()),
                "case {:?}: expected the versioning refusal's own sentence, got {:?}",
                row.case,
                created.body
            );
            assert!(
                listed.is_empty(),
                "case {:?}: a refused create must persist nothing, but ListFileSystems \
                 reported {listed:?}",
                row.case
            );
        }
    }
}

/// The identical request, sent twice around one bucket's versioning being turned on: refused
/// first, accepted after — so what decides is the bucket's versioning and nothing about the
/// request itself.
#[tokio::test]
async fn turning_versioning_on_is_what_admits_the_identical_create() {
    let aws = Aws::new();
    let bucket = "s3files-versioning-enabled-later";
    let bucket_arn = aws.bucket(bucket, None).await;

    let before = aws.create_file_system(&bucket_arn, None).await;
    assert_eq!(
        (before.status, before.error_type.as_str()),
        (400, VALIDATION_EXCEPTION),
        "before versioning is on the create must be refused, got {} / {:?}",
        before.status,
        before.body
    );
    assert!(
        aws.file_systems_on(&bucket_arn).await.is_empty(),
        "a refused create must leave the bucket with no file system"
    );

    aws.s3()
        .put_bucket_versioning()
        .bucket(bucket)
        .versioning_configuration(
            ::aws_sdk_s3::types::VersioningConfiguration::builder()
                .status(::aws_sdk_s3::types::BucketVersioningStatus::Enabled)
                .build(),
        )
        .send()
        .await
        .expect("PutBucketVersioning must succeed");

    let after = aws.create_file_system(&bucket_arn, None).await;
    assert_eq!(
        after.status, 201,
        "once the bucket is versioned the identical create must succeed, got {} / {:?}",
        after.status, after.body
    );
    assert_eq!(
        aws.file_systems_on(&bucket_arn).await,
        vec![after.text("fileSystemId")],
        "the accepted create must be the one file system on that bucket"
    );
}
