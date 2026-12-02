// SPDX-License-Identifier: CC0-1.0

//! A universal target's occurrence is performed only while the schedule is ENABLED — end
//! to end over the wire through the real `MultiServiceRouter`, with AWS Fault Injection
//! Service mounted beside EventBridge Scheduler on ONE engine, so the occurrence is
//! asserted where a client observes it: in the state the CALLED service holds afterwards.
//!
//! RULE: `State` decides whether a stored schedule is on the clock at all. A schedule
//! written `ENABLED` has its occurrences performed — for `at(<instant>)` under
//! `FlexibleTimeWindow` `Mode` `OFF` that is exactly one call, at the instant the
//! expression names, made under `Target.RoleArn` with `Target.Input` as the invoked
//! operation's own request. A schedule written `DISABLED` has none performed, and keeps
//! none for as long as it stays `DISABLED`. An update that sets `State` to `ENABLED`
//! arms the series the updated `ScheduleExpression` names, so the occurrences of that
//! series are performed from then on. The rule is the schedule's, not the target's: it
//! holds for a universal target (`arn:<partition>:scheduler:::aws-sdk:<service>:<op>`)
//! exactly as it holds for a templated one, whichever API operation the ARN names.
//!
//! `State`'s two values are the whole of `ScheduleState`
//! (`smithy_query(query="shape", shape="ScheduleState")`: `DISABLED | ENABLED`), so the
//! rows below span it: each value as the state the schedule is CREATED in, each operation
//! this suite's service states the wire facts of (a tag write carrying a map member, an
//! experiment start carrying none), a disabled row later ENABLED by an update, and a
//! disabled row left alone.
//!
//! That a disabled row performed nothing is only worth asserting once the clock has run
//! PAST the instant its expression names, which a SENTINEL schedule proves: an enabled
//! schedule whose own occurrence is later than every row's, so its target call having
//! been made means every row's nominal instant is behind the clock.
//!
//! Nothing here waits for a fixed span: every wait watches for the CONDITION it expects
//! until a generous deadline, and nothing is asserted about how long anything took.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::schedule_invocation::{
    at_expression_body, given_execution_role_granting, scheduler, seconds_from_now, POLL_INTERVAL,
};
// The FIS wire harness this crate already keeps (`tests/all/universal_target_fis_invocation.rs`):
// the router with FIS mounted beside the scheduler, the template builder, and FIS's own
// readers of what a call left behind.
// The budgets a universal target's occurrence is watched for are that suite's too, so they
// are stated once: `PATIENCE` is room for the clock's tick and the call, `QUIET_WINDOW` is
// how long an ABSENCE keeps being looked for.
use crate::universal_target_fis_invocation::{
    emulator, experiments_of, given_template, marker, template_tags, Operation, PATIENCE,
    QUIET_WINDOW, TAG_KEY,
};

/// How long the check of an absence waits between looks: a second rather than the poll
/// interval the waits above use, because nothing is expected to appear there and a look is
/// three reads through the whole router.
const QUIET_LOOK_AGAIN_AFTER: Duration = Duration::from_secs(1);

/// How far ahead of the clock each row states the one occurrence it is created with.
const OCCURRENCE_IN: u64 = 4;

/// How far ahead the SENTINEL states its own occurrence: past every row's, so the
/// sentinel's call having been made places every row's nominal instant in the past.
const SENTINEL_IN: u64 = 12;

/// How far ahead the fresh instant an enabling update states its occurrence at.
const RESUMED_IN: u64 = 4;

/// The two values of `ScheduleState` — "Specifies whether the schedule is enabled or
/// disabled" (`ScheduleState`: `DISABLED | ENABLED`).
const ENABLED: &str = "ENABLED";
/// See [`ENABLED`].
const DISABLED: &str = "DISABLED";

/// The case the sentinel schedule's own assertions are named by.
const SENTINEL: &str = "the sentinel whose occurrence is later than every row's";

/// The marker the sentinel tags its own template with, so it is never a row's.
const SENTINEL_MARKER: &str = "sentinel";

/// What one row asks of the clock.
struct Row {
    case: &'static str,
    /// Which FIS operation the row's universal target ARN names.
    operation: Operation,
    /// The `State` the schedule is CREATED in.
    created: &'static str,
    /// Whether an update later sets `State` to `ENABLED` with a fresh instant.
    enabled_by_an_update: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "an enabled one-time tag write",
        operation: Operation::TagResource,
        created: ENABLED,
        enabled_by_an_update: false,
    },
    Row {
        case: "a disabled one-time tag write an update enables",
        operation: Operation::TagResource,
        created: DISABLED,
        enabled_by_an_update: true,
    },
    Row {
        case: "a disabled one-time tag write that is never enabled",
        operation: Operation::TagResource,
        created: DISABLED,
        enabled_by_an_update: false,
    },
    Row {
        case: "an enabled one-time experiment start",
        operation: Operation::StartExperiment,
        created: ENABLED,
        enabled_by_an_update: false,
    },
    Row {
        case: "a disabled experiment start an update enables",
        operation: Operation::StartExperiment,
        created: DISABLED,
        enabled_by_an_update: true,
    },
];

/// What one prepared row carries into the assertions.
struct Prepared {
    row: &'static Row,
    index: usize,
    template_id: String,
    role: String,
    target: String,
    input: String,
    schedule: String,
}

/// The request the row's universal target hands the operation it names, written in the
/// PascalCase an integration's parameters are written in. Which spellings reach the
/// operation is `universal_target_fis_invocation`'s own subject; here every row writes
/// one, because what differs between the rows is the schedule's `State`.
fn request_of(operation: Operation, template_id: &str, template_arn: &str, index: usize) -> String {
    match operation {
        Operation::TagResource => json!({
            "ResourceArn": template_arn,
            "Tags": { TAG_KEY: marker(index) },
        }),
        Operation::StartExperiment => json!({
            "ClientToken": format!("state-occurrence-{index}"),
            "ExperimentTemplateId": template_id,
        }),
    }
    .to_string()
}

/// A one-time schedule definition: the instant `seconds` ahead, no flexible window, and
/// the universal target `target` invoked under `role` with `input` as its request.
fn definition(target: &str, role: &str, input: &str, state: &str, seconds: u64) -> Value {
    json!({
        "ScheduleExpression": format!("at({})", at_expression_body(seconds_from_now(seconds))),
        "ScheduleExpressionTimezone": "UTC",
        "FlexibleTimeWindow": { "Mode": "OFF" },
        "State": state,
        "Target": {
            "Arn": target,
            "RoleArn": role,
            "Input": input,
        },
    })
}

/// Write one schedule, and assert the write itself was served.
async fn write_schedule(
    router: &MultiServiceRouter,
    case: &str,
    method: &str,
    name: &str,
    body: Value,
) {
    let (status, answered) =
        scheduler(router, method, &format!("/schedules/{name}"), Some(body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {method} /schedules/{name} answered {status} {answered}"
    );
}

/// The `State` EventBridge Scheduler's own reader reports for the schedule `name`.
async fn reported_state(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, read) = scheduler(router, "GET", &format!("/schedules/{name}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetSchedule answered {status} {read}"
    );
    read["State"].as_str().unwrap_or_default().to_string()
}

/// Whether the call the row's universal target names has been made, read through the
/// CALLED service's own readers: the tag the tag write applies, an experiment the start
/// creates.
async fn called(router: &MultiServiceRouter, prepared: &Prepared) -> bool {
    let case = prepared.row.case;
    match prepared.row.operation {
        Operation::TagResource => {
            let tags = template_tags(router, case, &prepared.template_id).await;
            tags[TAG_KEY].as_str() == Some(marker(prepared.index).as_str())
        }
        Operation::StartExperiment => experiments_of(router, case, &prepared.template_id).await >= 1,
    }
}

/// Whether the called service holds NOTHING of that call: no tag of the row's key at all,
/// and no experiment at all. The absence is read as nothing-rather-than-something, so a
/// schedule that invoked its target more than once, or wrote another value, is not reported
/// quiet.
async fn untouched(router: &MultiServiceRouter, prepared: &Prepared) -> bool {
    let case = prepared.row.case;
    match prepared.row.operation {
        Operation::TagResource => {
            let tags = template_tags(router, case, &prepared.template_id).await;
            tags[TAG_KEY].is_null()
        }
        Operation::StartExperiment => experiments_of(router, case, &prepared.template_id).await == 0,
    }
}

/// What the called service holds for the row's template, for an assertion's message.
async fn observed(router: &MultiServiceRouter, prepared: &Prepared) -> String {
    let case = prepared.row.case;
    format!(
        "tags {:?} and {} experiment(s)",
        template_tags(router, case, &prepared.template_id).await,
        experiments_of(router, case, &prepared.template_id).await
    )
}

/// Watch for the row's call until it has been made, or the deadline passes.
async fn await_called(router: &MultiServiceRouter, prepared: &Prepared) {
    let case = prepared.row.case;
    let deadline = Instant::now() + PATIENCE;
    loop {
        if called(router, prepared).await {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the enabled schedule {:?} to invoke {:?}, got {}",
            prepared.schedule,
            prepared.target,
            observed(router, prepared).await
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Assert the called service holds nothing of the row's call.
async fn assert_not_called(router: &MultiServiceRouter, prepared: &Prepared) {
    let case = prepared.row.case;
    if !untouched(router, prepared).await {
        panic!(
            "case {case:?}: expected the disabled schedule {:?} to invoke {:?} never, got {}",
            prepared.schedule,
            prepared.target,
            observed(router, prepared).await
        );
    }
}

/// Every row: a universal target's occurrence is performed exactly while the schedule's
/// `State` is `ENABLED` — at creation, or from the update that enables it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_universal_target_is_invoked_only_while_the_schedule_is_enabled() {
    let emulator = emulator();
    let mut table = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let (template_id, template_arn) =
            given_template(&emulator, case, &format!("tpl-state-{index}")).await;
        // Every row's role ALLOWS its own call on its own template: what withholds a call
        // is `universal_target_fis_invocation`'s subject, and here nothing but `State`
        // may decide whether the call was made.
        let role = given_execution_role_granting(
            &emulator,
            case,
            &format!("fis-state-role-{index}"),
            &[(row.operation.action(), template_arn.as_str())],
        )
        .await;
        let input = request_of(row.operation, &template_id, &template_arn, index);
        let target = format!("arn:aws:scheduler:::aws-sdk:fis:{}", row.operation.named());
        let schedule = format!("fis-state-{index}");
        write_schedule(
            &emulator,
            case,
            "POST",
            &schedule,
            definition(&target, &role, &input, row.created, OCCURRENCE_IN),
        )
        .await;
        table.push(Prepared {
            row,
            index,
            template_id,
            role,
            target,
            input,
            schedule,
        });
    }

    // The sentinel, written LAST so its occurrence is later than every row's.
    let (sentinel_id, sentinel_arn) =
        given_template(&emulator, SENTINEL, "tpl-state-sentinel").await;
    let sentinel_role = given_execution_role_granting(
        &emulator,
        SENTINEL,
        "fis-state-sentinel",
        &[(Operation::TagResource.action(), sentinel_arn.as_str())],
    )
    .await;
    let sentinel_target = format!(
        "arn:aws:scheduler:::aws-sdk:fis:{}",
        Operation::TagResource.named()
    );
    write_schedule(
        &emulator,
        SENTINEL,
        "POST",
        "fis-state-sentinel",
        definition(
            &sentinel_target,
            &sentinel_role,
            &json!({ "ResourceArn": sentinel_arn, "Tags": { TAG_KEY: SENTINEL_MARKER } })
                .to_string(),
            ENABLED,
            SENTINEL_IN,
        ),
    )
    .await;

    // Each created-ENABLED row's call is made, and the sentinel's too — which places the
    // nominal instant of every row, enabled or not, behind the clock.
    for prepared in table.iter().filter(|prepared| prepared.row.created == ENABLED) {
        await_called(&emulator, prepared).await;
    }
    let deadline = Instant::now() + PATIENCE;
    loop {
        let tags = template_tags(&emulator, SENTINEL, &sentinel_id).await;
        if tags[TAG_KEY].as_str() == Some(SENTINEL_MARKER) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {SENTINEL:?}: the sentinel schedule was never invoked, so nothing is known \
             about the disabled rows: got tags {tags:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    // Every created-DISABLED row performed nothing, and reports the state it was written
    // in.
    for prepared in table.iter().filter(|prepared| prepared.row.created == DISABLED) {
        let case = prepared.row.case;
        assert_not_called(&emulator, prepared).await;
        let reported = reported_state(&emulator, case, &prepared.schedule).await;
        assert_eq!(
            reported, DISABLED,
            "case {case:?}: expected GetSchedule to report State {DISABLED}, got {reported:?}"
        );
    }

    // An update that sets `State` to `ENABLED` with a fresh instant arms the series it
    // names, so the call the schedule has been holding is made.
    for prepared in table.iter().filter(|prepared| prepared.row.enabled_by_an_update) {
        let case = prepared.row.case;
        write_schedule(
            &emulator,
            case,
            "PUT",
            &prepared.schedule,
            definition(
                &prepared.target,
                &prepared.role,
                &prepared.input,
                ENABLED,
                RESUMED_IN,
            ),
        )
        .await;
        let reported = reported_state(&emulator, case, &prepared.schedule).await;
        assert_eq!(
            reported, ENABLED,
            "case {case:?}: expected GetSchedule to report State {ENABLED} after the update, \
             got {reported:?}"
        );
    }
    for prepared in table.iter().filter(|prepared| prepared.row.enabled_by_an_update) {
        await_called(&emulator, prepared).await;
    }

    // A row left DISABLED keeps performing nothing, watched for as long as a call this
    // emulator would have made needs to appear.
    let deadline = Instant::now() + QUIET_WINDOW;
    while Instant::now() < deadline {
        for prepared in table.iter().filter(|prepared| {
            prepared.row.created == DISABLED && !prepared.row.enabled_by_an_update
        }) {
            assert_not_called(&emulator, prepared).await;
            let case = prepared.row.case;
            let reported = reported_state(&emulator, case, &prepared.schedule).await;
            assert_eq!(
                reported, DISABLED,
                "case {case:?}: expected GetSchedule to still report State {DISABLED}, got \
                 {reported:?}"
            );
        }
        tokio::time::sleep(QUIET_LOOK_AGAIN_AFTER).await;
    }
}
