// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the WIRE FORM of the `LastModified` an asynchronous-invocation
//! configuration is reported with.
//!
//! The rule under test, one level above the recorded case that filed the issue (one update
//! whose member carried seven fractional digits):
//!
//! > A timestamp member of this service that targets `com.amazonaws.lambda#Date`
//! > (`smithy_query(query="shape", shape="FunctionEventInvokeConfig")`: `LastModified` targets
//! > `Date`, a bare `timestamp` the model puts no `@timestampFormat` on) travels as this
//! > `restJson1` service's epoch-seconds NUMBER at the resolution the service reports a DATE
//! > at — WHOLE seconds — rather than as a reading of the emulator's clock taken to the
//! > microsecond. It is the date of the last change, so it never goes backwards, and every
//! > reporter of one configuration reports the one stored value.
//!
//! The particular instant in any one run is per-run and is NOT the requirement; the type, the
//! units and the resolution are, which is all this suite asserts about the value.
//!
//! The rows differ along what the rule generalises over: WHICH qualifier the configuration
//! belongs to (the unpublished version, a published version, an alias), WHICH settings the
//! request carries (retries alone, age alone, both with a destination), and WHICH operation
//! reported the member (`PutFunctionEventInvokeConfig`,
//! `UpdateFunctionEventInvokeConfig`, `GetFunctionEventInvokeConfig` and
//! `ListFunctionEventInvokeConfigs`, each of them checked on every row).
//!
//! The same reading serves the other member of this service that targets `Date`, an event
//! source mapping's own `LastModified`, which is covered by
//! [`crate::event_source_mapping_instant_and_attempt`].

use std::sync::Arc;

use serde_json::{json, Value};

// How this resource is addressed, how its `FunctionArn` is formed and how a version is
// published are the same here as in the suite that covers the resource as a whole, so the two
// modules cannot drift on them: they are its helpers, imported rather than restated.
use crate::event_invoke_config::{config_uri, configured_arn, publish_version};
use crate::event_source_mappings::{call, create_function, router_on, Answer};

/// Where `CreateAlias` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The earliest and the latest epoch SECOND this suite admits for a date the emulator wrote
/// just now: 2001-09-09 and 5138-11-16. They are deliberately far apart — the value is a
/// clock reading and no row asserts what it is — and bound the member's UNITS alone, so a
/// member carrying MILLISECONDS or microseconds since the epoch lands outside them.
const SECONDS_FLOOR: f64 = 1_000_000_000.0;
/// See [`SECONDS_FLOOR`].
const SECONDS_CEILING: f64 = 100_000_000_000.0;

/// One row: the qualifier the configuration belongs to and the settings the calls carry.
struct Row {
    case: &'static str,
    function: &'static str,
    /// The alias the configuration is put on, `None` for the function's unpublished version.
    alias: Option<&'static str>,
    /// Whether the configuration is put on the PUBLISHED version instead, by `Qualifier`.
    on_published_version: bool,
    /// The body a put carries.
    put: Value,
    /// The body the update that follows it carries.
    update: Value,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the unpublished version, retries alone",
            function: "eic-last-modified-latest",
            alias: None,
            on_published_version: false,
            put: json!({ "MaximumRetryAttempts": 1 }),
            update: json!({ "MaximumRetryAttempts": 0 }),
        },
        Row {
            case: "a published version, the event age alone",
            function: "eic-last-modified-version",
            alias: None,
            on_published_version: true,
            put: json!({ "MaximumEventAgeInSeconds": 60 }),
            update: json!({ "MaximumEventAgeInSeconds": 21_600 }),
        },
        Row {
            case: "an alias, both settings and a destination",
            function: "eic-last-modified-alias",
            alias: Some("live"),
            on_published_version: false,
            put: json!({
                "MaximumRetryAttempts": 2,
                "MaximumEventAgeInSeconds": 300,
                "DestinationConfig": {
                    "OnSuccess": {
                        "Destination": "arn:aws:sqs:us-east-1:000000000000:eic-records",
                    },
                },
            }),
            update: json!({ "MaximumRetryAttempts": 1 }),
        },
    ]
}

/// The `LastModified` of one answer, asserted to be a NUMBER of whole epoch seconds.
///
/// `reporter` names the operation under test and `case` the row, so a failure says which
/// answer carried the value.
fn reported_date(case: &str, reporter: &str, answer: &Answer) -> f64 {
    let member = answer
        .json()
        .get("LastModified")
        .cloned()
        .unwrap_or(Value::Null);
    let seconds = member.as_f64().unwrap_or_else(|| {
        panic!(
            "case {case:?}: {reporter} must report LastModified as an epoch-seconds number, \
             got {member:?} in {}",
            answer.text()
        )
    });
    assert_eq!(
        seconds.fract(),
        0.0,
        "case {case:?}: {reporter} must report LastModified at whole-second resolution, got \
         {member:?}"
    );
    assert!(
        (SECONDS_FLOOR..SECONDS_CEILING).contains(&seconds),
        "case {case:?}: {reporter} must report LastModified in SECONDS since the epoch, \
         between {SECONDS_FLOOR} and {SECONDS_CEILING}, got {member:?}"
    );
    seconds
}

/// The `FunctionArn` of one answer, so each row checks it reported the qualifier it was
/// addressed on beside the date.
fn reported_arn(case: &str, reporter: &str, answer: &Answer) -> String {
    answer.string("FunctionArn").unwrap_or_else(|| {
        panic!(
            "case {case:?}: {reporter} must report a FunctionArn, got {}",
            answer.text()
        )
    })
}

/// Create the alias `alias` of `function` on the version `version`.
async fn given_alias(router: &smithy_server_runtime::MultiServiceRouter, case: &str, function: &str, alias: &str, version: &str) {
    let answer = call(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{function}/aliases"),
        &json!({ "Name": alias, "FunctionVersion": version }),
    )
    .await;
    assert_eq!(
        answer.status,
        201,
        "case {case:?}: CreateAlias must succeed, got {} {}",
        answer.status,
        answer.text()
    );
}

/// RULE: every reporter of one asynchronous-invocation configuration answers its
/// `LastModified` as a whole-second epoch-seconds number, and the date never goes backwards.
#[tokio::test]
async fn the_configurations_last_modified_is_a_whole_second_epoch_number() {
    for row in rows() {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        create_function(&router, row.function).await;
        let case = row.case;

        // Which qualifier this row's configuration belongs to.
        let qualifier: Option<String> = if let Some(alias) = row.alias {
            let version = publish_version(&router, row.function).await;
            given_alias(&router, case, row.function, alias, &version).await;
            Some(alias.to_string())
        } else if row.on_published_version {
            Some(publish_version(&router, row.function).await)
        } else {
            None
        };
        let qualifier = qualifier.as_deref();
        let expected_arn = configured_arn(row.function, qualifier);

        let put = call(&router, "PUT", &config_uri(row.function, qualifier), &row.put).await;
        assert_eq!(
            put.status,
            200,
            "case {case:?}: PutFunctionEventInvokeConfig must succeed, got {} {}",
            put.status,
            put.text()
        );
        let stored = reported_date(case, "PutFunctionEventInvokeConfig", &put);
        assert_eq!(
            reported_arn(case, "PutFunctionEventInvokeConfig", &put),
            expected_arn,
            "case {case:?}: the put must report the qualifier it was addressed on"
        );

        // The READ reports the one stored value, at the same resolution.
        let read = call(
            &router,
            "GET",
            &config_uri(row.function, qualifier),
            &Value::Null,
        )
        .await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: GetFunctionEventInvokeConfig must succeed, got {} {}",
            read.status,
            read.text()
        );
        assert_eq!(
            reported_date(case, "GetFunctionEventInvokeConfig", &read),
            stored,
            "case {case:?}: the read must report the date the put stored"
        );

        // So does the LISTING of the function's configurations.
        let listed = call(
            &router,
            "GET",
            &format!("/2019-09-25/functions/{}/event-invoke-config/list", row.function),
            &Value::Null,
        )
        .await;
        assert_eq!(
            listed.status,
            200,
            "case {case:?}: ListFunctionEventInvokeConfigs must succeed, got {} {}",
            listed.status,
            listed.text()
        );
        let entries = listed
            .json()
            .get("FunctionEventInvokeConfigs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            entries.len(),
            1,
            "case {case:?}: the listing must carry the one configuration, got {}",
            listed.text()
        );
        let entry = entries[0]
            .get("LastModified")
            .cloned()
            .unwrap_or(Value::Null);
        assert_eq!(
            entry.as_f64().map(|seconds| (seconds, seconds.fract())),
            Some((stored, 0.0)),
            "case {case:?}: the listed entry must carry the same whole-second date, got {entry:?}"
        );

        // The UPDATE writes a new date, in the same form, and the date of a later change is
        // never earlier than the date of the one before it.
        let updated = call(
            &router,
            "POST",
            &config_uri(row.function, qualifier),
            &row.update,
        )
        .await;
        assert_eq!(
            updated.status,
            200,
            "case {case:?}: UpdateFunctionEventInvokeConfig must succeed, got {} {}",
            updated.status,
            updated.text()
        );
        let changed = reported_date(case, "UpdateFunctionEventInvokeConfig", &updated);
        assert!(
            changed >= stored,
            "case {case:?}: the date of a later change must not be earlier than the one \
             before it, got {changed} after {stored}"
        );

        let read_again = call(
            &router,
            "GET",
            &config_uri(row.function, qualifier),
            &Value::Null,
        )
        .await;
        assert_eq!(
            reported_date(case, "the read after the update", &read_again),
            changed,
            "case {case:?}: the read must report the date the update stored"
        );
    }
}
