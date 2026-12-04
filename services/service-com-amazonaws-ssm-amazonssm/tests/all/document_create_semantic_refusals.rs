// SPDX-License-Identifier: CC0-1.0

//! The SEMANTIC validation `CreateDocument` applies to a body and to a `Requires` list,
//! beyond the shape constraints the model declares.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.CreateDocument` and an `awsJson1_1` body — and the documents the
//! creates that ARE admitted mint are read back through `DescribeDocument`, so what is
//! asserted is what a client sees.
//!
//! The two rules under test:
//!
//! 1. An `aws:loop` step decides whether another iteration runs in exactly ONE of the two
//!    forms the action takes: a `LoopCondition` it iterates while, bounded by the
//!    `MaxIterations` that says how often the condition may be re-read, or the
//!    `Iterators`/`IteratorDataType` pair it iterates over. A body declaring the condition
//!    beside either member of the iterator form, or declaring neither form completely,
//!    declares no iteration the action runs: the create is refused `InvalidDocumentContent`
//!    naming the step, and no document is minted for it.
//! 2. A `Requires` entry resolves the document it names by version NUMBER
//!    (`DocumentRequires$Version`); the artefact version NAME a document version carries
//!    (`DocumentRequires$VersionName`) is no form a requirement is resolved by, so a create
//!    stating one is refused `ValidationException` naming the type of the document that
//!    carried it (`crate::state::version_name_under_requires_unsupported`, which this suite
//!    is the wire half of).

use serde_json::{json, Value};

use crate::parameter_store::{call, error_code, error_message, router};

/// One body step that does nothing but take an instant: an `aws:sleep` of no span at all.
fn tick(name: &str) -> Value {
    json!({"name": name, "action": "aws:sleep", "inputs": {"Duration": "PT0S"}})
}

/// A runbook whose one top-level step is a loop named `step_name` over one body step, with
/// the loop inputs `inputs` declares beside its `Steps`.
fn loop_runbook(step_name: &str, inputs: Value) -> String {
    let mut loop_inputs = inputs.as_object().cloned().unwrap_or_default();
    loop_inputs.insert("Steps".to_string(), json!([tick("inner")]));
    json!({
        "schemaVersion": "0.3",
        "mainSteps": [{
            "name": step_name,
            "action": "aws:loop",
            "inputs": Value::Object(loop_inputs),
        }],
    })
    .to_string()
}

/// A runbook whose top-level step is a loop over a body that is ITSELF a loop, so the rule is
/// asserted at a nesting depth the content reaches rather than only at the top.
fn nested_loop_runbook(inner_name: &str, inner_inputs: Value) -> String {
    let mut inner = inner_inputs.as_object().cloned().unwrap_or_default();
    inner.insert("Steps".to_string(), json!([tick("innermost")]));
    json!({
        "schemaVersion": "0.3",
        "mainSteps": [{
            "name": "outer",
            "action": "aws:loop",
            "inputs": {
                "Iterators": ["alpha"],
                "Steps": [{
                    "name": inner_name,
                    "action": "aws:loop",
                    "inputs": Value::Object(inner),
                }],
            },
        }],
    })
    .to_string()
}

/// A condition stated in the grammar a loop's own `LoopCondition` takes.
fn condition() -> Value {
    json!({"Variable": "{{ inner.Status }}", "StringEquals": "Success"})
}

/// RULE 1: a loop declares its iteration source one way, and a body declaring both ways at
/// once is refused when the document is created.
///
/// The rows differ along WHICH member of the iterator form stands beside the condition
/// (`Iterators`, `IteratorDataType`, both), whether the step also bounds its count, the
/// step's own NAME — which the refusal quotes — and the DEPTH the offending step sits at.
#[tokio::test]
async fn a_loop_declaring_both_iteration_forms_is_refused_at_creation() {
    let router = router();

    // (case, the step the refusal names, the content submitted)
    let rows: Vec<(&str, &str, String)> = vec![
        (
            "a condition beside the values it would iterate over",
            "cycle",
            loop_runbook(
                "cycle",
                json!({"Iterators": ["alpha"], "LoopCondition": condition()}),
            ),
        ),
        (
            "a condition beside the type those values are read as",
            "cycle",
            loop_runbook(
                "cycle",
                json!({"IteratorDataType": "String", "LoopCondition": condition()}),
            ),
        ),
        (
            "a condition beside both members of the iterator form",
            "cycle",
            loop_runbook(
                "cycle",
                json!({
                    "Iterators": ["alpha", "beta"],
                    "IteratorDataType": "String",
                    "LoopCondition": condition(),
                }),
            ),
        ),
        (
            "both forms on a step that also bounds its iteration count",
            "cycle",
            loop_runbook(
                "cycle",
                json!({
                    "Iterators": ["alpha"],
                    "LoopCondition": condition(),
                    "MaxIterations": 10,
                }),
            ),
        ),
        (
            "both forms on a step whose name is the caller's own",
            "walk-the-estate",
            loop_runbook(
                "walk-the-estate",
                json!({"Iterators": ["alpha"], "LoopCondition": condition()}),
            ),
        ),
        (
            "both forms on a loop nested inside another loop",
            "inner-cycle",
            nested_loop_runbook(
                "inner-cycle",
                json!({"Iterators": ["alpha"], "LoopCondition": condition()}),
            ),
        ),
    ];

    for (index, (case, step_name, content)) in rows.iter().enumerate() {
        let name = format!("LoopForms{index}");
        let (status, body) = call(
            &router,
            "CreateDocument",
            &json!({
                "Name": name,
                "DocumentType": "Automation",
                "Content": content,
            }),
        )
        .await;
        assert_eq!(
            (status, error_code(&body)),
            (400, "InvalidDocumentContent".to_string()),
            "case {case:?}: expected the create refused as invalid content, got {status} with \
             {body}"
        );
        assert_eq!(
            error_message(&body),
            format!(
                "In step {step_name}, inputs LoopCondition and {{Iterators, \
                 IteratorDataType}} must not be provided together."
            ),
            "case {case:?}: expected the refusal to name the step and both forms, got {body}"
        );
        // Nothing was minted for a body the service refused: the name is still free, which a
        // read of it states.
        let (read_status, read) = call(&router, "DescribeDocument", &json!({ "Name": name })).await;
        assert_eq!(
            (read_status, error_code(&read)),
            (400, "InvalidDocument".to_string()),
            "case {case:?}: a refused create mints no document, got {read_status} with {read}"
        );
    }
}

/// RULE 1, the other side: a loop declaring ONE of the two forms COMPLETELY is admitted, and
/// the document it mints is readable.
///
/// The rows differ along which form the step declares and what else it carries beside it.
#[tokio::test]
async fn a_loop_declaring_one_iteration_form_is_admitted() {
    let router = router();

    // (case, the loop inputs beside `Steps`)
    let rows: Vec<(&str, Value)> = vec![
        ("the values alone", json!({"Iterators": ["alpha"]})),
        (
            "the values and the type they are read as",
            json!({"Iterators": ["alpha"], "IteratorDataType": "String"}),
        ),
        (
            "the values bounded by a maximum",
            json!({"Iterators": ["alpha", "beta"], "MaxIterations": 2}),
        ),
        (
            "an empty list of values, which is still the iterator form",
            json!({"Iterators": []}),
        ),
        (
            "the condition and the bound on how often it is re-read",
            json!({"LoopCondition": condition(), "MaxIterations": 3}),
        ),
    ];
    for (index, (case, inputs)) in rows.iter().enumerate() {
        let name = format!("LoopOneForm{index}");
        let (status, body) = call(
            &router,
            "CreateDocument",
            &json!({
                "Name": name,
                "DocumentType": "Automation",
                "Content": loop_runbook("cycle", inputs.clone()),
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the runbook created, got {status} with {body}"
        );
        let (read_status, read) = call(&router, "DescribeDocument", &json!({ "Name": name })).await;
        assert_eq!(
            read_status, 200,
            "case {case:?}: the created runbook must read back, got {read_status} with {read}"
        );
        assert_eq!(
            read["Document"]["Name"].as_str(),
            Some(name.as_str()),
            "case {case:?}: expected the document {name} read back, got {read}"
        );
    }
}

/// RULE 1, the third side: a loop declaring NEITHER form completely is refused, and the
/// refusal names the inputs the step did declare.
///
/// The iterator form is the values to iterate over; the condition form is the condition
/// TOGETHER WITH the bound on how often it is re-read, because a condition alone names no end
/// to the iteration. The rows differ along what the step declares instead — nothing but its
/// body, a bound alone, a condition alone, the type of values it never names — and along the
/// depth the offending step sits at.
#[tokio::test]
async fn a_loop_declaring_neither_iteration_form_completely_is_refused() {
    let router = router();

    // (case, the step the refusal names, the loop inputs beside `Steps`, the inputs the
    // refusal lists)
    let rows: Vec<(&str, &str, Value, &[&str])> = vec![
        (
            "a bound with no condition to re-read",
            "cycle",
            json!({"MaxIterations": 3}),
            &["MaxIterations", "Steps"],
        ),
        (
            "a condition with no bound on how often it is re-read",
            "cycle",
            json!({"LoopCondition": condition()}),
            &["LoopCondition", "Steps"],
        ),
        (
            "the type of values the step never names",
            "cycle",
            json!({"IteratorDataType": "String"}),
            &["IteratorDataType", "Steps"],
        ),
        (
            "nothing but the body to run",
            "cycle",
            json!({}),
            &["Steps"],
        ),
        (
            "neither form on a step whose name is the caller's own",
            "walk-the-estate",
            json!({"MaxIterations": 3}),
            &["MaxIterations", "Steps"],
        ),
    ];

    for (index, (case, step_name, inputs, provided)) in rows.iter().enumerate() {
        let name = format!("LoopNoForm{index}");
        let (status, body) = call(
            &router,
            "CreateDocument",
            &json!({
                "Name": name,
                "DocumentType": "Automation",
                "Content": loop_runbook(step_name, inputs.clone()),
            }),
        )
        .await;
        assert_eq!(
            (status, error_code(&body)),
            (400, "InvalidDocumentContent".to_string()),
            "case {case:?}: expected the create refused as invalid content, got {status} with \
             {body}"
        );
        assert_eq!(
            error_message(&body),
            format!(
                "In step {step_name}, missing required input names. \
                 Required={{LoopCondition, MaxIterations}} or Iterators, Provided =[ [{}] ].",
                provided.join(", ")
            ),
            "case {case:?}: expected the refusal to name the step and the inputs it had, got \
             {body}"
        );
    }

    // The same rule inside a nested loop: the body of an admitted loop is held to it too.
    let (status, body) = call(
        &router,
        "CreateDocument",
        &json!({
            "Name": "LoopNoFormNested",
            "DocumentType": "Automation",
            "Content": nested_loop_runbook("inner-cycle", json!({"MaxIterations": 3})),
        }),
    )
    .await;
    assert_eq!(
        (status, error_code(&body)),
        (400, "InvalidDocumentContent".to_string()),
        "case \"neither form on a nested loop\": expected the create refused, got {status} with \
         {body}"
    );
    assert_eq!(
        error_message(&body),
        "In step inner-cycle, missing required input names. Required={LoopCondition, \
         MaxIterations} or Iterators, Provided =[ [MaxIterations, Steps] ].",
        "case \"neither form on a nested loop\": expected the refusal to name the nested step, \
         got {body}"
    );
}

/// RULE 2: a `Requires` entry carrying a `VersionName` is refused, whatever document type
/// carried it and wherever in the list it sits; an entry naming a version by NUMBER, or
/// naming none, is admitted.
///
/// The document types are the ones the model's `DocumentType` declares
/// (`smithy_query(query="shape", shape="DocumentType")`), so the rows span a type the
/// requirement list is documented for and one it is not, and the refusal's variable part is
/// the type the request stated. The schema the admitted rows require is created first,
/// because a requirement is ON a document and one naming nothing this endpoint holds is
/// refused about that document instead.
#[tokio::test]
async fn a_requires_entry_naming_a_version_by_name_is_refused() {
    let router = router();
    let required = "RequiresVersionNameSchema";
    let (status, created) = call(
        &router,
        "CreateDocument",
        &json!({
            "Name": required,
            "DocumentType": "ApplicationConfigurationSchema",
            "Content": r#"{"$schema":"http://json-schema.org/draft-07/schema#","type":"object"}"#,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the required schema must be created first, got {status} with {created}"
    );

    // (case, the document type, the `Requires` list, the refusal expected of it)
    let rows: Vec<(&str, &str, Value, Option<String>)> = vec![
        (
            "the one entry carries a version name",
            "ApplicationConfiguration",
            json!([{ "Name": required, "VersionName": "Release12.1" }]),
            Some(
                "VersionName under Requires is not supported for ApplicationConfiguration \
                 document."
                    .to_string(),
            ),
        ),
        (
            "a LATER entry carries a version name",
            "ApplicationConfiguration",
            json!([
                { "Name": required, "Version": "1" },
                { "Name": required, "VersionName": "2.0" },
            ]),
            Some(
                "VersionName under Requires is not supported for ApplicationConfiguration \
                 document."
                    .to_string(),
            ),
        ),
        (
            "a version name on another document type, which the sentence names",
            "ApplicationConfigurationSchema",
            json!([{ "Name": required, "VersionName": "2.0" }]),
            Some(
                "VersionName under Requires is not supported for \
                 ApplicationConfigurationSchema document."
                    .to_string(),
            ),
        ),
        (
            "a version name beside a require type",
            "ApplicationConfiguration",
            json!([{
                "Name": required,
                "RequireType": "ApplicationConfigurationSchema",
                "VersionName": "3.0",
            }]),
            Some(
                "VersionName under Requires is not supported for ApplicationConfiguration \
                 document."
                    .to_string(),
            ),
        ),
        (
            "a version name on a requirement naming a document nothing holds, which is read \
             first",
            "ApplicationConfiguration",
            json!([{ "Name": "NothingHoldsThisName", "VersionName": "4.0" }]),
            Some(
                "VersionName under Requires is not supported for ApplicationConfiguration \
                 document."
                    .to_string(),
            ),
        ),
        (
            "the version named by NUMBER, which is the form a requirement takes",
            "ApplicationConfiguration",
            json!([{ "Name": required, "Version": "1" }]),
            None,
        ),
        (
            "a selector in place of a number",
            "ApplicationConfiguration",
            json!([{ "Name": required, "Version": "$LATEST" }]),
            None,
        ),
        (
            "no version at all, which the version in force answers for",
            "ApplicationConfiguration",
            json!([{ "Name": required }]),
            None,
        ),
    ];

    for (index, (case, document_type, requires, refused)) in rows.iter().enumerate() {
        let name = format!("RequiresVersionName{index}");
        let (status, body) = call(
            &router,
            "CreateDocument",
            &json!({
                "Name": name,
                "DocumentType": document_type,
                "Content": json!({ "Application": "configuration" }).to_string(),
                "Requires": requires,
            }),
        )
        .await;
        match refused {
            Some(message) => {
                assert_eq!(
                    (status, error_code(&body)),
                    (400, "ValidationException".to_string()),
                    "case {case:?}: expected the create refused, got {status} with {body}"
                );
                assert_eq!(
                    &error_message(&body),
                    message,
                    "case {case:?}: expected the refusal to name the document type, got {body}"
                );
                let (read_status, read) =
                    call(&router, "DescribeDocument", &json!({ "Name": name })).await;
                assert_eq!(
                    (read_status, error_code(&read)),
                    (400, "InvalidDocument".to_string()),
                    "case {case:?}: a refused create mints no document, got {read_status} with \
                     {read}"
                );
            }
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the create admitted, got {status} with {body}"
                );
                let (read_status, read) =
                    call(&router, "DescribeDocument", &json!({ "Name": name })).await;
                assert_eq!(
                    read_status, 200,
                    "case {case:?}: the created document must read back, got {read_status} with \
                     {read}"
                );
                assert_eq!(
                    read["Document"]["Requires"].as_array().map(Vec::len),
                    requires.as_array().map(Vec::len),
                    "case {case:?}: expected the stored Requires list read back, got {read}"
                );
            }
        }
    }
}
