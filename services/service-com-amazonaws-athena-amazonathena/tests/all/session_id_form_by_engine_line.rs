// SPDX-License-Identifier: CC0-1.0

//! The FORM of the `SessionId` a start hands back, and what that form makes reachable: driven
//! end to end over the same router the emulator boots (awsJson1_1,
//! `x-amz-target: AmazonAthena.<Operation>`), `StartSession` mints the id and
//! `GetResourceDashboard` is the read that measures a session ARN — the id interpolated into it
//! included — against the character constraint the service publishes for its `ResourceARN`.
//!
//! THE RULE UNDER TEST: the form of a minted `SessionId` follows the ENGINE LINE the session's
//! workgroup selected. Athena's Apache Spark line writes an id as `s-` and lower-case
//! alphanumerics, which is exactly what the session segment of the published ARN expression
//! admits ([`state::RESOURCE_ARN_PATTERN`]) — so the ARN a client ASSEMBLES from such an id is
//! read and resolves to that session's dashboard. Every other line, the PySpark line Athena
//! documents its notebooks on included, writes an id as a hyphenated UUID, which that session
//! segment does NOT admit — so an ARN assembled from one is outside the published expression and
//! a dashboard read of it is refused as the constraint it broke. Either form is inside the
//! charset every session-addressed call measures a `SessionId` against, so a session of either
//! line reads back by its own id.
//!
//! The rows differ along what the rule generalises over: the engine version the workgroup
//! selected (both Spark offers the service publishes) and how many sessions of one workgroup are
//! started — two of each, so the form is asserted of more than one minted id and two sessions
//! are never handed one id.

use serde_json::json;
use service_com_amazonaws_athena_amazonathena::state::{
    self, APACHE_SPARK_ENGINE_VERSION, ERROR_CODE_INVALID_INPUT, PYSPARK_ENGINE_VERSION,
    RESOURCE_ARN_PATTERN, SESSION_ID_PREFIX,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, engine_and_router};

/// The Region every request of this suite is signed for, which is the Region the harness's
/// SigV4 credential scope names.
const REGION: &str = "us-east-1";

/// Create the Spark enabled workgroup `name` on the engine version `engine_version`.
async fn given_spark_work_group(router: &MultiServiceRouter, name: &str, engine_version: &str) {
    let (status, created) = call(
        router,
        "CreateWorkGroup",
        &json!({
            "Name": name,
            "Configuration": {
                "EngineVersion": { "SelectedEngineVersion": engine_version },
                "ExecutionRole": "arn:aws:iam::000000000000:role/AthenaSparkExecution",
                "ResultConfiguration": { "OutputLocation": "s3://athena-spark/session-ids/" }
            }
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the workgroup {name} on {engine_version:?} must be created, got {status} with {created:?}"
    );
}

/// Start one session in `work_group` and hand back the `SessionId` it minted.
async fn given_session(router: &MultiServiceRouter, work_group: &str) -> String {
    let (status, started) = call(
        router,
        "StartSession",
        &json!({
            "WorkGroup": work_group,
            "EngineConfiguration": { "MaxConcurrentDpus": 2 }
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "StartSession in {work_group} must be accepted, got {status} with {started:?}"
    );
    started["SessionId"]
        .as_str()
        .unwrap_or_else(|| panic!("StartSession must answer with a SessionId, got {started:?}"))
        .to_string()
}

/// The ARN a client assembles for one session of `work_group`, which is the value
/// `GetResourceDashboard` takes.
fn session_arn(work_group: &str, session_id: &str) -> String {
    format!(
        "arn:aws:athena:{REGION}:{}:workgroup/{work_group}/session/{session_id}",
        ::engine::emulator_account_id()
    )
}

/// Whether `session_id` is of the session-segment form a session ARN admits: the prefix the
/// Apache Spark line mints an id under, followed by one or more lower-case alphanumerics — the
/// class the published expression states, read off its own text rather than from a second
/// expression written here.
fn is_arn_session_segment(session_id: &str) -> bool {
    session_id.strip_prefix(SESSION_ID_PREFIX).is_some_and(|rest| {
        !rest.is_empty()
            && rest
                .chars()
                .all(|ch| ch.is_ascii_digit() || ch.is_ascii_lowercase())
    })
}

/// The sentence a value outside the character constraint the service applies to the member is
/// refused with: AWS's validation envelope over one clause, naming the member and quoting the
/// expression — written out here as the wire carries it, with the published expression as its
/// one variable part.
fn wire_resource_arn_pattern_refusal() -> String {
    format!(
        "1 validation error detected: Value at 'resourceARN' failed to satisfy constraint: \
         Member must satisfy regular expression pattern: {RESOURCE_ARN_PATTERN}"
    )
}

/// One row of the engine-line table: how a failure names it, the workgroup, the engine version
/// it selects, and whether an ARN assembled from a session id of that line is one the published
/// expression admits.
struct LineCase {
    label: &'static str,
    work_group: &'static str,
    engine_version: &'static str,
    /// Whether the minted id is of the form the ARN's session segment admits.
    arn_addressable: bool,
}

/// RULE: the minted form follows the engine line — the Apache Spark line mints the form a
/// session ARN admits, the PySpark line does not — and an id of either form is one every
/// session-addressed call admits and reads a session back by.
#[tokio::test]
async fn the_minted_session_id_form_follows_the_engine_line() {
    let (_engine, router) = engine_and_router();

    // Both Spark offers of the service's own published catalog.
    let rows = [
        LineCase {
            label: "the Apache Spark line",
            work_group: "session-id-apache",
            engine_version: APACHE_SPARK_ENGINE_VERSION,
            arn_addressable: true,
        },
        LineCase {
            label: "the PySpark line",
            work_group: "session-id-pyspark",
            engine_version: PYSPARK_ENGINE_VERSION,
            arn_addressable: false,
        },
    ];

    for case in rows {
        let label = case.label;
        given_spark_work_group(&router, case.work_group, case.engine_version).await;
        // Two sessions of the same workgroup, so the form is asserted of more than one minted
        // id and two sessions are never handed one id.
        let first = given_session(&router, case.work_group).await;
        let second = given_session(&router, case.work_group).await;
        assert_ne!(
            first, second,
            "case {label:?}: two sessions must be minted two ids, got {first:?} twice"
        );

        for minted in [&first, &second] {
            assert_eq!(
                is_arn_session_segment(minted),
                case.arn_addressable,
                "case {label:?}: expected an id the ARN session segment admits = {}, got \
                 {minted:?}",
                case.arn_addressable
            );
            // Whichever form was minted, it is one every session-addressed call admits.
            assert!(
                state::session_id_pattern_refusal::<()>(minted).is_none(),
                "case {label:?}: the minted id {minted:?} must be inside the charset the \
                 service measures a SessionId against"
            );
            // And the session it names reads back by that id.
            let (status, read) = call(&router, "GetSession", &json!({ "SessionId": minted })).await;
            assert_eq!(
                status, 200,
                "case {label:?}: the session {minted:?} must read back, got {status} with {read:?}"
            );
            assert_eq!(
                read["SessionId"].as_str(),
                Some(minted.as_str()),
                "case {label:?}: the read must report the id it was asked for, got {read:?}"
            );
        }
    }
}

/// RULE: because the Apache Spark line's minted form is the one a session ARN admits, the ARN a
/// client assembles from the id the service just handed it RESOLVES — the dashboard of that
/// session is served — while the PySpark line's hyphenated form leaves the assembled ARN outside
/// the published expression, so the read is refused as that constraint rather than resolved.
#[tokio::test]
async fn the_arn_assembled_from_a_minted_id_resolves_only_on_the_line_whose_form_it_admits() {
    let (_engine, router) = engine_and_router();

    let rows = [
        LineCase {
            label: "the Apache Spark line",
            work_group: "dashboard-id-apache",
            engine_version: APACHE_SPARK_ENGINE_VERSION,
            arn_addressable: true,
        },
        LineCase {
            label: "the PySpark line",
            work_group: "dashboard-id-pyspark",
            engine_version: PYSPARK_ENGINE_VERSION,
            arn_addressable: false,
        },
    ];

    for case in rows {
        let label = case.label;
        given_spark_work_group(&router, case.work_group, case.engine_version).await;
        let session_id = given_session(&router, case.work_group).await;
        let arn = session_arn(case.work_group, &session_id);
        let (status, answered) = call(
            &router,
            "GetResourceDashboard",
            &json!({ "ResourceARN": arn }),
        )
        .await;
        if case.arn_addressable {
            assert_eq!(
                status, 200,
                "case {label:?}: the dashboard of the session {session_id:?} must be served for \
                 the ARN {arn:?}, got {status} with {answered:?}"
            );
            let url = answered["Url"].as_str().unwrap_or_default();
            assert!(
                url.starts_with("https://"),
                "case {label:?}: expected an https address, got {url:?}"
            );
            assert!(
                url.contains(&session_id),
                "case {label:?}: expected the address to name the session {session_id:?}, got \
                 {url:?}"
            );
        } else {
            crate::harness::assert_refusal(
                label,
                status,
                &answered,
                ERROR_CODE_INVALID_INPUT,
                &wire_resource_arn_pattern_refusal(),
            );
        }
    }
}

/// RULE: the form is a rule about the ids the SERVICE mints, not a reading of the ARN — so an
/// ARN whose session segment is of that form but names a session nobody started resolves to no
/// dashboard, and says so in its own sentence rather than as a constraint violation.
#[tokio::test]
async fn an_id_of_that_form_that_was_never_issued_resolves_to_no_dashboard() {
    const WORK_GROUP: &str = "dashboard-id-unissued";
    let (_engine, router) = engine_and_router();
    given_spark_work_group(&router, WORK_GROUP, APACHE_SPARK_ENGINE_VERSION).await;

    // Rows differ along the body of an id of the admitted form that this service minted for
    // nothing: hexadecimal of the length a mint produces, a single character, and digits only.
    let unissued = [
        ("a body of the minted length", format!("{SESSION_ID_PREFIX}{}", "0".repeat(32))),
        ("a one-character body", format!("{SESSION_ID_PREFIX}a")),
        ("a body of digits", format!("{SESSION_ID_PREFIX}1234567890")),
    ];
    for (case, session_id) in unissued {
        let (status, refused) = call(
            &router,
            "GetResourceDashboard",
            &json!({ "ResourceARN": session_arn(WORK_GROUP, &session_id) }),
        )
        .await;
        crate::harness::assert_refusal(
            case,
            status,
            &refused,
            state::ERROR_CODE_INVALID_INPUT,
            state::RESOURCE_ARN_NOT_FOUND,
        );
    }
}
