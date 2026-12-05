// SPDX-License-Identifier: CC0-1.0

//! The `AWS/CodeBuild` `Duration` a build whose commands take NO time of their own publishes
//! — read in CloudWatch, where a client reads it.
//!
//! The rule under test: **a build that ENDS publishes a STRICTLY POSITIVE `Duration`, in
//! `Seconds`, bounded by the window its own record reports — because a build is a sequence of
//! phases that occupy real time before any command of its buildspec runs, so its window never
//! collapses to a single instant however little those commands do.** Two crates have to agree
//! for that to hold (CodeBuild runs the builds and reports their windows, CloudWatch answers
//! for the series), which is why the suite lives here.
//!
//! Why it is a rule and not a preference: a client bounds the published `Duration` by the
//! window the build itself reports, which is the only ground truth it has for how long the
//! build took. A zero window takes that ceiling away: every threshold compares against
//! nothing, a fast build and a build whose timing was never recorded read the same, and a
//! datapoint published in the wrong unit cannot be told from a correct one.
//!
//! What this adds over [`crate::codebuild_build_outcome_metrics`], which owns WHICH series a
//! build's outcome publishes into, and over [`crate::codebuild_build_phase_clock`], which owns
//! that the published span IS the build's window: every build below runs commands that state
//! no time at all, so the positive span can come from nothing but the phases every build
//! spends before and around them — where those suites' builds each state tens of seconds, so a
//! collapsed window could not fail them. The rows differ along what the rule generalises over:
//! what the buildspec declares, in how many phases, and whether the build comes to rest
//! SUCCEEDED or FAILED.
//!
//! The router, the two services' wires and the metric read come from the harness
//! [`crate::codebuild_build_outcome_metrics`] owns, so the two suites cannot disagree about
//! how the series is published or read.
//!
//! Nothing here asserts on how fast the host runs: the wait ends on the CONDITION that the
//! build reports itself complete, and the only bound on the published span is the window the
//! build itself reports.

use std::collections::BTreeSet;
use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::codebuild_build_outcome_metrics::{
    codebuild, create_project, datapoints, emulator, DURATION_METRIC, POLL_PAUSE,
    SECONDS_UNIT, SETTLE_DEADLINE,
};

/// The two outcomes the rows come to rest in, as `StatusType` spells them
/// (`smithy_query(query="shape",shape="StatusType")`: SUCCEEDED, FAILED, FAULT, TIMED_OUT,
/// IN_PROGRESS, STOPPED).
const SUCCEEDED: &str = "SUCCEEDED";
/// See [`SUCCEEDED`].
const FAILED: &str = "FAILED";

/// How far the published span may differ from the window the build reports and still be the
/// same span: CloudWatch holds the datapoint in seconds, so the two agree to within one.
const ONE_SECOND: f64 = 1.0;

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

/// Start one build of `project`, look again until it reports itself complete, and answer the
/// record `BatchGetBuilds` reports for it.
///
/// The wait ends on the CONDITION; the deadline is only there so a build that never completes
/// fails the row instead of hanging it.
async fn settled_build(router: &MultiServiceRouter, case: &str, project: &str) -> Value {
    let started = codebuild(router, case, "StartBuild", &json!({"projectName": project})).await;
    let id = started["build"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: StartBuild must answer a build id, got {started}"))
        .to_string();
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let read = codebuild(router, case, "BatchGetBuilds", &json!({"ids": [id.clone()]})).await;
        let build = read["builds"][0].clone();
        if build["buildComplete"] == json!(true) {
            return build;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: build {id} never completed, last read {build}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// RULE: a build no command of which takes any time still reports a strictly positive window,
/// and the `Duration` series published for it reports a strictly positive span, in `Seconds`,
/// bounded by that window.
#[tokio::test]
async fn a_build_whose_commands_take_no_time_publishes_a_positive_duration() {
    let router = emulator();
    // (case, the buildspec, the outcome the build comes to rest in)
    let rows: Vec<(&str, String, &str)> = vec![
        (
            "one instantaneous command in the build phase",
            buildspec(&[("build", &["echo building"])]),
            SUCCEEDED,
        ),
        (
            "an instantaneous command that then exits non-zero",
            buildspec(&[("build", &["echo failing", "exit 1"])]),
            FAILED,
        ),
        (
            "an instantaneous command in every command phase",
            buildspec(&[
                ("install", &["echo installing"]),
                ("pre_build", &["echo preparing"]),
                ("build", &["echo building"]),
                ("post_build", &["echo finishing"]),
            ]),
            SUCCEEDED,
        ),
        (
            "a buildspec declaring no phase at all",
            "version: 0.2".to_string(),
            SUCCEEDED,
        ),
    ];

    for (index, (case, spec, outcome)) in rows.iter().enumerate() {
        let project = format!("instant-duration-{index}");
        create_project(&router, case, &project, spec).await;
        let build = settled_build(&router, case, &project).await;
        assert_eq!(
            build["buildStatus"],
            json!(outcome),
            "case {case:?}: expected the build to come to rest {outcome}, got {build}"
        );

        // The window the build's own record reports, which is the ceiling a client bounds the
        // published span by.
        let start = build["startTime"]
            .as_f64()
            .unwrap_or_else(|| panic!("case {case:?}: a build states when it started, got {build}"));
        let end = build["endTime"].as_f64().unwrap_or_else(|| {
            panic!("case {case:?}: a build that ended states when it ended, got {build}")
        });
        let reported = end - start;
        assert!(
            reported > 0.0,
            "case {case:?}: a completed build reports a strictly positive window, got \
             {reported} s over {start}..{end} in {build}"
        );

        let points = datapoints(&router, case, &project, DURATION_METRIC).await;
        let samples: f64 = points
            .iter()
            .map(|point| point["SampleCount"].as_f64().unwrap_or_default())
            .sum();
        assert_eq!(
            samples, 1.0,
            "case {case:?}: one build that ended publishes one {DURATION_METRIC} observation, \
             got {points:?}"
        );
        let published = points
            .iter()
            .map(|point| point["Maximum"].as_f64().unwrap_or_default())
            .fold(0.0_f64, f64::max);
        assert!(
            published > 0.0,
            "case {case:?}: the {DURATION_METRIC} of a build that ran is strictly positive, got \
             {published} over {points:?}"
        );
        assert!(
            published <= reported + ONE_SECOND,
            "case {case:?}: the {DURATION_METRIC} is bounded by the {reported} s window the \
             build reports, got {published} over {points:?}"
        );
        let units: BTreeSet<String> = points
            .iter()
            .map(|point| point["Unit"].as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(
            units,
            BTreeSet::from([SECONDS_UNIT.to_string()]),
            "case {case:?}: a span of time is published in {SECONDS_UNIT}, got {points:?}"
        );
    }
}
