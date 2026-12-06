// SPDX-License-Identifier: CC0-1.0

//! How `RotateSecret` answers rotation rules that state the rotation schedule TWICE.
//!
//! RULE under test: **`AutomaticallyAfterDays` and `ScheduleExpression` are two ways of
//! stating one rotation schedule — "In RotateSecret, you can set the rotation schedule in
//! RotationRules with AutomaticallyAfterDays or ScheduleExpression, but not both"
//! (`RotationRulesType$AutomaticallyAfterDays`, this service's Smithy model) — so rules
//! carrying both are refused as a parameter the service cannot use, with HTTP 400,
//! `InvalidParameterException` and that class's own fixed sentence, and nothing of the
//! rotation is configured; rules carrying either one alone state one schedule and are
//! applied.**
//!
//! Why it matters: a caller that sent two schedules has to be told which pair of members it
//! may not combine, and told it in the words the service answers for that class — a client,
//! a deployment tool or an operator runbook keyed to that sentence sees nothing it
//! recognises otherwise. And a refused call must leave the secret exactly as it was: rules
//! stating two schedules must not be stored as if one of them had been chosen.
//!
//! The rows differ along what the rule generalises over: the FREQUENCY the rules state (each
//! published bound of `AutomaticallyAfterDays`' 1..1000 range and a value between them) and
//! the FORM of the expression beside it (a `rate()` in hours, a `rate()` in days and a
//! `cron()` calendar), so no row's refusal can depend on either value. The boundary of the
//! rule is the last test: each member alone is accepted and round-trips through
//! `DescribeSecret`.
//!
//! The sentence is the service's own constant, read from the crate that owns it rather than
//! copied here.

use serde_json::{json, Value};
use service_com_amazonaws_secretsmanager_secretsmanager::state::CONFLICTING_ROTATION_SCHEDULE_MESSAGE;

use crate::secret_rotation::{call, create_secret, describe, emulator, stored_rules, LAMBDA_ARN};

/// The modelled code for a parameter value the service cannot use, which is what rules that
/// cannot hold together are (`InvalidParameterException`, this service's Smithy model).
const PARAMETER: &str = "InvalidParameterException";

/// The published bounds of `AutomaticallyAfterDays` (`AutomaticallyRotateAfterDaysType`,
/// `@range` 1..1000, this service's Smithy model) and one value between them.
const SHORTEST_FREQUENCY: i64 = 1;
const LONGEST_FREQUENCY: i64 = 1000;
const MIDDLE_FREQUENCY: i64 = 30;

/// The forms a `ScheduleExpression` is stated in: "a rate() or cron() expression"
/// (`RotationRulesType$ScheduleExpression`, this service's Smithy model), with the rate in
/// each of the two units that member expresses an interval in.
const EXPRESSIONS: &[(&str, &str)] = &[
    ("a rate in hours", "rate(12 hours)"),
    ("a rate in days", "rate(10 days)"),
    ("a cron calendar", "cron(0 8 1 * ? *)"),
];

/// The `__type` discriminator of an `awsJson1_1` error body, without its namespace.
fn error_code(parsed: &Value, case: &str) -> String {
    let raw = parsed
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: no __type in error body {parsed}"));
    raw.split('#').next_back().unwrap_or(raw).to_string()
}

/// The `message` an error body carries.
fn error_message(parsed: &Value, case: &str) -> String {
    parsed
        .get("message")
        .or_else(|| parsed.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: no message in error body {parsed}"))
        .to_string()
}

#[tokio::test]
async fn rules_stating_a_frequency_and_an_expression_together_are_refused() {
    let router = emulator();
    let secret = "two-schedules";
    create_secret(&router, secret, "the-current-value", "setup").await;

    for days in [SHORTEST_FREQUENCY, MIDDLE_FREQUENCY, LONGEST_FREQUENCY] {
        for (form, expression) in EXPRESSIONS {
            let case = format!("{days} days beside {form}");
            let (status, answered) = call(
                &router,
                "RotateSecret",
                &json!({
                    "SecretId": secret,
                    "RotationLambdaARN": LAMBDA_ARN,
                    "RotationRules": {
                        "AutomaticallyAfterDays": days,
                        "ScheduleExpression": expression,
                    },
                }),
            )
            .await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected the two schedules to be refused, got {status} with \
                 body {answered}"
            );
            let code = error_code(&answered, &case);
            assert_eq!(
                code, PARAMETER,
                "case {case:?}: expected {PARAMETER} for {expression}, got {code} in {answered}"
            );
            let message = error_message(&answered, &case);
            assert_eq!(
                message, CONFLICTING_ROTATION_SCHEDULE_MESSAGE,
                "case {case:?}: expected the service's own sentence for two schedules, got \
                 {message:?}"
            );

            // The refusal was real: the secret carries no rotation at all afterwards, so
            // neither of the two schedules was stored.
            let described = describe(&router, secret, &case).await;
            assert_eq!(
                described.get("RotationEnabled"),
                None,
                "case {case:?}: expected the refused call to configure nothing, got {described}"
            );
            assert_eq!(
                described.get("RotationRules"),
                None,
                "case {case:?}: expected no rules stored by the refused call, got {described}"
            );
        }
    }
}

/// The boundary of the rule: EITHER member alone states one schedule, so the call is served
/// and the rules it stated are what a read reports.
#[tokio::test]
async fn rules_stating_one_schedule_are_applied() {
    // (case, the rules the call carries)
    let mut rows: Vec<(String, Value)> = vec![];
    for days in [SHORTEST_FREQUENCY, MIDDLE_FREQUENCY, LONGEST_FREQUENCY] {
        rows.push((
            format!("a frequency of {days} days alone"),
            json!({"AutomaticallyAfterDays": days}),
        ));
    }
    for (form, expression) in EXPRESSIONS {
        rows.push((format!("{form} alone"), json!({"ScheduleExpression": expression})));
    }

    for (case, rules) in &rows {
        // A router of its own per row: what each case is about is its own rules, not what
        // another row configured.
        let router = emulator();
        let secret = "one-schedule";
        create_secret(&router, secret, "the-current-value", case).await;
        let (status, answered) = call(
            &router,
            "RotateSecret",
            &json!({
                "SecretId": secret,
                "RotationLambdaARN": LAMBDA_ARN,
                "RotationRules": rules,
                "RotateImmediately": false,
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected one schedule to be applied, got {status} with body \
             {answered}"
        );
        let described = describe(&router, secret, case).await;
        assert_eq!(
            stored_rules(&described).as_ref(),
            Some(rules),
            "case {case:?}: expected the stated rules to round-trip, got {described}"
        );
        assert_eq!(
            described.get("RotationEnabled"),
            Some(&json!(true)),
            "case {case:?}: expected rotation enabled, got {described}"
        );
    }
}
