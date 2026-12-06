// SPDX-License-Identifier: CC0-1.0

//! A schedule's IDENTITY is the pair `(GroupName, Name)`, asserted end to end over the
//! wire through the real `MultiServiceRouter` with AWS Batch, Amazon SQS and IAM mounted
//! beside EventBridge Scheduler on ONE engine — so the occurrence of each same-named
//! schedule is asserted where a client observes it, in the tags AWS Batch's own
//! `ListTagsForResource` reports.
//!
//! RULE: a schedule is identified by the pair of the group it lives in and its own name,
//! and the name is unique only WITHIN that group — `CreateSchedule.Name` is the
//! operation's one `@httpLabel` while `GroupName` names the group, and the required
//! `ScheduleArn` is group-qualified
//! (`^arn:aws[a-z-]*:scheduler:[a-z0-9\-]+:\d{12}:schedule\/[0-9a-zA-Z-_.]+\/[0-9a-zA-Z-_.]+$`,
//! `smithy_query(query="operation",operation="CreateSchedule")`). So one name in N
//! distinct groups is N independent schedules: each answers its own group-qualified ARN,
//! each resolves and lists under its own group alone, a re-used name collides only inside
//! the one group that holds it, and each is dispatched on its own expression with the
//! reserved schedule-arn context attribute resolving to its OWN ARN.
//!
//! The rows span the class rather than one recorded case: they differ along the NAME the
//! groups share — the published `@length min 1` of `Name`, a mid-length name using every
//! character class its `@pattern ^[0-9a-zA-Z-_.]+$` admits, and the published
//! `@length max 64` — and along the SET of groups sharing it (the built-in group beside a
//! created one, two created groups, and three groups at once). The bound one PAST that
//! maximum is a refusal, asserted in its own test below.
//!
//! Nothing here waits for a fixed span: the wait watches for the CONDITION it expects
//! until a generous deadline.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::schedule_invocation::{
    at_expression_body, given_execution_role_granting, scheduler, seconds_from_now, POLL_INTERVAL,
    REGION,
};
use crate::universal_target_batch_invocation::{
    emulator, given_group, given_scheduling_policy, listed_tags, SCHEDULE_ARN_ATTRIBUTE,
    TAG_RESOURCE, UNIVERSAL_TARGET,
};
use crate::wire_harness::{
    account_id, clause, encode_label, envelope, error_code, error_message,
};

/// How long the wait for the occurrences watches for the condition it expects. Every
/// schedule below states its one occurrence [`OCCURRENCE_IN`] seconds ahead, so this is
/// room for the clock's tick and the calls rather than a latency expectation.
const PATIENCE: Duration = Duration::from_secs(120);

/// How far ahead of the clock every schedule below states its one occurrence.
const OCCURRENCE_IN: u64 = 6;

/// The built-in schedule group every account owns, which a row uses beside its created
/// ones: the group a schedule naming none lives in.
const BUILT_IN_GROUP: &str = "default";

/// The published maximum of `Name`'s `@length`
/// (`smithy_query(query="shape",shape="com.amazonaws.scheduler#Name")`: min 1, max 64).
const NAME_MAX: usize = 64;

/// The ARN a schedule of `name` in `group` is identified by: the total function of the
/// partition, the service, the Region, the account, the GROUP and the name that a schedule
/// ARN is, written out here so every expectation is computed rather than read back out of
/// the answer being checked.
fn schedule_arn(group: &str, name: &str) -> String {
    format!(
        "arn:aws:scheduler:{REGION}:{}:schedule/{group}/{name}",
        account_id()
    )
}

/// One row: the name its groups share, and the groups that share it.
struct Row {
    case: &'static str,
    /// Built when the row runs, so a length bound is COMPUTED rather than typed out.
    name: fn() -> String,
    /// The groups the row writes that one name in, each an independent schedule.
    groups: &'static [&'static str],
}

const ROWS: &[Row] = &[
    Row {
        case: "a one-character name, the published minimum, in the built-in group and a \
               created one",
        name: || "q".to_string(),
        groups: &[BUILT_IN_GROUP, "identity-tenant-a"],
    },
    Row {
        case: "a mid-length name using every character class the pattern admits, in two \
               created groups",
        name: || "Ten4nt.42_east-1".to_string(),
        groups: &["identity-tenant-b", "identity-tenant-c"],
    },
    Row {
        case: "a 64-character name, the published maximum, in three groups at once",
        name: || format!("sim{}", "x".repeat(NAME_MAX - 3)),
        groups: &[BUILT_IN_GROUP, "identity-tenant-d", "identity-tenant-e"],
    },
];

/// The `NamePrefix` a row lists its groups with: the stem of its own name, which no other
/// row's name begins with.
fn prefix_of(name: &str) -> String {
    name.chars().take(3).collect()
}

/// The tag key the schedule of row `row` in its group number `which` writes, so every
/// schedule of the table has a key of its own on the one resource they all tag.
fn tag_key(row: usize, which: usize) -> String {
    format!("fired-{row}-{which}")
}

/// `CreateSchedule` for the schedule of `name` in `group`, pointed at the universal AWS
/// Batch tag write whose one tag carries the reserved schedule-arn attribute: the status
/// and the body the service answered.
async fn create(
    router: &MultiServiceRouter,
    name: &str,
    group: &str,
    role: &str,
    policy_arn: &str,
    key: &str,
) -> (u16, serde_json::Value) {
    let input = json!({ "ResourceArn": policy_arn, "Tags": { key: SCHEDULE_ARN_ATTRIBUTE } })
        .to_string();
    scheduler(
        router,
        "POST",
        &format!("/schedules/{}", encode_label(name)),
        Some(json!({
            "GroupName": group,
            "ScheduleExpression": format!("at({})", at_expression_body(seconds_from_now(OCCURRENCE_IN))),
            "ScheduleExpressionTimezone": "UTC",
            "FlexibleTimeWindow": { "Mode": "OFF" },
            "State": "ENABLED",
            "Target": {
                "Arn": UNIVERSAL_TARGET,
                "RoleArn": role,
                "Input": input,
                "RetryPolicy": { "MaximumRetryAttempts": 3, "MaximumEventAgeInSeconds": 300 },
            },
        })),
    )
    .await
}

/// `GetSchedule` for one schedule of `group`.
async fn read(
    router: &MultiServiceRouter,
    group: &str,
    name: &str,
) -> (u16, serde_json::Value) {
    scheduler(
        router,
        "GET",
        &format!(
            "/schedules/{}?groupName={}",
            encode_label(name),
            encode_label(group)
        ),
        None,
    )
    .await
}

/// The `(Name, Arn)` pairs `ListSchedules` reports for `group` under `prefix`, in the
/// order the service lists them.
async fn listed(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    prefix: &str,
) -> Vec<(String, String)> {
    let (status, body) = scheduler(
        router,
        "GET",
        &format!(
            "/schedules?ScheduleGroup={}&NamePrefix={}",
            encode_label(group),
            encode_label(prefix)
        ),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListSchedules answered {status} {body}"
    );
    body["Schedules"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no Schedules list in {body}"))
        .iter()
        .map(|summary| {
            (
                summary["Name"].as_str().unwrap_or_default().to_string(),
                summary["Arn"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// Every row: one name written in several groups is several independent schedules — each
/// answering, resolving and listing under its own group-qualified ARN, each colliding only
/// inside its own group, and each firing its own occurrence with its OWN ARN substituted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_name_in_several_groups_is_several_schedules_that_each_fire() {
    let emulator = emulator();
    let table = "the schedule identity table";
    // ONE resource every occurrence of the table tags, so the tag each schedule wrote is
    // read side by side with the others on the resource they all act on.
    let policy_arn = given_scheduling_policy(&emulator, table, "schedule-identity-policy").await;
    let role = given_execution_role_granting(
        &emulator,
        table,
        "schedule-identity-role",
        &[(TAG_RESOURCE, policy_arn.as_str())],
    )
    .await;

    // What every schedule of the table must have written: its own tag key, carrying its
    // own group-qualified ARN.
    let mut expected: BTreeMap<String, String> = BTreeMap::new();
    for (row_index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let name = (row.name)();
        assert!(
            name.len() <= NAME_MAX,
            "case {case:?}: the row's own name is inside the published maximum, got {} \
             characters",
            name.len()
        );
        for group in row.groups {
            if *group != BUILT_IN_GROUP {
                given_group(&emulator, case, group).await;
            }
        }
        for (which, group) in row.groups.iter().enumerate() {
            let key = tag_key(row_index, which);
            let (status, created) =
                create(&emulator, &name, group, &role, &policy_arn, &key).await;
            assert_eq!(
                status, 200,
                "case {case:?}: CreateSchedule in {group:?} answered {status} {created}"
            );
            let arn = schedule_arn(group, &name);
            assert_eq!(
                created["ScheduleArn"].as_str(),
                Some(arn.as_str()),
                "case {case:?}: expected the create in {group:?} to answer {arn:?}, got \
                 {created}"
            );
            expected.insert(key, arn);
        }

        // A re-used name collides only INSIDE the group that holds it: every group of the
        // row already holds the name, so each answers the conflict for its own schedule,
        // and the refusal names the schedule rather than the group.
        for (which, group) in row.groups.iter().enumerate() {
            let (status, refused) = create(
                &emulator,
                &name,
                group,
                &role,
                &policy_arn,
                &format!("never-{row_index}-{which}"),
            )
            .await;
            assert_eq!(
                (status, error_code(&refused).as_str()),
                (409, "ConflictException"),
                "case {case:?}: expected a 409 ConflictException in {group:?}, got {status} \
                 {refused}"
            );
            let message = error_message(&refused);
            let worded = format!("Schedule {name} already exists.");
            assert_eq!(
                message, worded,
                "case {case:?}: expected {worded:?} in {group:?}, got {message:?}"
            );
        }

        // Each schedule resolves under its OWN group, reporting that group and the ARN
        // qualified by it...
        for group in row.groups {
            let (status, read) = read(&emulator, group, &name).await;
            assert_eq!(
                status, 200,
                "case {case:?}: GetSchedule in {group:?} answered {status} {read}"
            );
            assert_eq!(
                (
                    read["Arn"].as_str(),
                    read["GroupName"].as_str(),
                    read["Name"].as_str(),
                    read["State"].as_str()
                ),
                (
                    Some(schedule_arn(group, &name).as_str()),
                    Some(*group),
                    Some(name.as_str()),
                    Some("ENABLED")
                ),
                "case {case:?}: expected the schedule of {group:?} to read back as its own, \
                 got {read}"
            );
        }

        // ...and lists under that group alone: the shared stem reports exactly the one
        // name, carrying the ARN of the group listed rather than of any other holder.
        let prefix = prefix_of(&name);
        for group in row.groups {
            let reported = listed(&emulator, case, group, &prefix).await;
            assert_eq!(
                reported,
                vec![(name.clone(), schedule_arn(group, &name))],
                "case {case:?}: expected {group:?} to list exactly its own schedule under \
                 the prefix {prefix:?}"
            );
        }
    }

    // Every schedule of the table fires its own occurrence: the resource ends up carrying
    // one tag per schedule, each valued with that schedule's OWN group-qualified ARN. The
    // wait watches for that condition rather than for a span.
    let deadline = Instant::now() + PATIENCE;
    loop {
        let tags = listed_tags(&emulator, table, &policy_arn).await;
        let missing: BTreeMap<&String, &String> = expected
            .iter()
            .filter(|(key, value)| tags.get(*key) != Some(*value))
            .collect();
        if missing.is_empty() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {table:?}: expected every same-named schedule to fire with its own ARN; \
             still missing {missing:?}, got {tags:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A name one PAST the published maximum is refused whichever group it is written in: the
/// bound belongs to `Name` itself, so it is answered about the name rather than about the
/// group that would have held it — including a group this account holds none of, which the
/// refusal says nothing about.
#[tokio::test]
async fn a_name_past_the_published_maximum_is_refused_in_every_group() {
    let emulator = emulator();
    let table = "the name bound table";
    let policy_arn = given_scheduling_policy(&emulator, table, "schedule-bound-policy").await;
    let role = given_execution_role_granting(
        &emulator,
        table,
        "schedule-bound-role",
        &[(TAG_RESOURCE, policy_arn.as_str())],
    )
    .await;
    given_group(&emulator, table, "identity-bound-group").await;

    // (case, the name submitted, the group it is written in): one character past the
    // maximum and well past it, in the built-in group, in a created group, and in a group
    // this account holds none of at all.
    let just_over = "n".repeat(NAME_MAX + 1);
    let well_over = format!("{}.{}", "n".repeat(NAME_MAX), "m".repeat(NAME_MAX));
    let rows: [(&str, &str, &str); 4] = [
        (
            "one character past the maximum, in the built-in group",
            just_over.as_str(),
            BUILT_IN_GROUP,
        ),
        (
            "one character past the maximum, in a created group",
            just_over.as_str(),
            "identity-bound-group",
        ),
        (
            "well past the maximum, in a created group",
            well_over.as_str(),
            "identity-bound-group",
        ),
        (
            "one character past the maximum, in a group this account does not hold",
            just_over.as_str(),
            "identity-no-such-group",
        ),
    ];

    for (case, name, group) in rows {
        let (status, refused) = create(&emulator, name, group, &role, &policy_arn, "never").await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected a 400 ValidationException, got {status} {refused}"
        );
        let message = error_message(&refused);
        let expected = envelope(&[clause(
            name,
            "name",
            &format!("Member must have length less than or equal to {NAME_MAX}"),
        )]);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }

    // ...and the name AT the maximum is accepted in each of those groups that exists, so
    // the refusal above is the bound rather than a ceiling one short of it.
    let at_max = "n".repeat(NAME_MAX);
    for (which, group) in [BUILT_IN_GROUP, "identity-bound-group"]
        .into_iter()
        .enumerate()
    {
        let case = "the name at the published maximum";
        let (status, created) = create(
            &emulator,
            &at_max,
            group,
            &role,
            &policy_arn,
            &format!("at-max-{which}"),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateSchedule in {group:?} answered {status} {created}"
        );
        assert_eq!(
            created["ScheduleArn"].as_str(),
            Some(schedule_arn(group, &at_max).as_str()),
            "case {case:?}: expected the create in {group:?} to answer its own ARN, got \
             {created}"
        );
    }
}
