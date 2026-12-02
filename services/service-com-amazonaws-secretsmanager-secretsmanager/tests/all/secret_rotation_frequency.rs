// SPDX-License-Identifier: CC0-1.0

//! What a rotation SCHEDULE EXPRESSION has to MEAN, beside the schema traits
//! `ScheduleExpressionType` declares, and the rotation frequency a read of a secret
//! derives from the schedule it stores.
//!
//! `RotationRulesType$ScheduleExpression` is modelled `@length` 1..256 with `@pattern
//! "^[0-9A-Za-z\(\)#\?\*\-\/, ]+$"` (this service's Smithy model), and the member's own
//! documentation is what a value inside those traits still has to satisfy: the legal
//! forms are `cron()` and `rate()`, the two day fields of a `cron()` expression state the
//! day of an occurrence in ONE of them — the other states "no specific value" — and "you
//! can rotate a secret as often as every four hours", which bounds how close together a
//! schedule may open two rotations however its fields space them. A value the traits
//! admit but those rules do not is `InvalidParameterException` at HTTP 400 with the
//! service's one sentence for it, and it configures nothing: the secret keeps the
//! rotation state it had.
//!
//! The read side of the same rules: "In DescribeSecret and ListSecrets, this value is
//! calculated from the rotation schedule after every successful rotation"
//! (`RotationRulesType$AutomaticallyAfterDays`, `@range` 1..1000) — so a read reports the
//! frequency the STORED schedule rotates at, derived from that schedule whichever form
//! stated it, and the schedule it reports is the one the last ACCEPTED call stored.
//!
//! Every test is a TABLE over the class its rule generalises: which day field states the
//! day, which cron field spaces the occurrences, how close together they fall, and which
//! form states the schedule.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::secret_rotation::{
    call, create_secret, describe, emulator, ok, stored_rules, LAMBDA_ARN,
};

/// The one sentence this service refuses a value that is no schedule expression with:
/// asserted as a literal rather than read from the crate, so the suite pins the text.
const INVALID_SCHEDULE: &str = "Invalid schedule expression.";

/// The modelled error class such a value is refused in.
const PARAMETER: &str = "InvalidParameterException";

/// Configure rotation for one secret with `rules`, reporting the status, the error class
/// and the message. Nothing is rotated: the row is about the SCHEDULE alone.
async fn configure(
    router: &MultiServiceRouter,
    name: &str,
    rules: &Value,
) -> (u16, String, String) {
    let (status, parsed) = call(
        router,
        "RotateSecret",
        &json!({
            "SecretId": name,
            "RotationLambdaARN": LAMBDA_ARN,
            "RotationRules": rules,
            "RotateImmediately": false,
        }),
    )
    .await;
    let raw = parsed
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let code = raw.split('#').next_back().unwrap_or(raw).to_string();
    let message = parsed
        .get("Message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    (status, code, message)
}

/// RULE: a `cron()` rotation schedule states the day of an occurrence in exactly ONE of
/// its two day fields — the other states `?` — and one that states it in both, or in
/// neither, is refused as no schedule expression, leaving the secret unconfigured.
///
/// The rows differ along which day field carries what: a day of the month beside a
/// weekday, `*` in both, `*` beside a value either way round, a named weekday, a
/// statement of the service's own dialect beside a weekday, and `?` in both — which
/// states the day nowhere.
#[tokio::test]
async fn a_cron_schedule_states_the_day_in_one_of_its_two_day_fields() {
    // (case, the expression its day fields are being read in)
    let refused: &[(&str, &str)] = &[
        ("a day of the month beside a weekday", "cron(0 18 1 * MON *)"),
        ("every day of the month beside a weekday", "cron(0 18 * * MON *)"),
        ("a day of the month beside every weekday", "cron(0 18 15 * * *)"),
        ("every value in both day fields", "cron(0 18 * * * *)"),
        ("a day of the month beside a weekday by number", "cron(0 18 1 * 2 *)"),
        ("a range of weekdays beside every day of the month", "cron(30 9 * * MON-FRI *)"),
        ("the last day of the month beside a weekday", "cron(0 17 L * FRI *)"),
        ("the nth weekday beside a day of the month", "cron(0 10 1 * 6#3 *)"),
        ("no specific value in either day field", "cron(0 18 ? * ? *)"),
    ];

    let router = emulator();
    for (index, (case, expression)) in refused.iter().enumerate() {
        let name = format!("both-day-fields-{index}");
        create_secret(&router, &name, "the-current-value", case).await;
        let rules = json!({"ScheduleExpression": expression});
        let (status, code, message) = configure(&router, &name, &rules).await;
        assert_eq!(
            (status, code.as_str(), message.as_str()),
            (400, PARAMETER, INVALID_SCHEDULE),
            "case {case:?}: expected 400 {PARAMETER} {INVALID_SCHEDULE:?} for {expression}, got \
             {status} {code} {message:?}"
        );

        // A refused schedule configures nothing: the three members a configured
        // rotation reports are all still absent.
        let described = describe(&router, &name, case).await;
        for member in ["RotationEnabled", "RotationLambdaARN", "NextRotationDate"] {
            assert_eq!(
                described.get(member),
                None,
                "case {case:?}: expected no {member} after a refused schedule, got {described}"
            );
        }
    }

    // The same calendars with the day stated in ONE field are schedules, either way
    // round and with the service's own dialect too.
    let accepted: &[(&str, &str)] = &[
        ("a day of the month, no weekday", "cron(0 18 1 * ? *)"),
        ("a weekday, no day of the month", "cron(0 18 ? * MON *)"),
        ("every day of the month, no weekday", "cron(0 18 * * ? *)"),
        ("every weekday, no day of the month", "cron(0 18 ? * * *)"),
        ("a range of weekdays, no day of the month", "cron(30 9 ? * MON-FRI *)"),
        ("the last day of the month, no weekday", "cron(0 17 L * ? *)"),
        ("the nth weekday, no day of the month", "cron(0 10 ? * 6#3 *)"),
    ];
    for (index, (case, expression)) in accepted.iter().enumerate() {
        let name = format!("one-day-field-{index}");
        create_secret(&router, &name, "the-current-value", case).await;
        let rules = json!({"ScheduleExpression": expression});
        let (status, code, message) = configure(&router, &name, &rules).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected {expression} to be accepted, got {status} {code} \
             {message:?}"
        );
        let described = describe(&router, &name, case).await;
        assert_eq!(
            stored_rules(&described).as_ref(),
            Some(&rules),
            "case {case:?}: expected {expression} to be stored, got {described}"
        );
    }
}

/// RULE: a rotation schedule may open two rotations no closer together than the
/// documented four hours — "you can rotate a secret as often as every four hours"
/// (`RotationRulesType$ScheduleExpression`) — whichever field of a `cron()` expression
/// spaces them, and a schedule that opens them closer is refused as no schedule
/// expression.
///
/// The rows differ along which field spaces the occurrences (the hour field as a
/// wildcard, as a list, as a step; the minute field as a list and as a step) and how
/// close together they fall, including the published bound itself and one step inside it.
#[tokio::test]
async fn a_schedule_rotates_no_more_often_than_the_documented_floor() {
    // (case, the expression, whether it is a schedule)
    let rows: &[(&str, &str, bool)] = &[
        ("every hour of the day", "cron(0 * * * ? *)", false),
        ("every second hour", "cron(0 */2 * * ? *)", false),
        ("two hours of the day three apart", "cron(0 6,9 * * ? *)", false),
        ("twice an hour", "cron(0,30 8 * * ? *)", false),
        ("every fifteen minutes of one hour", "cron(0/15 8 * * ? *)", false),
        ("hours two apart", "cron(0 0,2,4 * * ? *)", false),
        ("exactly the floor, as a list", "cron(0 0,4,8,12,16,20 * * ? *)", true),
        ("exactly the floor, as a step", "cron(0 */4 * * ? *)", true),
        ("six hours apart", "cron(0 0,6,12,18 * * ? *)", true),
        ("once a day", "cron(0 8 * * ? *)", true),
        ("once a week", "cron(0 8 ? * MON *)", true),
        // A rate states the same floor outright, and the two forms accept the same span.
        ("a rate at the floor", "rate(4 hours)", true),
        ("a rate below the floor", "rate(3 hours)", false),
    ];

    let router = emulator();
    for (index, (case, expression, is_a_schedule)) in rows.iter().enumerate() {
        let name = format!("rotation-floor-{index}");
        create_secret(&router, &name, "the-current-value", case).await;
        let rules = json!({"ScheduleExpression": expression});
        let (status, code, message) = configure(&router, &name, &rules).await;
        if *is_a_schedule {
            assert_eq!(
                status, 200,
                "case {case:?}: expected {expression} to be accepted, got {status} {code} \
                 {message:?}"
            );
            continue;
        }
        assert_eq!(
            (status, code.as_str()),
            (400, PARAMETER),
            "case {case:?}: expected 400 {PARAMETER} for {expression}, got {status} {code} \
             {message:?}"
        );
        let described = describe(&router, &name, case).await;
        assert_eq!(
            described.get("RotationEnabled"),
            None,
            "case {case:?}: expected no rotation configured by a refused schedule, got \
             {described}"
        );
    }
}

/// RULE: a read of a secret reports the schedule the last ACCEPTED `RotateSecret` stored
/// — a refused call stores none — and the rotation state it reports moves with it.
///
/// The rows are the sequence itself: an accepted schedule, a refused one, a second
/// accepted one, each read back through `DescribeSecret`.
#[tokio::test]
async fn a_read_reports_the_schedule_the_last_accepted_call_stored() {
    let router = emulator();
    let name = "reconfigured";
    let case = "the first accepted schedule";
    create_secret(&router, name, "the-current-value", case).await;

    let first = json!({"ScheduleExpression": "cron(0 18 * * ? *)"});
    let (status, code, message) = configure(&router, name, &first).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the first schedule to be accepted, got {status} {code} \
         {message:?}"
    );
    let described = describe(&router, name, case).await;
    assert_eq!(
        stored_rules(&described).as_ref(),
        Some(&first),
        "case {case:?}: expected the first schedule to be reported, got {described}"
    );

    // Two refused calls, one for each semantic rule: neither replaces the schedule the
    // secret holds.
    for (case, rules) in [
        (
            "a refused call stating the day in both day fields",
            json!({"ScheduleExpression": "cron(0 18 1 * MON *)"}),
        ),
        (
            "a refused call rotating more often than the floor",
            json!({"ScheduleExpression": "cron(0 * * * ? *)"}),
        ),
    ] {
        let (status, code, _) = configure(&router, name, &rules).await;
        assert_eq!(
            (status, code.as_str()),
            (400, PARAMETER),
            "case {case:?}: expected the call to be refused, got {status} {code}"
        );
        let described = describe(&router, name, case).await;
        assert_eq!(
            stored_rules(&described).as_ref(),
            Some(&first),
            "case {case:?}: expected the stored schedule to stand, got {described}"
        );
    }

    // A later accepted call REPLACES it, and the read follows.
    let case = "the second accepted schedule";
    let second = json!({"ScheduleExpression": "cron(0 9 ? * MON *)"});
    let (status, code, message) = configure(&router, name, &second).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the second schedule to be accepted, got {status} {code} \
         {message:?}"
    );
    let described = describe(&router, name, case).await;
    assert_eq!(
        stored_rules(&described).as_ref(),
        Some(&second),
        "case {case:?}: expected the last accepted schedule to be reported, got {described}"
    );
}

/// RULE: `DescribeSecret` and `ListSecrets` report `RotationRules.AutomaticallyAfterDays`
/// as the frequency the STORED schedule rotates at, in whole days inside the range the
/// member declares (`@range` 1..1000) — derived from the schedule, not echoed from the
/// request — and rules that stated the frequency themselves report what they stated.
///
/// The rows differ along which form states the schedule (a rotation frequency, a `rate()`
/// in hours and in days, a `cron()` calendar), how far apart it rotates (several times a
/// day, daily, weekly, monthly, yearly) and each published bound of the member's range.
/// A calendar whose period is a month or a year rotates as often as that month or year is
/// long, so those rows state the span the answer falls in.
#[tokio::test]
async fn a_read_derives_the_rotation_frequency_from_the_stored_schedule() {
    // (case, the rules the call stores, the days the read reports, from and to)
    let rows: &[(&str, Value, i64, i64)] = &[
        (
            "a rotation frequency, which is the frequency itself",
            json!({"AutomaticallyAfterDays": 30}),
            30,
            30,
        ),
        (
            "a rotation frequency at the bottom of the range",
            json!({"AutomaticallyAfterDays": 1}),
            1,
            1,
        ),
        (
            "a rotation frequency at the top of the range",
            json!({"AutomaticallyAfterDays": 1000}),
            1000,
            1000,
        ),
        (
            "a rate at the four-hour floor, which still rotates at least daily",
            json!({"ScheduleExpression": "rate(4 hours)"}),
            1,
            1,
        ),
        (
            "a rate in hours",
            json!({"ScheduleExpression": "rate(12 hours)"}),
            1,
            1,
        ),
        (
            "a rate of one day",
            json!({"ScheduleExpression": "rate(1 day)"}),
            1,
            1,
        ),
        (
            "a rate in days",
            json!({"ScheduleExpression": "rate(10 days)"}),
            10,
            10,
        ),
        (
            "a rate at the top of the range",
            json!({"ScheduleExpression": "rate(1000 days)"}),
            1000,
            1000,
        ),
        (
            "a calendar naming several starts a day",
            json!({"ScheduleExpression": "cron(0 0,8,16 * * ? *)"}),
            1,
            1,
        ),
        (
            "a calendar naming one start a day",
            json!({"ScheduleExpression": "cron(0 8 * * ? *)"}),
            1,
            1,
        ),
        (
            "a calendar naming one start a week",
            json!({"ScheduleExpression": "cron(0 8 ? * MON *)"}),
            7,
            7,
        ),
        (
            "a calendar naming one start a month, as long as the month ahead",
            json!({"ScheduleExpression": "cron(0 8 1 * ? *)"}),
            28,
            31,
        ),
        (
            "a calendar naming the last day of the month",
            json!({"ScheduleExpression": "cron(0 8 L * ? *)"}),
            28,
            31,
        ),
        (
            "a calendar naming one start a year, as long as the year ahead",
            json!({"ScheduleExpression": "cron(0 8 1 JAN ? *)"}),
            365,
            366,
        ),
    ];

    let router = emulator();
    for (index, (case, rules, from, to)) in rows.iter().enumerate() {
        let name = format!("derived-frequency-{index}");
        create_secret(&router, &name, "the-current-value", case).await;
        let (status, code, message) = configure(&router, &name, rules).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected {rules} to be accepted, got {status} {code} {message:?}"
        );

        let described = describe(&router, &name, case).await;
        let reported = frequency(&described, case);
        assert!(
            (*from..=*to).contains(&reported),
            "case {case:?}: expected AutomaticallyAfterDays in {from}..={to}, got {reported} in \
             {described}"
        );
        // The member is modelled `@range` 1..1000, so whatever a schedule works out to is
        // reported inside that range.
        assert!(
            (1..=1000).contains(&reported),
            "case {case:?}: expected a frequency the member can carry, got {reported}"
        );

        // "In DescribeSecret and ListSecrets": the same derived value through the list.
        let listed = ok(
            &router,
            "ListSecrets",
            json!({"Filters": [{"Key": "name", "Values": [name]}]}),
            case,
        )
        .await;
        let entry = listed
            .get("SecretList")
            .and_then(Value::as_array)
            .and_then(|list| list.first())
            .unwrap_or_else(|| panic!("case {case:?}: no SecretList entry in {listed}"));
        assert_eq!(
            frequency(entry, case),
            reported,
            "case {case:?}: expected ListSecrets to report the same frequency, got {entry}"
        );

        // And the expression the call stored is still reported beside it, unchanged.
        if let Some(expression) = rules.get("ScheduleExpression") {
            assert_eq!(
                described
                    .get("RotationRules")
                    .and_then(|reported| reported.get("ScheduleExpression")),
                Some(expression),
                "case {case:?}: expected the stored expression beside the frequency, got \
                 {described}"
            );
        }
    }
}

/// The `RotationRules.AutomaticallyAfterDays` a read reports.
fn frequency(reported: &Value, case: &str) -> i64 {
    reported
        .get("RotationRules")
        .and_then(|rules| rules.get("AutomaticallyAfterDays"))
        .and_then(Value::as_i64)
        .unwrap_or_else(|| panic!("case {case:?}: no RotationRules.AutomaticallyAfterDays in {reported}"))
}
