// SPDX-License-Identifier: CC0-1.0

//! How wide a fractional-seconds component a PUBLISHED reporting-period boundary is
//! reported with.
//!
//! RULE: `ReportSummary$periodStart`/`$periodEnd` and `ReportDetail$periodStart`/`$periodEnd`
//! target `com.amazonaws.artifact#TimestampAttribute`, which the model marks
//! `@timestampFormat("date-time")` (`smithy_query(query="shape",shape="TimestampAttribute")`)
//! and gives no sub-second precision. RFC 3339 makes the fractional-seconds component
//! optional and leaves its width to the writer, so the format alone does not settle a
//! boundary's text: the width is content of the REPORT that states the period, and every
//! operation that projects that report reports it at the width the stored record carries —
//! three digits for a report published at millisecond resolution, none for one published at
//! second resolution. Two reports whose boundaries fall on the same instant are therefore
//! reported differently, which is what no single service-wide width can do.
//!
//! The suite asserts that over a SET of inputs rather than one response: the rows are every
//! published report, which differ along the width their period is stated at (none and three
//! digits), the class they are published in, how many versions they hold and the instants
//! those versions cover; and each row is read through all three report projections
//! (`ListReports` across the whole paged enumeration at several page sizes,
//! `ListReportVersions` for every version, `GetReportMetadata` for the record itself), so a
//! width that holds in a listing and not in the single-record read fails here.
//!
//! The FORM of a date-time is one service-wide rule and is asserted by the crate's one form
//! assertion ([`crate::harness::assert_rendered_date_time`]); this suite adds the per-record
//! width on top of it. The width of a date-time this service names ITSELF — a record's
//! publication instants, an agreement's effective dates, an inquiry's clock instants — is
//! this service's own and is asserted by `crate::date_time_fraction_width`.

use std::collections::BTreeSet;
use std::sync::Arc;

use aws_smithy_schema_server::protocol::ServerProtocol;
use aws_smithy_types::DateTime;
use serde_json::Value;
use service_com_amazonaws_artifact_artifact::ops::types::ReportSummary;
use service_common::date_time_json::{
    DateTimeRestJson, FractionalSeconds, RecordFractionalSeconds,
};

use crate::harness::{
    assert_rendered_date_time, emulator, fraction_digits, get_report_metadata,
    list_report_versions, page_size_case, walk_reports, Expected, CATALOG,
};

/// The page sizes the catalog enumeration is walked at: the operation's own default (no
/// `maxResults`), the smallest page `MaxResultsAttribute`'s `@range 1..300` admits, and a
/// size that cuts the catalog into several pages without being its length.
const PAGE_SIZES: &[Option<i32>] = &[None, Some(1), Some(3)];

/// The two members that report a published reporting-period boundary, named as
/// `smithy_query(query="shape",shape="ReportSummary,ReportDetail")` spells them.
const PERIOD_MEMBERS: &[&str] = &["periodStart", "periodEnd"];

/// Assert one reported boundary carries exactly `digits` fractional-second digits — and is
/// a date-time of the instant it names at all.
fn assert_period_width(case: &str, member: &str, value: &Value, row: &Expected) {
    assert_rendered_date_time(case, member, value);
    let digits = row.period_fraction_digits;
    let source = if row.period_width_is_recorded {
        "a recorded width"
    } else {
        "a width this catalog infers"
    };
    let text = value.as_str().unwrap_or_default();
    let carried = fraction_digits(text);
    assert_eq!(
        carried, digits,
        "case {case:?}: {member} is reported at the width the stored report carries ({source}), \
         expected {digits} fractional-second digits, got {carried} in {text:?}"
    );
}

/// Every period member a record carries, at `row`'s width. Answers how many were asserted,
/// so a rule that reached no member cannot pass silently.
fn assert_record(case: &str, record: &Value, row: &Expected) -> usize {
    let mut asserted = 0usize;
    for member in PERIOD_MEMBERS {
        let value = &record[*member];
        if value.is_null() {
            continue;
        }
        assert_period_width(case, member, value, row);
        asserted += 1;
    }
    asserted
}

/// The catalog row the entry at `id` projects.
fn row_of(case: &str, id: &str) -> &'static Expected {
    CATALOG
        .iter()
        .find(|row| row.id == id)
        .unwrap_or_else(|| panic!("case {case:?}: {id} must be a published catalog row"))
}

/// RULE through `ListReports`: every entry of the whole paged enumeration, at every page
/// size, reports its period at the width the report that entry names carries.
#[tokio::test]
async fn a_listed_entry_reports_its_period_at_the_stored_reports_width() {
    let router = emulator();
    let mut asserted = 0usize;

    for size in PAGE_SIZES {
        let case = page_size_case(*size);
        let entries = walk_reports(&router, &case, *size).await;
        assert_eq!(
            entries.len(),
            CATALOG.len(),
            "case {case:?}: the enumeration must report every published report, got {} entries",
            entries.len()
        );
        for (page, summary) in &entries {
            let id = summary["id"].as_str().unwrap_or_default().to_string();
            let case = format!("{case} page {page} ListReports {id}");
            asserted += assert_record(&case, summary, row_of(&case, &id));
        }
    }

    assert!(
        asserted > 0,
        "the rule must be asserted over at least one reported boundary, asserted {asserted}"
    );
}

/// RULE through the per-version listing and the single-record read: the SAME record's width,
/// whichever projection reports it and whichever version is asked for, so two reads of one
/// stored report cannot disagree about the form of its period.
#[tokio::test]
async fn every_projection_of_one_report_reports_its_period_at_one_width() {
    let router = emulator();
    let mut asserted = 0usize;

    for row in CATALOG {
        let versions = list_report_versions(&router, &format!("?reportId={}", row.id)).await;
        assert_eq!(
            versions.status, 200,
            "case {:?}: ListReportVersions must be served, got {} with {:?}",
            row.id, versions.status, versions.body
        );
        assert_eq!(
            versions.reports().len(),
            row.versions.len(),
            "case {:?}: every published version must be reported, got {:?}",
            row.id,
            versions.body
        );
        for summary in versions.reports() {
            let version = summary["version"].as_i64().unwrap_or_default();
            let case = format!("ListReportVersions {} v{version}", row.id);
            asserted += assert_record(&case, summary, row);
        }

        for version in row.versions {
            let query = format!("?reportId={}&reportVersion={version}", row.id);
            let metadata = get_report_metadata(&router, &query).await;
            assert_eq!(
                metadata.status, 200,
                "case {:?}: GetReportMetadata must be served, got {} with {:?}",
                row.id, metadata.status, metadata.body
            );
            let case = format!("GetReportMetadata {} v{version}", row.id);
            asserted += assert_record(&case, &metadata.body["reportDetails"], row);
        }
    }

    assert!(
        asserted > 0,
        "the rule must be asserted over at least one reported boundary, asserted {asserted}"
    );
}

/// RULE, stated as the property that makes it a per-record width at all: one listing reports
/// boundaries at MORE THAN ONE width, and two entries that report the same instant are
/// rendered as their own records carry it. A service-wide width — whichever one — fails this.
///
/// Read over the rows whose width a recording discloses, so the property rests on evidence
/// rather than on a width this catalog inferred.
#[tokio::test]
async fn one_listing_reports_several_widths_for_the_same_instant() {
    let router = emulator();
    let case = "mixed widths";
    let entries = walk_reports(&router, case, None).await;

    let mut widths: BTreeSet<usize> = BTreeSet::new();
    // (the instant a boundary names, the width it was reported at) for every boundary the
    // enumeration reported for a row whose width is recorded.
    let mut by_instant: Vec<(String, usize)> = Vec::new();
    for (_, summary) in &entries {
        let id = summary["id"].as_str().unwrap_or_default().to_string();
        if !row_of(case, &id).period_width_is_recorded {
            continue;
        }
        for member in PERIOD_MEMBERS {
            let Some(text) = summary[*member].as_str() else {
                continue;
            };
            let width = fraction_digits(text);
            widths.insert(width);
            let second = text.split('.').next().unwrap_or(text).trim_end_matches('Z');
            by_instant.push((second.to_string(), width));
        }
    }

    assert!(
        widths.len() > 1,
        "case {case:?}: the published catalog states its periods at several widths, so one \
         listing must report more than one, got {widths:?}"
    );

    let shared: Vec<&(String, usize)> = by_instant
        .iter()
        .filter(|(instant, width)| {
            by_instant
                .iter()
                .any(|(other, seen)| other == instant && seen != width)
        })
        .collect();
    assert!(
        !shared.is_empty(),
        "case {case:?}: two reports state a boundary at the same instant and different \
         widths, so the listing must report that instant both ways, got {by_instant:?}"
    );
}

/// The instant the codec rows below report, on the second: 2024-11-01T00:00:00Z, the
/// boundary the recorded catalog carries both with and without a fractional group.
const CODEC_INSTANT: i64 = 1_730_419_200;

/// The width a test resolver answers for the record it is asked about, keyed by that
/// record's own id: the codec seam the service takes, driven with two records instead of
/// the stored catalog.
#[derive(Debug)]
struct WidthPerId(&'static [(&'static str, FractionalSeconds)]);

impl RecordFractionalSeconds for WidthPerId {
    fn identifies_record(&self, member: &str) -> bool {
        member == "com.amazonaws.artifact#ReportSummary$id"
    }

    fn fraction(&self, record: Option<&str>, _member: &str) -> FractionalSeconds {
        record
            .and_then(|id| {
                self.0
                    .iter()
                    .find(|(known, _)| *known == id)
                    .map(|(_, width)| *width)
            })
            .unwrap_or(FractionalSeconds::Milliseconds)
    }
}

/// RULE at the CODEC seam this service takes: the width is resolved from the RECORD the
/// entry reports and not from the instant, so one and the same instant in two entries of one
/// body is written at each entry's own width. Driven on the codec because that is where the
/// rule lives; the rows above assert the same rule end to end over HTTP.
#[test]
fn the_served_codec_writes_each_record_at_its_own_width() {
    const WIDE: &str = "report-0000000000000001";
    const NARROW: &str = "report-0000000000000002";
    let protocol = DateTimeRestJson::per_record(Arc::new(WidthPerId(&[
        (WIDE, FractionalSeconds::Milliseconds),
        (NARROW, FractionalSeconds::Canonical),
    ])));

    let rows: [(&str, &str, &str); 2] = [
        ("a record published at millisecond resolution", WIDE, "2024-11-01T00:00:00.000Z"),
        ("a record published at second resolution", NARROW, "2024-11-01T00:00:00Z"),
    ];
    for (case, id, expected) in rows {
        let summary = ReportSummary {
            id: Some(id.to_string()),
            period_start: Some(DateTime::from_secs(CODEC_INSTANT)),
            period_end: Some(DateTime::from_secs(CODEC_INSTANT)),
            ..ReportSummary::default()
        };
        let answered = protocol
            .serialize_output(&summary, &ReportSummary::SCHEMA, "ReportPeriodFraction", 200)
            .unwrap_or_else(|error| panic!("case {case:?}: the codec must serialize ({error})"));
        let bytes = answered
            .body()
            .bytes()
            .expect("the codec answers an in-memory body")
            .to_vec();
        let body: Value = serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "case {case:?}: the codec must answer JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        });
        for member in PERIOD_MEMBERS {
            let reported = body[*member].as_str().unwrap_or_default();
            assert_eq!(
                reported, expected,
                "case {case:?}: {member} is written at the width this record carries, expected \
                 {expected:?}, got {reported:?}"
            );
        }
    }
}
