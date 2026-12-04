// SPDX-License-Identifier: CC0-1.0

//! Which LOCATION a FUOTA start's refusal names, which DOCUMENTS decide the image's read, and
//! what an unanswerable question leaves the start at.
//!
//! The rule under test: **starting a FUOTA task is the service fetching the object the task's
//! own `FirmwareUpdateImage` names as the task's own `FirmwareUpdateRole`, so the start is
//! accepted (204) only where the object store HOLDS that object and the permissions in force
//! on that role — the role's own documents AND the image bucket's own policy, weighed
//! together, an `Allow` from either granting and a `Deny` from either refusing — admit Amazon
//! S3's own read of it. A start that is refused answers 400 `ValidationException` whose
//! message names the two halves of that task's own image location and that task's own role
//! ARN, taken from the task's state, and leaves the task unscheduled. A question the account's
//! records do not ANSWER refuses nothing: a role this account's IAM holds nothing under
//! establishes nothing about the read, so the start is accepted.**
//!
//! Only a cross-service suite can ask this: the question spans three services over ONE engine
//! exactly as `core/router/src/lib.rs` mounts them — AWS IoT Wireless for the task and its
//! start, Amazon S3 for the bucket, its policy and the image object, and IAM for the role
//! whose documents decide the read.
//!
//! This suite is the sibling of `iotwireless_fuota_start_reads_its_image_as_its_role`, which
//! spans WHY a role may or may not read one fixed location. The rows here differ along what
//! that suite holds fixed and what the rule still generalises over: the FORM of the image
//! location whose halves the refusal names (a nested key, a key at the bucket root, a key
//! carrying mixed case and separators, another bucket altogether), WHICH side states the
//! permission (the role's own documents, the bucket's policy naming the role, the bucket's
//! policy naming the service, the bucket denying what the role allows) and whether the records
//! answer the question at all (a role IAM holds nothing under, with and without a path).
//!
//! Nothing here waits on the clock: every start time is far from any bound the service holds
//! one to, and no case sleeps or asserts on elapsed time.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The wire encoders this tree already holds: one request to the service a signing name serves,
// the `awsQuery` IAM action, the trust policy a role carries, and the Region every call is
// signed for.
use crate::events_rule_firehose_target_delivery::{iam, send, trust_policy, REGION};

/// The service principal a role this service fetches an image as trusts, and the principal a
/// bucket policy written to open a bucket to this service names.
const SERVICE_PRINCIPAL: &str = "iotwireless.amazonaws.com";

/// Amazon S3's own read of an object, which is the call a firmware transfer makes.
const READ_ACTION: &str = "s3:GetObject";

/// Two of the modelled `FuotaTaskStatus` values — the one a created task carries and the one a
/// started task carries.
/// Source: `smithy_query(query="shape", shape="FuotaTaskStatus")` — Pending,
/// FuotaSession_Waiting, In_FuotaSession, FuotaDone, Delete_Waiting.
const STATUS_PENDING: &str = "Pending";
const STATUS_SESSION_WAITING: &str = "FuotaSession_Waiting";

/// How far ahead of now every start in this suite is asked for: well inside what the service
/// admits, so no row is deciding anything about the clock.
const START_LEAD: Duration = Duration::from_secs(50 * 60);

/// The sentence a start whose image cannot be read under its role is refused with: fixed text,
/// with the two halves of the task's own image location and its role ARN in it. Spelled out
/// here rather than imported, so a changed template fails this suite.
fn unreadable_message(bucket: &str, key: &str, role_arn: &str) -> String {
    format!(
        "Unable to find S3 bucket and key, {bucket} and key {key} using IAM role {role_arn}. \
         Please verify the S3 bucket permissions and the trust relationships configured for \
         the role assigned to the FUOTA task."
    )
}

/// The emulator the suite drives: the three services the question spans, on ONE engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_iotwireless_iotwireless::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
    router
}

/// One AWS IoT Wireless call (`restJson1`), answering its status and parsed body.
async fn iotwireless(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body
        .map(|value| value.to_string().into_bytes())
        .unwrap_or_default();
    let (status, answered) = send(
        router,
        "iotwireless",
        method,
        path,
        &[("content-type", "application/json")],
        payload,
    )
    .await;
    let parsed = if answered.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&answered).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The wire error code of a failure body (`__type`), or `"<no __type>"`.
fn error_code(body: &Value) -> &str {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
}

/// The ARN an identity or bucket statement names the object `key` of `bucket` by.
fn object_arn(bucket: &str, key: &str) -> String {
    format!("arn:aws:s3:::{bucket}/{key}")
}

/// The ARN a task carries for the role `name` of this account.
fn role_arn(name: &str) -> String {
    format!("arn:aws:iam::{}:role/{name}", engine::emulator_account_id())
}

/// Create `bucket` in [`REGION`].
async fn given_bucket(router: &MultiServiceRouter, bucket: &str) {
    let (status, body) = send(
        router,
        "s3",
        "PUT",
        &format!("/{bucket}"),
        &[],
        format!(
            "<CreateBucketConfiguration><LocationConstraint>{REGION}\
             </LocationConstraint></CreateBucketConfiguration>"
        )
        .into_bytes(),
    )
    .await;
    assert_eq!(
        status,
        200,
        "setup: CreateBucket({bucket:?}) must succeed, got {status} {}",
        String::from_utf8_lossy(&body)
    );
}

/// Write the firmware image bytes at `key` of `bucket`.
async fn given_object(router: &MultiServiceRouter, bucket: &str, key: &str) {
    let (status, body) = send(
        router,
        "s3",
        "PUT",
        &format!("/{bucket}/{key}"),
        &[],
        b"firmware-image-bytes".to_vec(),
    )
    .await;
    assert_eq!(
        status,
        200,
        "setup: PutObject({bucket:?}, {key:?}) must succeed, got {status} {}",
        String::from_utf8_lossy(&body)
    );
}

/// Put `document` in force on `bucket` as its own policy, through Amazon S3's own
/// `PutBucketPolicy`.
async fn given_bucket_policy(router: &MultiServiceRouter, bucket: &str, document: &Value) {
    let (status, body) = send(
        router,
        "s3",
        "PUT",
        &format!("/{bucket}?policy"),
        &[("content-type", "application/json")],
        document.to_string().into_bytes(),
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "setup: PutBucketPolicy({bucket:?}) must attach {document}, got {status} {}",
        String::from_utf8_lossy(&body)
    );
}

/// Create the role `name` trusting this service, with `statements` in force on it as its one
/// inline policy when a case states any.
async fn given_role(router: &MultiServiceRouter, case: &str, name: &str, statements: Option<Value>) {
    iam(
        router,
        case,
        "CreateRole",
        &[
            ("RoleName", name),
            ("AssumeRolePolicyDocument", &trust_policy(SERVICE_PRINCIPAL)),
        ],
    )
    .await;
    if let Some(statements) = statements {
        let document = json!({ "Version": "2012-10-17", "Statement": statements }).to_string();
        iam(
            router,
            case,
            "PutRolePolicy",
            &[
                ("RoleName", name),
                ("PolicyName", "read-the-image"),
                ("PolicyDocument", &document),
            ],
        )
        .await;
    }
}

/// `at` in the RFC-3339 form `LoRaWANStartFuotaTask$StartTime`'s
/// `@timestampFormat("date-time")` declares.
fn date_time_in(lead: Duration) -> String {
    aws_smithy_types::DateTime::from(std::time::SystemTime::now() + lead)
        .fmt(aws_smithy_types::date_time::Format::DateTime)
        .expect("a representable instant")
}

/// Create a FUOTA task pointing at `image`, fetched as `role`; answers its `Id`.
async fn given_task(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    image: &str,
    role: &str,
) -> String {
    let (status, created) = iotwireless(
        router,
        "POST",
        "/fuota-tasks",
        Some(json!({
            "Name": name,
            "FirmwareUpdateImage": image,
            "FirmwareUpdateRole": role,
            "LoRaWAN": { "RfRegion": "US915" },
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateFuotaTask must succeed, got {status} {created}"
    );
    created["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the create mints an Id, got {created}"))
        .to_string()
}

/// `StartFuotaTask` for the instant `requested`.
async fn start_task(router: &MultiServiceRouter, id: &str, requested: &str) -> (u16, Value) {
    iotwireless(
        router,
        "PUT",
        &format!("/fuota-tasks/{id}"),
        Some(json!({ "LoRaWAN": { "StartTime": requested } })),
    )
    .await
}

/// What `GetFuotaTask` reports for `id`.
async fn read_task(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let (status, task) = iotwireless(router, "GET", &format!("/fuota-tasks/{id}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetFuotaTask must succeed, got {status} {task}"
    );
    task
}

/// Assert the task `id` is still exactly as its create left it: unscheduled.
async fn assert_unscheduled(router: &MultiServiceRouter, case: &str, id: &str) {
    let task = read_task(router, case, id).await;
    assert_eq!(
        task["Status"],
        json!(STATUS_PENDING),
        "case {case:?}: a refused start must leave the task pending, got {:?}",
        task["Status"]
    );
    assert_eq!(
        task["LoRaWAN"]["StartTime"],
        Value::Null,
        "case {case:?}: a refused start must leave no start time, got {:?}",
        task["LoRaWAN"]["StartTime"]
    );
}

/// Assert the task `id` is scheduled for `requested`.
async fn assert_scheduled(router: &MultiServiceRouter, case: &str, id: &str, requested: &str) {
    let task = read_task(router, case, id).await;
    assert_eq!(
        task["Status"],
        json!(STATUS_SESSION_WAITING),
        "case {case:?}: an accepted start must move the task to a session waiting, got {:?}",
        task["Status"]
    );
    assert_eq!(
        task["LoRaWAN"]["StartTime"],
        json!(requested),
        "case {case:?}: expected the task to start at {requested:?}, got {:?}",
        task["LoRaWAN"]["StartTime"]
    );
}

/// One location row: the bucket and key a task's image location spells.
struct Location {
    case: &'static str,
    /// The infix of this row's resource names, so no two rows collide.
    key: &'static str,
    bucket: &'static str,
    object_key: &'static str,
}

/// The locations under test: a nested key, a key directly under the bucket, a key carrying
/// mixed case and separator characters, and another bucket altogether — so neither half of the
/// sentence can have come from a constant rather than from the task.
const LOCATIONS: &[Location] = &[
    Location {
        case: "an image at a nested key",
        key: "nested",
        bucket: "iotwireless-firmware-store",
        object_key: "firmware/2026/04/update.bin",
    },
    Location {
        case: "an image directly under the bucket",
        key: "root",
        bucket: "iotwireless-firmware-store",
        object_key: "update.bin",
    },
    Location {
        case: "an image whose key carries mixed case and separators",
        key: "mixed-case",
        bucket: "iotwireless-firmware-store",
        object_key: "Firmware_Images/v1.2.3/UPDATE.BIN",
    },
    Location {
        case: "an image in another bucket altogether",
        key: "other-bucket",
        bucket: "iotwireless-firmware-store-eu",
        object_key: "firmware/update.bin",
    },
];

/// A refused start names the two halves of the TASK's own image location and the TASK's own
/// role, whatever form that location takes, and leaves the task unscheduled.
#[tokio::test]
async fn a_refused_start_names_the_tasks_own_image_location_and_role() {
    let router = emulator();
    for bucket in ["iotwireless-firmware-store", "iotwireless-firmware-store-eu"] {
        given_bucket(&router, bucket).await;
    }
    let requested = date_time_in(START_LEAD);

    for location in LOCATIONS {
        given_object(&router, location.bucket, location.object_key).await;
        // A role carrying no policy at all, so what the refusal has to name is the location,
        // which is what this table varies.
        let role = format!("{}-image-role", location.key);
        given_role(&router, location.case, &role, None).await;
        let role_arn = role_arn(&role);
        let image = format!("s3://{}/{}", location.bucket, location.object_key);
        let id = given_task(
            &router,
            location.case,
            &format!("{}-task", location.key),
            &image,
            &role_arn,
        )
        .await;

        let (status, body) = start_task(&router, &id, &requested).await;
        assert_eq!(
            status, 400,
            "case {:?}: a role that may not read {image:?} must be refused, got {status} {body}",
            location.case
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {:?}: expected a ValidationException, got {body}",
            location.case
        );
        let expected = unreadable_message(location.bucket, location.object_key, &role_arn);
        assert_eq!(
            body["Message"],
            json!(expected),
            "case {:?}: expected {expected:?}, got {:?}",
            location.case,
            body["Message"]
        );
        assert_unscheduled(&router, location.case, &id).await;
    }
}

/// One row of the table below: which side states the permission on the image's read.
struct Stated {
    case: &'static str,
    key: &'static str,
    /// The statements in force on the row's role, rendered against the image's ARN.
    identity: Option<fn(&str) -> Value>,
    /// The policy in force on the image's bucket, rendered against the image's ARN and the
    /// row's role ARN.
    bucket: Option<fn(&str, &str) -> Value>,
    /// Whether the start is accepted.
    accepted: bool,
}

/// One statement of `effect` over the read of `resource`, naming no principal — an identity
/// document's form.
fn identity_statement(effect: &str, resource: &str) -> Value {
    json!([{ "Effect": effect, "Action": READ_ACTION, "Resource": resource }])
}

/// A bucket policy with one statement of `effect` over the read of `resource` for `principal`,
/// named by the key the element uses for that kind of principal.
fn bucket_policy(effect: &str, principal: Value, resource: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": effect,
            "Principal": principal,
            "Action": READ_ACTION,
            "Resource": resource,
        }],
    })
}

/// The rows: the role's own documents, the bucket's policy naming the role, the bucket's policy
/// naming the service this image is fetched by, and a bucket that denies what the role allows.
const STATED: &[Stated] = &[
    Stated {
        case: "the role's own documents allow the read",
        key: "by-role",
        identity: Some(|image| identity_statement("Allow", image)),
        bucket: None,
        accepted: true,
    },
    Stated {
        case: "the bucket's policy allows the role the read while its own documents are silent",
        key: "by-bucket-role",
        identity: None,
        bucket: Some(|image, role| bucket_policy("Allow", json!({ "AWS": role }), image)),
        accepted: true,
    },
    Stated {
        case: "the bucket's policy opens the image to this service while the role is silent",
        key: "by-bucket-service",
        identity: None,
        bucket: Some(|image, _role| {
            bucket_policy("Allow", json!({ "Service": SERVICE_PRINCIPAL }), image)
        }),
        accepted: true,
    },
    Stated {
        case: "the bucket's policy denies the read the role's own documents allow",
        key: "denied-by-bucket",
        identity: Some(|image| identity_statement("Allow", image)),
        bucket: Some(|image, role| bucket_policy("Deny", json!({ "AWS": role }), image)),
        accepted: false,
    },
    Stated {
        case: "neither side states anything about the read",
        key: "stated-nowhere",
        identity: None,
        bucket: None,
        accepted: false,
    },
];

/// Both documents in force on the read decide the start: an `Allow` from either side grants it
/// and a `Deny` from either refuses it, and a read neither side allows is refused.
#[tokio::test]
async fn both_documents_in_force_on_the_image_decide_the_start() {
    let router = emulator();
    let requested = date_time_in(START_LEAD);
    let object_key = "firmware/update.bin";

    for row in STATED {
        // One bucket per row, so the policy a row attaches is in force on its own image only.
        let bucket = format!("iotwireless-stated-{}", row.key);
        given_bucket(&router, &bucket).await;
        given_object(&router, &bucket, object_key).await;
        let image_arn = object_arn(&bucket, object_key);
        let role = format!("iotwireless-stated-{}", row.key);
        given_role(
            &router,
            row.case,
            &role,
            row.identity.map(|render| render(&image_arn)),
        )
        .await;
        let role_arn = role_arn(&role);
        if let Some(render) = row.bucket {
            given_bucket_policy(&router, &bucket, &render(&image_arn, &role_arn)).await;
        }
        let image = format!("s3://{bucket}/{object_key}");
        let id = given_task(&router, row.case, &format!("{}-task", row.key), &image, &role_arn)
            .await;

        let (status, body) = start_task(&router, &id, &requested).await;
        if row.accepted {
            assert_eq!(
                status, 204,
                "case {:?}: expected the start to be accepted, got {status} {body}",
                row.case
            );
            assert_scheduled(&router, row.case, &id, &requested).await;
        } else {
            assert_eq!(
                status, 400,
                "case {:?}: expected the start to be refused, got {status} {body}",
                row.case
            );
            assert_eq!(
                error_code(&body),
                "ValidationException",
                "case {:?}: expected a ValidationException, got {body}",
                row.case
            );
            let expected = unreadable_message(&bucket, object_key, &role_arn);
            assert_eq!(
                body["Message"],
                json!(expected),
                "case {:?}: expected {expected:?}, got {:?}",
                row.case,
                body["Message"]
            );
            assert_unscheduled(&router, row.case, &id).await;
        }
    }
}

/// A question the account's records do not ANSWER refuses nothing: a task whose role this
/// account's IAM holds nothing under — however that role ARN is spelled — says nothing about
/// whether the image can be read, and its image IS held, so the start is accepted and the task
/// is scheduled for the instant asked for.
#[tokio::test]
async fn a_role_iam_holds_nothing_under_refuses_no_start() {
    let router = emulator();
    let bucket = "iotwireless-unanswered-store";
    let object_key = "firmware/update.bin";
    given_bucket(&router, bucket).await;
    given_object(&router, bucket, object_key).await;
    let image = format!("s3://{bucket}/{object_key}");
    let requested = date_time_in(START_LEAD);

    // A role IAM DOES hold, carrying the read, so these rows differ from it only in that
    // nothing was ever created under the ARN they name.
    given_role(
        &router,
        "a held role",
        "iotwireless-unanswered-held",
        Some(identity_statement("Allow", &object_arn(bucket, object_key))),
    )
    .await;

    for (case, task_role) in [
        (
            "a role nothing was ever created under",
            role_arn("iotwireless-unanswered-absent"),
        ),
        (
            "a role under a path IAM holds nothing under",
            format!(
                "arn:aws:iam::{}:role/service-role/iotwireless-unanswered-absent",
                engine::emulator_account_id()
            ),
        ),
        (
            "a role name that is a prefix of one this account holds",
            role_arn("iotwireless-unanswered-hel"),
        ),
    ] {
        let id = given_task(&router, case, "unanswered-task", &image, &task_role).await;
        let (status, body) = start_task(&router, &id, &requested).await;
        assert_eq!(
            status, 204,
            "case {case:?}: nothing establishes that the image cannot be read, so the start \
             must be accepted, got {status} {body}"
        );
        assert_scheduled(&router, case, &id, &requested).await;
    }
}
