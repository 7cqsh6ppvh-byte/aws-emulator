// SPDX-License-Identifier: CC0-1.0

//! The WINDOW a completed build reports — driven over the wire the router serves (`POST /`
//! with `X-Amz-Target: CodeBuild_20161006.<Operation>` on awsJson1_1), through the harness
//! [`super::project_build_lifecycle`] owns.
//!
//! RULE under test: a build that has ENDED reports a STRICTLY POSITIVE window — its
//! `endTime` is strictly after its `startTime` — because a build is a sequence of phases
//! that occupy real time before any command of its buildspec runs (it is submitted, it waits
//! for capacity, and its environment is provisioned), so the window never collapses to a
//! single instant however little that buildspec's own commands do. Every phase window the
//! build reports lies inside the build's own window, in the order the build reached them, and
//! the window a completed build reports does not move when it is read again.
//!
//! Why it is a rule and not a preference: `Build$startTime` is "when the build process
//! started, expressed in Unix time format" and `Build$endTime` "when the build process
//! ended, expressed in Unix time format", so the span between them is the ground truth a
//! client bounds a build's cost, its `BuildPhase$durationInSeconds` timeline and the
//! `AWS/CodeBuild` `Duration` series against. A window of zero makes every one of those
//! comparisons meaningless — a build that ran fast and a build whose timing was never
//! recorded read exactly the same, and any threshold a client checks the published duration
//! against compares against nothing.
//!
//! The rows differ along what the rule generalises over: how many command phases the
//! buildspec declares, whether its commands state any time of their own, whether the build
//! comes to rest `SUCCEEDED` or `FAILED`, and whether any command of it ran at all. The
//! operation that MINTED the build is covered too, because a window belongs to every build
//! however it was started.
//!
//! Nothing here asserts on how fast the host runs: every wait ends on the CONDITION that the
//! build reports itself complete, and the only lower bound a row carries is the time its own
//! commands state they take.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::project_build_lifecycle::{
    call, create_project, emulator, read_until_complete, settled_build, start_build,
    BUILD_PHASE_SEQUENCE, COMPLETED_PHASE,
};

/// How much floating-point noise two instants compared here may differ by and still be
/// ordered: the timestamps travel as epoch seconds, so a comparison of two of them allows
/// nothing more than the representation's own error.
const NOISE: f64 = 0.001;

/// The `StatusType` values the rows come to rest in
/// (`smithy_query(query="shape",shape="StatusType")`: SUCCEEDED, FAILED, FAULT, TIMED_OUT,
/// IN_PROGRESS, STOPPED).
const SUCCEEDED: &str = "SUCCEEDED";
/// See [`SUCCEEDED`].
const FAILED: &str = "FAILED";

/// A buildspec declaring each phase named, with that phase's command lines in the order
/// CodeBuild runs them.
fn buildspec(phases: &[(&str, &[&str])]) -> String {
    let mut spec = String::from("version: 0.2\nphases:\n");
    for (phase, commands) in phases {
        spec.push_str(&format!("  {phase}:\n    commands:\n"));
        for command in *commands {
            spec.push_str(&format!("      - {command}\n"));
        }
    }
    spec
}

/// The window `build` itself reports, as `(startTime, endTime)` in epoch seconds.
fn window_of(case: &str, build: &Value) -> (f64, f64) {
    let start = build["startTime"].as_f64().unwrap_or_else(|| {
        panic!("case {case:?}: a build states when it started, got {build}")
    });
    let end = build["endTime"].as_f64().unwrap_or_else(|| {
        panic!("case {case:?}: a build that ended states when it ended, got {build}")
    });
    (start, end)
}

/// Assert the one thing this suite owns: the window `build` reports is strictly positive, and
/// covers the `at_least` seconds its own commands stated they take.
fn assert_window_is_positive(case: &str, build: &Value, at_least: f64) {
    let (start, end) = window_of(case, build);
    let span = end - start;
    assert!(
        span > 0.0,
        "case {case:?}: a completed build's endTime is strictly after its startTime, so the \
         window is strictly positive, got {span} s over {start}..{end} in {build}"
    );
    assert!(
        span + NOISE >= at_least,
        "case {case:?}: a build whose commands state {at_least} s covers at least that long a \
         window, got {span} s in {build}"
    );
}

/// Assert every phase window `build` reports lies inside the build's own window, that the
/// phases are reported in the order a build reaches them, and that the terminal marker is the
/// last of them and the only one that has not ended.
fn assert_phases_lie_inside_the_window(case: &str, build: &Value) {
    let (start, end) = window_of(case, build);
    let phases = build["phases"].as_array().cloned().unwrap_or_default();
    assert!(
        !phases.is_empty(),
        "case {case:?}: a completed build reports the phases it reached, got {build}"
    );

    let reported: Vec<String> = phases
        .iter()
        .map(|phase| phase["phaseType"].as_str().unwrap_or_default().to_string())
        .collect();
    let in_order: Vec<String> = BUILD_PHASE_SEQUENCE
        .iter()
        .filter(|phase| reported.iter().any(|seen| seen == *phase))
        .map(|phase| (*phase).to_string())
        .collect();
    assert_eq!(
        reported, in_order,
        "case {case:?}: expected the phases in the order a build reaches them, got {reported:?}"
    );
    assert_eq!(
        reported.last().map(String::as_str),
        Some(COMPLETED_PHASE),
        "case {case:?}: {COMPLETED_PHASE} is the last phase a completed build reports, got \
         {reported:?}"
    );

    let mut previous_end = start;
    for phase in &phases {
        let name = phase["phaseType"].as_str().unwrap_or_default();
        let opened = phase["startTime"].as_f64().unwrap_or_else(|| {
            panic!("case {case:?}: phase {name} states when it started, got {phase}")
        });
        assert!(
            opened + NOISE >= previous_end && opened <= end + NOISE,
            "case {case:?}: phase {name} opens inside the build's {start}..{end} window and \
             after the phase before it ended at {previous_end}, got {opened}"
        );
        if name == COMPLETED_PHASE {
            assert!(
                phase["endTime"].is_null(),
                "case {case:?}: {COMPLETED_PHASE} has not ended, so it states no endTime, got \
                 {phase}"
            );
            continue;
        }
        let closed = phase["endTime"].as_f64().unwrap_or_else(|| {
            panic!("case {case:?}: phase {name} ended, so it states when, got {phase}")
        });
        assert!(
            closed + NOISE >= opened && closed <= end + NOISE,
            "case {case:?}: phase {name} closes inside the build's {start}..{end} window and \
             no earlier than it opened at {opened}, got {closed}"
        );
        previous_end = closed;
    }
}

/// One row of the table: the buildspec the build runs, the outcome it comes to rest in, and
/// the seconds its own commands state they take.
struct Row {
    /// The case, named in every assertion.
    case: &'static str,
    /// The buildspec the project carries, which is what the build runs.
    spec: String,
    /// The `StatusType` the build is expected to come to rest in.
    outcome: &'static str,
    /// How many seconds this row's commands state they take, which the window has to cover
    /// on top of being positive.
    at_least: f64,
}

/// The rows: every kind of completed build this service can produce, spanning how much the
/// buildspec declares, whether its commands state time, whether the build succeeds or fails,
/// and whether any command of it ran.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one instantaneous command in the build phase",
            spec: buildspec(&[("build", &["echo built"])]),
            outcome: SUCCEEDED,
            at_least: 0.0,
        },
        Row {
            // The recorded instance's failing twin: an `echo` and then a non-zero exit, both
            // of which take no time of their own.
            case: "an instantaneous command that then exits non-zero",
            spec: buildspec(&[("build", &["echo failing", "exit 1"])]),
            outcome: FAILED,
            at_least: 0.0,
        },
        Row {
            case: "an instantaneous command in every command phase",
            spec: buildspec(&[
                ("install", &["echo installing"]),
                ("pre_build", &["echo preparing"]),
                ("build", &["echo building"]),
                ("post_build", &["echo finishing"]),
            ]),
            outcome: SUCCEEDED,
            at_least: 0.0,
        },
        Row {
            // A buildspec that declares no phase at all, so there is not even a command to
            // attribute time to.
            case: "a buildspec declaring no phase at all",
            spec: "version: 0.2".to_string(),
            outcome: SUCCEEDED,
            at_least: 0.0,
        },
        Row {
            // Tabs are illegal as YAML indentation, so this build is refused while its source
            // is being processed: no command of it ran, and it still occupied a window.
            case: "a buildspec no command of which could be read",
            spec: "version: 0.2\nphases:\n\tbuild:\n\t\tcommands:\n\t\t\t- echo tabbed\n"
                .to_string(),
            outcome: FAILED,
            at_least: 0.0,
        },
        Row {
            // The control: a build whose own command states a second covers at least that
            // second, so the positive window above is not a constant standing in for a
            // measurement.
            case: "a command that states a second of its own",
            spec: buildspec(&[("build", &["sleep 1"])]),
            outcome: SUCCEEDED,
            at_least: 1.0,
        },
    ]
}

/// Create a project carrying `spec` as its inline buildspec.
async fn project_running(router: &MultiServiceRouter, name: &str, spec: &str) {
    create_project(
        router,
        name,
        json!({"source": {"type": "NO_SOURCE", "buildspec": spec}}),
    )
    .await;
}

/// RULE: every completed build reports a strictly positive window, with its phase windows
/// inside it — whatever its buildspec declared, whether its commands stated any time, and
/// whether it succeeded or failed.
#[tokio::test]
async fn a_completed_build_reports_a_strictly_positive_window() {
    let router = emulator();
    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let project = format!("window-proj-{index}");
        project_running(&router, &project, &row.spec).await;

        let settled = settled_build(&router, &project, json!({})).await;
        assert_eq!(
            (
                settled["buildStatus"].as_str(),
                settled["buildComplete"].as_bool(),
                settled["currentPhase"].as_str(),
            ),
            (Some(row.outcome), Some(true), Some(COMPLETED_PHASE)),
            "case {case:?}: expected the build to come to rest {}, got {settled}",
            row.outcome
        );
        assert_window_is_positive(case, &settled, row.at_least);
        assert_phases_lie_inside_the_window(case, &settled);
    }
}

/// RULE (the same window, read twice): a completed build's window is a record, so reading the
/// build again reports the same `startTime` and `endTime` — a reporting call neither moves the
/// window nor recomputes it from the instant it was asked.
#[tokio::test]
async fn reading_a_completed_build_again_reports_the_same_window() {
    let router = emulator();
    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let project = format!("stable-window-proj-{index}");
        project_running(&router, &project, &row.spec).await;

        let build = start_build(&router, json!({"projectName": project})).await;
        let id = build["id"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the start reports a build id, got {build}"))
            .to_string();
        let first = read_until_complete(&router, &id).await;
        assert_window_is_positive(case, &first, row.at_least);

        let again = read_until_complete(&router, &id).await;
        assert_eq!(
            (first["startTime"].clone(), first["endTime"].clone()),
            (again["startTime"].clone(), again["endTime"].clone()),
            "case {case:?}: a later read reports the window the build already reported, got \
             {again} after {first}"
        );
    }
}

/// RULE (the same window, for a build minted another way): a build `RetryBuild` minted is a
/// build of its own, so it reports its own strictly positive window rather than inheriting or
/// collapsing the one of the build it retried.
#[tokio::test]
async fn a_retried_builds_own_window_is_positive_too() {
    let router = emulator();
    let project = "retry-window-proj";
    project_running(
        &router,
        project,
        &buildspec(&[("build", &["echo built"])]),
    )
    .await;

    let first = settled_build(&router, project, json!({})).await;
    let case = "the build the retry was asked of";
    assert_window_is_positive(case, &first, 0.0);
    let retried_id = first["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a settled build reports its id, got {first}"))
        .to_string();

    let (status, answer) = call(&router, "RetryBuild", json!({"id": retried_id})).await;
    assert_eq!(
        status, 200,
        "RetryBuild {retried_id}: expected 200, got {status} with {answer}"
    );
    let id = answer["build"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("RetryBuild must report the build it minted, got {answer}"))
        .to_string();
    let case = "the build the retry minted";
    let settled = read_until_complete(&router, &id).await;
    assert_window_is_positive(case, &settled, 0.0);
    assert_phases_lie_inside_the_window(case, &settled);
}
