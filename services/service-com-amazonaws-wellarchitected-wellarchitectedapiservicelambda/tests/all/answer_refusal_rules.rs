// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for how this service REFUSES a request about one answer of a lens
//! review, and for what such a refusal leaves behind.
//!
//! The rules pinned here, each over a table of inputs rather than one recorded request:
//!
//! 1. A request records ONE answer per choice of the question: `SelectedChoices` states the
//!    choices in place and each `ChoiceUpdates` entry carries one choice's answer in full,
//!    so a choice named twice — repeated in the list, or carried by both members — is
//!    refused `400 ValidationException` with `Reason` `FIELD_VALIDATION_FAILED`, the class
//!    sentence in `Message` and ONE `Fields` entry naming the member that carried the
//!    repeat, by both operations that record an answer. A request naming each choice once is
//!    served, so the refusal is the repetition. How that one entry WORDS the fault, and the
//!    choice ids a per-choice update of an already-selected choice is refused with, are
//!    pinned in `super::already_selected_choice_updates`.
//! 2. A refused write records NOTHING: the answer still stands as the last ACCEPTED write
//!    left it, and the read derives `SelectedChoices` from the choices whose status is
//!    `SELECTED`, in the question's own choice order.
//! 3. A body string past its `@length` maximum is refused with the finding the layer that
//!    reads the body states, which quotes the value the request CARRIED — whole, however
//!    long it was — and states that value's own character count beside the modelled
//!    maximum.
//! 4. A `MilestoneNumber` is RESOLVED against the milestones the workload recorded, by every
//!    operation that takes one: a number no milestone of it carries is `404
//!    ResourceNotFoundException` over `MILESTONE` and the composite
//!    `<WorkloadId>.<MilestoneNumber>`, whatever the `@range` published for the member says,
//!    while the number of a recorded milestone is served.
//!
//! Requests go through the real `MultiServiceRouter`, so routing, restJson1
//! (de)serialization, the boundary walk and the handlers all run as they do in production.
//! The HTTP client and the request builders are the shared `super::workload_harness`.

use serde_json::{json, Value};

use super::workload_harness::{
    assert_fields_failed, assert_not_found, created_id, encode_path_segment, member,
    minimal_create, review_template, Answer, Client,
};

use service_com_amazonaws_wellarchitected_wellarchitectedapiservicelambda::state;

/// The alias of the AWS-official lens the workloads here review.
const FRAMEWORK_LENS: &str = "wellarchitected";

/// The modelled maximum of `UpdateAnswerInput$Notes` — `Notes` is `@length(max: 2084)`
/// (`smithy_query(query="operation", operation="UpdateAnswer")`).
const NOTES_MAX: usize = 2084;

/// The member a refused list of choices is reported under, as the API spells it
/// (`UpdateAnswerInput$SelectedChoices`), and the member a refused per-choice update is
/// reported under (`UpdateAnswerInput$ChoiceUpdates`).
const SELECTED_CHOICES: &str = "SelectedChoices";
const CHOICE_UPDATES: &str = "ChoiceUpdates";

/// The finding this service states for a list of choices naming one of them twice: fixed
/// text over the member the list arrived in, with no value from the request in it.
fn duplicate_choices_finding(member_name: &str) -> String {
    format!("{member_name} contains duplicate choices.")
}

/// The finding this service states for `ChoiceUpdates` entries naming choices the same
/// request's `SelectedChoices` already marks as selected: fixed text over the ids of exactly
/// those choices. Pinned over a table of its own in
/// `super::already_selected_choice_updates`.
fn already_selected_finding(choice_ids: &[&str]) -> String {
    format!(
        "contains choices that are already marked as selected: [{}].",
        choice_ids.join(", ")
    )
}

/// `UpdateAnswer`: `PATCH /workloads/{WorkloadId}/lensReviews/{LensAlias}/answers/{QuestionId}`.
async fn update_answer(
    client: &Client,
    workload_id: &str,
    lens: &str,
    question_id: &str,
    body: Value,
) -> Answer {
    client
        .send(
            "PATCH",
            &format!(
                "/workloads/{}/lensReviews/{}/answers/{}",
                encode_path_segment(workload_id),
                encode_path_segment(lens),
                encode_path_segment(question_id)
            ),
            Some(body),
        )
        .await
}

/// `GetAnswer`: the same path read with `GET`.
async fn get_answer(client: &Client, workload_id: &str, lens: &str, question_id: &str) -> Answer {
    client
        .send(
            "GET",
            &format!(
                "/workloads/{}/lensReviews/{}/answers/{}",
                encode_path_segment(workload_id),
                encode_path_segment(lens),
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

/// The `Answer` an answer read or an answer write reported.
fn answer_of(answer: &Answer) -> Value {
    answer.body.get("Answer").cloned().unwrap_or(Value::Null)
}

/// `Answer$SelectedChoices` as reported, in the order it is reported.
fn selected_choices(answer: &Answer) -> Vec<String> {
    answer_of(answer)
        .get(SELECTED_CHOICES)
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .map(|id| id.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// `Answer$ChoiceAnswers` as reported: each `(ChoiceId, Status)` pair, in the order it is
/// reported.
fn choice_answers(answer: &Answer) -> Vec<(String, String)> {
    answer_of(answer)
        .get("ChoiceAnswers")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .map(|entry| {
                    let text = |name: &str| {
                        entry
                            .get(name)
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string()
                    };
                    (text("ChoiceId"), text("Status"))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Every `ChoiceId` the question's own catalog publishes, in the lens's order — the one
/// place a client discovers them (`Answer$Choices`), so a case states the question and not
/// its wire ids.
fn catalog(answer: &Answer) -> Vec<String> {
    answer_of(answer)
        .get("Choices")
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

/// The questions this suite answers, chosen to differ in HOW MANY best practices they ask
/// about, so "the first choice" and "every choice" are different selections for one of them
/// and the same for another. The ids are the framework lens's own
/// (`state::FRAMEWORK_LENS_QUESTIONS`), checked here so a row names a question the lens
/// really asks.
const QUESTIONS: [&str; 3] = ["organization-priorities", "identities", "region-selection"];

/// The `ChoiceStatus` a selected best practice is recorded with
/// (`smithy_query(query="shape", shape="ChoiceStatus")`).
const SELECTED: &str = "SELECTED";

/// The `ChoiceStatus` of a best practice the answer records as not applying, and one
/// `ChoiceReason` it may record with it (`smithy_query(query="shape",
/// shape="ChoiceStatus,ChoiceReason")`).
const NOT_APPLICABLE: &str = "NOT_APPLICABLE";
const OUT_OF_SCOPE: &str = "OUT_OF_SCOPE";

/// Rules 1 and 2 for `UpdateAnswer`: a request naming one choice twice is refused, and the
/// answer the last ACCEPTED write recorded still stands.
///
/// Rows span the shapes a repetition can take — the same id twice in the list, a repeat
/// beside other valid ids, the same id three times, the whole catalog with one entry
/// repeated, and one choice carried by BOTH members that name a choice — over questions that
/// differ in how many choices they offer. The finding names the member that carried the
/// repeat.
#[tokio::test]
async fn a_request_naming_one_choice_twice_is_refused() {
    let client = Client::new();
    let workload_id = framework_workload(&client, "duplicate-choices-host").await;

    for question_id in QUESTIONS {
        assert!(
            state::lens_question(state::FRAMEWORK_LENS_ALIAS, question_id).is_some(),
            "case {question_id:?}: the framework lens must ask this question"
        );
        let offered = catalog(&get_answer(&client, &workload_id, FRAMEWORK_LENS, question_id).await);
        assert!(
            offered.len() >= 2,
            "case {question_id:?}: the question must offer at least two choices, got {offered:?}"
        );

        // The last ACCEPTED write: exactly the first choice of the question is in place.
        let in_place = offered[0].clone();
        let accepted = update_answer(
            &client,
            &workload_id,
            FRAMEWORK_LENS,
            question_id,
            json!({ "SelectedChoices": [in_place] }),
        )
        .await;
        assert_eq!(
            accepted.status, 200,
            "case {question_id:?}: a distinct selection must be served, got {accepted:?}"
        );

        // What every refused row below must leave untouched: the selection above, and the
        // one choice the answer ANSWERS — a read reports a `ChoiceAnswer` for each choice
        // the answer records a status other than `UNSELECTED` for, in the question's own
        // choice order.
        let expected_selected = vec![in_place.clone()];
        let expected_statuses: Vec<(String, String)> =
            vec![(in_place.clone(), SELECTED.to_string())];

        // (case, the body the row sends, the member the finding must name, the finding).
        let mut rows: Vec<(String, Value, &str, String)> = vec![
            (
                format!("{question_id}/the-same-choice-twice"),
                json!({ "SelectedChoices": [offered[1].clone(), offered[1].clone()] }),
                SELECTED_CHOICES,
                duplicate_choices_finding(SELECTED_CHOICES),
            ),
            (
                format!("{question_id}/a-repeat-beside-another-choice"),
                json!({
                    "SelectedChoices": [
                        offered[0].clone(),
                        offered[1].clone(),
                        offered[0].clone(),
                    ],
                }),
                SELECTED_CHOICES,
                duplicate_choices_finding(SELECTED_CHOICES),
            ),
            (
                format!("{question_id}/the-same-choice-three-times"),
                json!({
                    "SelectedChoices": [
                        offered[1].clone(),
                        offered[1].clone(),
                        offered[1].clone(),
                    ],
                }),
                SELECTED_CHOICES,
                duplicate_choices_finding(SELECTED_CHOICES),
            ),
            // A choice named by BOTH members: the list says it is in place and the update
            // records an answer for it, which is two answers for one choice. The finding
            // names the member that carried the repeat and the choice it is about.
            (
                format!("{question_id}/selected-and-updated"),
                json!({
                    "SelectedChoices": [offered[0].clone()],
                    "ChoiceUpdates": {
                        offered[0].clone(): { "Status": NOT_APPLICABLE, "Reason": OUT_OF_SCOPE },
                    },
                }),
                CHOICE_UPDATES,
                already_selected_finding(&[&offered[0]]),
            ),
            (
                format!("{question_id}/updated-and-selected-among-others"),
                json!({
                    "SelectedChoices": [offered[0].clone(), offered[1].clone()],
                    "ChoiceUpdates": {
                        offered[1].clone(): { "Status": SELECTED },
                    },
                }),
                CHOICE_UPDATES,
                already_selected_finding(&[&offered[1]]),
            ),
        ];
        // The whole catalog with its last entry repeated: a list every entry of which names
        // a choice of the question, refused for the one repetition alone.
        let mut whole = offered.clone();
        whole.push(offered[offered.len() - 1].clone());
        rows.push((
            format!("{question_id}/the-whole-catalog-with-a-repeat"),
            json!({ "SelectedChoices": whole }),
            SELECTED_CHOICES,
            duplicate_choices_finding(SELECTED_CHOICES),
        ));

        for (case, body, named, finding) in rows {
            let refused =
                update_answer(&client, &workload_id, FRAMEWORK_LENS, question_id, body).await;
            assert_fields_failed(&case, &refused, named, &finding);

            // Rule 2: the refused write recorded nothing, so the read reports the answer the
            // accepted write left — read back through `GetAnswer`.
            let read = get_answer(&client, &workload_id, FRAMEWORK_LENS, question_id).await;
            assert_eq!(
                read.status, 200,
                "case {case:?}: the answer must still read back, got {read:?}"
            );
            assert_eq!(
                selected_choices(&read),
                expected_selected,
                "case {case:?}: a refused write must not change the choices in place, got {read:?}"
            );
            assert_eq!(
                choice_answers(&read),
                expected_statuses,
                "case {case:?}: a refused write must not change a choice's status, got {read:?}"
            );
        }
    }
}

/// Rule 1, the other side: a request that names each choice ONCE is served, so what the
/// rows above are refused for is the repetition and not the list's size, its contents, or
/// the two members being used together.
///
/// Rows span one choice, two, every choice the question offers, and a selection beside a
/// per-choice update of a choice the selection does not name.
#[tokio::test]
async fn a_request_naming_each_choice_once_is_served() {
    let client = Client::new();
    let workload_id = framework_workload(&client, "distinct-choices-host").await;
    let question_id = QUESTIONS[0];
    let offered = catalog(&get_answer(&client, &workload_id, FRAMEWORK_LENS, question_id).await);

    for (case, submitted, update) in [
        ("one-choice", vec![offered[0].clone()], None),
        (
            "two-choices",
            vec![offered[0].clone(), offered[1].clone()],
            None,
        ),
        ("every-choice", offered.clone(), None),
        (
            "a-selection-and-an-update-of-another-choice",
            vec![offered[0].clone()],
            Some(offered[1].clone()),
        ),
    ] {
        let mut body = json!({ "SelectedChoices": submitted });
        if let Some(updated) = &update {
            body["ChoiceUpdates"] =
                json!({ updated.clone(): { "Status": NOT_APPLICABLE, "Reason": OUT_OF_SCOPE } });
        }
        let written =
            update_answer(&client, &workload_id, FRAMEWORK_LENS, question_id, body).await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: a request naming each choice once must be served, got {written:?}"
        );
        let read = get_answer(&client, &workload_id, FRAMEWORK_LENS, question_id).await;
        let mut reported = selected_choices(&read);
        let mut expected = submitted.clone();
        reported.sort();
        expected.sort();
        assert_eq!(
            reported, expected,
            "case {case:?}: the choices in place must be the ones submitted, got {read:?}"
        );
    }
}

/// Rule 1 for the sibling operation: `UpdateReviewTemplateAnswer` records an answer from the
/// same members, so it refuses a repeated choice the same way and records nothing.
#[tokio::test]
async fn a_review_template_answer_refuses_a_repeated_choice() {
    let client = Client::new();
    let template_arn = review_template(&client, "duplicate-choices-template", &[FRAMEWORK_LENS]).await;
    let question_id = QUESTIONS[0];

    let read = client
        .get_review_template_answer(&template_arn, FRAMEWORK_LENS, question_id)
        .await;
    assert_eq!(
        read.status, 200,
        "the template's answer must read back, got {read:?}"
    );
    let offered: Vec<String> = read
        .body
        .get("Answer")
        .and_then(|answer| answer.get("Choices"))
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
        .unwrap_or_default();
    assert!(
        offered.len() >= 2,
        "the question must offer at least two choices, got {offered:?}"
    );

    // (case, the body the row sends, the member the finding must name, the finding).
    let rows: Vec<(&str, Value, &str, String)> = vec![
        (
            "the-same-choice-twice",
            json!({ "SelectedChoices": [offered[0].clone(), offered[0].clone()] }),
            SELECTED_CHOICES,
            duplicate_choices_finding(SELECTED_CHOICES),
        ),
        (
            "a-repeat-beside-another-choice",
            json!({
                "SelectedChoices": [
                    offered[1].clone(),
                    offered[0].clone(),
                    offered[1].clone(),
                ],
            }),
            SELECTED_CHOICES,
            duplicate_choices_finding(SELECTED_CHOICES),
        ),
        (
            "selected-and-updated",
            json!({
                "SelectedChoices": [offered[0].clone()],
                "ChoiceUpdates": {
                    offered[0].clone(): { "Status": NOT_APPLICABLE, "Reason": OUT_OF_SCOPE },
                },
            }),
            CHOICE_UPDATES,
            already_selected_finding(&[&offered[0]]),
        ),
    ];

    for (case, body, named, finding) in rows {
        let refused = client
            .update_review_template_answer(&template_arn, FRAMEWORK_LENS, question_id, body)
            .await;
        assert_fields_failed(case, &refused, named, &finding);

        // Nothing was recorded: no choice of the question is in place.
        let read = client
            .get_review_template_answer(&template_arn, FRAMEWORK_LENS, question_id)
            .await;
        let in_place: Vec<String> = read
            .body
            .get("Answer")
            .and_then(|answer| answer.get(SELECTED_CHOICES))
            .and_then(Value::as_array)
            .map(|ids| {
                ids.iter()
                    .map(|id| id.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            in_place.is_empty(),
            "case {case:?}: a refused write must record no choice, got {read:?}"
        );
    }
}

/// Rule 3: `Notes` past its modelled maximum is refused with the finding that quotes the
/// WHOLE submitted value and states that value's own character count.
///
/// Rows run one character past the maximum, far past it, and past it in multi-byte
/// characters — which is what tells a character count from a byte count — each far past the
/// prefix the framework's own constraint walk stores for a refused value.
#[tokio::test]
async fn notes_past_the_modelled_maximum_state_the_whole_submitted_value() {
    let client = Client::new();
    let workload_id = framework_workload(&client, "long-notes-host").await;
    let question_id = QUESTIONS[0];

    for (case, notes) in [
        ("one-past-the-maximum", "n".repeat(NOTES_MAX + 1)),
        ("far-past-the-maximum", "n".repeat(NOTES_MAX * 2)),
        ("multi-byte-past-the-maximum", "é".repeat(NOTES_MAX + 1)),
    ] {
        let refused = update_answer(
            &client,
            &workload_id,
            FRAMEWORK_LENS,
            question_id,
            json!({ "Notes": notes }),
        )
        .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: Notes past its maximum must be refused, got {}",
            refused.status
        );
        assert_eq!(
            refused.error_code, "ValidationException",
            "case {case:?}: expected ValidationException, got {:?}",
            refused.error_code
        );
        assert_eq!(
            member(&refused, "Message"),
            format!(
                "[Validation] [string \"{notes}\" is too long (length: {}, maximum allowed: \
                 {NOTES_MAX})]",
                notes.chars().count()
            ),
            "case {case:?}: the message must quote the whole value and state its length, got {}",
            member(&refused, "Message")
        );
        assert_eq!(
            refused.body.get("Reason"),
            None,
            "case {case:?}: a measured value is not classified, got {:?}",
            refused.body.get("Reason")
        );
        assert_eq!(
            refused.body.get("Fields"),
            None,
            "case {case:?}: the layer reports no per-member finding, got {:?}",
            refused.body.get("Fields")
        );

        // The refused write recorded nothing: the answer carries no notes.
        let read = get_answer(&client, &workload_id, FRAMEWORK_LENS, question_id).await;
        assert_eq!(
            answer_of(&read).get("Notes").and_then(Value::as_str),
            None,
            "case {case:?}: a refused write must record no notes, got {read:?}"
        );
    }

    // ON the published maximum the value is accepted and read back as sent, so the refusals
    // above are about the length.
    let at_the_bound = "n".repeat(NOTES_MAX);
    let written = update_answer(
        &client,
        &workload_id,
        FRAMEWORK_LENS,
        question_id,
        json!({ "Notes": at_the_bound }),
    )
    .await;
    assert_eq!(
        written.status, 200,
        "case \"at-the-maximum\": Notes at its maximum must be served, got {}",
        written.status
    );
    let read = get_answer(&client, &workload_id, FRAMEWORK_LENS, question_id).await;
    assert_eq!(
        answer_of(&read).get("Notes").and_then(Value::as_str),
        Some(at_the_bound.as_str()),
        "case \"at-the-maximum\": the notes must read back as sent"
    );
}

/// How one operation addresses its read of the milestone `number`: the URI it sends.
type ScopedRead = Box<dyn Fn(i64) -> String>;

/// Rule 4: every operation that takes a `MilestoneNumber` RESOLVES it against the milestones
/// the workload recorded.
///
/// Rows span the operations that carry one — in the path (`GetMilestone`) and in the query
/// string (the review reads and listings) — against numbers one step past each published
/// bound of `@range(min: 1, max: 100)` and far outside it on either side, plus a number
/// INSIDE the range that nothing recorded. The number of the milestone the workload really
/// holds is served by each of them, so the 404s are the lookup and not a refused read.
#[tokio::test]
async fn a_milestone_number_is_resolved_by_every_operation_that_takes_one() {
    let client = Client::new();
    let workload_id = framework_workload(&client, "milestone-lookup-host").await;
    let question_id = QUESTIONS[0];
    let recorded = client
        .send(
            "POST",
            &format!("/workloads/{}/milestones", encode_path_segment(&workload_id)),
            Some(json!({ "MilestoneName": "the-first-milestone", "ClientRequestToken": "tok-ms" })),
        )
        .await;
    assert_eq!(
        recorded.body.get("MilestoneNumber").and_then(Value::as_i64),
        Some(1),
        "the first milestone of a workload must be number 1, got {recorded:?}"
    );

    // (operation, the read scoped to milestone `number`) for every operation that takes one.
    let reads: Vec<(&str, ScopedRead)> = vec![
        (
            "GetMilestone",
            Box::new({
                let workload_id = workload_id.clone();
                move |number| {
                    format!(
                        "/workloads/{}/milestones/{number}",
                        encode_path_segment(&workload_id)
                    )
                }
            }),
        ),
        (
            "GetAnswer",
            Box::new({
                let workload_id = workload_id.clone();
                move |number| {
                    format!(
                        "/workloads/{}/lensReviews/{FRAMEWORK_LENS}/answers/{question_id}?MilestoneNumber={number}",
                        encode_path_segment(&workload_id)
                    )
                }
            }),
        ),
        (
            "ListAnswers",
            Box::new({
                let workload_id = workload_id.clone();
                move |number| {
                    format!(
                        "/workloads/{}/lensReviews/{FRAMEWORK_LENS}/answers?MilestoneNumber={number}",
                        encode_path_segment(&workload_id)
                    )
                }
            }),
        ),
        (
            "GetLensReview",
            Box::new({
                let workload_id = workload_id.clone();
                move |number| {
                    format!(
                        "/workloads/{}/lensReviews/{FRAMEWORK_LENS}?MilestoneNumber={number}",
                        encode_path_segment(&workload_id)
                    )
                }
            }),
        ),
        (
            "GetLensReviewReport",
            Box::new({
                let workload_id = workload_id.clone();
                move |number| {
                    format!(
                        "/workloads/{}/lensReviews/{FRAMEWORK_LENS}/report?MilestoneNumber={number}",
                        encode_path_segment(&workload_id)
                    )
                }
            }),
        ),
        (
            "ListLensReviewImprovements",
            Box::new({
                let workload_id = workload_id.clone();
                move |number| {
                    format!(
                        "/workloads/{}/lensReviews/{FRAMEWORK_LENS}/improvements?MilestoneNumber={number}",
                        encode_path_segment(&workload_id)
                    )
                }
            }),
        ),
        (
            "ListLensReviews",
            Box::new({
                let workload_id = workload_id.clone();
                move |number| {
                    format!(
                        "/workloads/{}/lensReviews?MilestoneNumber={number}",
                        encode_path_segment(&workload_id)
                    )
                }
            }),
        ),
    ];

    for (operation, uri_of) in &reads {
        for number in [-1_000, -1, 0, 2, 101, 1_000] {
            let answer = client.send("GET", &uri_of(number), None).await;
            let missing = i32::try_from(number).expect("a milestone number is modelled an i32");
            assert_not_found(
                &format!("{operation}/milestone-{number}"),
                &answer,
                state::MILESTONE_RESOURCE_TYPE,
                &state::milestone_resource_id(&workload_id, missing),
                &format!("milestone with number {number} in a workload with ID {workload_id}"),
            );
        }

        // The milestone the workload really holds is served by the same operation.
        let served = client.send("GET", &uri_of(1), None).await;
        assert_eq!(
            served.status, 200,
            "case {operation:?}/milestone-1: the recorded milestone must be served, got {served:?}"
        );
    }
}
