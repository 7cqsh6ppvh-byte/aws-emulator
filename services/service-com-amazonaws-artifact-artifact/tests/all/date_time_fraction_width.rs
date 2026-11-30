// SPDX-License-Identifier: CC0-1.0

//! How wide a fractional-seconds component this service writes onto a date-time it reports.
//!
//! RULE: every timestamp member of this service targets
//! `com.amazonaws.artifact#TimestampAttribute`, which the model marks
//! `@timestampFormat("date-time")` (`smithy_query(query="shape",shape="TimestampAttribute")`).
//! RFC 3339 makes the fractional-seconds component optional and leaves its WIDTH to the
//! writer, so the format alone does not settle a member's text; this service writes THREE
//! digits on every date-time it reports, whatever sub-second part the instant holds. An
//! instant stored on the second is therefore reported `...T00:00:00.000Z` rather than
//! `...T00:00:00Z`, and the digits are part of the rendering rather than of any one instant.
//!
//! The suite asserts that over a SET of inputs rather than one response: the rows differ
//! along operation, shape, member, whether the member is `@required` or optional-and-set,
//! whether the instant is a STORED calendar instant (the catalog's reporting periods and
//! publication instants, an agreement's effective dates) or one the CLOCK named when a
//! compliance inquiry was written, and — for the paged catalog — the page size the
//! enumeration was walked at, so an entry reached on a later page is held to the same
//! rendering as one on the first.
//!
//! The form is one service-wide rule, so each row is judged by the crate's one wire-form
//! assertion ([`crate::harness::assert_rendered_date_time`]) and this suite adds the width
//! on top of it.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    assert_rendered_date_time, call, emulator, get, get_compliance_inquiry_metadata,
    get_report_metadata, list_report_versions, page_size_case, settled_inquiry_status,
    walk_reports, CATALOG,
};

/// How many digits of a second every date-time this service reports carries.
const FRACTION_DIGITS: usize = 3;

/// The page sizes the catalog enumeration is walked at: the operation's own default (no
/// `maxResults`), the smallest page `MaxResultsAttribute`'s `@range 1..300` admits, and a
/// size that cuts the catalog into several pages without being its length.
const PAGE_SIZES: &[Option<i32>] = &[None, Some(1), Some(3)];

/// Assert one reported date-time is in this service's rendering AND carries exactly
/// [`FRACTION_DIGITS`] fractional-second digits.
fn assert_fraction_width(case: &str, member: &str, value: &Value) {
    assert_rendered_date_time(case, member, value);
    let text = value.as_str().unwrap_or_default();
    let fraction = text
        .rsplit_once('.')
        .map(|(_, tail)| tail.trim_end_matches('Z').len());
    assert_eq!(
        fraction,
        Some(FRACTION_DIGITS),
        "case {case:?}: {member} must carry exactly {FRACTION_DIGITS} fractional-second \
         digits, got {text:?}"
    );
}

/// Every date-time member of a record that is set, asserted by the rule.
fn assert_record(case: &str, record: &Value, members: &[&str]) -> usize {
    let mut asserted = 0usize;
    for member in members {
        let value = &record[*member];
        if value.is_null() {
            continue;
        }
        assert_fraction_width(case, member, value);
        asserted += 1;
    }
    asserted
}

/// `ReportSummary`'s date-time members
/// (`smithy_query(query="shape",shape="ReportSummary")`).
const SUMMARY_INSTANTS: &[&str] = &["periodStart", "periodEnd"];

/// `ReportDetail`'s date-time members
/// (`smithy_query(query="shape",shape="ReportDetail")`).
const DETAIL_INSTANTS: &[&str] = &["periodStart", "periodEnd", "createdAt", "lastModifiedAt"];

/// `CustomerAgreementSummary`'s date-time members
/// (`smithy_query(query="shape",shape="CustomerAgreementSummary")`).
const AGREEMENT_INSTANTS: &[&str] = &["effectiveStart", "effectiveEnd"];

/// `InquirySummary`/`InquiryDetail`'s date-time members
/// (`smithy_query(query="shape",shape="InquirySummary,InquiryDetail")`).
const INQUIRY_INSTANTS: &[&str] = &["createdAt", "updatedAt"];

/// RULE over the catalog's STORED calendar instants, across the whole paged enumeration:
/// every entry `ListReports` reports — on whichever page, at whichever page size — renders
/// its reporting period with the service's three-digit fraction, and so do the per-version
/// listing and the single-report projection the same entry is read back through.
#[tokio::test]
async fn every_catalog_instant_carries_a_three_digit_fraction() {
    let router = emulator();
    let mut asserted = 0usize;

    for size in PAGE_SIZES {
        let case = page_size_case(*size);
        let entries = walk_reports(&router, &case, *size).await;
        assert!(
            !entries.is_empty(),
            "case {case:?}: the enumeration must report entries for this rule to say anything"
        );
        for (page, summary) in &entries {
            let row = format!("{case} page {page} ListReports/ReportSummary");
            asserted += assert_record(&row, summary, SUMMARY_INSTANTS);
        }
    }

    for expected in CATALOG {
        let versions = list_report_versions(&router, &format!("?reportId={}", expected.id)).await;
        assert_eq!(
            versions.status, 200,
            "case {:?}: expected HTTP 200 from ListReportVersions, got {} with {:?}",
            expected.id, versions.status, versions.body
        );
        for summary in versions.reports() {
            let version = summary["version"].as_i64().unwrap_or_default();
            let row = format!(
                "ListReportVersions/ReportSummary {} v{version}",
                expected.id
            );
            asserted += assert_record(&row, summary, SUMMARY_INSTANTS);
        }

        let metadata = get_report_metadata(&router, &format!("?reportId={}", expected.id)).await;
        assert_eq!(
            metadata.status, 200,
            "case {:?}: expected HTTP 200 from GetReportMetadata, got {} with {:?}",
            expected.id, metadata.status, metadata.body
        );
        let row = format!("GetReportMetadata/ReportDetail {}", expected.id);
        asserted += assert_record(&row, &metadata.body["reportDetails"], DETAIL_INSTANTS);
    }

    assert!(
        asserted > 0,
        "the rule must be asserted over at least one reported instant, asserted {asserted}"
    );
}

/// RULE over the account's customer agreements: the same rendering, on a shape whose second
/// date-time member is optional, reached through another operation.
#[tokio::test]
async fn every_agreement_instant_carries_a_three_digit_fraction() {
    let router = emulator();
    let answer = get(&router, "/v1/customer-agreement/list").await;
    assert_eq!(
        answer.status, 200,
        "expected HTTP 200 from ListCustomerAgreements, got {} with {:?}",
        answer.status, answer.body
    );
    let agreements = answer.body["customerAgreements"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        !agreements.is_empty(),
        "the account must report agreements for this rule to say anything, got {:?}",
        answer.body
    );

    let mut asserted = 0usize;
    for (position, agreement) in agreements.iter().enumerate() {
        let row = format!("ListCustomerAgreements/CustomerAgreementSummary {position}");
        asserted += assert_record(&row, agreement, AGREEMENT_INSTANTS);
    }
    assert!(
        asserted > 0,
        "the rule must be asserted over at least one reported instant, asserted {asserted}"
    );
}

/// RULE over an instant the CLOCK named rather than one the catalog stores: a written
/// compliance inquiry's `createdAt`/`updatedAt`, read back before and after its processing
/// span, and the feedback `submittedAt` a write answers. A clock instant carries whatever
/// sub-second part it was taken at, so these rows are what tell a three-digit rendering from
/// one that reports the instant's own precision.
#[tokio::test]
async fn every_inquiry_instant_carries_a_three_digit_fraction() {
    let router = emulator();
    let created = call(
        &router,
        "POST",
        "/v1/compliance-inquiry/create",
        bytes(&json!({
            "name": "Data residency",
            "inquiryContent": { "query": "Where is customer data stored?" },
            "supportMode": "AI_ONLY",
        })),
    )
    .await;
    assert!(
        (200..300).contains(&created.status),
        "the create must be accepted, got {} with {:?}",
        created.status,
        created.body
    );
    let inquiry_id = created.body["complianceInquirySummary"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("the create reports the minted inquiry id, got {:?}", created.body))
        .to_string();

    let mut asserted = assert_record(
        "CreateComplianceInquiry/InquirySummary",
        &created.body["complianceInquirySummary"],
        INQUIRY_INSTANTS,
    );

    let pending = get_compliance_inquiry_metadata(&router, &inquiry_id).await;
    asserted += assert_record(
        "GetComplianceInquiryMetadata/InquiryDetail while processing",
        &pending.body["complianceInquiryDetail"],
        INQUIRY_INSTANTS,
    );

    // Waited out by POLLING for the condition the inquiry's clock-owed transition settles,
    // not by resting for a span.
    settled_inquiry_status(&router, "inquiry instants", &inquiry_id).await;

    let settled = get_compliance_inquiry_metadata(&router, &inquiry_id).await;
    asserted += assert_record(
        "GetComplianceInquiryMetadata/InquiryDetail once settled",
        &settled.body["complianceInquiryDetail"],
        INQUIRY_INSTANTS,
    );

    let listed = get(&router, "/v1/compliance-inquiry/list").await;
    for (position, summary) in listed.body["complianceInquirySummaries"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .enumerate()
    {
        let row = format!("ListComplianceInquiries/InquirySummary {position}");
        asserted += assert_record(&row, summary, INQUIRY_INSTANTS);
    }

    for (position, query) in queries(&router, &inquiry_id).await.iter().enumerate() {
        let row = format!("ListComplianceInquiryQueries/QuerySummary {position}");
        asserted += assert_record(&row, query, &["createdAt"]);
    }

    let feedback = call(
        &router,
        "PUT",
        "/v1/compliance-inquiry/putFeedback",
        bytes(&json!({
            "complianceInquiryId": inquiry_id,
            // `FeedbackRating`'s values (`smithy_query(query="shape",shape="FeedbackRating")`).
            "rating": "THUMBS_UP",
        })),
    )
    .await;
    assert_eq!(
        feedback.status, 200,
        "expected HTTP 200 from PutComplianceInquiryFeedback, got {} with {:?}",
        feedback.status, feedback.body
    );
    asserted += assert_record(
        "PutComplianceInquiryFeedback",
        &feedback.body,
        &["submittedAt"],
    );

    assert!(
        asserted > 0,
        "the rule must be asserted over at least one reported instant, asserted {asserted}"
    );
}

/// The queries one inquiry owns, as `ListComplianceInquiryQueries` reports them.
async fn queries(router: &MultiServiceRouter, inquiry_id: &str) -> Vec<Value> {
    let answer = get(
        router,
        &format!("/v1/compliance-inquiry/listQueries?complianceInquiryId={inquiry_id}"),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "expected HTTP 200 from ListComplianceInquiryQueries, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body["queries"].as_array().cloned().unwrap_or_default()
}

/// One JSON request body as the wire carries it.
fn bytes(body: &Value) -> ::bytes::Bytes {
    ::bytes::Bytes::from(body.to_string())
}
