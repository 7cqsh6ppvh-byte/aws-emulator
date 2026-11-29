// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for `ListPipelineParametersForExecution`.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, so
//! what these tests exercise is what a real SDK client gets.
//!
//! The tests assert RULES over a TABLE of inputs rather than one recorded call:
//!
//! * a listing reports one `Parameter` per parameter the run's STORED pipeline definition
//!   declares, resolved to the value the start call assigned it and otherwise to the
//!   default that declaration carried, in declaration order — and a parameter with
//!   neither value is reported by nothing;
//! * a run of a pipeline that declares no parameter answers the member as an empty list;
//! * `MaxResults` and `NextToken` walk that result set exactly once whatever the page
//!   size, and a token that names no boundary of it is refused;
//! * a run the store cannot resolve is refused, and the listing changes nothing a later
//!   caller sees.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_sagemaker_sagemaker::state;

use super::inference_deployment_lifecycle::{error_code, message, str_field, Emulator, ACCOUNT};
// The pipeline fixtures live beside the lifecycle suite that first needed them, so the
// shape of a create body and of a stored definition is written once.
use super::pipeline_lifecycle::{create_body, step, token, DEFINITION_VERSION};

/// A pipeline definition declaring `parameters` and one step, in the published schema
/// version. `pipeline_lifecycle::definition` writes the same document without the
/// top-level `Parameters` list, which only this suite reads back.
fn parameterised_definition(parameters: Value) -> String {
    json!({
        "Version": DEFINITION_VERSION,
        "Metadata": {},
        "Parameters": parameters,
        "Steps": [step("Only", &[])],
    })
    .to_string()
}

/// One parameter declaration, as the SageMaker Python SDK's `ParameterString` and friends
/// serialise one: a `Name`, a `Type` and an optional `DefaultValue`.
fn declared(name: &str, parameter_type: &str, default: Option<Value>) -> Value {
    let mut built = json!({ "Name": name, "Type": parameter_type });
    if let Some(default) = default {
        built["DefaultValue"] = default;
    }
    built
}

/// Create the pipeline `name` declaring `parameters` and start one execution of it that
/// assigns `assigned`, answering the `PipelineExecutionArn` the start minted.
async fn started(emulator: &Emulator, name: &str, parameters: Value, assigned: &Value) -> String {
    emulator
        .ok(
            "CreatePipeline",
            &create_body(name, &parameterised_definition(parameters), &token(name)),
        )
        .await;
    let mut body = json!({ "PipelineName": name, "ClientRequestToken": token(name) });
    if assigned.as_array().is_some_and(|list| !list.is_empty()) {
        body["PipelineParameters"] = assigned.clone();
    }
    let started = emulator.ok("StartPipelineExecution", &body).await;
    str_field(&started, "PipelineExecutionArn")
}

/// The `(Name, Value)` pairs a listing response reports, in the order it reported them.
fn listed(response: &Value) -> Vec<(String, String)> {
    response
        .get("PipelineParameters")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("expected a PipelineParameters list in {response}"))
        .iter()
        .map(|parameter| (str_field(parameter, "Name"), str_field(parameter, "Value")))
        .collect()
}

/// `expected` as the pairs [`listed`] answers.
fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    expected
        .iter()
        .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
        .collect()
}

/// One case: its name, the parameters the pipeline declares, what the start call assigns
/// and the `(name, value)` pairs the run then reports.
type Case = (
    &'static str,
    Value,
    Value,
    Vec<(&'static str, &'static str)>,
);

/// One started run of a [`Case`]: the case name, the run's ARN, the pairs it is to report
/// and the listing it answered while it was still executing.
type StartedCase = (
    &'static str,
    String,
    Vec<(&'static str, &'static str)>,
    Value,
);

/// RULE: a listing reports one parameter per parameter the run's stored pipeline
/// definition declares — resolved to the value the start call assigned it, and otherwise
/// to the default that declaration carried — in declaration order; a parameter the
/// definition declared without a default and the run assigned nothing to is reported by
/// nothing, and a run of a pipeline that declares none answers an empty list.
#[tokio::test]
async fn a_listing_reports_the_parameters_the_run_resolved() {
    let emulator = Emulator::new();

    // Rows differ along what the rule generalises over: how many parameters the
    // definition declares, the declared types (the four `ParameterType` members the
    // Pipelines schema publishes: String, Integer, Float, Boolean), whether each carries
    // a default, whether the run assigned a value, and the declaration order.
    let cases: Vec<Case> = vec![
        (
            "no-parameter-declared",
            json!([]),
            json!([]),
            vec![],
        ),
        (
            "defaults-of-every-published-type",
            json!([
                declared("Text", "String", Some(json!("alpha"))),
                declared("Count", "Integer", Some(json!(7))),
                declared("Ratio", "Float", Some(json!(0.5))),
                declared("Enabled", "Boolean", Some(json!(true))),
            ]),
            json!([]),
            vec![
                ("Text", "alpha"),
                ("Count", "7"),
                ("Ratio", "0.5"),
                ("Enabled", "true"),
            ],
        ),
        (
            "an-assignment-overrides-the-default",
            json!([
                declared("Text", "String", Some(json!("alpha"))),
                declared("Count", "Integer", Some(json!(7))),
            ]),
            json!([{ "Name": "Count", "Value": "11" }]),
            vec![("Text", "alpha"), ("Count", "11")],
        ),
        (
            "every-parameter-assigned",
            json!([
                declared("Text", "String", Some(json!("alpha"))),
                declared("Count", "Integer", Some(json!(7))),
            ]),
            json!([
                { "Name": "Text", "Value": "beta" },
                { "Name": "Count", "Value": "0" },
            ]),
            vec![("Text", "beta"), ("Count", "0")],
        ),
        (
            "declared-without-a-default",
            json!([
                declared("Unset", "String", None),
                declared("Given", "String", None),
            ]),
            json!([{ "Name": "Given", "Value": "supplied" }]),
            vec![("Given", "supplied")],
        ),
        (
            "declaration-order-is-not-alphabetical",
            json!([
                declared("Zulu", "String", Some(json!("z"))),
                declared("Alpha", "String", Some(json!("a"))),
                declared("Mike", "String", Some(json!("m"))),
            ]),
            json!([]),
            vec![("Zulu", "z"), ("Alpha", "a"), ("Mike", "m")],
        ),
        (
            "an-empty-default-is-a-value",
            json!([declared("Text", "String", Some(json!("")))]),
            json!([]),
            vec![("Text", "")],
        ),
    ];

    // Every run is started first, so the ones whose terminal status the clock owes are
    // settling while the rest are started rather than one after another.
    let mut runs: Vec<StartedCase> = Vec::new();
    for (case, parameters, assigned, expected) in cases {
        let execution_arn = started(&emulator, case, parameters, &assigned).await;
        let read = json!({ "PipelineExecutionArn": execution_arn.clone() });
        // A run that has only just started already carries its parameters: they were
        // resolved when it started, so the listing does not wait for the run to end.
        let listing = emulator
            .ok("ListPipelineParametersForExecution", &read)
            .await;
        assert_eq!(
            listed(&listing),
            pairs(&expected),
            "case {case}: expected {expected:?}, got {listing:?}"
        );
        assert!(
            listing.get("PipelineParameters").is_some(),
            "case {case}: the member is answered even where the run carries nothing, got \
             {listing:?}"
        );
        assert!(
            listing.get("NextToken").is_none(),
            "case {case}: the whole result set fits in one page, got {listing:?}"
        );
        runs.push((case, execution_arn, expected, listing));
    }

    for (case, execution_arn, expected, while_running) in runs {
        let read = json!({ "PipelineExecutionArn": execution_arn });
        // Wait for the CONDITION — the run left `Executing`, so nothing the clock owes it
        // is outstanding — rather than for a span.
        poll_until_terminal(&emulator, &read).await;
        let described = emulator.ok("DescribePipelineExecution", &read).await;

        let listing = emulator
            .ok("ListPipelineParametersForExecution", &read)
            .await;
        assert_eq!(
            listed(&listing),
            pairs(&expected),
            "case {case}: a run reports the values it resolved whatever status it is in, \
             got {listing:?}"
        );
        assert_eq!(
            listing, while_running,
            "case {case}: the values a run carries do not move with its status, got \
             {listing:?}"
        );

        // The listing is a REPORT: reading it again answers the same thing, and the run
        // it read is unchanged.
        let again = emulator
            .ok("ListPipelineParametersForExecution", &read)
            .await;
        assert_eq!(
            again, listing,
            "case {case}: the listing is stable across reads, got {again:?}"
        );
        let described_again = emulator.ok("DescribePipelineExecution", &read).await;
        assert_eq!(
            described_again, described,
            "case {case}: listing the parameters changes nothing a later caller sees, got \
             {described_again:?}"
        );
    }
}

/// Poll the run `read` addresses until it leaves `Executing`, waiting for the CONDITION
/// rather than for a span; panics once a generous deadline passes.
async fn poll_until_terminal(emulator: &Emulator, read: &Value) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let described = emulator.ok("DescribePipelineExecution", read).await;
        if str_field(&described, "PipelineExecutionStatus") != "Executing" {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the run never left Executing, last read {described:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// RULE: `MaxResults` caps one page and `NextToken` resumes exactly after the parameter
/// the page stopped at, so following the tokens walks the whole result set once, in
/// declaration order, whatever the page size — and a token that names no boundary of that
/// result set is refused.
#[tokio::test]
async fn pagination_walks_every_parameter_exactly_once() {
    let emulator = Emulator::new();

    // More parameters than the largest page this suite asks for, so every page size below
    // leaves something to resume from.
    let names: Vec<String> = (0..12).map(|index| format!("Param{index:02}")).collect();
    let declarations: Vec<Value> = names
        .iter()
        .map(|name| declared(name, "String", Some(json!(name))))
        .collect();
    let execution_arn = started(&emulator, "paged", json!(declarations), &json!([])).await;

    // Rows differ along the page size: one at a time, a few at a time, the whole set in
    // one page, and one past the service's own ceiling.
    let ceiling = state::MAX_PAGE_SIZE;
    for page_size in [1_i32, 2, 5, 12, ceiling, ceiling + 1] {
        let case = format!("max-results-{page_size}");
        let mut walked: Vec<String> = Vec::new();
        let mut next: Option<String> = None;
        let mut pages = 0_usize;
        loop {
            let mut body = json!({
                "PipelineExecutionArn": execution_arn,
                "MaxResults": page_size,
            });
            if let Some(token) = &next {
                body["NextToken"] = json!(token);
            }
            let page = emulator
                .ok("ListPipelineParametersForExecution", &body)
                .await;
            let reported = listed(&page);
            assert!(
                !reported.is_empty(),
                "case {case}: a page that carries a token has records, got {page:?}"
            );
            assert!(
                reported.len() <= page_size.min(ceiling) as usize,
                "case {case}: a page holds at most MaxResults records capped by the \
                 service ceiling, got {reported:?}"
            );
            walked.extend(reported.into_iter().map(|(name, _)| name));
            pages += 1;
            assert!(
                pages <= names.len() + 1,
                "case {case}: following the tokens terminates, walked {walked:?}"
            );
            match page.get("NextToken").and_then(Value::as_str) {
                Some(token) => next = Some(token.to_string()),
                None => break,
            }
        }
        assert_eq!(
            &walked, &names,
            "case {case}: following the tokens walks the whole result set once, in \
             declaration order, got {walked:?}"
        );
        assert_eq!(
            walked.iter().collect::<BTreeSet<&String>>().len(),
            walked.len(),
            "case {case}: no parameter is reported twice, got {walked:?}"
        );
    }

    // A token is opaque, but it must name a boundary of THIS result set: one minted for a
    // parameter the set does not hold, one the service never issued at all, and an empty
    // one that is no boundary either are all refused — and refused in the words SageMaker
    // refuses an unusable `NextToken` with, whichever way the token is unusable.
    for (case, token) in [
        ("token-naming-no-parameter", state::encode_page_token("Param99")),
        ("token-the-service-never-issued", "not-a-page-token".to_string()),
        ("token-that-is-hex-of-nothing", String::new()),
    ] {
        let (status, parsed) = emulator
            .call(
                "ListPipelineParametersForExecution",
                &json!({ "PipelineExecutionArn": execution_arn, "NextToken": token }),
            )
            .await;
        assert_eq!(
            (status, error_code(&parsed).as_str(), message(&parsed).as_str()),
            (400, "ValidationException", "Invalid or expired next token"),
            "case {case}: expected the unusable-token refusal, got {status} {parsed:?}"
        );
    }
}

/// RULE: a request the store cannot resolve, or one outside what the model admits, is
/// REFUSED — a run nobody holds with the modelled `ResourceNotFound` naming it, and a
/// `MaxResults` outside the published range as a bad request — while each published
/// `MaxResults` bound is accepted.
#[tokio::test]
async fn a_listing_the_store_cannot_resolve_is_refused() {
    let emulator = Emulator::new();
    let execution_arn = started(
        &emulator,
        "listable",
        json!([declared("Text", "String", Some(json!("alpha")))]),
        &json!([]),
    )
    .await;

    // A pipeline whose executions go with it when it is deleted, so an execution ARN that
    // resolved a moment ago resolves no longer.
    let deleted_execution = started(
        &emulator,
        "deleted",
        json!([declared("Text", "String", Some(json!("alpha")))]),
        &json!([]),
    )
    .await;
    emulator
        .ok(
            "DeletePipeline",
            &json!({
                "PipelineName": "deleted",
                "ClientRequestToken": token("delete-deleted"),
            }),
        )
        .await;

    let unknown = format!(
        "arn:aws:sagemaker:us-east-1:{ACCOUNT}:pipeline/listable/execution/0123456789abcdef"
    );
    let cases: Vec<(&str, Value, &str)> = vec![
        (
            "execution-nobody-started",
            json!({ "PipelineExecutionArn": unknown }),
            "ResourceNotFound",
        ),
        (
            "execution-of-a-deleted-pipeline",
            json!({ "PipelineExecutionArn": deleted_execution }),
            "ResourceNotFound",
        ),
        // `PipelineExecutionArn` is modelled required.
        ("no-execution-named", json!({}), "ValidationException"),
        (
            // `MaxResults` is modelled `range 1..100`.
            "max-results-one-below-the-published-bound",
            json!({ "PipelineExecutionArn": execution_arn, "MaxResults": 0 }),
            "ValidationException",
        ),
        (
            "max-results-one-past-the-published-bound",
            json!({ "PipelineExecutionArn": execution_arn, "MaxResults": 101 }),
            "ValidationException",
        ),
    ];

    for (case, body, expected_code) in cases {
        let (status, parsed) = emulator
            .call("ListPipelineParametersForExecution", &body)
            .await;
        assert_eq!(
            (status, error_code(&parsed).as_str()),
            (400, expected_code),
            "case {case}: expected 400 {expected_code}, got {status} {parsed:?}"
        );
    }

    // The refusal NAMES the run it could not resolve, through the same template every
    // reader of this service refuses an absent subject with.
    let (_, parsed) = emulator
        .call(
            "ListPipelineParametersForExecution",
            &json!({ "PipelineExecutionArn": unknown }),
        )
        .await;
    assert_eq!(
        message(&parsed),
        state::does_not_exist(state::PIPELINE_EXECUTION_ENTITY, &unknown),
        "the refusal names the execution it could not resolve, got {parsed:?}"
    );

    // Each published `MaxResults` bound itself is accepted.
    for bound in [1, 100] {
        let case = format!("max-results-{bound}");
        let listing = emulator
            .ok(
                "ListPipelineParametersForExecution",
                &json!({ "PipelineExecutionArn": execution_arn, "MaxResults": bound }),
            )
            .await;
        assert_eq!(
            listed(&listing),
            pairs(&[("Text", "alpha")]),
            "case {case}: a published bound is accepted and answers the result set, got \
             {listing:?}"
        );
    }
}

/// RULE: every paginated listing of this service refuses a `NextToken` it cannot resolve
/// against the current result set the same way — 400 `ValidationException` in the words
/// SageMaker refuses an unusable token with — whatever the listing is of.
#[tokio::test]
async fn every_listing_refuses_an_unusable_next_token_alike() {
    let emulator = Emulator::new();
    let execution_arn = started(
        &emulator,
        "shared-refusal",
        json!([declared("Text", "String", Some(json!("alpha")))]),
        &json!([]),
    )
    .await;

    // Rows span listings of different subjects: one of the account's pipelines, one of a
    // pipeline's runs, one of a run's steps and one of a run's parameters.
    let cases: Vec<(&str, Value)> = vec![
        ("ListPipelines", json!({})),
        (
            "ListPipelineExecutions",
            json!({ "PipelineName": "shared-refusal" }),
        ),
        (
            "ListPipelineExecutionSteps",
            json!({ "PipelineExecutionArn": execution_arn }),
        ),
        (
            "ListPipelineParametersForExecution",
            json!({ "PipelineExecutionArn": execution_arn }),
        ),
    ];

    for (target, mut body) in cases {
        body["NextToken"] = json!("not-a-page-token");
        let (status, parsed) = emulator.call(target, &body).await;
        assert_eq!(
            (status, error_code(&parsed).as_str(), message(&parsed).as_str()),
            (400, "ValidationException", "Invalid or expired next token"),
            "case {target}: expected the unusable-token refusal, got {status} {parsed:?}"
        );
    }
}
