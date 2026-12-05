// SPDX-License-Identifier: CC0-1.0

//! What `UpdateApplication` changes about an application, and what it refuses.
//!
//! "Updates the mutable configuration settings for a Amazon GameLift Streams application
//! resource. You can change the Description, ApplicationLogOutputUri, and
//! ApplicationLogPaths. To update application settings, specify the application ID and
//! provide the new values. If the operation is successful, it returns the complete updated
//! set of settings for the application" (`UpdateApplication`), bound to
//! `PATCH /applications/{Identifier}` with success 200
//! (`smithy_query(query="operation", operation="UpdateApplication")`).
//!
//! The rules pinned here, each over a TABLE of inputs rather than one recorded call:
//!
//! * a member the request carries replaces the stored value and a member it omits keeps
//!   it, and an empty value is a value — the model admits both an empty
//!   `ApplicationLogPaths` (`FilePaths`, `length 0..10`) and an empty
//!   `ApplicationLogOutputUri` (`pattern ^$|^s3://…`) — so a request carrying them turns
//!   log collection off, and the settings then CARRY those empty values and report them;
//!   only settings that were never set at all report neither member. Everything else about
//!   the application is immutable here, and every answer is read back through
//!   `GetApplication` and `ListApplications`.
//! * `ApplicationLogOutputUri` is "Required if you specify one or more
//!   ApplicationLogPaths", and the rule holds over the settings the application is LEFT
//!   with: a call that clears the destination while the stored paths remain is refused
//!   with the modelled `ValidationException` (400) too.
//! * "The log bucket must have permissions that give Amazon GameLift Streams access to
//!   write the log files" (`ApplicationLogOutputUri`), so a destination whose bucket the
//!   object store answers nothing opens to this service — it carries no policy, there is no
//!   such bucket, or the policy in force denies the write — is refused with the modelled
//!   `ValidationException` (400), naming the service principal and the Amazon S3 action a
//!   log-bucket policy has to grant, and nothing is stored. Those cases go through a router
//!   that mounts this service beside this emulator's own Amazon S3 on ONE engine, so the
//!   policies they are judged against are real ones, staged through Amazon S3's own API.
//! * that check is the WRITE: a destination this service accepts holds the one object the
//!   check leaves at the place the destination names — pinned in
//!   `tests/all/log_destination_access_check.rs`, which drives it through the helpers below.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::application_read_projection::{
    application_in_ready_status, emulator_with_staged_content, poll_until, s3, staged_source_uri,
};
use super::stream_workflow::{application_body, as_label, call, emulator, text, ACCOUNT, REGION};

/// The log destination most rows below configure.
const DESTINATION: &str = "s3://gameliftstreams-app-logs/logs/";

/// A second destination, so a row can replace one with another.
const OTHER_DESTINATION: &str = "s3://gameliftstreams-other-logs/elsewhere/";

/// The message AWS refuses a half-set log configuration with, without the per-request
/// internal id this service appends to every handler-side message.
const SET_INDEPENDENTLY: &str = "'ApplicationLogOutputUri' and 'ApplicationLogPaths' cannot \
                                 be set independently, they must both be specified or both be \
                                 empty";

/// The message AWS refuses a log destination this service may not write to with, likewise.
/// The service principal and the action are this service's own, so the whole sentence is
/// fixed text for the error class.
pub(crate) const WRITE_DENIED: &str = "The 'gameliftstreams.amazonaws.com' service does not \
                                       have permission to perform s3:PutObject actions at the \
                                       specified output URI";

/// The wire error code of an error body (`__type`), or the empty string.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// One handler-side message split into the text it asserts and the per-request correlation
/// id this service appends to every one of them — a per-run value, so it is only ever
/// checked for its form.
fn without_internal_id(message: &str, case: &str) -> String {
    let (head, suffix) = message
        .rsplit_once(" (Internal ID: ")
        .unwrap_or_else(|| panic!("case {case:?}: no internal id in {message:?}"));
    let id = suffix
        .strip_suffix(')')
        .unwrap_or_else(|| panic!("case {case:?}: unterminated internal id in {message:?}"));
    assert!(
        !id.is_empty(),
        "case {case:?}: expected a correlation id in {message:?}"
    );
    head.to_string()
}

/// Assert one answer is the refusal `status`/`code` carrying `expected` as its message.
pub(crate) fn assert_refused(
    status: u16,
    body: &Value,
    expected_status: u16,
    code: &str,
    expected: &str,
    case: &str,
) {
    assert_eq!(
        status, expected_status,
        "case {case:?}: expected {expected_status}, got {status} {body}"
    );
    assert_eq!(
        error_code(body),
        code,
        "case {case:?}: expected a {code}, got {body}"
    );
    let message = text(body, "/Message", case);
    assert_eq!(
        without_internal_id(&message, case),
        expected,
        "case {case:?}: expected {expected:?}, got {message:?}"
    );
}

/// The log settings a body reports: the paths in the order they are answered, and the
/// destination, which an application that collects no logs reports none of.
pub(crate) fn log_settings(body: &Value) -> (Vec<String>, Option<String>) {
    let paths = body["ApplicationLogPaths"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| item.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default();
    let destination = body["ApplicationLogOutputUri"]
        .as_str()
        .map(ToString::to_string);
    (paths, destination)
}

/// `POST /applications` with the log settings `paths`/`destination`, asserting the 201.
pub(crate) async fn create_application(
    router: &MultiServiceRouter,
    description: &str,
    source_uri: Option<&str>,
    paths: &[&str],
    destination: Option<&str>,
) -> Value {
    let mut body = application_body(description);
    if let Some(source_uri) = source_uri {
        body["ApplicationSourceUri"] = json!(source_uri);
    }
    if !paths.is_empty() {
        body["ApplicationLogPaths"] = json!(paths);
    }
    if let Some(destination) = destination {
        body["ApplicationLogOutputUri"] = json!(destination);
    }
    let (status, created) = call(router, "POST", "/applications", Some(body)).await;
    assert_eq!(
        status, 201,
        "case {description:?}: expected CreateApplication 201, got {status} {created}"
    );
    created
}

/// `PATCH /applications/<identifier>` with `body`.
pub(crate) async fn update_application(
    router: &MultiServiceRouter,
    identifier: &str,
    body: Value,
) -> (u16, Value) {
    call(
        router,
        "PATCH",
        &format!("/applications/{}", as_label(identifier)),
        Some(body),
    )
    .await
}

/// `GET /applications/<identifier>`, asserting the 200.
pub(crate) async fn get_application(
    router: &MultiServiceRouter,
    identifier: &str,
    case: &str,
) -> Value {
    let (status, body) = call(
        router,
        "GET",
        &format!("/applications/{}", as_label(identifier)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected GetApplication 200, got {status} {body}"
    );
    body
}

/// The members no update may touch, as the create answered them.
fn immutable_members(body: &Value) -> Vec<(&'static str, Value)> {
    [
        "Arn",
        "Id",
        "ApplicationSourceUri",
        "ExecutablePath",
        "RuntimeEnvironment",
        "CreatedAt",
    ]
    .into_iter()
    .map(|member| (member, body[member].clone()))
    .collect()
}

/// One merge row: the case, the log settings the application is created with, the PATCH
/// body, and the description, paths and destination the call must leave it with — where a
/// description of `None` means the one the create stored.
type MergeRow = (
    &'static str,
    (&'static [&'static str], Option<&'static str>),
    Value,
    (
        Option<&'static str>,
        &'static [&'static str],
        Option<&'static str>,
    ),
);

/// RULE: an update replaces every member the request carries and keeps every member it
/// omits, and an empty value is a value — so an empty path list and an empty destination
/// turn log collection off, and the settings then CARRY those empty values, which every
/// read reports. Everything else about the application is immutable, and the answer is what
/// every later read reports.
///
/// The rows differ along what the rule generalises over: which of the three mutable
/// members the request carries, how many paths it sets (one, several, the modelled maximum
/// of ten, none at all), whether a value replaces another or clears it, and a request that
/// carries nothing but the identifier.
#[tokio::test]
async fn an_update_replaces_what_it_carries_and_keeps_what_it_omits() {
    let router = emulator();
    // Ten paths: `ApplicationLogPaths` is modelled `length 0..10`, so this row sits on the
    // published ceiling.
    const TEN_PATHS: &[&str] = &[
        "logs/a.log",
        "logs/b.log",
        "logs/c.log",
        "logs/d.log",
        "logs/e.log",
        "logs/f.log",
        "logs/g.log",
        "logs/h.log",
        "logs/i.log",
        "logs/j.log",
    ];
    const ONE_PATH: &[&str] = &["logs/game.log"];
    const THREE_PATHS: &[&str] = &["logs/a.log", "logs/b.utrace", "logs/c.txt"];
    const NO_PATH: &[&str] = &[];

    let rows: Vec<MergeRow> = vec![
        (
            "the description alone",
            (ONE_PATH, Some(DESTINATION)),
            json!({"Description": "renamed-application"}),
            (
                Some("renamed-application"),
                ONE_PATH,
                Some(DESTINATION),
            ),
        ),
        (
            "the destination alone, replacing the stored one",
            (ONE_PATH, Some(DESTINATION)),
            json!({"ApplicationLogOutputUri": OTHER_DESTINATION}),
            (None, ONE_PATH, Some(OTHER_DESTINATION)),
        ),
        (
            "the paths alone, replacing the stored ones",
            (ONE_PATH, Some(DESTINATION)),
            json!({"ApplicationLogPaths": THREE_PATHS}),
            (None, THREE_PATHS, Some(DESTINATION)),
        ),
        (
            "both log members, on an application that collected nothing",
            (NO_PATH, None),
            json!({
                "ApplicationLogPaths": TEN_PATHS,
                "ApplicationLogOutputUri": DESTINATION,
            }),
            (None, TEN_PATHS, Some(DESTINATION)),
        ),
        (
            "all three members at once",
            (NO_PATH, None),
            json!({
                "Description": "fully-updated",
                "ApplicationLogPaths": THREE_PATHS,
                "ApplicationLogOutputUri": DESTINATION,
            }),
            (Some("fully-updated"), THREE_PATHS, Some(DESTINATION)),
        ),
        (
            "both log members cleared, which turns log collection off",
            (THREE_PATHS, Some(DESTINATION)),
            json!({"ApplicationLogPaths": [], "ApplicationLogOutputUri": ""}),
            // The empty values the request set are what the settings now carry, so they
            // are what every read reports — an application whose settings were never set
            // is the row below, which reports neither member.
            (None, NO_PATH, Some("")),
        ),
        (
            "the paths cleared while the destination stays",
            (ONE_PATH, Some(DESTINATION)),
            json!({"ApplicationLogPaths": []}),
            (None, NO_PATH, Some(DESTINATION)),
        ),
        (
            "nothing but the identifier",
            (ONE_PATH, Some(DESTINATION)),
            json!({}),
            (None, ONE_PATH, Some(DESTINATION)),
        ),
        (
            "nothing but the identifier, on an application that collects no logs",
            (NO_PATH, None),
            json!({}),
            (None, NO_PATH, None),
        ),
    ];

    for (index, (case, (initial_paths, initial_destination), patch, expected)) in
        rows.into_iter().enumerate()
    {
        // `Description` is modelled `pattern ^[a-zA-Z0-9-_.!+@/][a-zA-Z0-9-_.!+@/ ]*$`, so
        // the row's index names the application rather than its prose label.
        let created_description = format!("merge-case-{index}");
        let created = create_application(
            &router,
            &created_description,
            None,
            initial_paths,
            initial_destination,
        )
        .await;
        let id = text(&created, "/Id", case);
        let (expected_description, expected_paths, expected_destination) = expected;
        let expected_description = expected_description
            .map_or_else(|| created_description.clone(), ToString::to_string);

        let (status, updated) = update_application(&router, &id, patch).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected UpdateApplication 200, got {status} {updated}"
        );
        // The answer is "the complete updated set of settings for the application": every
        // read of it below reports the same values.
        for (label, body) in [
            ("the update's answer", updated.clone()),
            (
                "the read that follows it",
                get_application(&router, &id, case).await,
            ),
        ] {
            assert_eq!(
                body["Description"],
                json!(expected_description),
                "case {case:?} ({label}): expected Description {expected_description:?}, got \
                 {body}"
            );
            let (paths, destination) = log_settings(&body);
            assert_eq!(
                paths,
                expected_paths
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<String>>(),
                "case {case:?} ({label}): expected ApplicationLogPaths {expected_paths:?}, \
                 got {body}"
            );
            // Asserted as an `Option`, so a member the answer OMITS is distinguished from
            // one it reports empty: the empty value a disable stored is a value.
            assert_eq!(
                destination.as_deref(),
                expected_destination,
                "case {case:?} ({label}): expected ApplicationLogOutputUri \
                 {expected_destination:?}, got {body}"
            );
            for (member, value) in immutable_members(&created) {
                assert_eq!(
                    body[member], value,
                    "case {case:?} ({label}): {member} is not changed by an update, expected \
                     {value}, got {body}"
                );
            }
            // "A timestamp that indicates when this resource was last updated": the update
            // is the last thing that happened to the record, so it is not older than the
            // create.
            let created_at = created["CreatedAt"].as_f64().unwrap_or_default();
            let last_updated = body["LastUpdatedAt"].as_f64().unwrap_or_default();
            assert!(
                last_updated >= created_at,
                "case {case:?} ({label}): LastUpdatedAt {last_updated} must not precede \
                 CreatedAt {created_at}, got {body}"
            );
        }
    }
}

/// RULE: what an update stored is what the listing reports — the one place a client sees
/// every application at once.
#[tokio::test]
async fn the_listing_reports_what_an_update_stored() {
    let router = emulator();
    let created = create_application(&router, "listed-before-update", None, &[], None).await;
    let id = text(&created, "/Id", "the listing");
    let arn = text(&created, "/Arn", "the listing");

    let (status, updated) = update_application(
        &router,
        &id,
        json!({"Description": "listed-after-update"}),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected UpdateApplication 200, got {status} {updated}"
    );

    let (status, listed) = call(&router, "GET", "/applications", None).await;
    assert_eq!(
        status, 200,
        "expected ListApplications 200, got {status} {listed}"
    );
    let described: Vec<(String, String)> = listed["Items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    (
                        item["Arn"].as_str().unwrap_or_default().to_string(),
                        item["Description"].as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    assert!(
        described.contains(&(arn.clone(), "listed-after-update".to_string())),
        "the listing must report the updated description for {arn}, got {described:?}"
    );

    // The delete that follows takes it out of the listing again, so the listing is the
    // store and not a second copy of it. "You cannot delete an application that is
    // currently being created", so the delete waits for the status the clock owes rather
    // than for a span of time.
    application_in_ready_status(&router, &id, "before the delete").await;
    let (status, deleted) = call(
        &router,
        "DELETE",
        &format!("/applications/{}", as_label(&id)),
        None,
    )
    .await;
    assert_eq!(
        status, 204,
        "expected DeleteApplication 204, got {status} {deleted}"
    );
    let (status, listed) = call(&router, "GET", "/applications", None).await;
    assert_eq!(
        status, 200,
        "expected ListApplications 200, got {status} {listed}"
    );
    // The delete completes on the clock ("DELETING: Amazon GameLift Streams is in the
    // process of deleting the application"), so the listing is looked at again until the
    // record is gone rather than after a span of time.
    let listed = poll_until(&router, "/applications", "after the delete", |body| {
        !listed_arns(body).contains(&arn)
    })
    .await;
    assert!(
        !listed_arns(&listed).contains(&arn),
        "a deleted application is not listed, got {listed}"
    );
}

/// Every ARN a `ListApplications` answer reports.
fn listed_arns(listed: &Value) -> Vec<String> {
    listed["Items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| item["Arn"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// One pair row: the case, the settings the application is created with, the PATCH body
/// and the status it must be answered with.
type PairRow = (
    &'static str,
    (&'static [&'static str], Option<&'static str>),
    Value,
    u16,
);

/// RULE: a log path is only collected where a destination is configured, over the settings
/// the call LEAVES the application with — so a request that half-sets the pair, in one
/// call or against what is already stored, is refused 400 `ValidationException`.
///
/// The rows differ along what the rule generalises over: how many paths the pair holds,
/// whether the destination is absent or empty, whether the half-setting comes from the
/// request alone or from the request against the stored settings, and the accepted
/// combinations on either side of it.
#[tokio::test]
async fn log_paths_are_only_collected_where_a_destination_is_configured() {
    let router = emulator();
    const ONE_PATH: &[&str] = &["logs/game.log"];
    const THREE_PATHS: &[&str] = &["logs/a.log", "logs/b.log", "logs/c.utrace"];
    const NO_PATH: &[&str] = &[];

    let rows: Vec<PairRow> = vec![
        (
            "one path, no destination anywhere",
            (NO_PATH, None),
            json!({"ApplicationLogPaths": ONE_PATH}),
            400,
        ),
        (
            "several paths, no destination anywhere",
            (NO_PATH, None),
            json!({"ApplicationLogPaths": THREE_PATHS}),
            400,
        ),
        (
            "paths and an empty destination in one call",
            (NO_PATH, None),
            json!({"ApplicationLogPaths": ONE_PATH, "ApplicationLogOutputUri": ""}),
            400,
        ),
        (
            "the destination cleared while the stored paths remain",
            (ONE_PATH, Some(DESTINATION)),
            json!({"ApplicationLogOutputUri": ""}),
            400,
        ),
        (
            "paths added to an application whose destination was never set",
            (NO_PATH, None),
            json!({
                "Description": "half-set-with-a-description",
                "ApplicationLogPaths": THREE_PATHS,
            }),
            400,
        ),
        (
            "paths and a destination together",
            (NO_PATH, None),
            json!({
                "ApplicationLogPaths": ONE_PATH,
                "ApplicationLogOutputUri": DESTINATION,
            }),
            200,
        ),
        (
            "paths added where a destination is already stored",
            (ONE_PATH, Some(DESTINATION)),
            json!({"ApplicationLogPaths": THREE_PATHS}),
            200,
        ),
        (
            "both cleared at once",
            (ONE_PATH, Some(DESTINATION)),
            json!({"ApplicationLogPaths": [], "ApplicationLogOutputUri": ""}),
            200,
        ),
    ];

    for (index, (case, (initial_paths, initial_destination), patch, expected)) in
        rows.into_iter().enumerate()
    {
        let description = format!("pair-case-{index}");
        let created = create_application(
            &router,
            &description,
            None,
            initial_paths,
            initial_destination,
        )
        .await;
        let id = text(&created, "/Id", case);
        let before = log_settings(&created);

        let (status, answered) = update_application(&router, &id, patch).await;
        if expected == 400 {
            assert_refused(
                status,
                &answered,
                400,
                "ValidationException",
                SET_INDEPENDENTLY,
                case,
            );
            // A refused update writes nothing: the stored settings are the ones the create
            // left, and the description is untouched.
            let after = get_application(&router, &id, case).await;
            assert_eq!(
                log_settings(&after),
                before,
                "case {case:?}: a refused update must leave the log settings alone, got \
                 {after}"
            );
            assert_eq!(
                after["Description"],
                json!(description),
                "case {case:?}: a refused update must leave the description alone, got \
                 {after}"
            );
        } else {
            assert_eq!(
                status, expected,
                "case {case:?}: expected {expected}, got {status} {answered}"
            );
        }
    }
}

/// RULE: the `Identifier` has to name an application of this service — a value in ARN form
/// naming another kind of resource is a bad value for the member (400), and one that names
/// no stored application is the resource that could not be found (404), whichever form it
/// is written in.
#[tokio::test]
async fn an_identifier_naming_no_application_is_refused() {
    let router = emulator();
    let missing = format!("arn:aws:gameliftstreams:{REGION}:{ACCOUNT}:application/a-gone");
    let group = format!("arn:aws:gameliftstreams:{REGION}:{ACCOUNT}:streamgroup/sg-1");

    for (case, identifier, expected_arn) in [
        ("a bare id no application is stored under", "a-gone".to_string(), missing.clone()),
        ("the same application named by ARN", missing.clone(), missing.clone()),
        (
            "an ARN of another Region and account",
            "arn:aws:gameliftstreams:eu-west-1:111122223333:application/a-elsewhere".to_string(),
            "arn:aws:gameliftstreams:eu-west-1:111122223333:application/a-elsewhere".to_string(),
        ),
    ] {
        let (status, body) =
            update_application(&router, &identifier, json!({"Description": "unreachable"})).await;
        assert_refused(
            status,
            &body,
            404,
            "ResourceNotFoundException",
            &format!("Resource '{expected_arn}' does not exist"),
            case,
        );
    }

    let (status, body) =
        update_application(&router, &group, json!({"Description": "unreachable"})).await;
    assert_eq!(
        status, 400,
        "case \"an ARN naming a stream group\": expected 400, got {status} {body}"
    );
    assert_eq!(
        error_code(&body),
        "ValidationException",
        "case \"an ARN naming a stream group\": expected a ValidationException, got {body}"
    );
}

/// A bucket policy statement of `effect`, granting `principal` the `actions` on
/// `resources`.
pub(crate) fn statement(
    effect: &str,
    principal: &str,
    actions: &[&str],
    resources: &[String],
) -> Value {
    json!({
        "Effect": effect,
        "Principal": {"Service": principal},
        "Action": actions,
        "Resource": resources,
    })
}

/// A whole bucket policy document of `statements`.
pub(crate) fn policy(statements: Vec<Value>) -> String {
    json!({"Version": "2012-10-17", "Statement": statements}).to_string()
}

/// The bucket policy AWS publishes for an application log bucket: the service principal,
/// the write of a log file, the objects of the bucket, scoped by the two global condition
/// keys a grant to a service principal carries.
pub(crate) fn documented_log_grant(bucket: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": "gameliftstreams.amazonaws.com"},
            "Action": ["s3:PutObject"],
            "Resource": format!("arn:aws:s3:::{bucket}/*"),
            "Condition": {
                "StringEquals": {"aws:SourceAccount": ACCOUNT},
                "ArnLike": {
                    "aws:SourceArn":
                        format!("arn:aws:gameliftstreams:{REGION}:{ACCOUNT}:application/*"),
                },
            },
        }],
    })
    .to_string()
}

/// Create `bucket` in [`REGION`] and attach `document` to it, if any.
pub(crate) async fn stage_log_bucket(
    router: &MultiServiceRouter,
    bucket: &str,
    document: Option<String>,
) {
    let created = s3(router)
        .create_bucket()
        .bucket(bucket)
        .create_bucket_configuration(
            ::aws_sdk_s3::types::CreateBucketConfiguration::builder()
                .location_constraint(::aws_sdk_s3::types::BucketLocationConstraint::from(REGION))
                .build(),
        )
        .send()
        .await;
    assert!(
        created.is_ok(),
        "Amazon S3 must create the log bucket {bucket}, got {created:?}"
    );
    if let Some(document) = document {
        let attached = s3(router)
            .put_bucket_policy()
            .bucket(bucket)
            .policy(document)
            .send()
            .await;
        assert!(
            attached.is_ok(),
            "Amazon S3 must attach the policy of {bucket}, got {attached:?}"
        );
    }
}

/// RULE: a log destination is refused where the object store answers that nothing opens its
/// bucket to this service — it holds no policy for the bucket, or no such bucket — or where
/// the policy in force DENIES this service the write; what a policy in force leaves
/// undecided is not a refusal.
///
/// The rows differ along what the rule generalises over: whether the bucket exists at all,
/// whether it carries a policy, the effect that policy states, which principal and which
/// action it names, and which prefix it is scoped to against the one the destination names.
#[tokio::test]
async fn a_log_destination_is_configured_only_where_its_bucket_opens_to_the_write() {
    let router = emulator_with_staged_content().await;
    let source = staged_source_uri();

    let granted = "gls-logs-granted";
    let unpolicied = "gls-logs-unpolicied";
    let other_action = "gls-logs-other-action";
    let other_principal = "gls-logs-other-principal";
    let denied = "gls-logs-denied";
    let prefixed = "gls-logs-prefixed";
    let absent = "gls-logs-absent";

    stage_log_bucket(&router, granted, Some(documented_log_grant(granted))).await;
    stage_log_bucket(&router, unpolicied, None).await;
    stage_log_bucket(
        &router,
        other_action,
        Some(policy(vec![statement(
            "Allow",
            "gameliftstreams.amazonaws.com",
            &["s3:GetObject"],
            &[format!("arn:aws:s3:::{other_action}/*")],
        )])),
    )
    .await;
    stage_log_bucket(
        &router,
        other_principal,
        Some(policy(vec![statement(
            "Deny",
            "cloudfront.amazonaws.com",
            &["s3:PutObject"],
            &[format!("arn:aws:s3:::{other_principal}/*")],
        )])),
    )
    .await;
    stage_log_bucket(
        &router,
        denied,
        Some(policy(vec![
            statement(
                "Allow",
                "gameliftstreams.amazonaws.com",
                &["s3:PutObject"],
                &[format!("arn:aws:s3:::{denied}/*")],
            ),
            statement(
                "Deny",
                "gameliftstreams.amazonaws.com",
                &["s3:PutObject"],
                &[format!("arn:aws:s3:::{denied}/*")],
            ),
        ]))
    )
    .await;
    stage_log_bucket(
        &router,
        prefixed,
        Some(policy(vec![statement(
            "Deny",
            "gameliftstreams.amazonaws.com",
            &["s3:PutObject"],
            &[format!("arn:aws:s3:::{prefixed}/logs/*")],
        )])),
    )
    .await;

    // (case, the destination the update configures, the status it must be answered with:
    // 400, the operation's client-input refusal, where the destination is not writable)
    let rows: Vec<(&str, String, u16)> = vec![
        (
            "a bucket carrying the documented grant",
            format!("s3://{granted}/logs/"),
            200,
        ),
        (
            "the same grant, at the root of the bucket",
            format!("s3://{granted}/"),
            200,
        ),
        (
            "a bucket carrying no policy at all",
            format!("s3://{unpolicied}/logs/"),
            400,
        ),
        (
            "a bucket the object store does not hold",
            format!("s3://{absent}/logs/"),
            400,
        ),
        (
            "a policy in force that denies this service nothing",
            format!("s3://{other_action}/logs/"),
            200,
        ),
        (
            "a policy whose deny names another service",
            format!("s3://{other_principal}/logs/"),
            200,
        ),
        (
            "a policy that allows and denies the write",
            format!("s3://{denied}/logs/"),
            400,
        ),
        (
            "a deny scoped to the prefix the destination names",
            format!("s3://{prefixed}/logs/"),
            400,
        ),
        (
            "a deny scoped to another prefix of the same bucket",
            format!("s3://{prefixed}/elsewhere/"),
            200,
        ),
    ];

    for (index, (case, destination, expected)) in rows.into_iter().enumerate() {
        let created = create_application(
            &router,
            &format!("log-bucket-case-{index}"),
            Some(&source),
            &[],
            None,
        )
        .await;
        let id = text(&created, "/Id", case);
        let (status, answered) = update_application(
            &router,
            &id,
            json!({
                "ApplicationLogPaths": ["logs/game.log"],
                "ApplicationLogOutputUri": destination.clone(),
            }),
        )
        .await;
        if expected == 200 {
            assert_eq!(
                status, 200,
                "case {case:?} ({destination}): expected 200, got {status} {answered}"
            );
            let read = get_application(&router, &id, case).await;
            assert_eq!(
                log_settings(&read),
                (
                    vec!["logs/game.log".to_string()],
                    Some(destination.clone())
                ),
                "case {case:?}: the configured destination is what the store holds, got {read}"
            );
        } else {
            assert_refused(
                status,
                &answered,
                400,
                "ValidationException",
                WRITE_DENIED,
                case,
            );
            // A refused update stores no destination at all.
            let read = get_application(&router, &id, case).await;
            assert_eq!(
                log_settings(&read),
                (Vec::new(), None),
                "case {case:?}: a refused update must store no log settings, got {read}"
            );
        }
    }
}

/// RULE: only the destination a request CONFIGURES is asked about — an update that leaves
/// the stored destination alone asks nothing of a bucket it does not touch, and one that
/// turns log collection off asks nothing of any bucket.
#[tokio::test]
async fn an_update_that_configures_no_destination_asks_nothing_of_a_bucket() {
    let router = emulator_with_staged_content().await;
    let source = staged_source_uri();
    let bucket = "gls-logs-untouched";
    stage_log_bucket(&router, bucket, Some(documented_log_grant(bucket))).await;
    let destination = format!("s3://{bucket}/logs/");

    // The destination is configured while the grant is in force.
    let created = create_application(
        &router,
        "untouched-destination",
        Some(&source),
        &[],
        None,
    )
    .await;
    let id = text(&created, "/Id", "the configured destination");
    let (status, updated) = update_application(
        &router,
        &id,
        json!({
            "ApplicationLogPaths": ["logs/game.log"],
            "ApplicationLogOutputUri": destination.clone(),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "configuring the destination: expected 200, got {status} {updated}"
    );

    // The grant is then taken away: the stored destination is not re-judged.
    let removed = s3(&router)
        .delete_bucket_policy()
        .bucket(bucket)
        .send()
        .await;
    assert!(
        removed.is_ok(),
        "Amazon S3 must remove the policy of {bucket}, got {removed:?}"
    );

    let (status, renamed) =
        update_application(&router, &id, json!({"Description": "renamed-only"})).await;
    assert_eq!(
        status, 200,
        "a description-only update: expected 200, got {status} {renamed}"
    );
    assert_eq!(
        log_settings(&renamed),
        (
            vec!["logs/game.log".to_string()],
            Some(destination.clone())
        ),
        "a description-only update keeps the stored log settings, got {renamed}"
    );

    let (status, cleared) = update_application(
        &router,
        &id,
        json!({"ApplicationLogPaths": [], "ApplicationLogOutputUri": ""}),
    )
    .await;
    assert_eq!(
        status, 200,
        "turning log collection off: expected 200, got {status} {cleared}"
    );
    assert_eq!(
        log_settings(&cleared),
        (Vec::new(), Some(String::new())),
        "turning log collection off asks nothing of any bucket and leaves the settings \
         carrying the empty values that turned it off, got {cleared}"
    );

    // And the same destination cannot be configured again while nothing grants the write.
    let (status, refused) = update_application(
        &router,
        &id,
        json!({
            "ApplicationLogPaths": ["logs/game.log"],
            "ApplicationLogOutputUri": destination,
        }),
    )
    .await;
    assert_refused(
        status,
        &refused,
        400,
        "ValidationException",
        WRITE_DENIED,
        "the grant removed",
    );
}

/// RULE: a destination whose bucket does not admit THIS SERVICE's log write is a value of
/// the request the caller has to correct, so it is refused with the operation's client-input
/// error — `ValidationException` (400), "One or more parameter values in the request fail to
/// satisfy the specified constraints" — and never with its caller-identity
/// `AccessDeniedException` (403), whose 403 a caller would read as its OWN principal lacking
/// `UpdateApplication`. The sentence names the service principal a log-bucket policy grants
/// to and the Amazon S3 action it has to grant, both this service's own
/// (`smithy_query(query="doc", shape="UpdateApplicationInput",
/// member="ApplicationLogOutputUri")`: "The log bucket must have permissions that give
/// Amazon GameLift Streams access to write the log files"), so it carries no value of the
/// request and the same sentence answers every such destination. Attaching the documented
/// bucket policy and resending the IDENTICAL update is accepted, which is what makes this
/// refusal the retry-while-the-policy-propagates class rather than a permanent denial.
///
/// The rows differ along what the rule generalises over: the form of the destination the
/// member admits (the bucket root with and without its slash, a prefix with and without a
/// trailing slash, a nested prefix), the paths collected alongside it, and the way the
/// bucket fails to admit the write (no policy at all, a policy that denies it, no such
/// bucket).
#[tokio::test]
async fn an_unwritable_destination_is_refused_as_a_bad_value_and_taken_once_granted() {
    let router = emulator_with_staged_content().await;
    let source = staged_source_uri();

    let unpolicied = "gls-retried-unpolicied";
    let denied = "gls-retried-denied";
    stage_log_bucket(&router, unpolicied, None).await;
    stage_log_bucket(
        &router,
        denied,
        Some(policy(vec![statement(
            "Deny",
            "gameliftstreams.amazonaws.com",
            &["s3:PutObject"],
            &[format!("arn:aws:s3:::{denied}/*")],
        )])),
    )
    .await;

    // (case, the destination the update configures, the paths collected into it)
    let rows: Vec<(&str, String, Vec<&str>)> = vec![
        (
            "no policy, the bucket root",
            format!("s3://{unpolicied}"),
            vec!["diagnostics/"],
        ),
        (
            "no policy, the bucket root with its slash",
            format!("s3://{unpolicied}/"),
            vec!["diagnostics/", "logs/game.log"],
        ),
        (
            "no policy, a prefix without a trailing slash",
            format!("s3://{unpolicied}/streams"),
            vec!["diagnostics/"],
        ),
        (
            "no policy, a nested prefix",
            format!("s3://{unpolicied}/streams/diagnostics/"),
            vec!["logs/game.log"],
        ),
        (
            "a policy that denies the write",
            format!("s3://{denied}/streams"),
            vec!["diagnostics/"],
        ),
        (
            "a bucket the object store does not hold",
            "s3://gls-retried-absent/streams".to_string(),
            vec!["diagnostics/"],
        ),
    ];

    for (index, (case, destination, paths)) in rows.into_iter().enumerate() {
        let created = create_application(
            &router,
            &format!("unwritable-destination-{index}"),
            Some(&source),
            &[],
            None,
        )
        .await;
        let id = text(&created, "/Id", case);
        let (status, refused) = update_application(
            &router,
            &id,
            json!({
                "ApplicationLogPaths": paths,
                "ApplicationLogOutputUri": destination.clone(),
            }),
        )
        .await;
        assert_refused(
            status,
            &refused,
            400,
            "ValidationException",
            WRITE_DENIED,
            case,
        );
        let read = get_application(&router, &id, case).await;
        assert_eq!(
            log_settings(&read),
            (Vec::new(), None),
            "case {case:?} ({destination}): a refused update stores nothing, got {read}"
        );
    }

    // The documented bucket policy is then attached to the bucket that carried none, and
    // the IDENTICAL update that was refused is accepted and read back.
    let created = create_application(&router, "granted-after-refusal", Some(&source), &[], None)
        .await;
    let id = text(&created, "/Id", "the policy attached after the refusal");
    let destination = format!("s3://{unpolicied}/streams");
    let request = json!({
        "ApplicationLogPaths": ["diagnostics/"],
        "ApplicationLogOutputUri": destination.clone(),
    });
    let (status, refused) = update_application(&router, &id, request.clone()).await;
    assert_refused(
        status,
        &refused,
        400,
        "ValidationException",
        WRITE_DENIED,
        "before the policy is attached",
    );
    let attached = s3(&router)
        .put_bucket_policy()
        .bucket(unpolicied)
        .policy(documented_log_grant(unpolicied))
        .send()
        .await;
    assert!(
        attached.is_ok(),
        "Amazon S3 must attach the documented grant of {unpolicied}, got {attached:?}"
    );
    let (status, accepted) = update_application(&router, &id, request).await;
    assert_eq!(
        status, 200,
        "the identical update, once the grant is in force: expected 200, got {status} {accepted}"
    );
    assert_eq!(
        log_settings(&accepted),
        (
            vec!["diagnostics/".to_string()],
            Some(destination.clone())
        ),
        "the accepted update answers the configured log settings, got {accepted}"
    );
    let read = get_application(&router, &id, "the policy attached after the refusal").await;
    assert_eq!(
        log_settings(&read),
        (vec!["diagnostics/".to_string()], Some(destination)),
        "the stored log settings are what a later read reports, got {read}"
    );
}
