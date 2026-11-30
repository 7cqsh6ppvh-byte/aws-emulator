// SPDX-License-Identifier: CC0-1.0

//! WHEN a build advances, and WHEN the phase a `StopBuild` interrupts is closed — driven
//! over the wire the router serves (`POST /` with
//! `X-Amz-Target: CodeBuild_20161006.<Operation>` on awsJson1_1), through the harness
//! [`super::project_build_lifecycle`] owns.
//!
//! RULE under test: a build runs ASYNCHRONOUSLY of the API. Its phases advance on the wall
//! clock, one second per second of the time its own commands state they take, so
//! `BatchGetBuilds` is a point-in-time read: it reports the phase the build stands in at that
//! instant, leaves the build where it is and ends no other build. A build whose commands
//! state tens of seconds is therefore still reported `IN_PROGRESS` in that phase after a
//! client has been polling it for seconds, while a build started beside it whose commands
//! state nothing has already ended. And the instant a `StopBuild` arrives at is taken from
//! that same clock: the phase in flight closes THERE, so its `durationInSeconds` is the span
//! that really elapsed until the stop, not the span its command would have taken.
//!
//! What this adds over `stop_build_phases`, which owns WHICH phase a stop lands on (that
//! phase and no other carries `STOPPED`, the phases after it are unreported) and asserts its
//! duration only against a twin's: the TIMING. Every wait here is long enough that a build
//! advancing at anything other than the rate its commands state fails the suite — a build
//! that races through its phases is already complete, and a stop whose instant is scaled
//! reports a span far outside the one this suite measures around it.
//!
//! Why it is a rule and not a preference: `BatchGetBuilds` is the only way to observe a
//! running build. A client that cannot see a build in flight cannot stop it, wait for a
//! phase, or reconcile two builds of one project against each other, and a client reading a
//! stopped build's timeline cannot tell a stop from a run that was allowed to finish.
//!
//! The rows differ along what the rule generalises over: WHICH phase holds the command that
//! states the time (the first command phase, one in the middle, the build phase itself), how
//! much time it states, and — for the stop — the same phase of a twin build on the same
//! project whose own command states a shorter time and is left alone.
//!
//! Nothing here asserts on how fast the host runs: every wait ends on a CONDITION or spans a
//! span this suite measures, and the two bounds the stopped phase is checked against are
//! measured on the same clock as the span they bound.

use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::project_build_lifecycle::{
    assert_in_flight, buildspec_stating, call, create_project, duration_of, emulator, phase_of,
    phase_pairs, poll_build_until, read_build, read_until_complete, start_build, COMPLETED_PHASE,
};

/// How long this suite keeps polling a running build before it concludes the build is still
/// where it was.
///
/// Longer than the interval a client leaves between two polls of a running build (the clients
/// this service is read by poll a build every few seconds), and a small fraction of the span
/// the rows' builds state they take — so the span is what a client-scale observation costs,
/// and a build that advances faster than its commands state has ended well inside it.
const OBSERVATION_SPAN: Duration = Duration::from_secs(3);

/// How long a read inside [`OBSERVATION_SPAN`] leaves before looking again: often enough that
/// the span holds several reads, slow enough that it is a poll and not a spin.
const POLL_AGAIN_AFTER: Duration = Duration::from_millis(500);

/// The `StatusType` a build the caller STOPPED reports, and the status the one phase the stop
/// interrupted carries (`smithy_query(query="shape",shape="StatusType")`: SUCCEEDED, FAILED,
/// FAULT, TIMED_OUT, IN_PROGRESS, STOPPED).
const STOPPED: &str = "STOPPED";

/// See [`STOPPED`]: what a build, or a phase, that ran its own commands to the end reports.
const SUCCEEDED: &str = "SUCCEEDED";

/// How much rounding a reported `durationInSeconds` may differ by from a span measured in
/// milliseconds around it: the member is whole seconds ("how long, in seconds, between the
/// starting and ending times of the build's phase"), so each end of a bound carries one.
const ROUNDING_SECONDS: i64 = 1;

/// A buildspec no command of which states any time at all.
const INSTANT_BUILDSPEC: &str = "version: 0.2";

/// Start a build of `project` with `buildspec` as its start-time override, and hand back the
/// id it was minted under.
async fn started(
    router: &MultiServiceRouter,
    case: &str,
    project: &str,
    buildspec: &str,
) -> String {
    let build = start_build(
        router,
        json!({"projectName": project, "buildspecOverride": buildspec}),
    )
    .await;
    build["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the start must report a build id, got {build}"))
        .to_string()
}

/// Look again at the build `id` until it reports `phase` as the phase it is IN.
///
/// The wait ends on the CONDITION, through the one poll loop this crate's suites share; its
/// deadline is only there so a phase that is never reported fails the test instead of hanging
/// it.
async fn read_until_phase(router: &MultiServiceRouter, case: &str, id: &str, phase: &str) {
    poll_build_until(
        router,
        id,
        case,
        &format!("the build {id} to be observable in {phase}"),
        |build| build["currentPhase"] == json!(phase),
    )
    .await;
}

/// Poll the build `id` across [`OBSERVATION_SPAN`], asserting on EVERY read that it is still
/// in flight and still in `phase` — what a client that watches a running build sees.
///
/// Answers how many reads the span held, which the caller asserts was more than one: a span
/// that held a single read would prove nothing about a build advancing.
async fn in_flight_across_the_span(
    router: &MultiServiceRouter,
    case: &str,
    id: &str,
    phase: &str,
) -> usize {
    let until = tokio::time::Instant::now() + OBSERVATION_SPAN;
    let mut reads = 0;
    loop {
        let standing = read_build(router, id).await;
        assert_in_flight(case, "a read while the build's own commands state time", &standing);
        assert_eq!(
            standing["currentPhase"],
            json!(phase),
            "case {case:?}: the build must still report {phase} while its commands state \
             time, got {standing}"
        );
        // The phase it is IN carries no outcome yet, and no phase after it is reported: the
        // build has not attempted those.
        let reported = phase_pairs(&standing);
        let last = reported
            .last()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: a read must report phases, got {standing}"));
        assert_eq!(
            (last.0.as_str(), last.1.as_deref()),
            (phase, None),
            "case {case:?}: the phase list must end at {phase} with no outcome, got {reported:?}"
        );
        reads += 1;
        if tokio::time::Instant::now() >= until {
            return reads;
        }
        tokio::time::sleep(POLL_AGAIN_AFTER).await;
    }
}

/// What one phase of `build` reports for `durationInSeconds` — "how long, in seconds, between
/// the starting and ending times of the build's phase".
fn phase_duration(case: &str, build: &Value, phase_type: &str) -> i64 {
    let phase = phase_of(build, phase_type)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {phase_type} phase in {build}"));
    duration_of(&phase).unwrap_or_else(|| {
        panic!("case {case:?}: the {phase_type} phase must report durationInSeconds, got {phase}")
    })
}

/// The whole seconds `span` covers, rounded UP — an upper bound on a duration measured inside
/// it.
fn seconds_ceil(span: Duration) -> i64 {
    i64::try_from(span.as_millis().div_ceil(1_000)).unwrap_or(i64::MAX)
}

/// The whole seconds `span` covers, rounded DOWN — a lower bound on a duration that covers
/// it.
fn seconds_floor(span: Duration) -> i64 {
    i64::try_from(span.as_secs()).unwrap_or(i64::MAX)
}

/// One row of the point-in-time table: the phase whose command states time, and how much.
struct Standing {
    /// The case, named in every assertion.
    case: &'static str,
    /// The `BuildPhaseType` whose command states the time, which is the phase the build is
    /// observable in (`super::project_build_lifecycle::COMMAND_PHASES`).
    phase: &'static str,
    /// How many seconds that command states it takes.
    seconds: u32,
}

/// RULE: a read reports where a build stands at that instant and leaves it there, and a build
/// advances no faster than its own commands state — so a build whose command states tens of
/// seconds is still reported running, in that command's phase, after seconds of polling,
/// while a build started beside it that states no time has already ended.
#[tokio::test]
async fn a_build_stays_in_the_phase_its_commands_state_while_a_client_polls_it() {
    let router = emulator();
    // The spans the rows state are the ones a client of this service waits on (the shortest
    // is the thirty seconds a recorded build's `build` phase states), each many times
    // [`OBSERVATION_SPAN`].
    let rows = [
        Standing {
            case: "the build phase states thirty seconds",
            phase: "BUILD",
            seconds: 30,
        },
        Standing {
            case: "a middle command phase states a minute",
            phase: "PRE_BUILD",
            seconds: 60,
        },
        Standing {
            case: "the first command phase states ninety seconds",
            phase: "INSTALL",
            seconds: 90,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let project = format!("standing-proj-{index}");
        create_project(&router, &project, json!({})).await;

        // Two builds of ONE project, started back to back: one whose commands state the
        // row's time, and one whose commands state none.
        let running = started(
            &router,
            case,
            &project,
            &buildspec_stating(row.phase, row.seconds),
        )
        .await;
        let brief = started(&router, case, &project, INSTANT_BUILDSPEC).await;

        // The build that states no time reaches its outcome while the one beside it is still
        // running: the two advance independently, and neither read ran the other out.
        let ended = read_until_complete(&router, &brief).await;
        assert_eq!(
            ended["buildStatus"],
            json!(SUCCEEDED),
            "case {case:?}: the build that states no time comes to rest {SUCCEEDED}, got {ended}"
        );

        // And the build whose commands state time is still in that command's phase after a
        // client-scale span of polling. The phase is waited for first, so a row never turns
        // on whether the provisioning span happened to be over by this instant.
        read_until_phase(&router, case, &running, row.phase).await;
        let reads = in_flight_across_the_span(&router, case, &running, row.phase).await;
        assert!(
            reads > 1,
            "case {case:?}: the observation span must hold more than one read, got {reads}"
        );
    }
}

/// One row of the stop table: the phase the stop interrupts, the time the subject's command
/// in it states, and the shorter time the twin control's command in it states.
struct Stop {
    /// The case, named in every assertion.
    case: &'static str,
    /// The `BuildPhaseType` whose command states the time, which is the phase the stop
    /// interrupts (`super::project_build_lifecycle::COMMAND_PHASES`).
    phase: &'static str,
    /// How many seconds the SUBJECT's command in that phase states it takes.
    subject_seconds: u32,
    /// How many seconds the twin CONTROL's command in that phase states it takes — fewer,
    /// and it is left alone, so the phase it reports is the one that ran to the end.
    control_seconds: u32,
}

/// RULE: the instant a `StopBuild` arrives at is the instant the phase in flight closes — so
/// that phase reports the span that really elapsed until the stop, inside the span this
/// suite measured around it and strictly below the same phase of a twin build whose own
/// shorter command ran to completion, and no phase after it is reported at all.
#[tokio::test]
async fn a_stop_closes_the_phase_in_flight_at_the_instant_it_arrives() {
    let router = emulator();
    let rows = [
        Stop {
            case: "a stop in the first command phase",
            phase: "INSTALL",
            subject_seconds: 300,
            control_seconds: 60,
        },
        Stop {
            case: "a stop in a middle command phase",
            phase: "PRE_BUILD",
            subject_seconds: 600,
            control_seconds: 90,
        },
        Stop {
            case: "a stop in the build phase itself",
            phase: "BUILD",
            subject_seconds: 1_800,
            control_seconds: 120,
        },
    ];

    // Every row's twin control is started FIRST, so each of them runs the time its own
    // commands state while the subjects are being watched and stopped rather than after them.
    // Each row's subject is started in the loop below, so how long a subject has been running
    // when its stop arrives does not depend on how many rows came before it.
    let mut controls = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let project = format!("stop-proj-{index}");
        create_project(&router, &project, json!({})).await;
        let control = started(
            &router,
            case,
            &project,
            &buildspec_stating(row.phase, row.control_seconds),
        )
        .await;
        controls.push((project, control));
    }

    let mut stopped_builds = Vec::new();
    for (row, (project, _)) in rows.iter().zip(controls.iter()) {
        let case = row.case;
        let started_at = tokio::time::Instant::now();
        let subject = started(
            &router,
            case,
            project,
            &buildspec_stating(row.phase, row.subject_seconds),
        )
        .await;
        let subject = subject.as_str();
        // The stop is issued where a client issues one: once the build REPORTS it is in the
        // phase whose commands state the time, and after watching it stay there.
        read_until_phase(&router, case, subject, row.phase).await;
        let first_seen = tokio::time::Instant::now();
        in_flight_across_the_span(&router, case, subject, row.phase).await;
        // The two spans the reported duration is bounded by, both measured on the same clock
        // as each other and as the phase: the phase began no earlier than the build was
        // started and no later than it was first seen in that phase, and it ends at the stop.
        let (status, answer) = call(&router, "StopBuild", json!({"id": subject})).await;
        let at_most = seconds_ceil(started_at.elapsed()) + ROUNDING_SECONDS;
        let at_least = seconds_floor(first_seen.elapsed()) - ROUNDING_SECONDS;
        assert_eq!(
            status, 200,
            "case {case:?}: StopBuild {subject} expected 200, got {status} with {answer}"
        );
        // What the build reports from then on, read back through the reporting operation.
        let read = read_build(&router, subject).await;
        assert_eq!(
            (
                read["buildStatus"].as_str(),
                read["buildComplete"].as_bool(),
                read["currentPhase"].as_str(),
            ),
            (Some(STOPPED), Some(true), Some(COMPLETED_PHASE)),
            "case {case:?}: a stopped build reports {STOPPED}, complete and in \
             {COMPLETED_PHASE}, got {read}"
        );
        let reported = phase_pairs(&read);
        let interrupted: Vec<&(String, Option<String>)> = reported
            .iter()
            .filter(|(_, status)| status.as_deref() == Some(STOPPED))
            .collect();
        assert_eq!(
            interrupted.len(),
            1,
            "case {case:?}: exactly one phase carries {STOPPED}, got {reported:?}"
        );
        assert_eq!(
            interrupted[0].0, row.phase,
            "case {case:?}: the phase the stop interrupted is {}, got {reported:?}",
            row.phase
        );
        // Nothing the build never attempted is reported: the interrupted phase is followed
        // by the terminal marker and by nothing else.
        let after: Vec<String> = reported
            .iter()
            .skip_while(|(phase, _)| phase != row.phase)
            .skip(1)
            .map(|(phase, _)| phase.clone())
            .collect();
        assert_eq!(
            after,
            vec![COMPLETED_PHASE.to_string()],
            "case {case:?}: the phases after the stopped one are only {COMPLETED_PHASE}, got \
             {reported:?}"
        );

        // THE TIMING: the interrupted phase reports the span that really elapsed until the
        // stop. Both bounds were measured around that span rather than fixed, so a slow host
        // moves them with the span instead of failing the case.
        let stopped_duration = phase_duration(case, &read, row.phase);
        assert!(
            stopped_duration <= at_most,
            "case {case:?}: the stopped {} cannot have run longer than the {at_most} seconds \
             since the build was started, got {stopped_duration}",
            row.phase
        );
        assert!(
            stopped_duration >= at_least,
            "case {case:?}: the stopped {} ran at least the {at_least} seconds it was watched \
             in that phase, got {stopped_duration}",
            row.phase
        );
        stopped_builds.push((stopped_duration, read));
    }

    for ((row, (_, control)), (stopped_duration, subject_read)) in
        rows.iter().zip(controls.iter()).zip(stopped_builds)
    {
        let case = row.case;
        // The twin on the same project, left alone: its own shorter command ran to the end,
        // so the phase it reports is the window that command stated it occupied.
        let settled = read_until_complete(&router, control).await;
        assert_eq!(
            settled["buildStatus"],
            json!(SUCCEEDED),
            "case {case:?}: the twin control left alone comes to rest {SUCCEEDED}, got {settled}"
        );
        let control_phase = phase_of(&settled, row.phase).unwrap_or_else(|| {
            panic!("case {case:?}: expected a {} phase in {settled}", row.phase)
        });
        assert_eq!(
            control_phase["phaseStatus"],
            json!(SUCCEEDED),
            "case {case:?}: the twin control's {} ran to the end, got {control_phase}",
            row.phase
        );
        let control_duration = phase_duration(case, &settled, row.phase);
        assert!(
            control_duration >= i64::from(row.control_seconds),
            "case {case:?}: the twin control's {} ran its own {} seconds to the end, so it \
             reports at least that, got {control_duration}",
            row.phase,
            row.control_seconds
        );
        // The comparison the recorded client makes: the interrupted phase reports less than
        // the same phase of the build that ran its own SHORTER command to completion, and far
        // below what the subject's own command stated.
        assert!(
            stopped_duration < control_duration,
            "case {case:?}: expected the stopped {} to report less than the twin control's \
             {control_duration} seconds, got {stopped_duration}",
            row.phase
        );
        assert!(
            stopped_duration < i64::from(row.subject_seconds),
            "case {case:?}: expected the stopped {} to report far less than the {} seconds \
             its own command stated, got {stopped_duration}",
            row.phase,
            row.subject_seconds
        );
        // And the build's own window was cut with it: the stopped build occupied less than
        // the twin that was left to finish.
        let window = |build: &Value| {
            let start = build["startTime"].as_f64().unwrap_or_default();
            let end = build["endTime"].as_f64().unwrap_or_default();
            end - start
        };
        assert!(
            window(&subject_read) < window(&settled),
            "case {case:?}: expected the stopped build's window to be shorter than the twin \
             control's {}, got {}",
            window(&settled),
            window(&subject_read)
        );
    }
}
