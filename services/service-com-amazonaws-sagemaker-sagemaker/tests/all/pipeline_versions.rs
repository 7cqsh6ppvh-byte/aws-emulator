// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for `UpdatePipeline` and `DescribePipelineDefinitionForExecution`:
//! what updating a pipeline changes, which VERSION of a definition a read or a run resolves
//! to, and what an execution of it keeps.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, on the
//! harness `inference_deployment_lifecycle` declares.
//!
//! The RULES under test, each asserted over a TABLE of inputs rather than one call:
//!
//! * an update replaces exactly the members the request names, leaves the ones it does not
//!   as the pipeline holds them, and mints a new pipeline VERSION where — and only where —
//!   it supplies a definition, answering that version's id;
//! * a read or a run that names a version id reads the definition THAT version carries, a
//!   version id the pipeline does not hold is the modelled `ResourceNotFound`, and one that
//!   names none reads the latest;
//! * an execution keeps the definition it was started from: that is what
//!   `DescribePipelineDefinitionForExecution` answers, however the pipeline is updated
//!   afterwards, and the steps and parameters the run reports come from the same snapshot;
//! * the version aliases a call assigns belong to the version that call minted, so an alias
//!   resolves a read and a run to that one version and an older version keeps its own;
//! * a pipeline holds at most this emulator's own bound of versions
//!   (`state::PIPELINE_VERSIONS_PER_PIPELINE`), and an update past it mints none;
//! * an update of a name nothing holds, and a definition read for an execution nothing
//!   started, are the modelled `ResourceNotFound`, while a definition only Amazon S3 holds
//!   is answered 501 rather than stored unread.

use serde_json::{json, Value};
use service_com_amazonaws_sagemaker_sagemaker::state;

use crate::inference_deployment_lifecycle::{error_code, str_field, Emulator, ACCOUNT};
use crate::pipeline_lifecycle::{create_body, definition, step, token, DEFINITION_VERSION};

/// The role every pipeline below is registered around.
fn role() -> String {
    format!("arn:aws:iam::{ACCOUNT}:role/service-role/pipeline-role")
}

/// A pipeline definition declaring the parameter `parameter` and the one step `step_name`,
/// so two versions of one pipeline are told apart by the parameter a run of each carries.
fn versioned_definition(parameter: &str, step_name: &str) -> String {
    json!({
        "Version": DEFINITION_VERSION,
        "Metadata": {},
        "Parameters": [{ "Name": parameter, "Type": "String", "DefaultValue": "declared" }],
        "Steps": [step(step_name, &[])],
    })
    .to_string()
}

/// The names of the parameters `ListPipelineParametersForExecution` reports for a run.
async fn run_parameters(emulator: &Emulator, case: &str, execution_arn: &str) -> Vec<String> {
    let listed = emulator
        .ok(
            "ListPipelineParametersForExecution",
            &json!({ "PipelineExecutionArn": execution_arn }),
        )
        .await;
    listed
        .get("PipelineParameters")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected a parameter list, got {listed}"))
        .iter()
        .map(|parameter| str_field(parameter, "Name"))
        .collect()
}

/// `DescribePipeline` for `name`, with `extra` naming the version to read where a case
/// names one.
pub(crate) async fn described(emulator: &Emulator, name: &str, extra: Value) -> (u16, Value) {
    let mut body = json!({ "PipelineName": name });
    for (member, value) in extra.as_object().expect("a JSON object of extra members") {
        body[member] = value.clone();
    }
    emulator.call("DescribePipeline", &body).await
}

/// Register the pipeline `name` carrying `steps`.
async fn given_pipeline(emulator: &Emulator, name: &str, steps: Value) -> String {
    let first = definition(steps);
    emulator
        .ok(
            "CreatePipeline",
            &create_body(name, &first, &token(&format!("create{name}"))),
        )
        .await;
    first
}

/// RULE: an update replaces the members it names and mints a new version only where it
/// supplies a definition; each version then resolves to the definition it was minted with,
/// and a version id the pipeline does not hold is refused `ResourceNotFound`.
#[tokio::test]
async fn an_update_mints_a_version_for_the_definition_it_supplies() {
    let emulator = Emulator::new();
    let first = given_pipeline(&emulator, "versioned", json!([step("First", &[])])).await;

    // The create mints the pipeline's first version, which is the one a read that names no
    // version resolves to.
    let (_, created) = described(&emulator, "versioned", json!({})).await;
    assert_eq!(
        str_field(&created, "PipelineDefinition"),
        first,
        "case \"created\": the pipeline carries the definition it was created with, got \
         {created}"
    );

    // Rows differ along what the update supplies: another definition, members beside the
    // definition, and nothing but the name.
    let second = definition(json!([step("Second", &[])]));
    let third = definition(json!([step("Third", &[]), step("Fourth", &["Third"])]));
    /// One case: what the update sends beside `PipelineName`, the version id it must
    /// answer, and the definition the pipeline then reads as its latest.
    type Row = (&'static str, Value, i64, String);
    let rows: Vec<Row> = vec![
        (
            "a second definition",
            json!({ "PipelineDefinition": second.clone() }),
            2,
            second.clone(),
        ),
        (
            "members beside the definition",
            json!({
                "PipelineDefinition": third.clone(),
                "PipelineDescription": "the third version",
                "PipelineDisplayName": "VersionedPipeline",
            }),
            3,
            third.clone(),
        ),
        (
            // No definition, so no version: "the display name of the pipeline" changes and
            // the versions the pipeline holds are left as they were.
            "no definition at all",
            json!({ "PipelineDisplayName": "RenamedPipeline" }),
            3,
            third.clone(),
        ),
    ];

    for (case, update, expected_version, expected_definition) in rows {
        let mut body = json!({ "PipelineName": "versioned" });
        for (member, value) in update.as_object().expect("a JSON object of members") {
            body[member] = value.clone();
        }
        let answered = emulator.ok("UpdatePipeline", &body).await;
        assert_eq!(
            answered.get("PipelineVersionId").and_then(Value::as_i64),
            Some(expected_version),
            "case {case:?}: expected version {expected_version}, got {answered}"
        );
        assert_eq!(
            str_field(&answered, "PipelineArn"),
            format!("arn:aws:sagemaker:us-east-1:{ACCOUNT}:pipeline/versioned"),
            "case {case:?}: the update answers the pipeline's own ARN, got {answered}"
        );
        let (_, read) = described(&emulator, "versioned", json!({})).await;
        assert_eq!(
            str_field(&read, "PipelineDefinition"),
            expected_definition,
            "case {case:?}: a read that names no version reads the latest, got {read}"
        );
    }

    // The pipeline's own members are what the updates left: the display name the last update
    // set, and the description the one before it set — a member no update named is not
    // cleared.
    let (_, read) = described(&emulator, "versioned", json!({})).await;
    assert_eq!(
        (
            str_field(&read, "PipelineDisplayName"),
            str_field(&read, "PipelineDescription"),
            str_field(&read, "RoleArn"),
        ),
        (
            "RenamedPipeline".to_string(),
            "the third version".to_string(),
            role(),
        ),
        "case \"members\": an update replaces what it names and leaves the rest, got {read}"
    );

    // Each version resolves to the definition it was minted with, and one the pipeline does
    // not hold resolves to nothing.
    let versions: Vec<(&str, i64, Option<&String>)> = vec![
        ("the first version", 1, Some(&first)),
        ("the second version", 2, Some(&second)),
        ("the latest version", 3, Some(&third)),
        ("a version nothing minted", 4, None),
        ("a version far past the latest", 99, None),
    ];
    for (case, version, expected) in versions {
        let (status, read) =
            described(&emulator, "versioned", json!({ "PipelineVersionId": version })).await;
        match expected {
            Some(expected) => assert_eq!(
                (status, str_field(&read, "PipelineDefinition")),
                (200, expected.clone()),
                "case {case:?}: the version reads the definition it was minted with, got \
                 {status} with {read}"
            ),
            None => assert_eq!(
                (status, error_code(&read).as_str()),
                (400, "ResourceNotFound"),
                "case {case:?}: expected 400 ResourceNotFound, got {status} with {read}"
            ),
        }
    }
}

/// RULE: an execution keeps the definition it was started from — which is what
/// `DescribePipelineDefinitionForExecution` answers, and what the parameters the run reports
/// come from — however the pipeline is updated afterwards.
#[tokio::test]
async fn an_execution_keeps_the_definition_it_started_with() {
    let emulator = Emulator::new();
    let first = versioned_definition("Alpha", "First");
    emulator
        .ok(
            "CreatePipeline",
            &create_body("keepsdefinition", &first, &token("create-keeps")),
        )
        .await;
    let started = emulator
        .ok(
            "StartPipelineExecution",
            &json!({
                "PipelineName": "keepsdefinition",
                "ClientRequestToken": token("run-first"),
            }),
        )
        .await;
    let first_run = str_field(&started, "PipelineExecutionArn");

    // Rows differ along how many updates have landed since that run started: none, one, and
    // two — the definition the run answers is the same one each time.
    let second = versioned_definition("Beta", "Second");
    let third = versioned_definition("Gamma", "Third");
    let rows: Vec<(&str, Option<&String>)> = vec![
        ("before any update", None),
        ("after one update", Some(&second)),
        ("after a second update", Some(&third)),
    ];
    for (case, update) in rows {
        if let Some(update) = update {
            emulator
                .ok(
                    "UpdatePipeline",
                    &json!({
                        "PipelineName": "keepsdefinition",
                        "PipelineDefinition": update,
                    }),
                )
                .await;
        }
        let read = emulator
            .ok(
                "DescribePipelineDefinitionForExecution",
                &json!({ "PipelineExecutionArn": first_run }),
            )
            .await;
        assert_eq!(
            str_field(&read, "PipelineDefinition"),
            first,
            "case {case:?}: the run answers the definition it started with, got {read}"
        );
        assert!(
            read.get("CreationTime").is_some(),
            "case {case:?}: the answer carries the pipeline's creation time, got {read}"
        );
        // The parameters the run carries are the ones THAT definition declares, so a later
        // version's parameters are not reported for a run started before it.
        assert_eq!(
            run_parameters(&emulator, case, &first_run).await,
            vec!["Alpha".to_string()],
            "case {case:?}: the run reports the parameters of the definition it started with"
        );
    }

    // A run started AFTER the updates performs the version that is latest then, so the two
    // runs of one pipeline answer different definitions.
    let later = emulator
        .ok(
            "StartPipelineExecution",
            &json!({
                "PipelineName": "keepsdefinition",
                "ClientRequestToken": token("run-later"),
            }),
        )
        .await;
    let later_run = str_field(&later, "PipelineExecutionArn");
    let read = emulator
        .ok(
            "DescribePipelineDefinitionForExecution",
            &json!({ "PipelineExecutionArn": later_run }),
        )
        .await;
    assert_eq!(
        str_field(&read, "PipelineDefinition"),
        third,
        "case \"a later run\": it started from the version latest when it started, got {read}"
    );
    assert_eq!(
        run_parameters(&emulator, "a later run", &later_run).await,
        vec!["Gamma".to_string()],
        "case \"a later run\": it carries the latest version's parameters"
    );

    // A run may name an OLDER version, and then keeps that version's definition.
    let pinned = emulator
        .ok(
            "StartPipelineExecution",
            &json!({
                "PipelineName": "keepsdefinition",
                "PipelineVersionId": 1,
                "ClientRequestToken": token("run-pinned"),
            }),
        )
        .await;
    let read = emulator
        .ok(
            "DescribePipelineDefinitionForExecution",
            &json!({ "PipelineExecutionArn": str_field(&pinned, "PipelineExecutionArn") }),
        )
        .await;
    assert_eq!(
        str_field(&read, "PipelineDefinition"),
        first,
        "case \"a pinned run\": it started from the version it named, got {read}"
    );
}

/// RULE: the version aliases an update assigns belong to the version it minted, so an older
/// version keeps the aliases it was minted with, and an alias resolves a read and a run to
/// the one version it is assigned to.
#[tokio::test]
async fn an_alias_belongs_to_the_version_the_call_that_assigned_it_minted() {
    let emulator = Emulator::new();
    let first = versioned_definition("Alpha", "First");
    let mut created = create_body("aliased", &first, &token("create-aliased"));
    created["PipelineVersionAliases"] = json!(["released"]);
    emulator.ok("CreatePipeline", &created).await;

    let second = versioned_definition("Beta", "Second");
    emulator
        .ok(
            "UpdatePipeline",
            &json!({
                "PipelineName": "aliased",
                "PipelineDefinition": second.clone(),
                "PipelineVersionAliases": ["candidate", "latest"],
            }),
        )
        .await;

    // Rows differ along which alias is named and which version it is assigned to, and span
    // the alias the create assigned, both aliases the update assigned, and one nothing did.
    let rows: Vec<(&str, &str, Option<&String>)> = vec![
        ("the alias the create assigned", "released", Some(&first)),
        ("an alias the update assigned", "candidate", Some(&second)),
        ("the update's other alias", "latest", Some(&second)),
        ("an alias nothing assigned", "retired", None),
    ];
    for (case, alias, expected) in rows {
        let (status, read) =
            described(&emulator, "aliased", json!({ "PipelineVersionAlias": alias })).await;
        match expected {
            Some(expected) => assert_eq!(
                (status, str_field(&read, "PipelineDefinition")),
                (200, expected.clone()),
                "case {case:?}: the alias reads its own version, got {status} with {read}"
            ),
            None => assert_eq!(
                (status, error_code(&read).as_str()),
                (400, "ResourceNotFound"),
                "case {case:?}: expected 400 ResourceNotFound, got {status} with {read}"
            ),
        }
    }

    // Each version reports the aliases it holds, and no version reports another's.
    for (case, version, expected) in [
        ("the first version", 1, json!(["released"])),
        ("the second version", 2, json!(["candidate", "latest"])),
    ] {
        let (_, read) = described(&emulator, "aliased", json!({ "PipelineVersionId": version })).await;
        assert_eq!(
            read.get("PipelineVersionAliases"),
            Some(&expected),
            "case {case:?}: expected the aliases {expected}, got {read}"
        );
    }

    // A run may name the version by alias, and then performs that version.
    let started = emulator
        .ok(
            "StartPipelineExecution",
            &json!({
                "PipelineName": "aliased",
                "PipelineVersionAlias": "released",
                "ClientRequestToken": token("run-aliased"),
            }),
        )
        .await;
    let read = emulator
        .ok(
            "DescribePipelineDefinitionForExecution",
            &json!({ "PipelineExecutionArn": str_field(&started, "PipelineExecutionArn") }),
        )
        .await;
    assert_eq!(
        str_field(&read, "PipelineDefinition"),
        first,
        "case \"a run named by alias\": it started from that alias's version, got {read}"
    );
}

/// RULE: a pipeline holds at most the versions this emulator's own bound allows
/// (`state::PIPELINE_VERSIONS_PER_PIPELINE`, which keeps a caller updating one pipeline from
/// growing the store without end), and an update past it mints none and changes nothing.
#[tokio::test]
async fn an_update_mints_no_version_past_the_bound_a_pipeline_holds() {
    let emulator = Emulator::new();
    let bound = state::PIPELINE_VERSIONS_PER_PIPELINE;
    let first = versioned_definition("Alpha", "First");
    emulator
        .ok(
            "CreatePipeline",
            &create_body("bounded", &first, &token("create-bounded")),
        )
        .await;

    // The create minted the first version, so the updates below fill the rest of the bound.
    let definition_of = |version: usize| versioned_definition("Alpha", &format!("Step{version}"));
    for version in 2..=bound {
        let answered = emulator
            .ok(
                "UpdatePipeline",
                &json!({
                    "PipelineName": "bounded",
                    "PipelineDefinition": definition_of(version),
                }),
            )
            .await;
        assert_eq!(
            answered.get("PipelineVersionId").and_then(Value::as_i64),
            Some(version as i64),
            "case \"filling the bound\": version {version} is the one minted, got {answered}"
        );
    }

    // Rows differ along what the update past the bound supplies: a definition, which would
    // mint a version, and members beside it, which mint none and are still applied.
    let past = definition_of(bound + 1);
    let (status, refused) = emulator
        .call(
            "UpdatePipeline",
            &json!({ "PipelineName": "bounded", "PipelineDefinition": past }),
        )
        .await;
    assert_eq!(
        (status, error_code(&refused).as_str()),
        (400, "ValidationException"),
        "case \"past the bound\": expected 400 ValidationException, got {status} with {refused}"
    );
    let answered = emulator
        .ok(
            "UpdatePipeline",
            &json!({ "PipelineName": "bounded", "PipelineDisplayName": "StillUpdatable" }),
        )
        .await;
    assert_eq!(
        answered.get("PipelineVersionId").and_then(Value::as_i64),
        Some(bound as i64),
        "case \"no definition at the bound\": an update that mints no version is served, got \
         {answered}"
    );

    // The pipeline still holds exactly the bound's worth of versions: the refused update
    // minted none.
    let (status, absent) =
        described(&emulator, "bounded", json!({ "PipelineVersionId": bound + 1 })).await;
    assert_eq!(
        (status, error_code(&absent).as_str()),
        (400, "ResourceNotFound"),
        "case \"no version past the bound\": got {status} with {absent}"
    );
    let (status, held) = described(&emulator, "bounded", json!({ "PipelineVersionId": bound })).await;
    assert_eq!(
        (status, str_field(&held, "PipelineDefinition")),
        (200, definition_of(bound)),
        "case \"the last version held\": it keeps what minted it, got {status} with {held}"
    );
}

/// RULE: an update of a pipeline nothing holds, a definition read for an execution nothing
/// started, and a definition no pipeline could run are each refused, and nothing is stored.
#[tokio::test]
async fn an_update_resolves_its_pipeline_and_its_definition() {
    let emulator = Emulator::new();
    let first = given_pipeline(&emulator, "refuses", json!([step("First", &[])])).await;

    // Rows differ along what the request names: a pipeline nobody created, a definition
    // whose step graph does not resolve, both definition members at once, and neither.
    let rows: Vec<(&str, &str, Value, u16, &str)> = vec![
        (
            "a pipeline nothing holds",
            "UpdatePipeline",
            json!({
                "PipelineName": "nopipeline",
                "PipelineDefinition": definition(json!([step("First", &[])])),
            }),
            400,
            "ResourceNotFound",
        ),
        (
            "a definition depending on a step it does not declare",
            "UpdatePipeline",
            json!({
                "PipelineName": "refuses",
                "PipelineDefinition": definition(json!([step("Second", &["Absent"])])),
            }),
            400,
            "ValidationException",
        ),
        (
            "a definition that declares no step at all",
            "UpdatePipeline",
            json!({
                "PipelineName": "refuses",
                "PipelineDefinition": definition(json!([])),
            }),
            400,
            "ValidationException",
        ),
        (
            "both definition members at once",
            "UpdatePipeline",
            json!({
                "PipelineName": "refuses",
                "PipelineDefinition": definition(json!([step("Second", &[])])),
                "PipelineDefinitionS3Location": {
                    "Bucket": "a-bucket",
                    "ObjectKey": "a-definition.json",
                },
            }),
            400,
            "ValidationException",
        ),
        (
            // Retrieving the definition from Amazon S3 is not written yet, and a 200 would
            // mint a version whose definition nothing read.
            "a definition only Amazon S3 holds",
            "UpdatePipeline",
            json!({
                "PipelineName": "refuses",
                "PipelineDefinitionS3Location": {
                    "Bucket": "a-bucket",
                    "ObjectKey": "a-definition.json",
                },
            }),
            501,
            "NotImplemented",
        ),
        (
            "an execution nothing started",
            "DescribePipelineDefinitionForExecution",
            json!({
                "PipelineExecutionArn":
                    format!("arn:aws:sagemaker:us-east-1:{ACCOUNT}:pipeline/refuses/execution/0123456789ab"),
            }),
            400,
            "ResourceNotFound",
        ),
        (
            "an execution of a pipeline nobody created",
            "DescribePipelineDefinitionForExecution",
            json!({
                "PipelineExecutionArn":
                    format!("arn:aws:sagemaker:us-east-1:{ACCOUNT}:pipeline/nopipeline/execution/0123456789ab"),
            }),
            400,
            "ResourceNotFound",
        ),
    ];

    for (case, operation, body, expected_status, expected_code) in rows {
        let (status, answered) = emulator.call(operation, &body).await;
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (expected_status, expected_code),
            "case {case:?}: expected {expected_status} {expected_code}, got {status} with \
             {answered}"
        );
    }

    // Nothing a refused update sent was stored: the pipeline still holds the one version its
    // create minted.
    let (_, read) = described(&emulator, "refuses", json!({})).await;
    assert_eq!(
        str_field(&read, "PipelineDefinition"),
        first,
        "case \"left as it was\": a refused update changes nothing, got {read}"
    );
    let (status, absent) = described(&emulator, "refuses", json!({ "PipelineVersionId": 2 })).await;
    assert_eq!(
        (status, error_code(&absent).as_str()),
        (400, "ResourceNotFound"),
        "case \"no second version\": a refused update mints none, got {status} with {absent}"
    );
}
