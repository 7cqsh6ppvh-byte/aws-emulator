// SPDX-License-Identifier: CC0-1.0

//! A probe of the DOCUMENTED compliance-inquiry workflow, driven exactly as a client drives
//! it: `CreateComplianceInquiry`, then `ListComplianceInquiryQueries` polled until the
//! inquiry's query reaches a terminal `QueryStatus`, and then the answer read off that
//! record.
//!
//! Every assertion goes through the router, so the probe exercises routing, deserialization,
//! both handlers, the persisted state and serialization — the same path a client takes.
//!
//! What it pins is that the workflow TERMINATES with an observable answer: the poll reports
//! the inquiry's query from the first page onwards (`queries` is never an empty page for an
//! inquiry whose content carried something to process), the record leaves `PROCESSING`
//! because the CLOCK makes its processing due and not because anything was read, and from
//! that point the `response` and the `citations` supporting it are there to be read — which
//! is what a caller needs in order to surface the answer and attribute it. The poll waits
//! for that CONDITION, never for a span.

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, emulator, get, SETTLE_DEADLINE};

/// How long one turn of the poll rests before looking again — the interval a client would
/// poll at, and nothing the outcome depends on: the loop ends on the CONDITION.
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(20);

/// One page of one inquiry's query history.
async fn list_queries(router: &MultiServiceRouter, inquiry_id: &str) -> Vec<Value> {
    let answer = get(
        router,
        &format!("/v1/compliance-inquiry/listQueries?complianceInquiryId={inquiry_id}"),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "the poll must be served on every turn, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body["queries"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

#[tokio::test]
async fn polling_the_query_history_of_a_created_inquiry_reaches_a_readable_answer() {
    let router = emulator();

    // The submission: one text query asking after the compliance posture of one AWS service,
    // which is what the documented workflow starts with.
    let body = json!({
        "name": "Compliance posture",
        "inquiryContent": { "query": "Which compliance programs cover Amazon S3?" },
        "supportMode": "AI_ONLY",
    });
    let created = call(
        &router,
        "POST",
        "/v1/compliance-inquiry/create",
        Bytes::from(body.to_string()),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "the submission must be accepted with the modelled 202, got {} with {:?}",
        created.status, created.body
    );
    let summary = &created.body["complianceInquirySummary"];
    let inquiry_id = summary["id"].as_str().unwrap_or_else(|| {
        panic!("the create must report the inquiry it minted, got {summary:?}")
    });
    assert_eq!(
        summary["status"].as_str(),
        Some("PROCESSING"),
        "the create must answer with a non-terminal inquiry, got {summary:?}"
    );

    // The poll: the inquiry's query is reported from the first turn — an inquiry that
    // carried work never reports an empty page — and the clock is what takes it to a
    // terminal status.
    let deadline = std::time::Instant::now() + SETTLE_DEADLINE;
    let settled = loop {
        let queries = list_queries(&router, inquiry_id).await;
        assert_eq!(
            queries.len(),
            1,
            "the poll must report the one query the submission carried on every turn, got \
             {queries:?}"
        );
        let status = queries[0]["status"].as_str().unwrap_or_default();
        if status != "PROCESSING" {
            break queries[0].clone();
        }
        assert!(
            queries[0]["response"].is_null() && queries[0]["citations"].is_null(),
            "a query still being processed reports no answer, got {:?}",
            queries[0]
        );
        assert!(
            std::time::Instant::now() < deadline,
            "the query must reach a terminal status, got {:?}",
            queries[0]
        );
        std::thread::sleep(POLL_INTERVAL);
    };

    assert_eq!(
        settled["status"].as_str(),
        Some("COMPLETED"),
        "a submitted query whose processing is over is reported complete, got {settled:?}"
    );
    assert_eq!(
        settled["statusMessage"].as_str(),
        Some("Query processing is complete."),
        "the terminal record must carry the modelled QueryStatusMessage for it, got \
         {settled:?}"
    );
    assert_eq!(
        settled["queryIdentifier"].as_i64(),
        Some(1),
        "the inquiry's first query is numbered from 1, got {settled:?}"
    );

    // And the answer is there to be read and attributed.
    let response = settled["response"].as_str().unwrap_or_else(|| {
        panic!("a terminal query the corpus bears on must report its response, got {settled:?}")
    });
    let citations = settled["citations"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        !citations.is_empty(),
        "a reported response must name the sources it was drawn from, got {settled:?}"
    );
    for (index, citation) in citations.iter().enumerate() {
        let source_label = citation["sourceLabel"].as_str().unwrap_or_default();
        let source_link = citation["sourceLink"].as_str().unwrap_or_default();
        let source_content = citation["sourceContent"].as_str().unwrap_or_default();
        assert!(
            !source_label.is_empty() && source_label == source_link,
            "citation {index}: a cited source is named by the locator it is published at, got \
             {citation:?}"
        );
        assert!(
            source_link.starts_with("https://"),
            "citation {index}: a cited source must carry its published locator, got \
             {citation:?}"
        );
        assert!(
            response.contains(source_content),
            "citation {index}: the response is the passages it cites, got {response:?} \
             without {source_content:?}"
        );
    }

    // Reading the answer again changes nothing a later caller sees.
    let reread = list_queries(&router, inquiry_id).await;
    assert_eq!(
        reread,
        vec![settled.clone()],
        "polling again must report the same record, got {reread:?} after {settled:?}"
    );
}
