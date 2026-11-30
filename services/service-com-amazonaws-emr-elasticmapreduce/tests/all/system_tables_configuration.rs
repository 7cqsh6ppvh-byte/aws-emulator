// SPDX-License-Identifier: CC0-1.0

//! EMR system tables configuration, end to end over the wire.
//!
//! Every case drives the real HTTP path — `POST /` with
//! `X-Amz-Target: ElasticMapReduce.<Op>` and an `awsJson1_1` body — through the router's
//! `dispatch`, so these are the same bytes an SDK client sends. Nothing reaches into the
//! service's state struct: a configuration is only ever read back through
//! `GetSystemTablesConfiguration`, which is what makes these cases evidence that the
//! response is computed from persisted state.
//!
//! THE RULE under assertion: the account holds ONE system tables configuration per Amazon
//! EMR platform; `PutSystemTablesConfiguration` replaces the configuration of each platform
//! the request names and leaves every other platform alone, and
//! `GetSystemTablesConfiguration` reports every platform's configuration — a platform no put
//! has named with a mode of `NONE` and every table type `DISABLED` — with each table type's
//! status following the mode the platform holds and the set-up the clock owes it.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

// The wire harness every suite in this target shares, rather than a copy per suite.
use crate::job_flow_lifecycle::{at, Emr};

/// Every value of `com.amazonaws.emr#SystemTablesPlatform`
/// (`smithy_query(query="shape", shape="SystemTablesPlatform")`), which is the set of
/// platforms a configuration is held and reported for.
const PLATFORMS: [&str; 3] = ["EMR_EC2", "EMR_EKS", "EMR_SERVERLESS"];

/// Every value of `com.amazonaws.emr#SystemTableType`
/// (`smithy_query(query="shape", shape="SystemTableType")`), which is the set of table types
/// `SystemTablesConfigurationSummary$Tables` reports a status for — "including table types
/// that the platform doesn't enable".
const TABLE_TYPES: [&str; 4] = ["JOB_RUNS", "JOB_LIFECYCLE", "SESSIONS", "SESSION_LIFECYCLE"];

/// Every value of `com.amazonaws.emr#SystemTablesMode`
/// (`smithy_query(query="shape", shape="SystemTablesMode")`).
const MODE_ALL: &str = "ALL";
const MODE_NONE: &str = "NONE";

/// The `com.amazonaws.emr#SystemTableStatus` values a table of this emulator reports
/// (`smithy_query(query="shape", shape="SystemTableStatus")`).
const STATUS_DISABLED: &str = "DISABLED";
const STATUS_PROVISIONING: &str = "PROVISIONING";
const STATUS_ACTIVE: &str = "ACTIVE";

/// How long a wait for a status the clock owes may take before a case gives up: far above
/// every span this service owes a system table, so a slow or loaded host delays a wait
/// rather than failing it.
const WAIT_DEADLINE: Duration = Duration::from_secs(120);

/// One look inside [`WAIT_DEADLINE`].
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// A KMS key ARN of the modelled length (`KmsKeyArn`, len 1..2048), for the cases that put
/// an encryption configuration beside a mode.
const KMS_KEY_ARN: &str =
    "arn:aws:kms:us-east-1:123456789012:key/11111111-2222-3333-4444-555555555555";

/// One platform's entry in a `PutSystemTablesConfiguration` request.
fn platform_entry(platform: &str, mode: &str, kms_key_arn: Option<&str>) -> Value {
    let mut entry = json!({ "Platform": platform, "SystemTables": { "Mode": mode } });
    if let Some(arn) = kms_key_arn {
        entry["EncryptionConfiguration"] = json!({ "KmsKeyArn": arn });
    }
    entry
}

/// `PutSystemTablesConfiguration` with `platforms`, which must be accepted; answers the
/// whole output.
async fn put_ok(emr: &Emr, case: &str, platforms: Vec<Value>) -> Value {
    let (status, payload) = emr
        .call(
            "PutSystemTablesConfiguration",
            json!({ "Platforms": platforms }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutSystemTablesConfiguration must answer 200, got {status} with \
         {payload}"
    );
    payload
}

/// `GetSystemTablesConfiguration` for every platform, which must be accepted.
async fn get_all(emr: &Emr, case: &str) -> Value {
    let (status, payload) = emr.call("GetSystemTablesConfiguration", json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetSystemTablesConfiguration must answer 200, got {status} with \
         {payload}"
    );
    payload
}

/// The summary `output` reports for `platform`.
fn summary_of<'a>(case: &str, output: &'a Value, platform: &str) -> &'a Value {
    let configurations = at(output, &["Configurations"])
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: Configurations must be a list, got {output}"));
    configurations
        .iter()
        .find(|summary| at(summary, &["Platform"]).as_str() == Some(platform))
        .unwrap_or_else(|| {
            panic!("case {case:?}: no configuration reported for {platform}, got {output}")
        })
}

/// The status `summary` reports for every table type, keyed in [`TABLE_TYPES`] order.
fn table_statuses(case: &str, summary: &Value) -> Vec<(String, String)> {
    let tables = at(summary, &["Tables"])
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: Tables must be a list, got {summary}"));
    for table_type in TABLE_TYPES {
        assert!(
            tables
                .iter()
                .any(|table| at(table, &["TableType"]).as_str() == Some(table_type)),
            "case {case:?}: Tables must report every table type, {table_type} missing from \
             {summary}"
        );
    }
    assert_eq!(
        tables.len(),
        TABLE_TYPES.len(),
        "case {case:?}: Tables must report exactly {} table types, got {} in {summary}",
        TABLE_TYPES.len(),
        tables.len()
    );
    tables
        .iter()
        .map(|table| {
            (
                at(table, &["TableType"])
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                at(table, &["Status"])
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

/// Every table of `summary` reports `status`.
fn assert_every_table(case: &str, summary: &Value, status: &str) {
    for (table_type, actual) in table_statuses(case, summary) {
        assert_eq!(
            actual, status,
            "case {case:?}: table {table_type} must report {status}, got {actual:?} in \
             {summary}"
        );
    }
}

/// Every table of `summary` reports a status of an ENABLED platform — the set-up the clock
/// owes has either not come due yet or has.
fn assert_every_table_enabled(case: &str, summary: &Value) {
    for (table_type, actual) in table_statuses(case, summary) {
        assert!(
            actual == STATUS_PROVISIONING || actual == STATUS_ACTIVE,
            "case {case:?}: table {table_type} of an enabled platform must report \
             {STATUS_PROVISIONING} or {STATUS_ACTIVE}, got {actual:?} in {summary}"
        );
    }
}

/// `summary` reports `mode`.
fn assert_mode(case: &str, summary: &Value, mode: &str) {
    let actual = at(summary, &["SystemTables", "Mode"]).as_str();
    assert_eq!(
        actual,
        Some(mode),
        "case {case:?}: SystemTables.Mode must be {mode}, got {actual:?} in {summary}"
    );
}

/// The output reports exactly one summary per platform, in [`PLATFORMS`] order.
fn assert_every_platform_reported(case: &str, output: &Value) {
    let reported: Vec<&str> = at(output, &["Configurations"])
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: Configurations must be a list, got {output}"))
        .iter()
        .map(|summary| at(summary, &["Platform"]).as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        reported,
        PLATFORMS.to_vec(),
        "case {case:?}: every platform must be reported once, got {reported:?} in {output}"
    );
}

/// Poll `GetSystemTablesConfiguration` until every table of `platform` reports
/// [`STATUS_ACTIVE`], and answer the summary it then reported.
///
/// The wait looks again until the condition holds or a deadline far above the span this
/// service owes a table's set-up passes, so a slow or loaded host delays a case rather than
/// failing it.
async fn await_active_tables(emr: &Emr, case: &str, platform: &str) -> Value {
    let deadline = Instant::now() + WAIT_DEADLINE;
    loop {
        let output = get_all(emr, case).await;
        let summary = summary_of(case, &output, platform).clone();
        let all_active = table_statuses(case, &summary)
            .iter()
            .all(|(_, status)| status == STATUS_ACTIVE);
        if all_active {
            return summary;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {platform} never reported every table {STATUS_ACTIVE}, last \
             {summary}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A refusal: the status, the wire error code and the message a case asserts on.
async fn refusal(emr: &Emr, operation: &str, body: Value) -> (u16, String, String) {
    let (status, payload) = emr.call(operation, body).await;
    let code = at(&payload, &["__type"])
        .as_str()
        .unwrap_or_default()
        .to_string();
    // A modelled EMR error carries its sentence under the capital `Message` its member list
    // names; the framework's own request refusal carries it under lower-case `message`.
    let message = at(&payload, &["Message"])
        .as_str()
        .or_else(|| at(&payload, &["message"]).as_str())
        .unwrap_or_default()
        .to_string();
    (status, code, message)
}

/// THE RULE, first half: a platform no put has named reports a mode of `NONE` with every
/// table type `DISABLED`, and a read naming one platform reports that platform alone while a
/// read naming none reports every platform.
///
/// The table spans the read's own input: every platform the model declares, and the omitted
/// member.
#[tokio::test]
async fn a_platform_no_put_has_named_reports_mode_none_with_every_table_disabled() {
    let emr = Emr::new();

    let case = "every platform, read with Platform omitted";
    let output = get_all(&emr, case).await;
    assert_every_platform_reported(case, &output);
    for platform in PLATFORMS {
        let summary = summary_of(case, &output, platform);
        assert_mode(case, summary, MODE_NONE);
        assert_every_table(case, summary, STATUS_DISABLED);
        assert!(
            summary.get("EncryptionConfiguration").is_none(),
            "case {case:?}: an unconfigured {platform} must report no EncryptionConfiguration, \
             got {summary}"
        );
    }

    for platform in PLATFORMS {
        let case = format!("read of {platform} alone");
        let (status, payload) = emr
            .call("GetSystemTablesConfiguration", json!({ "Platform": platform }))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetSystemTablesConfiguration must answer 200, got {status} with \
             {payload}"
        );
        let reported: Vec<&str> = at(&payload, &["Configurations"])
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: Configurations must be a list, got {payload}"))
            .iter()
            .map(|summary| at(summary, &["Platform"]).as_str().unwrap_or_default())
            .collect();
        assert_eq!(
            reported,
            vec![platform],
            "case {case:?}: a read naming one platform must report that platform alone, got \
             {reported:?} in {payload}"
        );
        assert_mode(&case, summary_of(&case, &payload, platform), MODE_NONE);
    }
}

/// THE RULE, second half: a put replaces the configuration of each platform it names — the
/// mode and the encryption configuration are read back exactly as put, and the named
/// platform's tables are enabled — and every platform it does not name is unchanged.
///
/// The table spans what the rule generalises over: which platform is named, how many are
/// named in one call, whether an encryption configuration is given, and whether the mode put
/// enables or disables.
#[tokio::test]
async fn a_put_replaces_the_platforms_it_names_and_leaves_the_others_alone() {
    /// One row: the entries one `PutSystemTablesConfiguration` carries, as
    /// (platform, mode, KMS key ARN).
    type Row<'a> = (&'a str, Vec<(&'a str, &'a str, Option<&'a str>)>);

    let rows: Vec<Row> = vec![
        ("one platform enabled", vec![("EMR_EC2", MODE_ALL, None)]),
        (
            "one platform enabled with an encryption configuration",
            vec![("EMR_SERVERLESS", MODE_ALL, Some(KMS_KEY_ARN))],
        ),
        (
            "one platform put disabled while it was never configured",
            vec![("EMR_EKS", MODE_NONE, None)],
        ),
        (
            "two platforms in one call, one of them encrypted",
            vec![
                ("EMR_EKS", MODE_ALL, Some(KMS_KEY_ARN)),
                ("EMR_EC2", MODE_ALL, None),
            ],
        ),
        (
            "every platform in one call, with mixed modes",
            vec![
                ("EMR_SERVERLESS", MODE_ALL, None),
                ("EMR_EC2", MODE_NONE, None),
                ("EMR_EKS", MODE_ALL, Some(KMS_KEY_ARN)),
            ],
        ),
    ];

    for (case, entries) in rows {
        // A fresh emulator per row, so each row starts from the never-configured account.
        let emr = Emr::new();
        let request: Vec<Value> = entries
            .iter()
            .map(|(platform, mode, arn)| platform_entry(platform, mode, *arn))
            .collect();
        let put = put_ok(&emr, case, request).await;
        // "The resulting system tables configuration of every platform, including platforms
        // that the request didn't change."
        assert_every_platform_reported(case, &put);

        // The put's OWN answer reports a freshly enabled platform's tables as
        // PROVISIONING: the set-up is owed from the instant the put applied.
        for (platform, mode, _) in &entries {
            if *mode == MODE_ALL {
                assert_every_table(case, summary_of(case, &put, platform), STATUS_PROVISIONING);
            }
        }

        let read = get_all(&emr, case).await;
        assert_every_platform_reported(case, &read);
        for platform in PLATFORMS {
            let summary = summary_of(case, &read, platform);
            match entries.iter().find(|(named, _, _)| *named == platform) {
                Some((_, mode, arn)) => {
                    assert_mode(case, summary, mode);
                    if *mode == MODE_ALL {
                        assert_every_table_enabled(case, summary);
                    } else {
                        assert_every_table(case, summary, STATUS_DISABLED);
                    }
                    let reported_arn = at(summary, &["EncryptionConfiguration", "KmsKeyArn"]).as_str();
                    assert_eq!(
                        reported_arn, *arn,
                        "case {case:?}: {platform} must report the KmsKeyArn it was put with, \
                         got {reported_arn:?} in {summary}"
                    );
                }
                None => {
                    assert_mode(case, summary, MODE_NONE);
                    assert_every_table(case, summary, STATUS_DISABLED);
                }
            }
        }
    }
}

/// THE RULE for the status the clock owes: a table a put enables reports `PROVISIONING`
/// until the set-up comes due and `ACTIVE` from then on, and a put of the mode a platform
/// already holds leaves its tables where they are rather than sending an `ACTIVE` table back
/// to `PROVISIONING`.
#[tokio::test]
async fn enabled_tables_reach_active_and_a_repeated_put_leaves_them_there() {
    let case = "EMR_EC2 enabled, then enabled again";
    let emr = Emr::new();

    let put = put_ok(&emr, case, vec![platform_entry("EMR_EC2", MODE_ALL, None)]).await;
    assert_every_table(case, summary_of(case, &put, "EMR_EC2"), STATUS_PROVISIONING);

    let active = await_active_tables(&emr, case, "EMR_EC2").await;
    assert_mode(case, &active, MODE_ALL);

    // The same configuration put again: the platform already holds it, so nothing is set up
    // afresh and the tables stay ACTIVE.
    let again = put_ok(&emr, case, vec![platform_entry("EMR_EC2", MODE_ALL, None)]).await;
    assert_every_table(case, summary_of(case, &again, "EMR_EC2"), STATUS_ACTIVE);
    let read = get_all(&emr, case).await;
    assert_every_table(case, summary_of(case, &read, "EMR_EC2"), STATUS_ACTIVE);
}

/// THE RULE for a deletion: disabling a platform's tables disables every one of them and
/// leaves that platform's storage transitioning, so a put naming it is refused with
/// `ConflictException` until the transition is over — while a put naming another platform is
/// unaffected, because the storage is per platform.
#[tokio::test]
async fn disabling_a_platform_refuses_a_put_naming_it_until_its_storage_settles() {
    let case = "EMR_SERVERLESS enabled, then disabled";
    let emr = Emr::new();

    put_ok(&emr, case, vec![platform_entry("EMR_SERVERLESS", MODE_ALL, None)]).await;
    await_active_tables(&emr, case, "EMR_SERVERLESS").await;

    let disabled = put_ok(
        &emr,
        case,
        vec![platform_entry("EMR_SERVERLESS", MODE_NONE, None)],
    )
    .await;
    let summary = summary_of(case, &disabled, "EMR_SERVERLESS");
    assert_mode(case, summary, MODE_NONE);
    assert_every_table(case, summary, STATUS_DISABLED);

    // The storage of the platform just disabled is still transitioning, so a put naming it
    // is refused — "wait a few minutes and retry".
    let (status, code, message) = refusal(
        &emr,
        "PutSystemTablesConfiguration",
        json!({ "Platforms": [platform_entry("EMR_SERVERLESS", MODE_ALL, None)] }),
    )
    .await;
    assert_eq!(
        status, 409,
        "case {case:?}: a put naming a platform whose storage is still transitioning must \
         answer 409, got {status} with {code:?} / {message:?}"
    );
    assert!(
        code.contains("ConflictException"),
        "case {case:?}: expected error code ConflictException, got {code:?} / {message:?}"
    );
    assert!(
        message.contains("EMR_SERVERLESS")
            && message.contains("still transitioning after a recent deletion"),
        "case {case:?}: the refusal must say the platform's storage is still transitioning \
         after a recent deletion, got {message:?}"
    );

    // Another platform's storage is its own: a put naming one is served inside the same
    // window.
    let other = put_ok(&emr, case, vec![platform_entry("EMR_EKS", MODE_ALL, None)]).await;
    assert_every_table(case, summary_of(case, &other, "EMR_EKS"), STATUS_PROVISIONING);

    // The window closes on its own: look again until the put is served, rather than waiting
    // a fixed time for it.
    let deadline = Instant::now() + WAIT_DEADLINE;
    loop {
        let (status, payload) = emr
            .call(
                "PutSystemTablesConfiguration",
                json!({ "Platforms": [platform_entry("EMR_SERVERLESS", MODE_ALL, None)] }),
            )
            .await;
        if status == 200 {
            assert_every_table(
                case,
                summary_of(case, &payload, "EMR_SERVERLESS"),
                STATUS_PROVISIONING,
            );
            break;
        }
        assert_eq!(
            status, 409,
            "case {case:?}: the put must answer 200 or 409 while the storage settles, got \
             {status} with {payload}"
        );
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the system tables storage never stopped transitioning, last \
             {payload}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// THE RULE's boundary: a request outside it is refused rather than stored — a `Platforms`
/// list naming one platform twice breaks "specify each platform at most once", a platform
/// outside the model's enumerated set is no platform at all, and a `Platforms` list shorter
/// than the modelled minimum carries nothing to apply.
///
/// The table spans every platform for the duplicate rule, so the refusal is not keyed to one
/// platform's name.
#[tokio::test]
async fn a_request_outside_the_rule_is_refused_and_stores_nothing() {
    for platform in PLATFORMS {
        let case = format!("{platform} named twice");
        let emr = Emr::new();
        let (status, code, message) = refusal(
            &emr,
            "PutSystemTablesConfiguration",
            json!({
                "Platforms": [
                    platform_entry(platform, MODE_ALL, None),
                    platform_entry(platform, MODE_NONE, None),
                ]
            }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: a duplicate platform must answer 400, got {status} with {code:?} \
             / {message:?}"
        );
        assert!(
            code.contains("ValidationException"),
            "case {case:?}: expected error code ValidationException, got {code:?} / {message:?}"
        );
        assert!(
            message.contains(platform) && message.contains("at most once"),
            "case {case:?}: the refusal must name the platform and the rule it breaks, got \
             {message:?}"
        );
        // Nothing was stored: the request was refused before anything was applied.
        let read = get_all(&emr, &case).await;
        for reported in PLATFORMS {
            assert_mode(&case, summary_of(&case, &read, reported), MODE_NONE);
        }
    }

    let emr = Emr::new();

    // One past the enumerated set of platforms: `SystemTablesPlatform` admits exactly
    // [`PLATFORMS`], so a value outside it is refused on the way in.
    for (case, body) in [
        (
            "a platform outside the enumerated set, on the put",
            json!({ "Platforms": [platform_entry("EMR_ON_PREM", MODE_ALL, None)] }),
        ),
        (
            "a mode outside the enumerated set",
            json!({ "Platforms": [platform_entry("EMR_EC2", "SOME", None)] }),
        ),
        (
            "a Platforms list shorter than the modelled minimum of one",
            json!({ "Platforms": [] }),
        ),
    ] {
        let (status, code, message) = refusal(&emr, "PutSystemTablesConfiguration", body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: the request must be refused with 400, got {status} with {code:?} \
             / {message:?}"
        );
        assert!(
            code.contains("ValidationException"),
            "case {case:?}: expected error code ValidationException, got {code:?} / {message:?}"
        );
    }

    let (status, code, message) = refusal(
        &emr,
        "GetSystemTablesConfiguration",
        json!({ "Platform": "EMR_ON_PREM" }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case \"a platform outside the enumerated set, on the read\": the request must be \
         refused with 400, got {status} with {code:?} / {message:?}"
    );
    assert!(
        code.contains("ValidationException"),
        "case \"a platform outside the enumerated set, on the read\": expected error code \
         ValidationException, got {code:?} / {message:?}"
    );

    // Every refusal above left the account where it was.
    let read = get_all(&emr, "after every refusal").await;
    for platform in PLATFORMS {
        let summary = summary_of("after every refusal", &read, platform);
        assert_mode("after every refusal", summary, MODE_NONE);
        assert_every_table("after every refusal", summary, STATUS_DISABLED);
    }
}
