// SPDX-License-Identifier: CC0-1.0

//! The QUERY HISTORY one compliance inquiry reports, and the HANDLE each of its citations
//! names its source by, end to end over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes. Two rules are under test:
//!
//! * `ListComplianceInquiryQueries` reports ONE `QuerySummary` per unit of work the
//!   submitted `inquiryContent` carries — a single text query submits one, and an uploaded
//!   document one per section it names ("List of file sections/sheets to process",
//!   `InquiryFileContent$fileSections`), the document as a whole when it names none —
//!   numbered from 1 in `queryIdentifier` order, with every member the model requires
//!   populated. So the listing of an inquiry whose content carried something to process is
//!   never an empty page, whatever page size it is walked at; only a submission carrying
//!   nothing to process owns no query at all.
//! * a citation names the compliance source it quotes by the LOCATOR that source is
//!   published at: `sourceLabel` and `sourceLink` both carry that locator
//!   (`smithy_query(query="shape",shape="Citation")`: "Label identifying the compliance
//!   source" / "Link to the compliance source"), and `sourceContent` is a passage the
//!   document published there really publishes — so the triple identifies one published
//!   document and a reader following the link reaches the material the passage was quoted
//!   from.
//!
//! The rows differ along what those rules generalise over: the FORM of the submission (a
//! text query and an uploaded document), how many units of work it carries (one, two,
//! three), whether the submitted content names terms the published corpus bears on (a
//! compliance question about one AWS service, one about a compliance programme, and terms no
//! published source carries), whether it carries anything to process at all, and the page
//! size the history is walked at. The citation rule is asserted over EVERY source the
//! service's published corpus holds, not only the kind a recorded answer happens to quote.

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_artifact_artifact::state::{
    published_compliance_sources, ComplianceSource,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{assert_rendered_date_time, call, emulator, get, settled_inquiry_status};

/// `QueryStatus`'s values (`smithy_query(query="shape",shape="QueryStatus")`), one of which
/// every reported record carries in its `@required` `status`.
const QUERY_STATUSES: &[&str] = &["PROCESSING", "COMPLETED", "FAILED"];

/// `QueryStatusMessage`'s values
/// (`smithy_query(query="shape",shape="QueryStatusMessage")`), one of which every reported
/// record carries in its `@required` `statusMessage`.
const QUERY_STATUS_MESSAGES: &[&str] = &[
    "Query processing is complete.",
    "Query processing is in-progress.",
    "An internal error occurred while processing the query. Try again at a later time.",
    "Query is pending human review.",
    "Query contains restricted or unsupported content.",
];

/// `ReviewType`'s values (`smithy_query(query="shape",shape="ReviewType")`), one of which a
/// record reporting a review type carries.
const REVIEW_TYPES: &[&str] = &["HUMAN", "AI"];

/// `LongStringAttribute`'s published maximum (`@length(min: 1, max: 2048)`), which `query`,
/// `response` and a citation's `sourceContent` and `sourceLink` all target.
const LONG_STRING_MAX: usize = 2048;

/// The most passages one answer cites — the bound the answer plane states
/// (`crate::state::ANSWER_CITATION_CAPACITY`), spelled out here so a changed bound fails
/// this suite instead of redefining what it asserts.
const CITATION_BOUND: usize = 4;

/// One submission, and the query history the inquiry it creates must report.
struct Row {
    case: &'static str,
    body: Value,
    /// The text each reported record must carry, in `queryIdentifier` order — one entry per
    /// unit of work the submitted content carries. Empty for a submission that carried
    /// nothing to process.
    units: &'static [&'static str],
}

/// A `CreateComplianceInquiry` body for a single submitted query.
fn text_body(name: &str, query: &str) -> Value {
    json!({ "name": name, "inquiryContent": { "query": query } })
}

/// A `CreateComplianceInquiry` body for an uploaded document processed section by section.
/// `content` is the document's bytes, base64 as the wire form of a blob member.
fn file_body(name: &str, content: &str, sections: &[&str]) -> Value {
    json!({
        "name": name,
        "inquiryContent": { "fileContent": { "content": content, "fileSections": sections } },
    })
}

/// The submissions this suite covers.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a single text query asking after one AWS service's compliance posture",
            body: text_body(
                "Storage",
                "What compliance programs does Amazon S3 fall under?",
            ),
            units: &["What compliance programs does Amazon S3 fall under?"],
        },
        Row {
            case: "a single text query naming one compliance programme",
            body: text_body("Examination", "Which SOC reports does AWS publish?"),
            units: &["Which SOC reports does AWS publish?"],
        },
        Row {
            case: "a single text query naming terms no published source carries",
            body: text_body("Unknown", "zzqqxx wibblewobble nonexistentcomplianceterm"),
            units: &["zzqqxx wibblewobble nonexistentcomplianceterm"],
        },
        Row {
            case: "an uploaded document naming no section",
            body: file_body("Vendor questionnaire", "cXVlc3Rpb25uYWlyZQ==", &[]),
            // The document as a whole is the one unit of work, under the title the
            // submission carried.
            units: &["Vendor questionnaire"],
        },
        Row {
            case: "an uploaded document naming one section",
            body: file_body(
                "One section",
                "cXVlc3Rpb25uYWlyZQ==",
                &["Amazon S3 compliance programs"],
            ),
            units: &["Amazon S3 compliance programs"],
        },
        Row {
            case: "an uploaded document naming three sections",
            body: file_body(
                "Three sections",
                "cXVlc3Rpb25uYWlyZQ==",
                &[
                    "ISO 27001 certification scope",
                    "PCI DSS cardholder data",
                    "zzqqxx wibblewobble",
                ],
            ),
            units: &[
                "ISO 27001 certification scope",
                "PCI DSS cardholder data",
                "zzqqxx wibblewobble",
            ],
        },
        Row {
            case: "an uploaded document carrying nothing to process",
            body: file_body("Empty upload", "", &[]),
            units: &[],
        },
    ]
}

/// Create one inquiry and answer the `InquiryId` it minted.
async fn create(router: &MultiServiceRouter, case: &str, body: &Value) -> String {
    let answer = call(
        router,
        "POST",
        "/v1/compliance-inquiry/create",
        Bytes::from(body.to_string()),
    )
    .await;
    assert_eq!(
        answer.status, 202,
        "case {case:?}: the submission must be accepted, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body["complianceInquirySummary"]["id"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: the create must report an inquiry id, got {:?}",
                answer.body
            )
        })
        .to_string()
}

/// One page of one inquiry's query history, at `max_results` and resuming at `token`.
async fn page(
    router: &MultiServiceRouter,
    case: &str,
    inquiry_id: &str,
    max_results: Option<i32>,
    token: Option<&str>,
) -> (Vec<Value>, Option<String>) {
    let mut uri = format!("/v1/compliance-inquiry/listQueries?complianceInquiryId={inquiry_id}");
    if let Some(size) = max_results {
        uri.push_str(&format!("&maxResults={size}"));
    }
    if let Some(cursor) = token {
        uri.push_str(&format!("&nextToken={cursor}"));
    }
    let answer = get(router, &uri).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: listing an inquiry's queries must succeed, got {} with {:?}",
        answer.status, answer.body
    );
    let queries = answer.body["queries"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let next = answer.body["nextToken"].as_str().map(str::to_string);
    (queries, next)
}

/// The WHOLE query history of one inquiry, walked at `max_results` until no token is
/// returned.
async fn walk(
    router: &MultiServiceRouter,
    case: &str,
    inquiry_id: &str,
    max_results: Option<i32>,
    units: usize,
) -> Vec<Value> {
    let mut records: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    let mut pages = 0usize;
    loop {
        pages += 1;
        assert!(
            pages <= units + 1,
            "case {case:?}: a walk of {units} records at maxResults={max_results:?} must \
             terminate, got {pages} pages"
        );
        let (queries, next) = page(router, case, inquiry_id, max_results, token.as_deref()).await;
        if let Some(size) = max_results {
            assert!(
                i32::try_from(queries.len()).unwrap_or(i32::MAX) <= size,
                "case {case:?}: page {pages} must be cut at maxResults={size}, got {} records",
                queries.len()
            );
        }
        records.extend(queries);
        match next {
            None => break,
            Some(issued) => token = Some(issued),
        }
    }
    records
}

/// Wait for the transition the CLOCK owes `inquiry_id` and answer its whole query history.
async fn settled_history(
    router: &MultiServiceRouter,
    case: &str,
    inquiry_id: &str,
    units: usize,
) -> Vec<Value> {
    let status = settled_inquiry_status(router, case, inquiry_id).await;
    let expected_status = if units == 0 { "FAILED" } else { "COMPLETED" };
    assert_eq!(
        status, expected_status,
        "case {case:?}: an inquiry carrying {units} unit(s) of work settles to \
         {expected_status:?}, got {status:?}"
    );
    walk(router, case, inquiry_id, None, units).await
}

#[tokio::test]
async fn the_history_reports_one_record_per_unit_of_work_the_submission_carried() {
    let router = emulator();
    let sources = published_compliance_sources();

    for row in rows() {
        let case = row.case;
        let id = create(&router, case, &row.body).await;
        let records = settled_history(&router, case, &id, row.units.len()).await;

        assert_eq!(
            records.len(),
            row.units.len(),
            "case {case:?}: the history must report one record per unit of work the \
             submission carried, expected {} record(s), got {records:?}",
            row.units.len()
        );
        assert_eq!(
            records.is_empty(),
            row.units.is_empty(),
            "case {case:?}: a submission that carried work must never report an empty \
             history, got {records:?}"
        );

        for (position, unit) in row.units.iter().enumerate() {
            let record = &records[position];
            assert_eq!(
                record["queryIdentifier"].as_i64(),
                Some(position as i64 + 1),
                "case {case:?}: record {position} must report its sequential identifier \
                 numbered from 1, got {record:?}"
            );
            assert_eq!(
                record["query"].as_str(),
                Some(*unit),
                "case {case:?}: record {position} must report the unit of work it was \
                 submitted as, got {record:?}"
            );
            let status = record["status"].as_str().unwrap_or_default();
            assert!(
                QUERY_STATUSES.contains(&status),
                "case {case:?}: record {position} must report one of QueryStatus's values \
                 {QUERY_STATUSES:?}, got {status:?}"
            );
            assert_eq!(
                status, "COMPLETED",
                "case {case:?}: record {position} must have left PROCESSING once the \
                 inquiry's processing was due, got {record:?}"
            );
            let message = record["statusMessage"].as_str().unwrap_or_default();
            assert!(
                QUERY_STATUS_MESSAGES.contains(&message),
                "case {case:?}: record {position} must report one of QueryStatusMessage's \
                 values {QUERY_STATUS_MESSAGES:?}, got {message:?}"
            );
            if let Some(review_type) = record["reviewType"].as_str() {
                assert!(
                    REVIEW_TYPES.contains(&review_type),
                    "case {case:?}: record {position} must report one of ReviewType's values \
                     {REVIEW_TYPES:?}, got {review_type:?}"
                );
            }
            assert_rendered_date_time(case, "queries[].createdAt", &record["createdAt"]);

            // The answer, when the corpus holds material bearing on this unit of work: the
            // response is the cited passages and every citation names a published source.
            let citations = record["citations"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            match record["response"].as_str() {
                None => assert!(
                    citations.is_empty(),
                    "case {case:?}: record {position} reports no response, so it cites \
                     nothing, got {citations:?}"
                ),
                Some(response) => {
                    assert!(
                        !citations.is_empty(),
                        "case {case:?}: record {position} reports a response, so it must name \
                         the sources it was drawn from, got {record:?}"
                    );
                    assert!(
                        !response.is_empty()
                            && response.chars().count() <= LONG_STRING_MAX
                            && !response.contains(['<', '>']),
                        "case {case:?}: record {position} must report a response inside \
                         LongStringAttribute's bounds, got {response:?}"
                    );
                    for (index, citation) in citations.iter().enumerate() {
                        assert_citation_names_a_published_source(
                            &format!("{case:?} record {position} citation {index}"),
                            &sources,
                            citation,
                        );
                        let quoted = citation["sourceContent"].as_str().unwrap_or_default();
                        assert!(
                            response.contains(quoted),
                            "case {case:?}: record {position} must report the passages it \
                             cites, got {response:?} without {quoted:?}"
                        );
                    }
                }
            }
        }

        // No page size under-reports the history: a walk cut at every size enumerates the
        // same records, in the same order, as the unpaged read.
        for size in [1, 2, 300] {
            let walked = walk(&router, case, &id, Some(size), row.units.len()).await;
            assert_eq!(
                walked, records,
                "case {case:?}: a walk at maxResults={size} must enumerate the whole history, \
                 got {walked:?} where the unpaged read reports {records:?}"
            );
        }
    }
}

/// Assert `citation` names one source the corpus publishes, by the locator it is published
/// at, and quotes a passage that same document publishes.
fn assert_citation_names_a_published_source(
    at: &str,
    sources: &[ComplianceSource],
    citation: &Value,
) {
    let source_label = citation["sourceLabel"].as_str().unwrap_or_else(|| {
        panic!("case {at}: a citation must name its source, got {citation:?}")
    });
    let source_link = citation["sourceLink"].as_str().unwrap_or_else(|| {
        panic!("case {at}: a citation must link to its source, got {citation:?}")
    });
    let source_content = citation["sourceContent"].as_str().unwrap_or_else(|| {
        panic!("case {at}: a citation must quote its source, got {citation:?}")
    });

    // The handle a published document is identified by is the locator it is published at, so
    // the member that NAMES the source and the member that LINKS to it carry that one value.
    assert_eq!(
        source_label, source_link,
        "case {at}: a citation must name its source by the locator it is published at, \
         expected {source_link:?}, got {source_label:?}"
    );
    let cited = sources
        .iter()
        .find(|source| source.link == source_link)
        .unwrap_or_else(|| {
            panic!(
                "case {at}: a cited source must be one the corpus publishes, got \
                 {source_link:?}"
            )
        });
    assert!(
        cited.passages.iter().any(|passage| passage == source_content),
        "case {at}: a citation must quote a passage the source it names publishes, WHOLE and \
         as published, got {source_content:?} against {:?}",
        cited.passages
    );
    assert!(
        source_link.starts_with("https://")
            && (1..=LONG_STRING_MAX).contains(&source_link.chars().count()),
        "case {at}: a citation must carry the published locator of its source, got \
         {source_link:?}"
    );
}

#[tokio::test]
async fn every_published_source_is_cited_by_the_locator_it_is_published_at() {    let router = emulator();
    let sources = published_compliance_sources();
    assert!(
        !sources.is_empty(),
        "the service must hold published compliance material for an inquiry to be answered \
         out of, got none"
    );

    for source in &sources {
        // The query names what this document is about, which is how a client asks a question
        // the document answers — so the answer is drawn from it and its citation can be
        // read.
        let case = source.title.clone();
        let id = create(&router, &case, &text_body("Sources", &source.subject)).await;
        let records = settled_history(&router, &case, &id, 1).await;
        assert_eq!(
            records.len(),
            1,
            "case {case:?}: a single submitted query reports one record, got {records:?}"
        );
        let citations = records[0]["citations"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert!(
            !citations.is_empty(),
            "case {case:?}: a query naming what a published document is about must be \
             answered out of a published source, got {:?}",
            records[0]
        );
        for (index, citation) in citations.iter().enumerate() {
            assert_citation_names_a_published_source(
                &format!("{case:?} citation {index}"),
                &sources,
                citation,
            );
        }
        // And the document the query is about leads the answer, named by its own locator.
        assert_eq!(
            citations[0]["sourceLabel"].as_str(),
            Some(source.link.as_str()),
            "case {case:?}: a query naming what one published document is about must be \
             answered out of that document first, got {citations:?}"
        );

        // The answer carries the passages it found, up to the bound the answer plane states
        // and never past it; the leading source contributes every passage of its own the
        // query's terms were found in, so no published passage is dropped short of that
        // bound and the remainder of the budget goes to the next-best sources.
        assert!(
            citations.len() <= CITATION_BOUND,
            "case {case:?}: an answer cites at most {CITATION_BOUND} passages, got \
             {citations:?}"
        );
        let bearing = source
            .passages
            .iter()
            .filter(|passage| {
                source
                    .subject
                    .split_whitespace()
                    .any(|term| passage.to_lowercase().contains(&term.to_lowercase()))
            })
            .count();
        let from_leading = citations
            .iter()
            .filter(|citation| citation["sourceLabel"].as_str() == Some(source.link.as_str()))
            .count();
        assert_eq!(
            from_leading,
            bearing.min(CITATION_BOUND),
            "case {case:?}: the leading source must contribute every passage of its own the \
             query's terms were found in, up to {CITATION_BOUND}, expected {} of its {} \
             published passages, got {citations:?}",
            bearing.min(CITATION_BOUND),
            source.passages.len()
        );
    }
}
