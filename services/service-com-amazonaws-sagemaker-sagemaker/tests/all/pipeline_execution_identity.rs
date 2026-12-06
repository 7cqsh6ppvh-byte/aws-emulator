// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for the IDENTITY a started pipeline execution carries: the
//! `PipelineExecutionArn` the start mints and the `PipelineExecutionDisplayName` the run is
//! displayed under.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, so what
//! these tests exercise is what a real SDK client gets.
//!
//! The rules under test, asserted over TABLES of inputs rather than one recorded call:
//!
//! * every started run is displayed under a name — the one the start supplied, or the one
//!   the service derived for a start that supplied none — and the reported value is inside
//!   `PipelineExecutionName`'s modelled `len 1..82` and matches its pattern
//!   `^[a-zA-Z0-9](-*[a-zA-Z0-9]){0,81}$`
//!   (`smithy_query(query="shape",shape="PipelineExecutionName")`);
//! * the `execution/<id>` segment the start mints is a short lowercase-alphanumeric id of
//!   `state::PIPELINE_EXECUTION_ID_LEN` characters, one per started run;
//! * `ClientRequestToken` makes the start idempotent: a repeat for the same pipeline
//!   answers the ARN the first call answered and leaves the account holding ONE run,
//!   whatever the other members the repeat carries.
//!
//! Nothing here sleeps or asserts on the wall clock: every rule holds the instant the start
//! answers.

use serde_json::{json, Value};
use service_com_amazonaws_sagemaker_sagemaker::state;

use super::inference_deployment_lifecycle::{str_field, Emulator};
use super::pipeline_lifecycle::{create_body, definition, step, token};

/// Create a one-step pipeline under `name`, answering its `PipelineArn`.
async fn pipeline(emulator: &Emulator, name: &str) -> String {
    let created = emulator
        .ok(
            "CreatePipeline",
            &create_body(name, &definition(json!([step("Only", &[])])), &token(name)),
        )
        .await;
    str_field(&created, "PipelineArn")
}

/// A `StartPipelineExecution` body naming `name` with `request_token`, plus whatever
/// optional members `extra` carries.
fn start_body(name: &str, request_token: &str, extra: &Value) -> Value {
    let mut body = json!({ "PipelineName": name, "ClientRequestToken": request_token });
    if let Some(members) = extra.as_object() {
        for (member, value) in members {
            body[member.as_str()] = value.clone();
        }
    }
    body
}

/// `DescribePipelineExecution` for `execution_arn`.
async fn described(emulator: &Emulator, execution_arn: &str) -> Value {
    emulator
        .ok(
            "DescribePipelineExecution",
            &json!({ "PipelineExecutionArn": execution_arn }),
        )
        .await
}

/// The `PipelineExecutionArn`s `ListPipelineExecutions` reports for the pipeline `name`.
async fn listed(emulator: &Emulator, name: &str) -> Vec<String> {
    let listing = emulator
        .ok("ListPipelineExecutions", &json!({ "PipelineName": name }))
        .await;
    listing
        .get("PipelineExecutionSummaries")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("expected a PipelineExecutionSummaries list in {listing}"))
        .iter()
        .map(|summary| str_field(summary, "PipelineExecutionArn"))
        .collect()
}

/// The id segment of an execution ARN that extends `pipeline_arn`.
fn execution_id(case: &str, pipeline_arn: &str, execution_arn: &str) -> String {
    let prefix = format!("{pipeline_arn}/execution/");
    execution_arn
        .strip_prefix(&prefix)
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected an ARN extending {prefix}, got {execution_arn}")
        })
        .to_string()
}

/// The display name SageMaker Pipelines gives a run whose start supplied none, read off the
/// run's OWN start instant — `read`'s `instant_member`, which is `CreationTime` on a
/// describe and `StartTime` on a listing's summary: `execution-<that instant in
/// milliseconds since the epoch>`, the form the service labels such a run with in its
/// listings and consoles.
///
/// Taken from the response rather than from the test's own clock, so the expectation is an
/// exact value and nothing here is timed. A JSON timestamp member carries epoch seconds at
/// millisecond resolution, which is the same instant the name names.
pub(crate) fn derived_display_name(read: &Value, instant_member: &str) -> String {
    let started = read
        .get(instant_member)
        .and_then(Value::as_f64)
        .unwrap_or_else(|| panic!("expected a {instant_member} number in {read}"));
    format!("execution-{}", (started * 1000.0).round() as i64)
}

/// `PipelineExecutionName`'s modelled bounds, which a reported display name is inside
/// whoever chose it (`smithy_query(query="shape",shape="PipelineExecutionName")` answers
/// `len 1..82`, pattern `^[a-zA-Z0-9](-*[a-zA-Z0-9]){0,81}$`).
const DISPLAY_NAME_MIN: usize = 1;
/// See [`DISPLAY_NAME_MIN`].
const DISPLAY_NAME_MAX: usize = 82;

/// Whether `displayed` is a value `PipelineExecutionName` admits: the modelled length, and
/// the pattern read as "an alphanumeric first character, then alphanumerics optionally
/// separated by hyphens".
fn is_a_display_name(displayed: &str) -> bool {
    (DISPLAY_NAME_MIN..=DISPLAY_NAME_MAX).contains(&displayed.len())
        && displayed
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_alphanumeric())
        && displayed
            .chars()
            .next_back()
            .is_some_and(|last| last.is_ascii_alphanumeric())
        && displayed
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-')
}

/// RULE: a started run is displayed under a name whatever the start supplied — the supplied
/// one when there was one, the one the service derived otherwise — the reader and the
/// listing report the same value, and it is a value `PipelineExecutionName` admits.
#[tokio::test]
async fn every_started_run_is_displayed_under_a_name() {
    let emulator = Emulator::new();

    // Rows differ along the display name the start supplied: none at all, the shortest the
    // member admits, the longest, a hyphenated one, one of digits alone, and one in mixed
    // case — the character classes and both published length bounds of the member's
    // pattern.
    let longest = format!("a{}", "b".repeat(DISPLAY_NAME_MAX - 1));
    let cases: Vec<(&str, Option<String>)> = vec![
        ("no-display-name", None),
        ("shortest-admitted", Some("a".repeat(DISPLAY_NAME_MIN))),
        ("longest-admitted", Some(longest)),
        ("hyphenated", Some("nightly-training-run".to_string())),
        ("digits-only", Some("20261127".to_string())),
        ("mixed-case", Some("NightlyRun7".to_string())),
    ];

    for (case, supplied) in cases {
        let pipeline_arn = pipeline(&emulator, case).await;
        let extra = match &supplied {
            Some(name) => json!({ "PipelineExecutionDisplayName": name }),
            None => json!({}),
        };
        let started = emulator
            .ok(
                "StartPipelineExecution",
                &start_body(case, &token(case), &extra),
            )
            .await;
        let execution_arn = str_field(&started, "PipelineExecutionArn");

        let read = described(&emulator, &execution_arn).await;
        let displayed = str_field(&read, "PipelineExecutionDisplayName");
        assert_eq!(
            displayed,
            supplied.clone().unwrap_or_else(|| derived_display_name(&read, "CreationTime")),
            "case {case:?}: the run is displayed under the name the start supplied, or the \
             one the service derived for it, got {read}"
        );
        assert!(
            is_a_display_name(&displayed),
            "case {case:?}: expected a display name PipelineExecutionName admits, got \
             {displayed:?}"
        );

        // The listing projects the SAME value the reader reports: one stored run, read two
        // ways.
        let listing = emulator
            .ok("ListPipelineExecutions", &json!({ "PipelineName": case }))
            .await;
        let summary = listing
            .get("PipelineExecutionSummaries")
            .and_then(Value::as_array)
            .and_then(|summaries| summaries.first().cloned())
            .unwrap_or_else(|| panic!("case {case:?}: no summary in {listing}"));
        assert_eq!(
            str_field(&summary, "PipelineExecutionDisplayName"),
            displayed,
            "case {case:?}: the listing projects the run's display name, got {listing}"
        );

        // A run the start named nothing for is still its own run: the derived name is a
        // value of the member, not the ARN or the pipeline's name.
        assert!(
            !displayed.contains('/'),
            "case {case:?}: a display name is a name rather than an ARN, got {displayed:?}"
        );
        let id = execution_id(case, &pipeline_arn, &execution_arn);
        assert!(
            !id.is_empty(),
            "case {case:?}: the ARN carries an execution id, got {execution_arn}"
        );
    }
}

/// RULE: the `execution/<id>` segment of a minted `PipelineExecutionArn` is a short
/// lowercase-alphanumeric id of [`state::PIPELINE_EXECUTION_ID_LEN`] characters, and each
/// started run gets its own.
#[tokio::test]
async fn a_minted_execution_id_is_a_short_lowercase_alphanumeric() {
    let emulator = Emulator::new();
    let pipeline_arn = pipeline(&emulator, "minted").await;

    // Rows differ along how many runs of the one pipeline have been started before this
    // one: the form holds for the first id and for every later one.
    let mut minted: Vec<String> = Vec::new();
    for run in 0..6_usize {
        let case = format!("run-{run}");
        let started = emulator
            .ok(
                "StartPipelineExecution",
                &start_body("minted", &token(&case), &json!({})),
            )
            .await;
        let execution_arn = str_field(&started, "PipelineExecutionArn");
        let id = execution_id(&case, &pipeline_arn, &execution_arn);
        assert_eq!(
            id.len(),
            state::PIPELINE_EXECUTION_ID_LEN,
            "case {case:?}: expected an id of {} characters, got {id:?}",
            state::PIPELINE_EXECUTION_ID_LEN
        );
        assert!(
            id.chars()
                .all(|character| character.is_ascii_lowercase() || character.is_ascii_digit()),
            "case {case:?}: expected a lowercase-alphanumeric id, got {id:?}"
        );
        assert!(
            !minted.contains(&id),
            "case {case:?}: every start mints its own id, got the already minted {id:?}"
        );
        minted.push(id);
    }
}

/// RULE: `ClientRequestToken` completes a start no more than once — a repeat for the same
/// pipeline answers the ARN the first call answered, whatever else the repeat carries, and
/// the account holds ONE run — while a token of its own starts a run of its own.
#[tokio::test]
async fn a_repeated_token_answers_the_first_runs_arn_and_starts_nothing() {
    let emulator = Emulator::new();
    let pipeline_arn = pipeline(&emulator, "idempotent").await;
    let shared = token("one-and-only");

    let first = str_field(
        &emulator
            .ok(
                "StartPipelineExecution",
                &start_body(
                    "idempotent",
                    &shared,
                    &json!({ "PipelineExecutionDisplayName": "the-first-run" }),
                ),
            )
            .await,
        "PipelineExecutionArn",
    );

    // Rows differ along what the REPEAT carries beside the token it repeats: nothing, the
    // same members the first call carried, and members that differ from them — none of
    // which starts a second run.
    let repeats: Vec<(&str, Value)> = vec![
        ("bare-repeat", json!({})),
        (
            "the-same-members",
            json!({ "PipelineExecutionDisplayName": "the-first-run" }),
        ),
        (
            "different-members",
            json!({
                "PipelineExecutionDisplayName": "a-different-name",
                "PipelineExecutionDescription": "a description the first call never sent",
            }),
        ),
        (
            "naming-the-pipeline-by-arn",
            json!({ "PipelineName": pipeline_arn.clone() }),
        ),
    ];

    for (case, extra) in repeats {
        let answered = str_field(
            &emulator
                .ok(
                    "StartPipelineExecution",
                    &start_body("idempotent", &shared, &extra),
                )
                .await,
            "PipelineExecutionArn",
        );
        assert_eq!(
            answered, first,
            "case {case:?}: a repeated token answers the first call's run, got {answered}"
        );
        let runs = listed(&emulator, "idempotent").await;
        assert_eq!(
            runs,
            vec![first.clone()],
            "case {case:?}: the account holds the one run the first call started, got {runs:?}"
        );
        let read = described(&emulator, &first).await;
        assert_eq!(
            str_field(&read, "PipelineExecutionDisplayName"),
            "the-first-run",
            "case {case:?}: a repeat rewrites nothing of the recorded run, got {read}"
        );
    }

    // A token of its own starts its own run of the same pipeline, so the refusal above is
    // about the token rather than about the pipeline.
    let second = str_field(
        &emulator
            .ok(
                "StartPipelineExecution",
                &start_body("idempotent", &token("a-second-start"), &json!({})),
            )
            .await,
        "PipelineExecutionArn",
    );
    assert_ne!(
        second, first,
        "case \"a-token-of-its-own\": a start with its own token starts its own run, got \
         {second}"
    );
    let runs = listed(&emulator, "idempotent").await;
    assert_eq!(
        runs.len(),
        2,
        "case \"a-token-of-its-own\": the account now holds both runs, got {runs:?}"
    );
}
