// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the PUBLISHED text and documents of a lens Amazon Web Services
//! publishes: the text a catalog row describes the lens with, the prose a question's choices
//! carry, and the two documents the lens serves for each of its questions.
//!
//! The model carries none of this content — `LensSummary$Description` and
//! `Choice$Description` are only `@length(1, 1024)` and `Answer$HelpfulResourceUrl` /
//! `$ImprovementPlanUrl` only `@length(1, 2048)`
//! (`smithy_query(query="shape", shape="LensSummary,Choice,Answer")`) — so these rules are
//! about WHERE the text comes from, which is the lens:
//!
//! 1. A catalog row's `Description` is that lens's own published text, WHOLE: a lens AWS
//!    describes with a paragraph carries that paragraph to its last sentence, and a lens AWS
//!    describes in the catalog's short form carries the short form — never a truncation of
//!    either, and never a form spelled from the lens's name.
//! 2. A choice's `Description` is the lens's published sentence carried VERBATIM — its
//!    wording and its punctuation, the typographic apostrophe the lens publishes included —
//!    and the terminal "None of these" choice, which is not a best practice, carries no
//!    prose at all. The same text on every path that projects the choice: the read of an
//!    answer, the write of one, the re-read after the write and the list.
//! 3. The documents an answer points at are the lens's own: each is served under the lens's
//!    content release and addressed by the lens's alias and the question's own `QuestionId`,
//!    the improvement plan being a document of its OWN beside the question's helpful
//!    resources rather than a section of it. A write does not move them, and a lens whose
//!    question content is not published serves neither.
//!
//! The rows of each table differ along what its rule generalises over: rule 1 over the form
//! a row's description takes (two published paragraphs and one short form) and rule 3 over
//! the pillars a question belongs to, both including entries no issue cited; rule 2 over
//! every choice of one question crossed with all four projections of it.
//!
//! Requests go through the real `MultiServiceRouter`, so routing, restJson1
//! (de)serialization, boundary constraint validation and the handler all run as they do in
//! production. The HTTP client and the resource builders are the shared
//! `super::workload_harness`.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use service_com_amazonaws_wellarchitected_wellarchitectedapiservicelambda::state;

use super::workload_harness::{
    created_id, encode_path_segment, minimal_create, official_lens_arn, Answer, Client,
    SIGNED_REGION,
};

/// The page size a listing is asked for: the ceiling `MaxResults` allows
/// (`@range(min: 1, max: 50)`), which holds the whole AWS-official catalog and the whole of
/// one pillar's answers in one page.
const FULL_PAGE: usize = 50;

/// The framework lens and the question of it these tests read: `COST 1`, under the
/// `QuestionId` the framework publishes it as, in the pillar it belongs to.
const FRAMEWORK_LENS: &str = "wellarchitected";
const COST_QUESTION: &str = "cloud-financial-management";
const COST_PILLAR: &str = "costOptimization";

/// The release of the framework lens's CONTENT its per-question documents are served under,
/// as the lens publishes it: `YYYY-MM-DDTHH-MM-SS`, the instant that content release was
/// published, spelled the way a document address spells an instant.
const FRAMEWORK_CONTENT_RELEASE: &str = "2025-02-25T08-00-00";

/// `Answer$HelpfulResourceUrl` / `$ImprovementPlanUrl` are `@length(min: 1, max: 2048)`
/// (`smithy_query(query="shape", shape="Answer")`).
const URL_LENGTH: (usize, usize) = (1, 2048);

/// `Choice$Description` is `@length(min: 1, max: 1024)`
/// (`smithy_query(query="shape", shape="Choice")`), which is the bound a BEST PRACTICE's
/// published prose sits inside.
const CHOICE_DESCRIPTION_LENGTH: (usize, usize) = (1, 1024);

/// How a lens addresses one of the documents it publishes for a question, spelled out here
/// in full rather than assembled from the crate's own constants so that the FORM is what
/// this suite pins: the host, the `/wellarchitected/` content root, the `TypeII/en`
/// segments and the `.en.html` extension are the same for every one of them; the lens's
/// content release, its alias, the `QuestionId` and which document it is are what vary.
fn published_document(release: &str, alias: &str, question_id: &str, document: &str) -> String {
    format!(
        "https://wa.aws.amazon.com/wellarchitected/{release}/TypeII/en/{alias}/\
         {alias}.{question_id}.{document}.en.html"
    )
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
    answer
        .body
        .get("LensSummaries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// A workload whose only lens review is of `lens`.
async fn workload_reviewing(client: &Client, lens: &str, case: &str) -> String {
    let mut request = minimal_create(&format!("wl-{case}"), &format!("tok-wl-{case}"));
    request["Lenses"] = json!([lens]);
    created_id(&client.create(request).await, case)
}

/// `GetAnswer`: `GET /workloads/{WorkloadId}/lensReviews/{LensAlias}/answers/{QuestionId}`.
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

/// `UpdateAnswer`: the same path written with `PATCH`.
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

/// The `AnswerSummary` `ListAnswers` reports for one question of one pillar.
async fn listed_answer(
    client: &Client,
    workload_id: &str,
    lens: &str,
    pillar_id: &str,
    question_id: &str,
) -> Value {
    let page = client
        .send(
            "GET",
            &format!(
                "/workloads/{}/lensReviews/{}/answers?PillarId={pillar_id}&MaxResults={FULL_PAGE}",
                encode_path_segment(workload_id),
                encode_path_segment(lens)
            ),
            None,
        )
        .await;
    assert_eq!(
        page.status, 200,
        "case {question_id:?}: expected ListAnswers 200, got {page:?}"
    );
    page.body
        .get("AnswerSummaries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|summary| text(&summary.clone(), "QuestionId").as_deref() == Some(question_id))
        .unwrap_or_else(|| panic!("case {question_id:?}: ListAnswers must report the question"))
}

/// The `Answer` a read or a write of one answer reported.
fn answer_of(answer: &Answer) -> Value {
    answer.body.get("Answer").cloned().unwrap_or(Value::Null)
}

/// One string member of a JSON object, `None` when it is absent.
fn text(value: &Value, name: &str) -> Option<String> {
    value
        .get(name)
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Every choice a projection of a question reports, by `ChoiceId`, with the `Description`
/// it carries (`None` when the member is absent).
fn choices_of(projection: &Value) -> BTreeMap<String, Option<String>> {
    projection
        .get("Choices")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|choice| {
            text(choice, "ChoiceId").map(|id| (id, text(choice, "Description")))
        })
        .collect()
}

/// Rule 1: each catalog row is described by its OWN published text, whole.
///
/// The rows differ in the FORM AWS describes the lens with: three lenses published with a
/// paragraph — whose last sentence is what a truncation would drop — and one published in
/// the catalog's short form, which no issue cited.
#[tokio::test]
async fn a_catalog_rows_description_is_its_whole_published_text() {
    // (case, LensAlias, the text AWS's lens catalog publishes for the lens, whether that
    // text is a paragraph of more than one sentence)
    let rows: [(&str, &str, &str, bool); 4] = [
        (
            "published-paragraph",
            "containerbuild",
            "The Container Build Lens will focus specifically on the container design and \
             build process. Topics such as best practices for container orchestration \
             architecture design principals and general best practices in software \
             development are considered out of scope for this lens. These topics are \
             addressed in other AWS publications. See the Resources sections under Pillars \
             of the Well-Architected Framework for more information.",
            true,
        ),
        (
            "another-published-paragraph",
            "dataanalytics",
            "The Data Analytics Lens contains insights that AWS has gathered from \
             real-world case studies, and helps you learn the key design elements of \
             well-architected analytics workloads along with recommendations for \
             improvement. The document is intended for IT architects, developers, and team \
             members who build and operate analytics systems.",
            true,
        ),
        (
            "a-third-published-paragraph",
            "devops",
            "The DevOps Lens for the AWS Well-Architected Framework follows the AWS DevOps \
             Sagas as featured in the Well-Architected DevOps Guidance whitepaper. This \
             lens provides a focused approach to integrating DevOps principles and \
             practices into your organization and AWS workloads.",
            true,
        ),
        // A lens AWS describes in the catalog's short form, which this issue did not cite.
        (
            "catalog-short-form",
            "iot",
            "Best practices for IoT workload",
            false,
        ),
    ];

    let client = Client::new();
    let summaries = official_summaries(&client, "catalog").await;

    for (case, alias, published, paragraph) in rows {
        let arn = official_lens_arn(SIGNED_REGION, alias);
        let summary = summaries
            .iter()
            .find(|summary| text(summary, "LensArn").as_deref() == Some(arn.as_str()))
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: {alias:?} must be listed, got {summaries:?}"));

        assert_eq!(
            text(&summary, "Description").as_deref(),
            Some(published),
            "case {case:?}: expected the text AWS's lens catalog publishes for the lens, \
             got {summary:?}"
        );

        let description = text(&summary, "Description").unwrap_or_default();
        assert_eq!(
            description.matches(". ").count() > 0,
            paragraph,
            "case {case:?}: a lens described with a paragraph carries every sentence of it, \
             got {description:?}"
        );
        assert_eq!(
            description.ends_with('.'),
            paragraph,
            "case {case:?}: a paragraph ends in its last sentence, got {description:?}"
        );
    }
}

/// Rule 2: a choice's published prose, on all four projections of the question.
///
/// The rows are every choice whose wording this suite states, the terminal choice among
/// them, and the class-wide assertion below covers every other choice the question offers.
#[tokio::test]
async fn a_choices_description_is_the_lenss_published_sentence_on_every_path() {
    // (case, ChoiceId, the prose the lens publishes for it — `None` for the choice the lens
    // publishes none for)
    let rows: [(&str, &str, Option<&str>); 4] = [
        (
            "first-best-practice",
            "cost_cloud_financial_management_function",
            Some(
                "Create a team (Cloud Business Office, Cloud Center of Excellence, or \
                 FinOps team) that is responsible for establishing and maintaining cost \
                 awareness across your organization. The owner of cost optimization can be \
                 individual or a team (requires people from finance, technology, and \
                 business teams) that understands the entire organization and cloud \
                 finance.",
            ),
        ),
        (
            "possessive-written-with-the-typographic-apostrophe",
            "cost_cloud_financial_management_quantify_value",
            Some(
                "Quantifying business value from cost optimization allows you to understand \
                 the entire set of benefits to your organization. Because cost optimization \
                 is a necessary investment, quantifying business value allows you to explain \
                 the return on investment to stakeholders. Quantifying business value can \
                 help you gain more buy-in from stakeholders on future cost optimization \
                 investments, and provides a framework to measure the outcomes for your \
                 organization\u{2019}s cost optimization activities.",
            ),
        ),
        (
            "last-best-practice",
            "cost_cloud_financial_management_culture",
            Some(
                "Implement changes or programs across your organization to create a \
                 cost-aware culture. It is recommended to start small, then as your \
                 capabilities increase and your organization\u{2019}s use of the cloud \
                 increases, implement large and wide ranging programs.",
            ),
        ),
        // The terminal choice is not a best practice, so the lens publishes no prose for it.
        (
            "terminal-choice",
            "cost_cloud_financial_management_no",
            None,
        ),
    ];

    let client = Client::new();
    let workload_id = workload_reviewing(&client, FRAMEWORK_LENS, "published-prose").await;

    let read = get_answer(&client, &workload_id, FRAMEWORK_LENS, COST_QUESTION).await;
    assert_eq!(
        read.status, 200,
        "case \"read\": expected GetAnswer 200, got {read:?}"
    );
    let written = update_answer(
        &client,
        &workload_id,
        FRAMEWORK_LENS,
        COST_QUESTION,
        json!({ "SelectedChoices": ["cost_cloud_financial_management_function"] }),
    )
    .await;
    assert_eq!(
        written.status, 200,
        "case \"write\": expected UpdateAnswer 200, got {written:?}"
    );
    let re_read = get_answer(&client, &workload_id, FRAMEWORK_LENS, COST_QUESTION).await;
    assert_eq!(
        re_read.status, 200,
        "case \"re-read\": expected GetAnswer 200, got {re_read:?}"
    );
    let listed = listed_answer(
        &client,
        &workload_id,
        FRAMEWORK_LENS,
        COST_PILLAR,
        COST_QUESTION,
    )
    .await;

    let projections = [
        ("GetAnswer", choices_of(&answer_of(&read))),
        ("UpdateAnswer", choices_of(&answer_of(&written))),
        ("GetAnswer-after-the-write", choices_of(&answer_of(&re_read))),
        ("ListAnswers", choices_of(&listed)),
    ];

    for (case, choice_id, published) in rows {
        for (path, projected) in &projections {
            let case = format!("{case}/{path}");
            let reported = projected.get(choice_id).cloned().unwrap_or_else(|| {
                panic!("case {case:?}: the question must offer {choice_id:?}, got {projected:?}")
            });
            // A choice the lens publishes no prose for reports the member with no text in
            // it, which is what the terminal choice carries.
            assert_eq!(
                reported.as_deref(),
                Some(published.unwrap_or_default()),
                "case {case:?}: expected the lens's published prose, got {reported:?}"
            );
        }
    }

    // And over EVERY choice the question offers: the published prose of a best practice
    // sits inside the modelled bound and writes a possessive with the typographic
    // apostrophe the lens publishes, never the ASCII one; the terminal choice carries none.
    for (path, projected) in &projections {
        assert!(
            projected.len() > rows.len(),
            "case {path:?}: the question offers more choices than this table names, got \
             {projected:?}"
        );
        for (choice_id, reported) in projected {
            let case = format!("{choice_id}/{path}");
            let prose = reported.clone().unwrap_or_else(|| {
                panic!("case {case:?}: every choice reports its Description member")
            });
            assert!(
                !prose.contains('\''),
                "case {case:?}: the lens writes a possessive with U+2019, got {prose:?}"
            );
            let terminal = choice_id.ends_with(state::NONE_OF_THESE_ID_SUFFIX);
            assert_eq!(
                prose.is_empty(),
                terminal,
                "case {case:?}: a best practice carries published prose and the terminal \
                 choice carries none, got {prose:?}"
            );
            assert!(
                terminal
                    || (CHOICE_DESCRIPTION_LENGTH.0..=CHOICE_DESCRIPTION_LENGTH.1)
                        .contains(&prose.len()),
                "case {case:?}: Description is @length{CHOICE_DESCRIPTION_LENGTH:?}, got {} \
                 character(s)",
                prose.len()
            );
        }
    }
}

/// Rule 3: the two documents the lens serves for a question, on every path that reports
/// them.
///
/// The rows are questions of three different pillars of the framework lens — two of them
/// questions this issue did not cite — beside a question of a lens whose content this
/// emulator authored, which publishes neither document.
#[tokio::test]
async fn a_questions_documents_are_served_under_the_lenss_content_release_on_every_path() {
    // (case, LensAlias, QuestionId)
    let rows: [(&str, &str, &str); 4] = [
        ("operational-excellence", FRAMEWORK_LENS, "organization-priorities"),
        ("security", FRAMEWORK_LENS, "identities"),
        ("cost-optimization", FRAMEWORK_LENS, COST_QUESTION),
        // A lens whose question content is this emulator's own: it publishes no document.
        ("content-not-published", "serverless", "serverless-ops-01"),
    ];

    // The release in those addresses is the lens's own published content release, held by
    // its catalog row rather than read off the version string it carries.
    assert_eq!(
        state::official_lens(FRAMEWORK_LENS).and_then(|lens| lens.content_release),
        Some(FRAMEWORK_CONTENT_RELEASE),
        "the framework lens's row must carry the content release its documents are served \
         under"
    );

    let client = Client::new();
    for (case, alias, question_id) in rows {
        let lens = state::official_lens(alias)
            .unwrap_or_else(|| panic!("case {case:?}: the catalog must carry {alias:?}"));
        let question = state::lens_question(alias, question_id)
            .unwrap_or_else(|| panic!("case {case:?}: {alias:?} must ask {question_id:?}"));
        let workload_id = workload_reviewing(&client, alias, case).await;

        let expected = lens.content_release.map(|release| {
            (
                published_document(release, alias, question_id, "helpful-resources"),
                published_document(release, alias, question_id, "improvement-plan"),
            )
        });

        let read = get_answer(&client, &workload_id, alias, question_id).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: expected GetAnswer 200, got {read:?}"
        );
        let written = update_answer(
            &client,
            &workload_id,
            alias,
            question_id,
            json!({ "SelectedChoices": [question.choice_id(0)] }),
        )
        .await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: expected UpdateAnswer 200, got {written:?}"
        );
        let re_read = get_answer(&client, &workload_id, alias, question_id).await;
        assert_eq!(
            re_read.status, 200,
            "case {case:?}: expected GetAnswer 200, got {re_read:?}"
        );

        // A write records an ANSWER; the documents describe the QUESTION, so all three
        // paths report the same pair.
        for (path, answer) in [
            ("GetAnswer", answer_of(&read)),
            ("UpdateAnswer", answer_of(&written)),
            ("GetAnswer-after-the-write", answer_of(&re_read)),
        ] {
            let case = format!("{case}/{path}");
            let helpful = text(&answer, "HelpfulResourceUrl");
            let improvement = text(&answer, "ImprovementPlanUrl");
            assert_eq!(
                (helpful.as_deref(), improvement.as_deref()),
                (
                    expected.as_ref().map(|(resources, _)| resources.as_str()),
                    expected.as_ref().map(|(_, plan)| plan.as_str()),
                ),
                "case {case:?}: expected the two documents the lens serves for the question, \
                 got {answer:?}"
            );
            for (member, url) in [
                ("HelpfulResourceUrl", helpful.clone()),
                ("ImprovementPlanUrl", improvement.clone()),
            ] {
                let Some(url) = url else { continue };
                assert!(
                    (URL_LENGTH.0..=URL_LENGTH.1).contains(&url.len()),
                    "case {case:?}: {member} is @length{URL_LENGTH:?}, got {} character(s)",
                    url.len()
                );
                // Each is a document of its own, not a section of another one.
                assert!(
                    !url.contains('#'),
                    "case {case:?}: {member} must address a document rather than a section \
                     of one, got {url:?}"
                );
            }
            if expected.is_some() {
                assert_ne!(
                    helpful, improvement,
                    "case {case:?}: the helpful resources and the improvement plan are two \
                     documents, got {helpful:?} twice"
                );
            }
        }
    }
}
