// SPDX-License-Identifier: CC0-1.0

//! How this service answers a request that needs an archive to be `ACTIVE` when it is not,
//! and the ARN every archive response carries, end to end over the wire.
//!
//! Every assertion here goes through the real request path — `MultiServiceRouter::dispatch`
//! with `awsJson1_0` bodies, `POST /` and `X-Amz-Target: MailManagerSvc.<Operation>` — so
//! what it pins is the emulator's HTTP behaviour, not an internal helper.
//!
//! RULE (the state gate): an operation that needs an archive to be in the `ACTIVE` state
//! refuses one that is not with the modelled `ValidationException` — HTTP 400 — whatever the
//! request asked it to do, and the refusal echoes neither the id the request carried nor the
//! state the archive is in. The SENTENCE is the one its own surface states: a change to the
//! archive RESOURCE answers `Archive is not Active`, while the archive-scoped JOB operations
//! answer `Archive is not active.` — the same two surfaces that word the lookup miss
//! differently (`Archive <id> not found.` against `Archive not found.`). `ArchiveState` is an
//! enum of `ACTIVE | PENDING_DELETION`
//! (`smithy_query(query="shape",shape="ArchiveState")`), so `DeleteArchive` is what puts an
//! archive outside `ACTIVE`.
//!
//! The table spans what that generalises over: the operations that need an `ACTIVE` archive
//! (a change to its attributes, and the archive-scoped job operations), what the request
//! asked each to do (a rename, a new retention, both at once, a new search job, each of the
//! two job listings), and the archive's own history (deleted straight after create, and
//! renamed first). `StartArchiveExport` is left out: it is still a scaffold, so it answers
//! `501` for every input and has no state gate to reach. A `DeleteArchive` of an archive
//! already pending deletion is a different condition — the delete it asks for is already
//! under way, which is the conflict that operation models — and `archive_lifecycle.rs` pins
//! it.
//!
//! RULE (the ARN): the ARN an archive holds is built from one formatter, in the Mail Manager
//! archive ARN space `arn:<partition>:ses:<region>:<account>:` followed by the single
//! resource-type token `mailmanager-archive` and the archive's own id — so the read that
//! reports it and the tag surface that resolves it agree, and an update does not move it.
//!
//! Nothing here waits for a clock: the state gate is reached from the instant the delete
//! returns.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_mailmanager_mailmanagersvc::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region the test signs for; the ARNs the service returns must carry it.
const REGION: &str = "eu-west-1";

/// The account id every emulated ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The sentence the state gate of the archive RESOURCE surface refuses with, spelled out here
/// rather than read off the implementation so a change of wording fails this suite.
const ARCHIVE_NOT_ACTIVE: &str = "Archive is not Active";

/// The sentence the state gate of the archive-scoped JOB surface refuses with, spelled out for
/// the same reason.
const ARCHIVE_JOB_NOT_ACTIVE: &str = "Archive is not active.";

/// The resource type an archive's ARN carries, spelled out for the same reason.
const ARCHIVE_RESOURCE_TYPE: &str = "mailmanager-archive";

/// One emulator holding one MailManager service on one shared engine.
struct Harness {
    router: MultiServiceRouter,
}

impl Harness {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The signature itself is not under test here, and the fixed test credential below
        // is not this process's signing key.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    /// Call one operation and return `(http status, parsed body)`.
    async fn call(&self, operation: &str, body: Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.0")
            .header("x-amz-target", format!("MailManagerSvc.{operation}"))
            // A signed SDK request routes by its SigV4 credential scope, whose 4th field is
            // this service's signing name (`ses`) and whose 3rd is the region the response's
            // ARNs must use.
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261021/{REGION}/ses/aws4_request, \
                     SignedHeaders=host;x-amz-target, Signature=0000"
                ),
            )
            .body(bytes::Bytes::from(
                serde_json::to_vec(&body).expect("the request body serializes"),
            ))
            .expect("a valid HTTP request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            json!({})
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// Create an archive and return its `ArchiveId`, failing the test on any refusal.
    async fn create(&self, name: &str) -> String {
        let (status, out) = self.call("CreateArchive", json!({ "ArchiveName": name })).await;
        assert_eq!(
            status, 200,
            "case {name:?}: expected CreateArchive to answer 200, got {status} {out:?}"
        );
        out["ArchiveId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {name:?}: CreateArchive returned no ArchiveId: {out:?}"))
            .to_string()
    }

    /// `DeleteArchive` the archive, which moves it out of `ACTIVE`.
    async fn delete(&self, archive_id: &str) {
        let (status, out) = self
            .call("DeleteArchive", json!({ "ArchiveId": archive_id }))
            .await;
        assert_eq!(
            status, 200,
            "expected DeleteArchive to answer 200, got {status} {out:?}"
        );
    }
}

/// The wire error code of a failure body: the `__type` member, without its namespace.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .split('#')
        .next_back()
        .unwrap_or_default()
        .to_string()
}

/// The `Message` of a failure body, whichever casing the protocol put it under.
fn error_message(body: &Value) -> Option<&str> {
    body["Message"].as_str().or_else(|| body["message"].as_str())
}

/// One row's request, built from the `ArchiveId` of the archive that row created: the
/// operation to call, the body to call it with, and the sentence that surface refuses with.
type RequestOfArchive = fn(&str) -> (&'static str, Value, &'static str);

/// Every operation that needs an `ACTIVE` archive refuses one that is not with the same
/// status, the same error shape and the same fixed sentence — and changes nothing while
/// doing so.
#[tokio::test]
async fn an_archive_that_is_not_active_is_refused_as_a_validation_failure() {
    // Rows: the request, and whether the archive was renamed before it was deleted. The
    // body is built per row from the id the row's own archive was created as.
    let requests: [(&str, RequestOfArchive); 6] = [
        ("a rename", |id| {
            (
                "UpdateArchive",
                json!({ "ArchiveId": id, "ArchiveName": "renamed-after-delete" }),
                ARCHIVE_NOT_ACTIVE,
            )
        }),
        ("a new retention", |id| {
            (
                "UpdateArchive",
                json!({ "ArchiveId": id, "Retention": { "RetentionPeriod": "THREE_MONTHS" } }),
                ARCHIVE_NOT_ACTIVE,
            )
        }),
        ("a rename and a new retention at once", |id| {
            (
                "UpdateArchive",
                json!({
                    "ArchiveId": id,
                    "ArchiveName": "renamed-and-retained",
                    "Retention": { "RetentionPeriod": "NINE_MONTHS" },
                }),
                ARCHIVE_NOT_ACTIVE,
            )
        }),
        ("a new search job", |id| {
            (
                "StartArchiveSearch",
                json!({
                    "ArchiveId": id,
                    // Any pair inside `Timestamp`'s range does; these are epoch seconds a
                    // day apart.
                    "FromTimestamp": 1_761_000_000.0,
                    "ToTimestamp": 1_761_086_400.0,
                    "MaxResults": 10,
                }),
                ARCHIVE_JOB_NOT_ACTIVE,
            )
        }),
        ("the search listing", |id| {
            (
                "ListArchiveSearches",
                json!({ "ArchiveId": id }),
                ARCHIVE_JOB_NOT_ACTIVE,
            )
        }),
        ("the export listing", |id| {
            (
                "ListArchiveExports",
                json!({ "ArchiveId": id }),
                ARCHIVE_JOB_NOT_ACTIVE,
            )
        }),
    ];

    for (index, (case, request)) in requests.into_iter().enumerate() {
        for renamed in [false, true] {
            let harness = Harness::new();
            let case = format!("{case}, renamed first: {renamed}");
            let created_as = format!("gate-{index}-{renamed}");
            let archive_id = harness.create(&created_as).await;
            let name_before = if renamed {
                let renamed_to = format!("{created_as}-renamed");
                let (status, out) = harness
                    .call(
                        "UpdateArchive",
                        json!({ "ArchiveId": &archive_id, "ArchiveName": &renamed_to }),
                    )
                    .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: the rename of an ACTIVE archive must be accepted, got \
                     {status} {out:?}"
                );
                renamed_to
            } else {
                created_as
            };
            harness.delete(&archive_id).await;

            let (operation, body, expected_message) = request(&archive_id);
            let (status, out) = harness.call(operation, body).await;
            assert_eq!(
                status, 400,
                "case {case:?} ({operation}): a non-ACTIVE archive must be refused with 400, \
                 got {status} {out:?}"
            );
            assert_eq!(
                error_code(&out),
                "ValidationException",
                "case {case:?} ({operation}): unexpected error code, got {out:?}"
            );
            assert_eq!(
                error_message(&out),
                Some(expected_message),
                "case {case:?} ({operation}): expected {expected_message:?}, got {out:?}"
            );
            // The sentence is wholly fixed: it states neither the id nor the state.
            let message = error_message(&out).unwrap_or_default();
            assert!(
                !message.contains(archive_id.as_str()) && !message.contains("PENDING_DELETION"),
                "case {case:?} ({operation}): the message must echo neither the id nor the \
                 state, got {out:?}"
            );

            // The refusal applied nothing: the archive still carries the name it held and is
            // still readable in the state the delete left it in.
            let (status, after) = harness
                .call("GetArchive", json!({ "ArchiveId": &archive_id }))
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: a pending-deletion archive must still resolve, got {status} \
                 {after:?}"
            );
            assert_eq!(
                (after["ArchiveName"].as_str(), after["ArchiveState"].as_str()),
                (Some(name_before.as_str()), Some("PENDING_DELETION")),
                "case {case:?}: the refused request must have changed nothing, got {after:?}"
            );
            assert_eq!(
                after["Retention"]["RetentionPeriod"].as_str(),
                Some("PERMANENT"),
                "case {case:?}: the refused request must not have moved the retention, got \
                 {after:?}"
            );
        }
    }
}

/// The ARN an archive holds is reported by its read and resolves back to that same archive
/// on the tag surface, and an update does not re-mint it.
///
/// `GetArchive` is the one archive response carrying an `ArchiveArn`
/// (`smithy_query(query="operation",operation="CreateArchive,ListArchives")`: neither the
/// create nor the listing declares the member), and the tag operations take the same ARN
/// through `TaggableResourceArn` — so a token that is not the one this service's archives are
/// addressed by would be visible as a tag write that resolves to nothing.
#[tokio::test]
async fn every_archive_response_carries_the_same_archive_arn() {
    let harness = Harness::new();

    // Rows: archives created with names of different shapes, so the ARN is read off several
    // archives rather than the only one there is.
    for name in ["arn-1", "arn_two", "ab", "A-very-Long-archive-name-0123456789"] {
        let archive_id = harness.create(name).await;
        let expected =
            format!("arn:aws:ses:{REGION}:{ACCOUNT}:{ARCHIVE_RESOURCE_TYPE}/{archive_id}");

        let (status, read) = harness
            .call("GetArchive", json!({ "ArchiveId": &archive_id }))
            .await;
        assert_eq!(
            status, 200,
            "case {name:?}: expected GetArchive to answer 200, got {status} {read:?}"
        );
        assert_eq!(
            read["ArchiveArn"].as_str(),
            Some(expected.as_str()),
            "case {name:?}: GetArchive must report {expected:?}, got {read:?}"
        );

        // The ARN the read hands out is the one the tag surface resolves to this archive.
        let (status, out) = harness
            .call(
                "TagResource",
                json!({
                    "ResourceArn": &expected,
                    "Tags": [{ "Key": "team", "Value": "mail" }],
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {name:?}: the reported ARN must be taggable, got {status} {out:?}"
        );
        let (status, tags) = harness
            .call("ListTagsForResource", json!({ "ResourceArn": &expected }))
            .await;
        assert_eq!(
            (status, tags["Tags"][0]["Key"].as_str()),
            (200, Some("team")),
            "case {name:?}: the reported ARN must read its own tags back, got {status} {tags:?}"
        );

        // An update does not re-mint the ARN: the identifier it is built from does not move.
        let (status, out) = harness
            .call(
                "UpdateArchive",
                json!({ "ArchiveId": &archive_id, "ArchiveName": format!("{name}-updated") }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {name:?}: expected UpdateArchive to answer 200, got {status} {out:?}"
        );
        let (_, after) = harness
            .call("GetArchive", json!({ "ArchiveId": &archive_id }))
            .await;
        assert_eq!(
            after["ArchiveArn"].as_str(),
            Some(expected.as_str()),
            "case {name:?}: the ARN must survive an update unchanged, got {after:?}"
        );
    }
}
