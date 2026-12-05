// SPDX-License-Identifier: CC0-1.0

//! What a log destination this service ACCEPTS holds afterwards, and what an application's
//! log settings report once they have been set and turned off again.
//!
//! "The log bucket must have permissions that give Amazon GameLift Streams access to write
//! the log files" (`UpdateApplicationInput$ApplicationLogOutputUri`,
//! `smithy_query(query="doc", shape="UpdateApplicationInput",
//! member="ApplicationLogOutputUri")`), and the service's check of that permission is the
//! WRITE: a destination it takes holds exactly one object at the place the destination names,
//! under a name that is fixed text — only the bucket and the place come from the request. The
//! model says nothing further about that object, so its name is recorded behaviour.
//!
//! Beside it, the second rule the same path settles: the log settings an answer reports are
//! the ones the record CARRIES. An empty path list and an empty destination are values the
//! model admits (`FilePaths length 0..10`, `ApplicationLogOutputUri pattern ^$|^s3://…`), so
//! the settings a request turned off carry and report those empty values, and only settings
//! that were never set report neither member.
//!
//! Every case goes through the front door a client uses, against a router that mounts this
//! service beside this emulator's own Amazon S3 on ONE engine, so the bucket policies are
//! real ones staged through Amazon S3's own API and the objects asserted on are real objects
//! of that store. The refusal envelope, the merge rules and the pair rule of the same
//! operation are pinned in `tests/all/update_application.rs`, whose helpers this suite
//! drives.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::application_read_projection::{emulator_with_staged_content, s3, staged_source_uri};
use super::stream_workflow::text;
use super::update_application::{
    assert_refused, create_application, documented_log_grant, get_application, log_settings,
    policy, stage_log_bucket, statement, update_application, WRITE_DENIED,
};

/// The one name this service gives the object its check of a log destination leaves there.
/// Fixed text: only the bucket and the place under it come from the request.
const ACCESS_CHECK: &str = "gameliftstreams-logs-access-check";

/// The keys this emulator's Amazon S3 holds under `prefix` of `bucket`, in the order the
/// listing answers them.
async fn keys_under(
    router: &MultiServiceRouter,
    bucket: &str,
    prefix: &str,
    case: &str,
) -> Vec<String> {
    let listed = s3(router)
        .list_objects_v2()
        .bucket(bucket)
        .prefix(prefix)
        .send()
        .await
        .unwrap_or_else(|failure| {
            panic!("case {case:?}: Amazon S3 must list {bucket}/{prefix}, got {failure:?}")
        });
    listed
        .contents()
        .iter()
        .map(|object| object.key().unwrap_or_default().to_string())
        .collect()
}

/// The place a destination names, as a listing prefix: the path under the bucket, with the
/// separator supplied where the value left it out.
fn listing_prefix(path: &str) -> String {
    match path.is_empty() || path.ends_with('/') {
        true => path.to_string(),
        false => format!("{path}/"),
    }
}

/// RULE: a log destination this service ACCEPTS is one it has written into — the place the
/// accepted `ApplicationLogOutputUri` names holds exactly one object, the fixed-named
/// access-check object — and a destination it refuses leaves that place untouched.
///
/// The rows differ along what the rule generalises over: where under the bucket the
/// destination points (one prefix, a nested prefix, the bucket root), whether the value
/// carries the trailing separator, whether the bucket's policy opens the write at all, and a
/// destination configured twice.
#[tokio::test]
async fn an_accepted_log_destination_holds_the_object_the_check_wrote() {
    let router = emulator_with_staged_content().await;
    let source = staged_source_uri();

    // (case, the path under the bucket the destination names, whether the bucket's policy
    // opens the write to this service, the status the update is answered with)
    let rows: Vec<(&str, &str, bool, u16)> = vec![
        (
            "one prefix, with the trailing separator",
            "applogs/",
            true,
            200,
        ),
        ("one prefix, without it", "applogs", true, 200),
        ("the bucket root, with the bare separator", "", true, 200),
        (
            "a nested prefix, with the trailing separator",
            "games/one/logs/",
            true,
            200,
        ),
        ("a nested prefix, without it", "games/one/logs", true, 200),
        (
            "a bucket whose policy denies this service the write",
            "applogs/",
            false,
            400,
        ),
    ];

    for (index, (case, path, opens, expected)) in rows.into_iter().enumerate() {
        // A bucket of its own per row, so the listing below sees this row's writes and no
        // other's.
        let bucket = format!("gls-check-{index}");
        let document = match opens {
            true => documented_log_grant(&bucket),
            false => policy(vec![statement(
                "Deny",
                "gameliftstreams.amazonaws.com",
                &["s3:PutObject"],
                &[format!("arn:aws:s3:::{bucket}/*")],
            )]),
        };
        stage_log_bucket(&router, &bucket, Some(document)).await;
        let destination = match path.is_empty() {
            true => format!("s3://{bucket}/"),
            false => format!("s3://{bucket}/{path}"),
        };
        let created = create_application(
            &router,
            &format!("access-check-case-{index}"),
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
        match expected {
            200 => assert_eq!(
                status, 200,
                "case {case:?} ({destination}): expected 200, got {status} {answered}"
            ),
            // A destination the bucket does not open is the operation's client-input
            // refusal, which `update_application.rs` pins the wording of.
            _ => assert_refused(
                status,
                &answered,
                400,
                "ValidationException",
                WRITE_DENIED,
                case,
            ),
        }

        let prefix = listing_prefix(path);
        let expected_keys: Vec<String> = match expected {
            200 => vec![format!("{prefix}{ACCESS_CHECK}")],
            _ => Vec::new(),
        };
        // The WHOLE bucket, so the one object is the only one anywhere in it.
        let keys = keys_under(&router, &bucket, "", case).await;
        assert_eq!(
            keys, expected_keys,
            "case {case:?} ({destination}): expected {expected_keys:?} in {bucket}, got {keys:?}"
        );
        // ... and the place the destination named is where it sits.
        let keys = keys_under(&router, &bucket, &prefix, case).await;
        assert_eq!(
            keys, expected_keys,
            "case {case:?} ({destination}): expected {expected_keys:?} under {bucket}/{prefix}, \
             got {keys:?}"
        );

        if expected != 200 {
            continue;
        }

        // The object carries no content: what it establishes is that the write reaches the
        // place, not anything about a log file.
        let read = s3(&router)
            .head_object()
            .bucket(&bucket)
            .key(format!("{prefix}{ACCESS_CHECK}"))
            .send()
            .await
            .unwrap_or_else(|failure| {
                panic!(
                    "case {case:?}: Amazon S3 must hold the access-check object, got {failure:?}"
                )
            });
        assert_eq!(
            read.content_length(),
            Some(0),
            "case {case:?}: the access-check object carries no content, got {read:?}"
        );

        // Configuring the same destination again leaves the place holding that one object.
        let (status, again) = update_application(
            &router,
            &id,
            json!({
                "ApplicationLogPaths": ["logs/game.log", "logs/second.log"],
                "ApplicationLogOutputUri": destination.clone(),
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?} ({destination}): expected a second 200, got {status} {again}"
        );
        let keys = keys_under(&router, &bucket, &prefix, case).await;
        assert_eq!(
            keys,
            vec![format!("{prefix}{ACCESS_CHECK}")],
            "case {case:?} ({destination}): a destination configured twice holds the one \
             object, got {keys:?}"
        );
    }
}

/// One step of the round trip below: the case, the PATCH body it sends (none for the state
/// the create left), the log settings every read must then report, and the raw
/// `ApplicationLogPaths` member those reads must carry.
type RoundTripStep = (
    &'static str,
    Option<Value>,
    (Vec<String>, Option<String>),
    Value,
);

/// RULE: each call's answer and every later read report the log settings the record CARRIES
/// — so the three states of an application's log settings are distinguishable: never set
/// (neither member reported), set (the paths and the destination), and turned off (the empty
/// values that turned them off).
///
/// Both members are asserted in their RAW form as well as through the settings helper, so a
/// member an answer omits is distinguished from one it reports empty.
#[tokio::test]
async fn the_log_settings_round_trip_reports_what_each_call_left() {
    let router = emulator_with_staged_content().await;
    let source = staged_source_uri();
    let bucket = "gls-check-roundtrip";
    stage_log_bucket(&router, bucket, Some(documented_log_grant(bucket))).await;
    let destination = format!("s3://{bucket}/applogs");

    let created = create_application(
        &router,
        "log-settings-round-trip",
        Some(&source),
        &[],
        None,
    )
    .await;
    let id = text(&created, "/Id", "never set");

    let steps: Vec<RoundTripStep> = vec![
        ("never set", None, (Vec::new(), None), Value::Null),
        (
            "set",
            Some(json!({
                "ApplicationLogPaths": ["logs", "$HOME/.local/share/run.log"],
                "ApplicationLogOutputUri": destination.clone(),
            })),
            (
                vec!["logs".to_string(), "$HOME/.local/share/run.log".to_string()],
                Some(destination.clone()),
            ),
            json!(["logs", "$HOME/.local/share/run.log"]),
        ),
        (
            "turned off",
            Some(json!({"ApplicationLogPaths": [], "ApplicationLogOutputUri": ""})),
            (Vec::new(), Some(String::new())),
            json!([]),
        ),
    ];

    for (case, patch, expected, raw_paths) in steps {
        if let Some(patch) = patch {
            let (status, answered) = update_application(&router, &id, patch).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected UpdateApplication 200, got {status} {answered}"
            );
            assert_eq!(
                log_settings(&answered),
                expected,
                "case {case:?}: the update answers the settings it left, got {answered}"
            );
            assert_eq!(
                answered["ApplicationLogPaths"], raw_paths,
                "case {case:?}: expected ApplicationLogPaths {raw_paths}, got {answered}"
            );
        }
        let read = get_application(&router, &id, case).await;
        assert_eq!(
            log_settings(&read),
            expected,
            "case {case:?}: the read reports the settings the record carries, got {read}"
        );
        assert_eq!(
            read["ApplicationLogPaths"], raw_paths,
            "case {case:?}: expected ApplicationLogPaths {raw_paths}, got {read}"
        );
    }
}

/// RULE: only a destination an update CONFIGURES is written into — an update that carries no
/// destination, and one that turns log collection off, leaves every bucket exactly as it
/// found it.
#[tokio::test]
async fn an_update_that_configures_no_destination_writes_no_object() {
    let router = emulator_with_staged_content().await;
    let source = staged_source_uri();
    let bucket = "gls-check-untouched";
    stage_log_bucket(&router, bucket, Some(documented_log_grant(bucket))).await;

    let created = create_application(
        &router,
        "no-destination-configured",
        Some(&source),
        &[],
        None,
    )
    .await;
    let id = text(&created, "/Id", "no destination configured");

    for (case, body) in [
        (
            "the description alone",
            json!({"Description": "renamed-only"}),
        ),
        (
            "log collection turned off",
            json!({"ApplicationLogPaths": [], "ApplicationLogOutputUri": ""}),
        ),
    ] {
        let (status, answered) = update_application(&router, &id, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} {answered}"
        );
        let keys = keys_under(&router, bucket, "", case).await;
        assert!(
            keys.is_empty(),
            "case {case:?}: no object may be written into a bucket no destination names, \
             got {keys:?}"
        );
    }
}
