// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for ONE rule about the content of a lens Amazon Web Services
//! publishes: what this service reports about such a lens is that LENS's own published
//! data, held per row and per question, and every surface that projects it reports the same
//! text.
//!
//! The model carries none of this content — `LensSummary$Description` is only
//! `@length(1, 1024)` and `Choice$Description` only `@length(1, 1024)`
//! (`smithy_query(query="shape", shape="LensSummary,Choice")`) — so the rules are about
//! WHERE the values come from, which is the lens, not a form derived from the lens's name
//! or from the position of a question:
//!
//! 1. `ListLenses` publishes a summary for every lens the AWS-official catalog carries, in
//!    the catalog's own order, and each row's `Description`, `LensVersion`, `CreatedAt` and
//!    `UpdatedAt` are that row's own published data: the rows differ in the FORM of the
//!    description (the catalog's short form for the lenses AWS describes that way, the
//!    paragraph the lens's documentation opens with for the rest) and in whether the
//!    publication instants are the row's own or the start of the day its version names.
//! 2. A lens the catalog publishes is a lens a workload can be reviewed against, and the
//!    review reports that lens's own questions — so a row of the catalog is backed by
//!    content rather than being a name in a list.
//! 3. A question's published choice prose is fixed text of the LENS: the choice catalogue
//!    `GetAnswer` reports, the one `UpdateAnswer` answers a write with, and the one
//!    `ListAnswers` reports in an `AnswerSummary` are the same, choice for choice, and the
//!    text is the prose the framework lens publishes for that best practice.
//!
//! The rows differ along what each rule generalises over: rule 1 runs over the whole
//! catalog with named rows for the two description forms and the two instant sources; rule
//! 2 over the lens whose row this suite adds; rule 3 over all three projections of one
//! question crossed with every choice it offers, with the published prose pinned for the
//! best practices whose wording this suite states.
//!
//! Requests go through the real `MultiServiceRouter`, so routing, restJson1
//! (de)serialization, boundary constraint validation and the handler all run as they do in
//! production. The HTTP client and the resource builders are the shared
//! `super::workload_harness`.

use serde_json::{json, Value};
use service_com_amazonaws_wellarchitected_wellarchitectedapiservicelambda::state;

use super::workload_harness::{
    created_id, encode_path_segment, official_lens_arn, Answer, Client, SIGNED_REGION,
};

/// The page size `ListLenses` and `ListAnswers` are asked for: the ceiling `MaxResults`
/// allows (`@range(min: 1, max: 50)`), which holds the whole AWS-official catalog and the
/// whole of one pillar's answers in one page.
const FULL_PAGE: usize = 50;

/// The framework lens, and the question of it this suite reads: `COST 1`, the question the
/// framework publishes under this `QuestionId`.
const FRAMEWORK_LENS: &str = "wellarchitected";
const FRAMEWORK_QUESTION: &str = "cloud-financial-management";
const FRAMEWORK_PILLAR: &str = "costOptimization";

/// The lens rule 2 drives end to end: a lens AWS publishes whose summary a client must be
/// able to discover before it can apply it.
const CONTAINER_BUILD_LENS: &str = "containerbuild";

/// What `ListLenses` must report for that lens — the metadata AWS's lens catalog publishes
/// for it, as the row states it rather than as a form over its name: the published version
/// string, and the ONE instant it was published at, which it has not been revised since
/// (so `CreatedAt` and `UpdatedAt` are equal, and neither is the start of the day the
/// version names).
const CONTAINER_BUILD_NAME: &str = "Container Build Lens";
const CONTAINER_BUILD_VERSION: &str = "2024-03-26";
const CONTAINER_BUILD_PUBLISHED_AT: f64 = 1_711_463_669.0;

/// The lenses rule 1 names for the FORM of their description: AWS describes some of its
/// lenses in the catalog's short form over the subject the `LensName` names, and others
/// with the paragraph that lens's own documentation opens with. Both forms are row data, so
/// a row of either kind reports exactly what its row holds.
///
/// (case, LensAlias, whether the row is in the catalog's short form)
const DESCRIPTION_FORMS: [(&str, &str, bool); 4] = [
    ("short-form", "connectedmobility", true),
    ("published-paragraph", "dataanalytics", false),
    ("published-paragraph-of-the-added-row", CONTAINER_BUILD_LENS, false),
    ("published-paragraph-of-the-devops-lens", "devops", false),
];

/// The published prose of three of the best practices the framework lens asks about under
/// `COST 1`, each named by the `ChoiceId` the lens publishes it under.
///
/// SOURCE: the AWS Well-Architected Framework lens's own published content for that
/// question, the same source `state::FRAMEWORK_LENS_QUESTIONS` carries
/// (<https://docs.aws.amazon.com/wellarchitected/latest/framework/welcome.html>). A
/// choice's `Description` is fixed published text with no part taken from the request or
/// from state, so it is pinned here as text.
///
/// (ChoiceId, Description)
const PUBLISHED_CHOICE_PROSE: [(&str, &str); 3] = [
    (
        "cost_cloud_financial_management_proactive_process",
        "Implement tools and dashboards to monitor cost proactively for the workload. \
         Regularly review the costs with configured tools or out of the box tools, do not \
         just look at costs and categories when you receive notifications. Monitoring and \
         analyzing costs proactively helps to identify positive trends and allows you to \
         promote them throughout your organization.",
    ),
    (
        "cost_cloud_financial_management_quantify_value",
        "Quantifying business value from cost optimization allows you to understand the \
         entire set of benefits to your organization. Because cost optimization is a \
         necessary investment, quantifying business value allows you to explain the return \
         on investment to stakeholders. Quantifying business value can help you gain more \
         buy-in from stakeholders on future cost optimization investments, and provides a \
         framework to measure the outcomes for your organization’s cost optimization \
         activities.",
    ),
    (
        "cost_cloud_financial_management_usage_report",
        "Set up cloud budgets and configure mechanisms to detect anomalies in usage. \
         Configure related tools for cost and usage alerts against pre-defined targets and \
         receive notifications when any usage exceeds those targets. Have regular meetings \
         to analyze the cost-effectiveness of your workloads and promote cost awareness.",
    ),
];

/// A `CreateWorkload` request reviewing exactly the named lenses.
fn create_reviewing(name: &str, lenses: &[&str]) -> Value {
    json!({
        "WorkloadName": name,
        "Description": "a workload under test",
        "Environment": "PRODUCTION",
        "Lenses": lenses,
        "AwsRegions": ["us-east-1"],
        "ReviewOwner": "owner@example.com",
        "ClientRequestToken": format!("tok-{name}"),
    })
}

/// `ListLenses` over the AWS-official half of the catalog, at a page that holds all of it.
async fn official_summaries(client: &Client, case: &str) -> Vec<Value> {
    let answer = client
        .send(
            "GET",
            &format!("/lenses?LensType=AWS_OFFICIAL&MaxResults={FULL_PAGE}"),
            None,
        )
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected ListLenses 200, got {answer:?}"
    );
    assert_eq!(
        answer.body.get("NextToken"),
        None,
        "case {case:?}: one page must hold the whole official catalog, got {answer:?}"
    );
    answer
        .body
        .get("LensSummaries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// `GetAnswer`: `GET /workloads/{WorkloadId}/lensReviews/{LensAlias}/answers/{QuestionId}`.
async fn get_answer(client: &Client, workload_id: &str, question_id: &str) -> Answer {
    client
        .send(
            "GET",
            &format!(
                "/workloads/{}/lensReviews/{FRAMEWORK_LENS}/answers/{}",
                encode_path_segment(workload_id),
                encode_path_segment(question_id)
            ),
            None,
        )
        .await
}

/// `UpdateAnswer`: the same path written with `PATCH`.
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
                "/workloads/{}/lensReviews/{FRAMEWORK_LENS}/answers/{}",
                encode_path_segment(workload_id),
                encode_path_segment(question_id)
            ),
            Some(body),
        )
        .await
}

/// One `AnswerSummary` of a lens review: the one `ListAnswers` reports for `question_id`.
async fn answer_summary(
    client: &Client,
    workload_id: &str,
    question_id: &str,
    case: &str,
) -> Value {
    let answer = client
        .send(
            "GET",
            &format!(
                "/workloads/{}/lensReviews/{FRAMEWORK_LENS}/answers\
                 ?PillarId={FRAMEWORK_PILLAR}&MaxResults={FULL_PAGE}",
                encode_path_segment(workload_id)
            ),
            None,
        )
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected ListAnswers 200, got {answer:?}"
    );
    answer
        .body
        .get("AnswerSummaries")
        .and_then(Value::as_array)
        .and_then(|summaries| {
            summaries
                .iter()
                .find(|summary| {
                    summary.get("QuestionId").and_then(Value::as_str) == Some(question_id)
                })
                .cloned()
        })
        .unwrap_or_else(|| panic!("case {case:?}: the pillar's answers must hold the question, got {answer:?}"))
}

/// The `(ChoiceId, Description)` pairs a projection of the question carries, in the order
/// it reports them.
fn choices_of(value: &Value, case: &str) -> Vec<(String, String)> {
    value
        .get("Choices")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: the projection must carry Choices, got {value:?}"))
        .iter()
        .map(|choice| {
            (
                choice
                    .get("ChoiceId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                choice
                    .get("Description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

/// One member of a JSON object as a string, empty when the object carries none.
fn text(value: &Value, name: &str) -> String {
    value
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Rule 1: every catalog row is published, in catalog order, with its own metadata — and
/// the row for the lens this suite names carries the metadata AWS publishes for it.
#[tokio::test]
async fn list_lenses_publishes_every_catalog_row_with_its_own_metadata() {
    let client = Client::new();
    let summaries = official_summaries(&client, "catalog").await;

    let listed: Vec<String> = summaries
        .iter()
        .map(|summary| text(summary, "LensAlias"))
        .collect();
    // The published order: the framework lens at the head of the library — it is the lens
    // the service applies to every workload by default — then the rest in alias order.
    let mut carried: Vec<String> = state::OFFICIAL_LENS_CATALOG
        .iter()
        .map(|official| official.alias.to_string())
        .filter(|alias| alias != FRAMEWORK_LENS)
        .collect();
    carried.sort();
    carried.insert(0, FRAMEWORK_LENS.to_string());
    assert_eq!(
        listed, carried,
        "case \"catalog\": ListLenses must publish every catalog row, in catalog order"
    );

    // The lens the catalog gained: discoverable, and reported with the metadata AWS
    // publishes for it rather than with this catalog's own content revision.
    let container_build = summaries
        .iter()
        .find(|summary| text(summary, "LensAlias") == CONTAINER_BUILD_LENS)
        .cloned()
        .unwrap_or_else(|| {
            panic!("case \"containerbuild\": the lens must be listed, got {summaries:?}")
        });
    for (member, expected) in [
        ("LensName", CONTAINER_BUILD_NAME.to_string()),
        (
            "LensArn",
            official_lens_arn(SIGNED_REGION, CONTAINER_BUILD_LENS),
        ),
        ("LensVersion", CONTAINER_BUILD_VERSION.to_string()),
        ("LensType", "AWS_OFFICIAL".to_string()),
        ("LensStatus", "PUBLISHED".to_string()),
        ("Owner", state::AWS_OFFICIAL_LENS_OWNER.to_string()),
    ] {
        assert_eq!(
            text(&container_build, member),
            expected,
            "case \"containerbuild\": expected the published {member}, got {container_build:?}"
        );
    }
    for member in ["CreatedAt", "UpdatedAt"] {
        assert_eq!(
            container_build.get(member).and_then(Value::as_f64),
            Some(CONTAINER_BUILD_PUBLISHED_AT),
            "case \"containerbuild\": {member} is the instant AWS published the lens at, \
             got {container_build:?}"
        );
    }

    // Each row's description is the row's own text, in whichever form AWS describes that
    // lens: the short form is not imposed on a lens AWS describes with a paragraph.
    for (case, alias, short_form) in DESCRIPTION_FORMS {
        let official = state::official_lens(alias)
            .unwrap_or_else(|| panic!("case {case:?}: the catalog must carry {alias:?}"));
        let summary = summaries
            .iter()
            .find(|summary| text(summary, "LensAlias") == alias)
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: {alias:?} must be listed"));
        let description = text(&summary, "Description");
        assert_eq!(
            description, official.description,
            "case {case:?}: expected the row's own published description, got {summary:?}"
        );
        let in_short_form = description
            == format!(
                "{}{}{}",
                state::CATALOG_DESCRIPTION_PREFIX,
                official.name.strip_suffix(state::LENS_NAME_SUFFIX).unwrap_or(official.name),
                state::CATALOG_DESCRIPTION_SUFFIX
            );
        assert_eq!(
            in_short_form, short_form,
            "case {case:?}: expected the catalog's short form: {short_form}, got \
             {description:?}"
        );
    }

    // The catalog reports more than one version and more than one publication instant: the
    // rows state their own data rather than sharing one value.
    let versions: std::collections::BTreeSet<String> = summaries
        .iter()
        .map(|summary| text(summary, "LensVersion"))
        .collect();
    assert!(
        versions.len() > 1,
        "case \"catalog\": the rows must report their own versions, got {versions:?}"
    );
}

/// Rule 2: the lens the catalog publishes is reviewable, and the review reports that
/// lens's own questions — read back through `GetLensReview` and `ListAnswers`.
#[tokio::test]
async fn a_published_lens_is_reviewable_and_reports_its_own_questions() {
    let client = Client::new();
    let workload_id = created_id(
        &client
            .create(create_reviewing(
                "container-build-review",
                &[CONTAINER_BUILD_LENS],
            ))
            .await,
        "containerbuild",
    );

    let review = client
        .send(
            "GET",
            &format!(
                "/workloads/{}/lensReviews/{CONTAINER_BUILD_LENS}",
                encode_path_segment(&workload_id)
            ),
            None,
        )
        .await;
    assert_eq!(
        review.status, 200,
        "case \"containerbuild\": expected GetLensReview 200, got {review:?}"
    );
    let lens_review = review.body.get("LensReview").cloned().unwrap_or(Value::Null);
    assert_eq!(
        text(&lens_review, "LensName"),
        CONTAINER_BUILD_NAME,
        "case \"containerbuild\": the review must name the lens, got {lens_review:?}"
    );
    assert_eq!(
        text(&lens_review, "LensVersion"),
        CONTAINER_BUILD_VERSION,
        "case \"containerbuild\": the review must carry the lens's version, got {lens_review:?}"
    );

    let answers = client
        .send(
            "GET",
            &format!(
                "/workloads/{}/lensReviews/{CONTAINER_BUILD_LENS}/answers?MaxResults={FULL_PAGE}",
                encode_path_segment(&workload_id)
            ),
            None,
        )
        .await;
    assert_eq!(
        answers.status, 200,
        "case \"containerbuild\": expected ListAnswers 200, got {answers:?}"
    );
    let reported: Vec<String> = answers
        .body
        .get("AnswerSummaries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|summary| text(summary, "QuestionId"))
        .collect();
    let asked: Vec<String> = state::lens_questions(CONTAINER_BUILD_LENS)
        .iter()
        .map(|question| question.question_id.to_string())
        .collect();
    assert!(
        !asked.is_empty(),
        "case \"containerbuild\": a published catalog row must carry questions"
    );
    assert_eq!(
        reported, asked,
        "case \"containerbuild\": the review must ask the lens's own questions"
    );
}

/// Rule 3: the three projections of one question carry the same published choice prose.
#[tokio::test]
async fn every_projection_of_a_question_carries_the_lenss_published_choice_prose() {
    let client = Client::new();
    let workload_id = created_id(
        &client
            .create(create_reviewing("published-choice-prose", &[FRAMEWORK_LENS]))
            .await,
        "framework",
    );

    let read = get_answer(&client, &workload_id, FRAMEWORK_QUESTION).await;
    assert_eq!(
        read.status, 200,
        "case \"GetAnswer\": expected 200, got {read:?}"
    );
    let from_read = read.body.get("Answer").cloned().unwrap_or(Value::Null);
    let choices = choices_of(&from_read, "GetAnswer");
    assert!(
        choices.len() > 1,
        "case \"GetAnswer\": the question must offer a choice catalogue, got {choices:?}"
    );

    // The published prose this suite states, for the best practices it names.
    for (choice_id, published) in PUBLISHED_CHOICE_PROSE {
        let reported = choices
            .iter()
            .find(|(id, _)| id == choice_id)
            .map(|(_, description)| description.clone())
            .unwrap_or_else(|| {
                panic!("case {choice_id:?}: the question must offer the choice, got {choices:?}")
            });
        assert_eq!(
            reported, published,
            "case {choice_id:?}: expected the lens's published prose, got {reported:?}"
        );
    }

    // A write answers with the same catalogue, choice for choice ...
    let written = update_answer(
        &client,
        &workload_id,
        FRAMEWORK_QUESTION,
        json!({
            "SelectedChoices": [choices[0].0.clone()],
            "Notes": "a note the write records",
        }),
    )
    .await;
    assert_eq!(
        written.status, 200,
        "case \"UpdateAnswer\": expected 200, got {written:?}"
    );
    let from_write = written.body.get("Answer").cloned().unwrap_or(Value::Null);
    assert_eq!(
        choices_of(&from_write, "UpdateAnswer"),
        choices,
        "case \"UpdateAnswer\": a write must restate the lens's published choice catalogue"
    );

    // ... the re-read after the write still carries it ...
    let reread = get_answer(&client, &workload_id, FRAMEWORK_QUESTION).await;
    assert_eq!(
        reread.status, 200,
        "case \"GetAnswer/after-the-write\": expected 200, got {reread:?}"
    );
    assert_eq!(
        choices_of(
            &reread.body.get("Answer").cloned().unwrap_or(Value::Null),
            "GetAnswer/after-the-write"
        ),
        choices,
        "case \"GetAnswer/after-the-write\": the choice catalogue is the lens's, so a write \
         does not move it"
    );

    // ... and so does the list projection of the same question.
    let summary = answer_summary(&client, &workload_id, FRAMEWORK_QUESTION, "ListAnswers").await;
    assert_eq!(
        choices_of(&summary, "ListAnswers"),
        choices,
        "case \"ListAnswers\": the listed summary must carry the same published catalogue"
    );
}
