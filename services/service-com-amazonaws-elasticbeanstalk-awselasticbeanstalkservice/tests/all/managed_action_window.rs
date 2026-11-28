// SPDX-License-Identifier: CC0-1.0

//! The MAINTENANCE WINDOW a managed action waits in, and what the CLOCK does to
//! that action when the window opens — driven end to end over the service's
//! awsQuery HTTP surface.
//!
//! RULE under test: a managed action the service has not carried out yet is
//! reported in ONE maintenance window — the first opening of the window its
//! configuration states that follows the moment the maintenance came due — under
//! one `ActionId`, and the status it reports is the one the clock gives it:
//! `Scheduled` while that window is still to come, `Pending` from the instant it
//! opens. Neither the window nor the id moves when the clock crosses it, and a
//! `Pending` action is no longer one a caller can bring forward ("a managed
//! action can be applied only if its status is `Scheduled`").
//!
//! Nothing here reaches into the store: the window is stated through the
//! environment's own published configuration option and every assertion is made
//! over what the wire answered, so a handler that derived the window from the
//! READING instant — which moves the window forward exactly as it opens, and so
//! reports the same maintenance as a fresh action of the next window for ever —
//! fails these tests.
//!
//! The wait is for the CONDITION, never for a fixed time: the option states a
//! window to the minute ([`preferred_start_time`]), so the window this suite
//! states is the next whole minute to begin, and the poll below looks again
//! until the action reports that the window has opened.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;

use crate::lifecycle::{instant, Answer, Emulator, POLL_INTERVAL};
use crate::managed_actions::{branches, option_params};

/// The managed-update options this suite sets, from Elastic Beanstalk's
/// published configuration-option reference — the namespace and the two option
/// names `DescribeConfigurationOptions` publishes.
const MANAGED_ACTIONS: &str = "aws:elasticbeanstalk:managedactions";
/// See [`MANAGED_ACTIONS`].
const MANAGED_ACTIONS_ENABLED: &str = "ManagedActionsEnabled";
/// See [`MANAGED_ACTIONS`].
const PREFERRED_START_TIME: &str = "PreferredStartTime";

/// The `ActionStatus` values of the modelled set this suite reads
/// (`eb::ops::types::ACTION_STATUS_VALUES`): the one an action waiting for its
/// window carries, and the one it carries once that window has opened.
const SCHEDULED: &str = "Scheduled";
/// See [`SCHEDULED`].
const PENDING: &str = "Pending";

/// The message `ManagedActionInvalidStateException` carries, which names the
/// states an action cannot be applied out of.
const INVALID_STATE_MESSAGE: &str =
    "Managed action is scheduled to execute imminently, is going to be retried, or is already \
     running";

/// Seconds in a minute, in a day and in a week, for this suite's own reading of
/// the window the option states. A maintenance window is stated in UTC, where
/// every day is exactly this long.
const MINUTE: i64 = 60;
/// See [`MINUTE`].
const DAY: i64 = 24 * 60 * MINUTE;

/// How far ahead of the environment's launch the window this suite states opens,
/// at least: the launch has to happen while the window is still to come, so the
/// action is first reported waiting for it. Generous for one call against an
/// in-process emulator, and the only thing the margin bounds.
const LAUNCH_MARGIN: i64 = 10;

/// How long the poll below waits for the window to open before it calls the
/// transition missing: the whole minute the stated window can be away, the
/// margin above, and room to spare. It bounds nothing this suite asserts — it
/// only stops an action that never leaves `Scheduled` from hanging the target.
const WINDOW_DEADLINE: Duration = Duration::from_secs(95);

/// The weekday names `PreferredStartTime` states its window's day by, in week
/// order — the set the option's own published form allows.
const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// How many days into its week the epoch day is: 1970-01-01 was a Thursday, the
/// fourth day of a week that starts on Monday as [`WEEKDAYS`] does. This suite's
/// own statement of the calendar, so it does not read the service's.
const EPOCH_WEEKDAY: i64 = 3;

/// The server clock as this suite reads it, in whole epoch seconds.
fn now() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("a clock after the epoch")
            .as_secs(),
    )
    .expect("an epoch second fits")
}

/// The epoch second the first whole UTC minute to begin at least `margin`
/// seconds from now begins at.
fn next_minute_at_least(margin: i64) -> i64 {
    (now().saturating_add(margin).div_euclid(MINUTE) + 1) * MINUTE
}

/// The `PreferredStartTime` that states the window opening at the epoch second
/// `at`, in the weekday-and-time form the option publishes (`Tue:09:00`).
fn preferred_start_time(at: i64) -> String {
    let second_of_day = at.rem_euclid(DAY);
    let weekday = usize::try_from((at.div_euclid(DAY) + EPOCH_WEEKDAY).rem_euclid(7))
        .expect("a weekday inside the week");
    format!(
        "{}:{:02}:{:02}",
        WEEKDAYS[weekday],
        second_of_day / (60 * MINUTE),
        (second_of_day % (60 * MINUTE)) / MINUTE
    )
}

/// One managed action as a response reported it: the three members this suite
/// reads off it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reported {
    action_id: String,
    status: String,
    window_start_time: String,
}

/// Every managed action `answer` reports, in the order it reported them.
fn reported(answer: &Answer) -> Vec<Reported> {
    answer
        .elements_at("ManagedActions/member")
        .into_iter()
        .map(|member| Reported {
            action_id: member.value("ActionId").unwrap_or_default().to_string(),
            status: member.value("Status").unwrap_or_default().to_string(),
            window_start_time: member
                .value("WindowStartTime")
                .unwrap_or_default()
                .to_string(),
        })
        .collect()
}

/// `DescribeEnvironmentManagedActions` for `environment`, failing the case unless
/// it answered 200.
async fn described(emulator: &Emulator, case: &str, environment: &str) -> Vec<Reported> {
    let answer = emulator
        .call(
            "DescribeEnvironmentManagedActions",
            &[("EnvironmentName", environment)],
        )
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected 200 from DescribeEnvironmentManagedActions, got {} and body {}",
        answer.status, answer.body
    );
    reported(&answer)
}

/// Create an application and launch `environment` on the superseded release of a
/// branch of the service's own catalog, with managed updates turned on and
/// `window` as the maintenance window — the configuration that has the service
/// schedule a platform update for it.
async fn launched(emulator: &Emulator, case: &str, environment: &str, window: &str) {
    let branch = branches(1).pop().expect("one branch publishing a superseded release");
    let created = emulator
        .call("CreateApplication", &[("ApplicationName", "window-app")])
        .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: expected 200 from CreateApplication, got {} and body {}",
        created.status, created.body
    );
    let settings = option_params(&[
        (MANAGED_ACTIONS, MANAGED_ACTIONS_ENABLED, "true"),
        (MANAGED_ACTIONS, PREFERRED_START_TIME, window),
    ]);
    let mut params = vec![
        ("ApplicationName".to_string(), "window-app".to_string()),
        ("EnvironmentName".to_string(), environment.to_string()),
        ("PlatformArn".to_string(), branch.from_arn.clone()),
    ];
    params.extend(settings);
    let borrowed: Vec<(&str, &str)> = params
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let launch = emulator.call("CreateEnvironment", &borrowed).await;
    assert_eq!(
        launch.status, 200,
        "case {case:?}: expected 200 from CreateEnvironment, got {} and body {}",
        launch.status, launch.body
    );
}

/// RULE: the status an action that has not been carried out yet reports is the
/// clock's to say — `Scheduled` while the window it will execute in is still to
/// come, `Pending` from the instant that window opens.
///
/// The table spans what that rule generalises over: how far from the reading
/// instant the window sits, on either side of it, and the instant itself.
#[test]
fn the_window_decides_which_not_started_status_an_action_reports() {
    // (case, how far the window is from now, in seconds, the status that is then
    // reported)
    let rows: &[(&str, i64, &str)] = &[
        ("a window a week away", 7 * DAY, SCHEDULED),
        ("a window a day away", DAY, SCHEDULED),
        ("a window a minute away", MINUTE, SCHEDULED),
        ("a window two seconds away", 2, SCHEDULED),
        ("a window that opened two seconds ago", -2, PENDING),
        ("a window that opened a minute ago", -MINUTE, PENDING),
        ("a window that opened a week ago", -7 * DAY, PENDING),
    ];
    for (case, offset, expected) in rows {
        let window_start = now().saturating_add(*offset);
        let actual = eb::state::window_driven_status(window_start);
        assert_eq!(
            actual, *expected,
            "case {case:?}: expected {expected}, got {actual}"
        );
        // Whatever it is, it is a value of the modelled set.
        assert!(
            eb::ops::types::ACTION_STATUS_VALUES.contains(&actual),
            "case {case:?}: expected a modelled ActionStatus, got {actual:?}"
        );
    }
}

/// RULE: a managed action waits in ONE window under ONE id — the first opening
/// of the stated window after the environment's launch — and when the clock
/// reaches that window the SAME action is reported `Pending` instead of
/// `Scheduled`, which is no longer a state a caller can apply it out of.
#[tokio::test]
async fn a_scheduled_action_becomes_pending_when_its_window_opens() {
    let case = "a window that opens while the client is watching";
    let environment = "window-env-1";
    // The window the only way the option states one: a weekday and a time of
    // day in UTC, to the minute. The minute chosen is the next one to begin that
    // the launch below lands ahead of, so the action is first reported waiting
    // for a window still to come and the clock then crosses it.
    let opens_at = next_minute_at_least(LAUNCH_MARGIN);
    let emulator = Emulator::new();
    launched(&emulator, case, environment, &preferred_start_time(opens_at)).await;

    let waiting = described(&emulator, case, environment).await;
    assert_eq!(
        waiting.len(),
        1,
        "case {case:?}: expected the one platform update the configuration has due, got \
         {waiting:?}"
    );
    let waiting = waiting.into_iter().next().expect("checked above");
    assert_eq!(
        waiting.status, SCHEDULED,
        "case {case:?}: an action whose window is still to come is {SCHEDULED}, got {waiting:?}"
    );
    assert_eq!(
        instant(&waiting.window_start_time, case) as i64,
        opens_at,
        "case {case:?}: expected the window the configuration states, {opens_at}, got {waiting:?}"
    );

    // Look again until the window has opened — the CONDITION, never a fixed
    // wait: what moves the action is the clock reaching the window it already
    // reported.
    let started = std::time::Instant::now();
    let pending = loop {
        let reported = described(&emulator, case, environment).await;
        assert_eq!(
            reported.len(),
            1,
            "case {case:?}: expected the same one action throughout, got {reported:?}"
        );
        let action = reported.into_iter().next().expect("checked above");
        // Neither the window nor the id moves while the action waits in it, so
        // the action reported after the window opened is the one reported
        // before it did.
        assert_eq!(
            action.action_id, waiting.action_id,
            "case {case:?}: expected the same ActionId throughout, got {action:?} against \
             {waiting:?}"
        );
        assert_eq!(
            action.window_start_time, waiting.window_start_time,
            "case {case:?}: expected the same window throughout, got {action:?} against \
             {waiting:?}"
        );
        if action.status == PENDING {
            break action;
        }
        assert_eq!(
            action.status, SCHEDULED,
            "case {case:?}: an action nothing has applied reports one of the two not-started \
             statuses, got {action:?}"
        );
        assert!(
            started.elapsed() < WINDOW_DEADLINE,
            "case {case:?}: the action never left {SCHEDULED} as its window opened, last read \
             {action:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };

    // "To show only actions with a particular status, specify a status": the
    // action is reported under the status it now carries, and under no other.
    for (status, expected) in [(PENDING, vec![pending.clone()]), (SCHEDULED, Vec::new())] {
        let filtered = emulator
            .call(
                "DescribeEnvironmentManagedActions",
                &[("EnvironmentName", environment), ("Status", status)],
            )
            .await;
        assert_eq!(
            reported(&filtered),
            expected,
            "case {case:?}: the {status} filter must select {expected:?}, got body {}",
            filtered.body
        );
    }

    // "A managed action can be applied only if its status is Scheduled": the
    // window has opened, so this action is not one a caller brings forward any
    // more.
    let applied = emulator
        .call(
            "ApplyEnvironmentManagedAction",
            &[
                ("EnvironmentName", environment),
                ("ActionId", &pending.action_id),
            ],
        )
        .await;
    assert_eq!(
        applied.status, 400,
        "case {case:?}: expected 400 for an action whose window has opened, got {} and body {}",
        applied.status, applied.body
    );
    assert_eq!(
        applied.error_code(),
        "ManagedActionInvalidStateException",
        "case {case:?}: unexpected error code in {}",
        applied.body
    );
    assert_eq!(
        applied.error_message(),
        INVALID_STATE_MESSAGE,
        "case {case:?}: unexpected message in {}",
        applied.body
    );
}
