// SPDX-License-Identifier: CC0-1.0

//! `StartFuotaTask` takes the task's own firmware image AS the task's own role, so a start
//! is accepted only where that image can be READ under that role.
//!
//! The rule under test: **starting a FUOTA task is the service fetching the image the task
//! names (`FirmwareUpdateImage`, "The S3 URI points to a firmware update image that is to be
//! used with a FUOTA task") as the role it names (`FirmwareUpdateRole`, "The firmware update
//! role that is to be used with a FUOTA task"), so the start is accepted (204) only where the
//! object store HOLDS that object and the permissions in force on that role allow Amazon S3's
//! own read of it. A start whose image cannot be read that way is refused 400
//! `ValidationException` with the sentence naming the bucket, the key and the role, and
//! leaves the task unscheduled — `GetFuotaTask` still reports `Pending` and no
//! `LoRaWAN.StartTime` — while an accepted start moves the task to `FuotaSession_Waiting`
//! with `LoRaWAN.StartTime` at the instant the request asked for.**
//!
//! Only a cross-service suite can ask this: the question spans three services over ONE
//! engine exactly as `core/router/src/lib.rs` mounts them — AWS IoT Wireless for the task and
//! its start, Amazon S3 for the bucket and the image object, and IAM for the role whose
//! documents decide the read. The iotwireless crate's own suites stand the service up alone,
//! where neither of those answers anything, and a start is accepted because nothing
//! established that the image cannot be read.
//!
//! The rows differ along what the rule generalises over: WHY the image can or cannot be read
//! under the role (the read allowed on that one object, allowed over every object of its
//! bucket, allowed on another object, allowed on another bucket's objects, denied outright,
//! stated nowhere at all) and whether the object store holds the object at all. Nothing here
//! asserts how fast the host ran: every start time is far from any bound and no case waits.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The wire encoders this tree already holds: one request to the service a signing name
// serves, the `awsQuery` IAM action, the trust policy a role carries and the Region every
// call is signed for.
use crate::events_rule_firehose_target_delivery::{iam, send, trust_policy, REGION};

/// The bucket every row's image lives in.
const BUCKET: &str = "iotwireless-fuota-images";

/// Another bucket, so a row can scope its role's read to a bucket that is not the image's.
const OTHER_BUCKET: &str = "iotwireless-fuota-images-elsewhere";

/// The key every row's image is written at.
const IMAGE_KEY: &str = "images/update.bin";

/// Another key of the same bucket, so a row can scope its role's read to an object that is
/// not the image.
const OTHER_KEY: &str = "images/other.bin";

/// The key a row's task points at that NOTHING was ever written to.
const ABSENT_KEY: &str = "images/never-written.bin";

/// The service principal a role this service fetches an image as trusts.
const SERVICE_PRINCIPAL: &str = "iotwireless.amazonaws.com";

/// Amazon S3's own read of an object, which is the call a firmware transfer makes.
const READ_ACTION: &str = "s3:GetObject";

/// The `FuotaTaskStatus` a created task carries, and the one a started task carries — two of
/// the modelled values (`smithy_query(query="shape", shape="FuotaTaskStatus")`: Pending,
/// FuotaSession_Waiting, In_FuotaSession, FuotaDone, Delete_Waiting).
const STATUS_PENDING: &str = "Pending";
const STATUS_SESSION_WAITING: &str = "FuotaSession_Waiting";

/// What a row's role says about reading the image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grant {
    /// The read, on the image object itself — the least-privilege grant that covers it.
    TheImageObject,
    /// The read, on every object of the image's own bucket.
    EveryObjectOfTheBucket,
    /// The read, on another object of that same bucket.
    AnotherObjectOfTheBucket,
    /// The read, on another bucket's objects altogether.
    AnotherBucketsObjects,
    /// The read allowed over everything and DENIED on the image: an explicit no.
    DeniedOnTheImage,
    /// Nothing at all: a role created for the task and never given a policy.
    Nothing,
}

/// What `StartFuotaTask` must answer for a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// The start is accepted and the task is scheduled.
    Scheduled,
    /// The start is refused and the task is left as it was.
    Refused,
}

/// One row: a FUOTA task, the image it points at and the role it is fetched as.
struct Row {
    case: &'static str,
    /// The infix of this row's resource names, so no two rows collide.
    key: &'static str,
    /// The key under [`BUCKET`] this row's task points at.
    image_key: &'static str,
    grant: Grant,
    outcome: Outcome,
}

impl Row {
    /// The role this row's task is fetched as.
    fn role_name(&self) -> String {
        format!("{}-fuota-role", self.key)
    }

    /// That role's ARN, as the task carries it and as the refusal names it.
    fn role_arn(&self) -> String {
        format!(
            "arn:aws:iam::{}:role/{}",
            engine::emulator_account_id(),
            self.role_name()
        )
    }

    /// The `s3://` location this row's task names its image by.
    fn image(&self) -> String {
        format!("s3://{BUCKET}/{}", self.image_key)
    }

    /// The statements this row's role carries, and `None` for the role that carries none.
    fn statements(&self) -> Option<Vec<Value>> {
        let read = |resource: String| json!({
            "Effect": "Allow",
            "Action": READ_ACTION,
            "Resource": resource,
        });
        match self.grant {
            Grant::TheImageObject => Some(vec![read(object_arn(BUCKET, self.image_key))]),
            Grant::EveryObjectOfTheBucket => Some(vec![read(object_arn(BUCKET, "*"))]),
            Grant::AnotherObjectOfTheBucket => Some(vec![read(object_arn(BUCKET, OTHER_KEY))]),
            Grant::AnotherBucketsObjects => Some(vec![read(object_arn(OTHER_BUCKET, "*"))]),
            Grant::DeniedOnTheImage => Some(vec![
                read(object_arn(BUCKET, "*")),
                json!({
                    "Effect": "Deny",
                    "Action": READ_ACTION,
                    "Resource": object_arn(BUCKET, self.image_key),
                }),
            ]),
            Grant::Nothing => None,
        }
    }
}

/// The rows under test. Several must be scheduled and several refused, so neither answer can
/// be had by a service that accepts every start or refuses every one.
const ROWS: &[Row] = &[
    Row {
        case: "a role allowed the read of the task's own image",
        key: "allowed-object",
        image_key: IMAGE_KEY,
        grant: Grant::TheImageObject,
        outcome: Outcome::Scheduled,
    },
    Row {
        case: "a role allowed the read of every object of the image's bucket",
        key: "allowed-bucket",
        image_key: IMAGE_KEY,
        grant: Grant::EveryObjectOfTheBucket,
        outcome: Outcome::Scheduled,
    },
    Row {
        case: "a role carrying no policy at all",
        key: "unstated",
        image_key: IMAGE_KEY,
        grant: Grant::Nothing,
        outcome: Outcome::Refused,
    },
    Row {
        case: "a role whose read is scoped to another object of the bucket",
        key: "other-object",
        image_key: IMAGE_KEY,
        grant: Grant::AnotherObjectOfTheBucket,
        outcome: Outcome::Refused,
    },
    Row {
        case: "a role whose read is scoped to another bucket's objects",
        key: "other-bucket",
        image_key: IMAGE_KEY,
        grant: Grant::AnotherBucketsObjects,
        outcome: Outcome::Refused,
    },
    Row {
        case: "a role denied the read of the image it allows everything else of",
        key: "denied",
        image_key: IMAGE_KEY,
        grant: Grant::DeniedOnTheImage,
        outcome: Outcome::Refused,
    },
    Row {
        case: "an image the object store holds nothing at, read by a role allowed everything",
        key: "absent-object",
        image_key: ABSENT_KEY,
        grant: Grant::EveryObjectOfTheBucket,
        outcome: Outcome::Refused,
    },
];

/// The ARN an identity statement names the object `key` of `bucket` by.
fn object_arn(bucket: &str, key: &str) -> String {
    format!("arn:aws:s3:::{bucket}/{key}")
}

/// The sentence a start whose image cannot be read under its role is refused with: fixed
/// text, with the two halves of the task's own image location and its role ARN in it.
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

/// Create `bucket` in [`REGION`] and write `keys` into it.
async fn seed_bucket(router: &MultiServiceRouter, bucket: &str, keys: &[&str]) {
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
    for key in keys {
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
            "setup: PutObject({key:?}) must succeed, got {status} {}",
            String::from_utf8_lossy(&body)
        );
    }
}

/// The role `row` is fetched as: trusting this service, with the inline policy its grant
/// states, and none for the row whose role carries none.
async fn given_role(router: &MultiServiceRouter, row: &Row) {
    iam(
        router,
        row.case,
        "CreateRole",
        &[
            ("RoleName", &row.role_name()),
            ("AssumeRolePolicyDocument", &trust_policy(SERVICE_PRINCIPAL)),
        ],
    )
    .await;
    if let Some(statements) = row.statements() {
        let document = json!({ "Version": "2012-10-17", "Statement": statements }).to_string();
        iam(
            router,
            row.case,
            "PutRolePolicy",
            &[
                ("RoleName", &row.role_name()),
                ("PolicyName", "read-the-image"),
                ("PolicyDocument", &document),
            ],
        )
        .await;
    }
}

/// `at` in the RFC-3339 form `LoRaWANStartFuotaTask$StartTime`'s
/// `@timestampFormat("date-time")` declares.
fn date_time_in(lead: std::time::Duration) -> String {
    aws_smithy_types::DateTime::from(std::time::SystemTime::now() + lead)
        .fmt(aws_smithy_types::date_time::Format::DateTime)
        .expect("a representable instant")
}

/// The task `row` starts, created pointing at its own image and role; answers its `Id`.
async fn given_task(router: &MultiServiceRouter, row: &Row) -> String {
    let (status, created) = iotwireless(
        router,
        "POST",
        "/fuota-tasks",
        Some(json!({
            "Name": format!("{}-task", row.key),
            "FirmwareUpdateImage": row.image(),
            "FirmwareUpdateRole": row.role_arn(),
            "LoRaWAN": { "RfRegion": "US915" },
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {:?}: CreateFuotaTask must succeed, got {status} {created}",
        row.case
    );
    created["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {:?}: the create mints an Id, got {created}", row.case))
        .to_string()
}

#[tokio::test]
async fn a_fuota_start_is_accepted_only_where_its_role_can_read_its_image() {
    let router = emulator();
    seed_bucket(&router, BUCKET, &[IMAGE_KEY, OTHER_KEY]).await;
    seed_bucket(&router, OTHER_BUCKET, &[IMAGE_KEY]).await;

    // Far from any bound the service holds a start time to, so no row is deciding anything
    // about the clock.
    let requested = date_time_in(std::time::Duration::from_secs(50 * 60));

    for row in ROWS {
        given_role(&router, row).await;
        let id = given_task(&router, row).await;

        let (status, body) = iotwireless(
            &router,
            "PUT",
            &format!("/fuota-tasks/{id}"),
            Some(json!({ "LoRaWAN": { "StartTime": requested } })),
        )
        .await;

        match row.outcome {
            Outcome::Scheduled => assert_eq!(
                status, 204,
                "case {:?}: expected the start to be accepted, got {status} {body}",
                row.case
            ),
            Outcome::Refused => {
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
                assert_eq!(
                    body["Message"],
                    json!(unreadable_message(
                        BUCKET,
                        row.image_key,
                        &row.role_arn()
                    )),
                    "case {:?}: expected the unreadable-image sentence, got {:?}",
                    row.case,
                    body["Message"]
                );
            }
        }

        // What the task's own reader reports is the other half of the answer: a refused
        // start leaves the task exactly as its create left it, and an accepted one carries
        // the instant the request asked for.
        let (status, task) = iotwireless(&router, "GET", &format!("/fuota-tasks/{id}"), None).await;
        assert_eq!(
            status, 200,
            "case {:?}: GetFuotaTask must succeed, got {status} {task}",
            row.case
        );
        let expected_status = match row.outcome {
            Outcome::Scheduled => STATUS_SESSION_WAITING,
            Outcome::Refused => STATUS_PENDING,
        };
        assert_eq!(
            task["Status"],
            json!(expected_status),
            "case {:?}: expected Status {expected_status:?}, got {:?}",
            row.case,
            task["Status"]
        );
        let reported_start = task["LoRaWAN"]["StartTime"].clone();
        match row.outcome {
            Outcome::Scheduled => assert_eq!(
                reported_start,
                json!(requested),
                "case {:?}: expected the task to start at the requested instant, got \
                 {reported_start:?}",
                row.case
            ),
            Outcome::Refused => assert_eq!(
                reported_start,
                Value::Null,
                "case {:?}: a refused start must leave no start time, got {reported_start:?}",
                row.case
            ),
        }
    }
}

#[tokio::test]
async fn a_second_start_of_a_readable_task_conflicts_with_the_one_already_set() {
    let router = emulator();
    seed_bucket(&router, BUCKET, &[IMAGE_KEY]).await;

    let row = Row {
        case: "a task started twice",
        key: "restarted",
        image_key: IMAGE_KEY,
        grant: Grant::EveryObjectOfTheBucket,
        outcome: Outcome::Scheduled,
    };
    given_role(&router, &row).await;
    let id = given_task(&router, &row).await;

    let path = format!("/fuota-tasks/{id}");
    let start = |lead: u64| {
        let body = json!({
            "LoRaWAN": { "StartTime": date_time_in(std::time::Duration::from_secs(lead)) },
        });
        iotwireless(&router, "PUT", &path, Some(body))
    };

    let (status, body) = start(45 * 60).await;
    assert_eq!(
        status, 204,
        "the first start must be accepted, got {status} {body}"
    );

    // The image is still readable, so what the second start answers is the task's own
    // state: a start time is already set, which is the modelled conflict rather than the
    // image refusal above.
    let (status, body) = start(90 * 60).await;
    assert_eq!(
        status, 409,
        "a second start must conflict, got {status} {body}"
    );
    assert_eq!(
        error_code(&body),
        "ConflictException",
        "a second start must be a ConflictException, got {body}"
    );
    assert_eq!(
        body["Message"],
        json!(format!(
            "Can not complete step because startTime is already set for resource type \
             FuotaTask, resource Id {id}"
        )),
        "a second start must name the resource already started, got {:?}",
        body["Message"]
    );
}
