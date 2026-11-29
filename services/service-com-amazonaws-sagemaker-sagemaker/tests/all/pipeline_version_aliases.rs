// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for the ALIASES a pipeline version carries: the ones
//! `CreatePipeline` assigns to the first version, the reads that report them, and the
//! operations that name a version by alias instead of by id.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, on the
//! harness `tests/all/inference_deployment_lifecycle.rs` owns, so what these tests exercise
//! is what a real SDK client gets.
//!
//! The rules under test, each over a TABLE of inputs rather than one recorded call:
//!
//! * a pipeline's version holds exactly the aliases the create assigned it, and every read
//!   of the pipeline or of a run of it reports them off that record;
//! * an operation that names a version by ALIAS resolves it against the aliases the
//!   pipeline's versions hold, and refuses `ResourceNotFound` when no version has it;
//! * `ListPipelines` filters by who manages a pipeline, and every pipeline a caller created
//!   is the caller's own.

use serde_json::{json, Value};

use crate::inference_deployment_lifecycle::{error_code, message, str_field, Emulator, ACCOUNT};
use crate::pipeline_lifecycle::{create_body, definition, step, token};

/// The most aliases one pipeline version may hold (`PipelineVersionAliasList`, len 0..10).
const MAX_ALIASES: usize = 10;

/// The longest one alias may be (`PipelineVersionAlias`, len 1..128).
const MAX_ALIAS_LENGTH: usize = 128;

/// The definition every pipeline in this suite is created with: one step, in the published
/// schema version.
fn fixture_definition() -> String {
    definition(json!([step("Prepare", &[])]))
}

/// Create a pipeline named `name` holding `aliases` on its first version, answering its
/// `PipelineArn`. An empty slice assigns none, i.e. omits the member.
async fn pipeline_with_aliases(emulator: &Emulator, name: &str, aliases: &[String]) -> String {
    let mut body = create_body(name, &fixture_definition(), &token(name));
    if !aliases.is_empty() {
        body["PipelineVersionAliases"] = json!(aliases);
    }
    let created = emulator.ok("CreatePipeline", &body).await;
    str_field(&created, "PipelineArn")
}

/// The `PipelineVersionAliases` a response reports, or `None` when it reports none.
fn reported_aliases(body: &Value) -> Option<Vec<String>> {
    body.get("PipelineVersionAliases")
        .and_then(Value::as_array)
        .map(|listed| {
            listed
                .iter()
                .map(|alias| alias.as_str().unwrap_or_default().to_string())
                .collect()
        })
}

/// Start one run of `pipeline`, answering its `PipelineExecutionArn`.
async fn run(emulator: &Emulator, pipeline: &str, seed: &str) -> String {
    let started = emulator
        .ok(
            "StartPipelineExecution",
            &json!({ "PipelineName": pipeline, "ClientRequestToken": token(seed) }),
        )
        .await;
    str_field(&started, "PipelineExecutionArn")
}

/// The alias sets a row of the first rule assigns, differing along what the rule
/// generalises over: how many aliases a version holds (none, one, several, the modelled
/// maximum) and the shape of an alias (the three punctuation characters the pattern admits,
/// digits beside letters, and the modelled maximum length).
fn alias_rows() -> Vec<(&'static str, Vec<String>)> {
    vec![
        ("no-alias", Vec::new()),
        ("one-alias", vec!["prod".to_string()]),
        (
            "three-aliases",
            vec![
                "prod".to_string(),
                "staging".to_string(),
                "canary".to_string(),
            ],
        ),
        (
            "punctuation-and-digits",
            // `PipelineVersionAlias` admits letters, digits, `.`, `-` and `_`
            // (pattern ^[a-zA-Z0-9._\-]{1,128}$).
            vec![
                "release.2".to_string(),
                "blue-green".to_string(),
                "last_known_good".to_string(),
            ],
        ),
        (
            "longest-alias",
            vec!["a".repeat(MAX_ALIAS_LENGTH)],
        ),
        (
            "the-modelled-maximum-count",
            (0..MAX_ALIASES).map(|index| format!("v{index}")).collect(),
        ),
    ]
}

/// RULE: a pipeline's version holds exactly the aliases its create assigned, and
/// `DescribePipeline` reports them off that record — a version the create assigned none
/// reports no alias member at all.
#[tokio::test]
async fn a_create_assigns_the_aliases_the_pipeline_read_reports() {
    let emulator = Emulator::new();

    for (case, aliases) in alias_rows() {
        let name = format!("aliases-{case}");
        pipeline_with_aliases(&emulator, &name, &aliases).await;

        let described = emulator
            .ok("DescribePipeline", &json!({ "PipelineName": name }))
            .await;
        let expected = (!aliases.is_empty()).then(|| aliases.clone());
        assert_eq!(
            reported_aliases(&described),
            expected,
            "case {case:?}: expected PipelineVersionAliases {expected:?}, got {described:?}"
        );
    }
}

/// A request body naming a pipeline version by ALIAS, for the operation the row exercises:
/// the two readers take the alias on its own, and the start also carries the idempotency
/// token its model requires.
fn alias_body(target: &str, pipeline: &str, alias: &str) -> Value {
    let mut body = json!({ "PipelineName": pipeline, "PipelineVersionAlias": alias });
    if target == "StartPipelineExecution" {
        body["ClientRequestToken"] = json!(token(alias));
    }
    body
}

/// RULE: an operation that names a pipeline version by ALIAS is answered for the version
/// holding that alias, and refused with the modelled `ResourceNotFound` when no version of
/// that pipeline holds it — whichever operation names it, and whatever else the pipeline's
/// versions hold.
#[tokio::test]
async fn an_alias_no_version_holds_is_refused_by_every_operation_that_resolves_one() {
    let emulator = Emulator::new();
    let held = vec!["prod".to_string(), "canary".to_string()];
    let arn = pipeline_with_aliases(&emulator, "alias-resolution", &held).await;

    // Rows differ along the operation resolving the alias.
    let operations = [
        "DescribePipeline",
        "ListPipelineExecutions",
        "StartPipelineExecution",
    ];
    // Aliases no version holds, differing in shape from the held ones and from each other.
    let unknown = ["production", "prod.1", "PROD", "v0"];

    for target in operations {
        for alias in &held {
            let (status, answered) = emulator
                .call(target, &alias_body(target, "alias-resolution", alias))
                .await;
            assert_eq!(
                status, 200,
                "case {target} with the held alias {alias:?}: expected HTTP 200, got {status} \
                 with {answered}"
            );
        }
        for alias in unknown {
            let (status, refused) = emulator
                .call(target, &alias_body(target, "alias-resolution", alias))
                .await;
            assert_eq!(
                status, 400,
                "case {target} with the unheld alias {alias:?}: expected HTTP 400, got {status} \
                 with {refused}"
            );
            assert_eq!(
                error_code(&refused),
                "ResourceNotFound",
                "case {target} with the unheld alias {alias:?}: expected ResourceNotFound, got \
                 {refused}"
            );
            let expected = format!("Pipeline {arn} does not have a version with alias {alias}.");
            assert_eq!(
                message(&refused),
                expected,
                "case {target} with the unheld alias {alias:?}: expected {expected:?}, got \
                 {refused}"
            );
        }
    }
}

/// RULE: every read of a RUN reports the aliases currently assigned to the version it ran,
/// and reports no execution role — a role is reported only for a run of a pipeline Amazon
/// Web Services manages, and every pipeline here is one a caller created.
#[tokio::test]
async fn a_run_reports_the_aliases_of_the_version_it_ran_and_no_execution_role() {
    let emulator = Emulator::new();

    for (case, aliases) in alias_rows() {
        let name = format!("run-aliases-{case}");
        pipeline_with_aliases(&emulator, &name, &aliases).await;
        let execution = run(&emulator, &name, case).await;
        let expected = (!aliases.is_empty()).then(|| aliases.clone());

        let described = emulator
            .ok(
                "DescribePipelineExecution",
                &json!({ "PipelineExecutionArn": execution }),
            )
            .await;
        assert_eq!(
            reported_aliases(&described),
            expected,
            "case {case:?}: expected the run's PipelineVersionAliases {expected:?}, got \
             {described:?}"
        );
        assert!(
            described.get("RoleArn").is_none(),
            "case {case:?}: expected no RoleArn on a run of a caller-created pipeline, got \
             {described:?}"
        );

        let listed = emulator
            .ok("ListPipelineExecutions", &json!({ "PipelineName": name }))
            .await;
        let summaries = listed
            .get("PipelineExecutionSummaries")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: expected summaries in {listed}"));
        assert_eq!(
            summaries.len(),
            1,
            "case {case:?}: expected one summary, got {listed:?}"
        );
        assert_eq!(
            reported_aliases(&summaries[0]),
            expected,
            "case {case:?}: expected the summary's PipelineVersionAliases {expected:?}, got \
             {listed:?}"
        );
    }
}

/// RULE: a listing of a pipeline's executions filtered by an alias reports the executions
/// of the version holding that alias — every run of this pipeline, whatever the alias used
/// to select it, because a created pipeline carries exactly one version.
#[tokio::test]
async fn a_listing_filtered_by_an_alias_reports_the_runs_of_the_version_holding_it() {
    let emulator = Emulator::new();
    let held = vec!["prod".to_string(), "latest".to_string()];
    pipeline_with_aliases(&emulator, "alias-filter", &held).await;

    // Rows differ along how many runs the pipeline has when the filter is applied.
    let mut started: Vec<String> = Vec::new();
    for index in 0..3usize {
        started.push(run(&emulator, "alias-filter", &format!("filter{index}")).await);
        started.sort();
        for alias in &held {
            let listed = emulator
                .ok(
                    "ListPipelineExecutions",
                    &json!({ "PipelineName": "alias-filter", "PipelineVersionAlias": alias }),
                )
                .await;
            let mut reported: Vec<String> = listed
                .get("PipelineExecutionSummaries")
                .and_then(Value::as_array)
                .unwrap_or_else(|| panic!("expected summaries in {listed}"))
                .iter()
                .map(|summary| str_field(summary, "PipelineExecutionArn"))
                .collect();
            reported.sort();
            assert_eq!(
                reported, started,
                "case {index} runs filtered by {alias:?}: expected {started:?}, got {reported:?}"
            );
        }
    }
}

/// RULE: `ListPipelines` reports the pipelines the filter asks for by who manages them —
/// the caller's own when the request names `CUSTOMER` or names no value at all, and none of
/// them when it asks for the ones Amazon Web Services manages.
#[tokio::test]
async fn the_managed_by_filter_selects_the_pipelines_the_caller_created() {
    let emulator = Emulator::new();
    let mut created: Vec<String> = Vec::new();
    for index in 0..3usize {
        let name = format!("managed-{index}");
        pipeline_with_aliases(&emulator, &name, &[]).await;
        created.push(name);

        // Rows differ along the filter value, over a store that grows between them.
        // `PipelineManagedBy` declares exactly these two values
        // (smithy_query shape=PipelineManagedBy).
        let rows: [(&str, Value, Vec<String>); 3] = [
            ("absent", json!({}), created.clone()),
            (
                "CUSTOMER",
                json!({ "ManagedBy": "CUSTOMER" }),
                created.clone(),
            ),
            ("AWS", json!({ "ManagedBy": "AWS" }), Vec::new()),
        ];
        for (case, body, expected) in rows {
            let listed = emulator.ok("ListPipelines", &body).await;
            let mut reported: Vec<String> = listed
                .get("PipelineSummaries")
                .and_then(Value::as_array)
                .unwrap_or_else(|| panic!("case {case}: expected summaries in {listed}"))
                .iter()
                .map(|summary| str_field(summary, "PipelineName"))
                .collect();
            reported.sort();
            let mut expected = expected;
            expected.sort();
            assert_eq!(
                reported, expected,
                "case {case} over {} pipelines: expected {expected:?}, got {reported:?}",
                created.len()
            );
        }
    }
    // The ARNs the listing reports are this account's, so a caller reading the page sees
    // the same identifiers the create answered.
    let listed = emulator.ok("ListPipelines", &json!({})).await;
    for summary in listed
        .get("PipelineSummaries")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("expected summaries in {listed}"))
    {
        let arn = str_field(summary, "PipelineArn");
        assert!(
            arn.contains(&format!(":{ACCOUNT}:pipeline/")),
            "expected a pipeline ARN of this account, got {arn:?}"
        );
    }
}
