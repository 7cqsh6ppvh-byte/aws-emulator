// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the DIAGNOSTIC an answer-recording request gets when its
//! per-choice updates speak about choices the same request's selection already marks as
//! selected.
//!
//! The rule pinned here: when a request records an answer and its `ChoiceUpdates` names
//! choices its own `SelectedChoices` already marks as selected, the refusal's one `Fields`
//! entry names `ChoiceUpdates` and states, as its only variable part, the ids of EXACTLY
//! those choices — bracketed, comma separated, in the selection's own order — so a caller
//! can drop them and retry. The envelope (`400 ValidationException`, `Reason`
//! `FIELD_VALIDATION_FAILED`, the class sentence in `Message`) is the shared one
//! `super::workload_harness::assert_fields_failed` pins, and the refusal itself — a request
//! may record only one answer per choice — is pinned over its own table in
//! `super::answer_refusal_rules`.
//!
//! Rows vary what the rule generalises over: how many choices overlap (one, two, three,
//! every choice the question offers), where in the selection they sit, how many choices of
//! each member do NOT overlap, which `ChoiceStatus` the updates carry, and the question
//! whose choices they are. Both operations that record an answer are driven, because they
//! record one from the same members.
//!
//! Requests go through the real `MultiServiceRouter`, so routing, restJson1
//! (de)serialization, the boundary walk and the handlers all run as they do in production.
//! The HTTP client and the request builders are the shared `super::workload_harness`.

use serde_json::{json, Map, Value};

use super::workload_harness::{
    assert_fields_failed, created_id, encode_path_segment, minimal_create, review_template, Answer,
    Client,
};

use service_com_amazonaws_wellarchitected_wellarchitectedapiservicelambda::state;

/// The alias of the AWS-official lens the resources here review.
const FRAMEWORK_LENS: &str = "wellarchitected";

/// The member a refused per-choice update is reported under, as the API spells it
/// (`UpdateAnswerInput$ChoiceUpdates`).
const CHOICE_UPDATES: &str = "ChoiceUpdates";

/// The questions driven here, chosen to differ in HOW MANY best practices they ask about, so
/// "every choice" is a different selection for each. The ids are the framework lens's own
/// (`state::FRAMEWORK_LENS_QUESTIONS`), checked in each test so a row names a question the
/// lens really asks.
const QUESTIONS: [&str; 3] = ["organization-priorities", "identities", "region-selection"];

/// The `ChoiceStatus` values a `ChoiceUpdate` may record, and the `ChoiceReason` one of them
/// may carry (`smithy_query(query="shape", shape="ChoiceStatus,ChoiceReason")`).
const STATUSES: [&str; 3] = ["SELECTED", "UNSELECTED", "NOT_APPLICABLE"];
const OUT_OF_SCOPE: &str = "OUT_OF_SCOPE";

/// `UpdateAnswer`: `PATCH /workloads/{WorkloadId}/lensReviews/{LensAlias}/answers/{QuestionId}`.
async fn update_answer(
    client: &Client,
    workload_id: &str,
    question_id: &str,
    body: Value,
) -> Answer {
    client
        .send(
            "PATCH",
            &format!(
                "/workloads/{}/lensReviews/{}/answers/{}",
                encode_path_segment(workload_id),
                encode_path_segment(FRAMEWORK_LENS),
                encode_path_segment(question_id)
            ),
            Some(body),
        )
        .await
}

/// `GetAnswer`: the same path read with `GET`.
async fn get_answer(client: &Client, workload_id: &str, question_id: &str) -> Answer {
    client
        .send(
            "GET",
            &format!(
                "/workloads/{}/lensReviews/{}/answers/{}",
                encode_path_segment(workload_id),
                encode_path_segment(FRAMEWORK_LENS),
                encode_path_segment(question_id)
            ),
            None,
        )
        .await
}

/// A workload reviewing exactly `FRAMEWORK_LENS`, and its `WorkloadId`.
async fn framework_workload(client: &Client, name: &str) -> String {
    let mut request = minimal_create(name, &format!("tok-{name}"));
    request["Lenses"] = json!([FRAMEWORK_LENS]);
    created_id(&client.create(request).await, name)
}

/// Every `ChoiceId` the answer's own catalog publishes, in the lens's order — the one place a
/// client discovers them (`Answer$Choices`), so a row states the question and not its wire
/// ids.
fn catalog(answer: &Answer) -> Vec<String> {
    answer
        .body
        .get("Answer")
        .and_then(|value| value.get("Choices"))
        .and_then(Value::as_array)
        .map(|choices| {
            choices
                .iter()
                .map(|choice| {
                    choice
                        .get("ChoiceId")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The finding the rule requires: fixed text over the ids of exactly the overlapping
/// choices, in the order the request's selection names them.
fn already_selected_finding(choice_ids: &[&str]) -> String {
    format!(
        "contains choices that are already marked as selected: [{}].",
        choice_ids.join(", ")
    )
}

/// A `ChoiceUpdates` map carrying one entry per id, each with `status` (and, where the
/// status admits one, a `ChoiceReason`).
fn updates_of(choice_ids: &[&str], status: &str) -> Value {
    let mut map = Map::new();
    for choice_id in choice_ids {
        let mut update = json!({ "Status": status });
        if status == "NOT_APPLICABLE" {
            update["Reason"] = json!(OUT_OF_SCOPE);
        }
        map.insert((*choice_id).to_string(), update);
    }
    Value::Object(map)
}

/// One row of the table: the selection the request sends, the choices its updates speak
/// about, and the ids the finding must state — the overlap, in the selection's order.
struct Row {
    case: String,
    selected: Vec<String>,
    updated: Vec<String>,
    status: &'static str,
}

impl Row {
    /// The body the row sends.
    fn body(&self) -> Value {
        let updated: Vec<&str> = self.updated.iter().map(String::as_str).collect();
        json!({
            "SelectedChoices": self.selected.clone(),
            CHOICE_UPDATES: updates_of(&updated, self.status),
        })
    }

    /// The ids the finding must state: the choices the selection marks as selected that the
    /// updates also speak about, in the selection's own order.
    fn expected_ids(&self) -> Vec<&str> {
        self.selected
            .iter()
            .map(String::as_str)
            .filter(|choice_id| self.updated.iter().any(|updated| updated == choice_id))
            .collect()
    }
}

/// The rows for one question's choice catalog: the overlap's size and position, how much of
/// each member does not overlap, and the status the updates carry are all varied.
fn rows_for(question_id: &str, offered: &[String]) -> Vec<Row> {
    let id = |index: usize| offered[index].clone();
    let last = offered.len() - 1;
    let mut rows = vec![
        // One choice in both members, and nothing else in either.
        Row {
            case: format!("{question_id}/one-choice-in-both"),
            selected: vec![id(0)],
            updated: vec![id(0)],
            status: STATUSES[0],
        },
        // The overlap is the LAST entry of the selection, beside entries that do not
        // overlap: only the overlapping id is stated.
        Row {
            case: format!("{question_id}/the-overlap-last-in-the-selection"),
            selected: vec![id(0), id(1)],
            updated: vec![id(1)],
            status: STATUSES[0],
        },
        // The overlap is the FIRST entry of the selection, and the updates also speak about
        // a choice the selection does not name: that choice is not stated.
        Row {
            case: format!("{question_id}/the-overlap-first-with-an-update-beside-it"),
            selected: vec![id(0), id(last)],
            updated: vec![id(0), id(1)],
            status: STATUSES[2],
        },
        // Two overlapping choices: both stated, in the selection's order, which here is the
        // REVERSE of the question's catalog order.
        Row {
            case: format!("{question_id}/two-choices-in-the-selection-order"),
            selected: vec![id(1), id(0)],
            updated: vec![id(0), id(1)],
            status: STATUSES[1],
        },
        // Every choice the question offers, in both members: every id is stated.
        Row {
            case: format!("{question_id}/every-choice-in-both"),
            selected: offered.to_vec(),
            updated: offered.to_vec(),
            status: STATUSES[0],
        },
    ];
    // Three overlapping choices among a wider selection, where the question offers enough
    // of them.
    if offered.len() >= 4 {
        rows.push(Row {
            case: format!("{question_id}/three-choices-among-a-wider-selection"),
            selected: vec![id(3), id(2), id(1), id(0)],
            updated: vec![id(1), id(2), id(3)],
            status: STATUSES[2],
        });
    }
    rows
}

/// The rule for `UpdateAnswer`, over the whole table.
#[tokio::test]
async fn update_answer_states_the_already_selected_choice_ids() {
    let client = Client::new();
    let workload_id = framework_workload(&client, "already-selected-updates-host").await;

    for question_id in QUESTIONS {
        assert!(
            state::lens_question(state::FRAMEWORK_LENS_ALIAS, question_id).is_some(),
            "case {question_id:?}: the framework lens must ask this question"
        );
        let offered = catalog(&get_answer(&client, &workload_id, question_id).await);
        assert!(
            offered.len() >= 2,
            "case {question_id:?}: the question must offer at least two choices, got {offered:?}"
        );

        for row in rows_for(question_id, &offered) {
            let refused = update_answer(&client, &workload_id, question_id, row.body()).await;
            let expected = row.expected_ids();
            assert!(
                !expected.is_empty(),
                "case {:?}: the row must overlap at least one choice, got {expected:?}",
                row.case
            );
            assert_fields_failed(
                &row.case,
                &refused,
                CHOICE_UPDATES,
                &already_selected_finding(&expected),
            );
        }
    }
}

/// The same rule for the sibling operation: `UpdateReviewTemplateAnswer` records an answer
/// from the same members, so it states the same ids the same way.
#[tokio::test]
async fn a_review_template_answer_states_the_already_selected_choice_ids() {
    let client = Client::new();
    let template_arn =
        review_template(&client, "already-selected-updates-template", &[FRAMEWORK_LENS]).await;
    let question_id = QUESTIONS[1];
    let offered = catalog(
        &client
            .get_review_template_answer(&template_arn, FRAMEWORK_LENS, question_id)
            .await,
    );
    assert!(
        offered.len() >= 2,
        "the question must offer at least two choices, got {offered:?}"
    );

    for row in rows_for(question_id, &offered) {
        let refused = client
            .update_review_template_answer(&template_arn, FRAMEWORK_LENS, question_id, row.body())
            .await;
        assert_fields_failed(
            &row.case,
            &refused,
            CHOICE_UPDATES,
            &already_selected_finding(&row.expected_ids()),
        );
    }
}

/// The other side of the rule, so what the rows above are refused for is the OVERLAP and not
/// the two members being used together: a request whose updates speak only about choices its
/// selection does not name is served, and records both members.
#[tokio::test]
async fn updates_of_choices_the_selection_does_not_name_are_served() {
    let client = Client::new();
    let workload_id = framework_workload(&client, "disjoint-choice-members-host").await;

    for question_id in QUESTIONS {
        let offered = catalog(&get_answer(&client, &workload_id, question_id).await);
        assert!(
            offered.len() >= 2,
            "case {question_id:?}: the question must offer at least two choices, got {offered:?}"
        );
        let selection = vec![offered[0].clone()];
        let updated: Vec<&str> = offered[1..].iter().map(String::as_str).collect();

        for status in STATUSES {
            let case = format!("{question_id}/{status}");
            let written = update_answer(
                &client,
                &workload_id,
                question_id,
                json!({
                    "SelectedChoices": selection.clone(),
                    CHOICE_UPDATES: updates_of(&updated, status),
                }),
            )
            .await;
            assert_eq!(
                written.status, 200,
                "case {case:?}: disjoint members must be served, got {written:?}"
            );

            // The write landed: the choice the selection names is in place, and so is every
            // choice an update marked as selected.
            let read = get_answer(&client, &workload_id, question_id).await;
            let mut in_place: Vec<String> = read
                .body
                .get("Answer")
                .and_then(|answer| answer.get("SelectedChoices"))
                .and_then(Value::as_array)
                .map(|ids| {
                    ids.iter()
                        .map(|id| id.as_str().unwrap_or_default().to_string())
                        .collect()
                })
                .unwrap_or_default();
            let mut expected: Vec<String> = selection.clone();
            if status == "SELECTED" {
                expected.extend(updated.iter().map(|id| (*id).to_string()));
            }
            in_place.sort();
            expected.sort();
            assert_eq!(
                in_place, expected,
                "case {case:?}: the choices in place must be the ones the request recorded, \
                 got {read:?}"
            );
        }
    }
}
