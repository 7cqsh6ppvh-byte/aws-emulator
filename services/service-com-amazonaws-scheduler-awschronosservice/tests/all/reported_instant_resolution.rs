// SPDX-License-Identifier: CC0-1.0

//! The RESOLUTION this service serializes a clock-read instant at.
//!
//! `CreationDate` and `LastModificationDate` are plain `@timestamp` members with no
//! `@timestampFormat` override (`smithy_query(query="shape",
//! shape="GetScheduleOutput,GetScheduleGroupOutput,ScheduleSummary,ScheduleGroupSummary")`),
//! so on this restJson1 service they travel in the protocol's default form for a JSON body:
//! an epoch-seconds NUMBER. EventBridge Scheduler serves such a member at millisecond
//! resolution — a whole number of seconds and at most three fractional digits — so the
//! sub-millisecond tick the host clock offers is no part of the value a client reads back.
//!
//! The rule under test: every instant this service reads off the clock is reported at whole
//! millisecond resolution, by EVERY reader of it — `GetSchedule`, `GetScheduleGroup` and the
//! summaries of `ListSchedules` and `ListScheduleGroups` — and the value one record reports
//! does not depend on which reader answered or how often it was asked.
//!
//! The instants themselves are the host clock's, so the clock is the generator here: each
//! row below is a resource created at its own arbitrary clock reading, and the suites assert
//! the SHAPE of what comes back rather than any one instant. Every assertion reads the RAW
//! body, because the defect is in the digits the serializer wrote: a parsed number would hide
//! them.

use smithy_server_runtime::MultiServiceRouter;

use crate::wire_harness::{call, encode_label, group_arn, request, scheduler_router, REGION};

/// How many fractional digits an epoch-seconds timestamp may carry: EventBridge Scheduler
/// reports these members at millisecond resolution.
const MAX_FRACTION_DIGITS: usize = 3;

/// The two members every reader of a schedule or a group reports a clock reading in.
const INSTANT_MEMBERS: [&str; 2] = ["CreationDate", "LastModificationDate"];

/// Group names spanning the modelled `ScheduleGroupName` class — length 1..64, pattern
/// `^[0-9a-zA-Z-_.]+$` (`smithy_query(query="shape", shape="ScheduleGroupName")`): one
/// character, a leading digit, mixed case and every punctuation mark the pattern allows.
const GROUP_NAMES: [(&str, &str); 4] = [
    ("one character", "g"),
    ("leading digit", "7seven"),
    ("mixed case", "YankeeGroup"),
    ("dots, dashes and underscores", "a.b-c_d"),
];

/// How many schedules each suite creates in one group: enough distinct clock readings that
/// the sub-millisecond part of the instant varies from row to row, few enough that the whole
/// suite is a handful of in-process calls.
const SCHEDULES_PER_GROUP: usize = 4;

/// A write body for a schedule. These suites are about the instants the SERVER stamps, so
/// every row carries the same minimal definition, and the router mounts no IAM to resolve a
/// role against — the role is only shaped like one.
fn schedule_body(group_name: &str) -> serde_json::Value {
    serde_json::json!({
        "GroupName": group_name,
        "ScheduleExpression": "rate(5 minutes)",
        "FlexibleTimeWindow": { "Mode": "OFF" },
        "Target": {
            "Arn": "arn:aws:sqs:eu-west-2:000000000000:q",
            "RoleArn": "arn:aws:iam::000000000000:role/r"
        },
    })
}

/// A GET through the real front door, answered as the RAW body text the serializer wrote.
async fn raw_read(router: &MultiServiceRouter, case: &str, uri: &str) -> String {
    let response = router.dispatch(request("GET", uri, REGION, None)).await;
    let status = response.status().as_u16();
    let body = String::from_utf8(response.into_body().to_vec())
        .unwrap_or_else(|error| panic!("case {case:?}: GET {uri} answered no UTF-8 body: {error}"));
    assert_eq!(
        status, 200,
        "case {case:?}: GET {uri} must answer 200, got {status} {body}"
    );
    body
}

/// Every value `body` carries for `member`, as the TEXT the serializer wrote for it.
///
/// A list answer carries one per entry, so this collects them all: the rule holds for each
/// entry of `ListSchedules`/`ListScheduleGroups` exactly as it does for a single read.
fn reported_texts(body: &str, member: &str) -> Vec<String> {
    let key = format!("\"{member}\":");
    body.match_indices(&key)
        .map(|(at, _)| {
            body[at + key.len()..]
                .chars()
                .take_while(|character| !matches!(character, ',' | '}' | ']'))
                .collect::<String>()
                .trim()
                .to_string()
        })
        .collect()
}

/// How many digits follow the decimal point of a number's text, and none for a whole number.
fn fraction_digits(text: &str) -> usize {
    text.split_once('.')
        .map_or(0, |(_, fraction)| fraction.chars().count())
}

/// Hold one reported value to the rule: a plain decimal epoch-seconds number carrying at most
/// a millisecond's worth of fractional digits.
fn assert_millisecond_resolution(case: &str, member: &str, text: &str) {
    let parsed = text.parse::<f64>();
    assert!(
        parsed.is_ok() && !text.contains(['e', 'E']),
        "case {case:?}: {member} must be a plain decimal epoch-seconds number, got {text:?}"
    );
    let digits = fraction_digits(text);
    assert!(
        digits <= MAX_FRACTION_DIGITS,
        "case {case:?}: {member} must carry at most {MAX_FRACTION_DIGITS} fractional digits, \
         got {digits} in {text:?}"
    );
    let seconds = parsed.unwrap_or_default();
    assert!(
        seconds > 0.0,
        "case {case:?}: {member} must report the instant a call made, got {text:?}"
    );
}

/// Hold every value `body` reports for the instant members to the rule, and answer how many
/// values were checked — so a suite can also assert the reader reported any at all.
fn assert_body_resolution(case: &str, body: &str, members: &[&str]) -> usize {
    let mut checked = 0;
    for member in members {
        for text in reported_texts(body, member) {
            assert_millisecond_resolution(case, member, &text);
            checked += 1;
        }
    }
    checked
}

/// `CreateScheduleGroup` for `name`, which has to succeed.
async fn create_group(router: &MultiServiceRouter, case: &str, name: &str) {
    let (status, body) = call(router, "POST", &format!("/schedule-groups/{name}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateScheduleGroup({name}) got {status} {body}"
    );
}

/// `CreateSchedule` for `name` in `group_name`, which has to succeed.
async fn create_schedule(router: &MultiServiceRouter, case: &str, group_name: &str, name: &str) {
    let (status, body) = call(
        router,
        "POST",
        &format!("/schedules/{name}"),
        Some(schedule_body(group_name)),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSchedule({name}) got {status} {body}"
    );
}

#[tokio::test]
async fn every_clock_read_instant_is_reported_at_millisecond_resolution() {
    let router = scheduler_router();

    // One row per group-name class, each holding several schedules: every create reads the
    // host clock afresh, so the rows sample the sub-millisecond offsets the clock hands out.
    for (group_case, group_name) in GROUP_NAMES {
        create_group(&router, group_case, group_name).await;
        for index in 0..SCHEDULES_PER_GROUP {
            let name = format!("{group_name}-s{index}");
            create_schedule(&router, group_case, group_name, &name).await;
        }
    }

    // An UPDATE re-stamps the modification instant from the clock, so it is a second kind of
    // reading the same rule has to hold for.
    let updated = format!("{}-s0", GROUP_NAMES[0].1);
    let (status, body) = call(
        &router,
        "PUT",
        &format!("/schedules/{updated}"),
        Some(schedule_body(GROUP_NAMES[0].1)),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"an updated schedule\": UpdateSchedule got {status} {body}"
    );

    // Tagging the built-in group stamps a modification instant on a group no call created,
    // which is the one record that reports a modification instant and no creation instant.
    let (status, body) = call(
        &router,
        "POST",
        &format!("/tags/{}", encode_label(&group_arn(REGION, "default"))),
        Some(serde_json::json!({ "Tags": [{ "Key": "env", "Value": "p" }] })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the tagged built-in group\": TagResource got {status} {body}"
    );

    // Each reader of each record, single reads and list entries alike. A record a call
    // created reports both instants, so each read's count is asserted too: a reader that
    // silently reported none would otherwise pass every resolution assertion by vacuity.
    for (group_case, group_name) in GROUP_NAMES {
        let case = format!("{group_case} via GetScheduleGroup");
        let body = raw_read(
            &router,
            group_case,
            &format!("/schedule-groups/{group_name}"),
        )
        .await;
        assert_eq!(
            assert_body_resolution(&case, &body, &INSTANT_MEMBERS),
            INSTANT_MEMBERS.len(),
            "case {case:?}: a created group reports both instants, got {body}"
        );

        let case = format!("{group_case} via ListSchedules");
        let body = raw_read(
            &router,
            group_case,
            // `ListSchedules` binds its group filter to the `ScheduleGroup` query
            // parameter (`smithy_query(query="operation", operation="ListSchedules")`),
            // where `GetSchedule` spells it `groupName`.
            &format!("/schedules?ScheduleGroup={group_name}"),
        )
        .await;
        assert_eq!(
            assert_body_resolution(&case, &body, &INSTANT_MEMBERS),
            INSTANT_MEMBERS.len() * SCHEDULES_PER_GROUP,
            "case {case:?}: every summary of the group's schedules reports both instants, \
             got {body}"
        );

        for index in 0..SCHEDULES_PER_GROUP {
            let case = format!("{group_case} schedule {index} via GetSchedule");
            let body = raw_read(
                &router,
                group_case,
                &format!("/schedules/{group_name}-s{index}?groupName={group_name}"),
            )
            .await;
            assert_eq!(
                assert_body_resolution(&case, &body, &INSTANT_MEMBERS),
                INSTANT_MEMBERS.len(),
                "case {case:?}: a created schedule reports both instants, got {body}"
            );
        }
    }

    // `ListScheduleGroups` reports every group, so each created group's two instants are in
    // it. Whichever instants the built-in group's own projection carries are held to the same
    // rule by `assert_body_resolution`; how many it carries is that group's own suite's
    // subject (`built_in_schedule_group_timestamps.rs`), not this one's, so the count here is
    // a floor rather than an equality.
    let case = "every group via ListScheduleGroups";
    let body = raw_read(&router, case, "/schedule-groups").await;
    let listed = assert_body_resolution(case, &body, &INSTANT_MEMBERS);
    let least = GROUP_NAMES.len() * INSTANT_MEMBERS.len();
    assert!(
        listed >= least,
        "case {case:?}: expected at least {least} reported instants, got {listed} in {body}"
    );
}

#[tokio::test]
async fn one_record_reports_one_value_to_every_reader_on_every_read() {
    // What the resolution is FOR: a client comparing a date it read back against one it read
    // before, or against the same date from another reader, must see one value — so the
    // resolution is a property of the record, never of the call that answered.
    let router = scheduler_router();
    let group_name = "agreement-group";
    create_group(&router, "the agreeing group", group_name).await;
    for index in 0..SCHEDULES_PER_GROUP {
        create_schedule(
            &router,
            "the agreeing group",
            group_name,
            &format!("agreed-{index}"),
        )
        .await;
    }

    for index in 0..SCHEDULES_PER_GROUP {
        let case = format!("schedule {index}");
        let name = format!("agreed-{index}");
        let uri = format!("/schedules/{name}?groupName={group_name}");
        let first = raw_read(&router, &case, &uri).await;
        let second = raw_read(&router, &case, &uri).await;
        let listed = raw_read(
            &router,
            &case,
            &format!("/schedules?ScheduleGroup={group_name}"),
        )
        .await;
        for member in INSTANT_MEMBERS {
            let read_again = reported_texts(&second, member);
            assert_eq!(
                reported_texts(&first, member),
                read_again,
                "case {case:?}: a read reports, so {member} must not move between two \
                 reads, got {read_again:?}"
            );
            let from_get = reported_texts(&first, member);
            let from_list = reported_texts(&listed, member);
            assert!(
                from_get.len() == 1 && from_list.contains(&from_get[0]),
                "case {case:?}: {member} must read the same through GetSchedule and \
                 ListSchedules, got {from_get:?} and {from_list:?}"
            );
        }
        // The create call made both instants, so they are one reading reported twice.
        assert_eq!(
            reported_texts(&first, "CreationDate"),
            reported_texts(&first, "LastModificationDate"),
            "case {case:?}: nothing has changed this schedule, so both instants are the \
             create call's, got {first}"
        );
    }

    // An update moves the modification instant and leaves the creation instant alone; both
    // stay at the resolution the service reports.
    let name = format!("agreed-{}", SCHEDULES_PER_GROUP - 1);
    let read_uri = format!("/schedules/{name}?groupName={group_name}");
    let before = raw_read(&router, "before the update", &read_uri).await;
    let (status, body) = call(
        &router,
        "PUT",
        &format!("/schedules/{name}"),
        Some(schedule_body(group_name)),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the updated schedule\": UpdateSchedule got {status} {body}"
    );
    let after = raw_read(&router, "after the update", &read_uri).await;
    assert_eq!(
        reported_texts(&after, "CreationDate"),
        reported_texts(&before, "CreationDate"),
        "case \"the updated schedule\": an update must not move CreationDate, got {after}"
    );
    assert_eq!(
        assert_body_resolution("the updated schedule", &after, &INSTANT_MEMBERS),
        2,
        "case \"the updated schedule\": expected both instants reported, got {after}"
    );
    let modified = reported_texts(&after, "LastModificationDate");
    let created = reported_texts(&after, "CreationDate");
    let (modified_seconds, created_seconds) = (
        modified[0].parse::<f64>().unwrap_or_default(),
        created[0].parse::<f64>().unwrap_or_default(),
    );
    assert!(
        modified_seconds >= created_seconds,
        "case \"the updated schedule\": expected LastModificationDate at or after \
         CreationDate {created_seconds}, got {modified_seconds}"
    );
}
