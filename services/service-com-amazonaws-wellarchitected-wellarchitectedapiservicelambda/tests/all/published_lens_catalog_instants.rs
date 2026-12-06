// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for ONE rule about a lens Amazon Web Services publishes: every
//! catalog member its summary reports — `Description`, `LensVersion`, `CreatedAt` and
//! `UpdatedAt` — is that lens's OWN published datum, reported as AWS publishes it. None of
//! them is read off another member (the day the `LensVersion` string names) and none is
//! spelled from the lens's `LensName`.
//!
//! The rules pinned here, each over a table:
//!
//! 1. Each lens reports the catalog data AWS publishes for IT: the version string, the
//!    instant it was created and the instant it was last revised, stated here as values of
//!    their own rather than read back out of the catalog the response is served from.
//! 2. Those instants are independent of the version string in both directions: the catalog
//!    holds a lens whose published instant falls on an earlier day than the one its version
//!    names, lenses published at a time of day inside that day, and a lens revised long
//!    after it — so neither instant can be derived from the version, and neither is the
//!    start of a day.
//!
//! The rows differ along what the rule generalises over: the lens, the version AWS publishes
//! it at, and whether its published instants fall before, inside or after the day that
//! version names.
//!
//! SOURCE of every value pinned below: the data AWS's lens catalog publishes for those
//! lenses (<https://docs.aws.amazon.com/wellarchitected/latest/userguide/lenses.html>), the
//! same source `state::OFFICIAL_LENS_CATALOG` carries per row — fixed published catalog
//! data, the same for every account, Region and run, with no part taken from a request or
//! from state. Values are stated here so this suite checks the catalog rather than echoing
//! it; the whole-catalog consistency rules (a second read, `GetLens` agreement, paging and
//! Region invariance) are pinned by `super::official_lens_catalog_publication_data`, and the
//! published description TEXT of a row by `super::published_lens_text_and_documents`.
//!
//! Requests go through the real `MultiServiceRouter`, so routing, restJson1
//! (de)serialization, boundary constraint validation and the handler all run as they do in
//! production. The client is the shared `super::workload_harness`.

use serde_json::Value;

use service_com_amazonaws_wellarchitected_wellarchitectedapiservicelambda::state;

use super::workload_harness::Client;

/// The page `ListLenses` is asked for: `MaxResults`'s modelled ceiling
/// (`@range(min: 1, max: 50)`), which holds the whole AWS-official catalog at once.
const FULL_PAGE: usize = 50;

/// Seconds in a day: what a published instant is checked against to show it names a time of
/// day rather than the start of one.
const SECONDS_PER_DAY: f64 = 86_400.0;

/// Where each lens's published instants fall relative to the day its `LensVersion` names —
/// the three cases AWS's catalog holds, which is what makes the pair independent of the
/// version string in both directions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AgainstVersionDay {
    /// Published on an EARLIER day than the one the version names.
    Before,
    /// Published at a time of day inside the day the version names.
    Inside,
    /// Last revised after the day the version names had passed.
    RevisedAfter,
}

/// Rule 1 and 2's rows: the lenses whose publication instants AWS's lens catalog states,
/// with the `LensVersion` each is published at and where those instants fall relative to the
/// day that version names.
///
/// (case, LensAlias, LensVersion, CreatedAt, UpdatedAt, where the instants fall)
const PUBLISHED_CATALOG_DATA: [(&str, &str, &str, f64, f64, AgainstVersionDay); 5] = [
    // The one lens AWS has published revisions of: created years before, and last revised
    // after, the day the version it carries now names.
    (
        "revised-since-its-version-was-published",
        "wellarchitected",
        "2025-02-25",
        1_568_405_610.0,
        1_790_853_813.0,
        AgainstVersionDay::RevisedAfter,
    ),
    (
        "published-before-its-version-day",
        "connectedmobility",
        "2024-03-26",
        1_711_050_610.0,
        1_711_050_610.0,
        AgainstVersionDay::Before,
    ),
    (
        "another-lens-published-before-its-version-day",
        "devops",
        "2024-03-26",
        1_711_049_123.0,
        1_711_049_123.0,
        AgainstVersionDay::Before,
    ),
    (
        "published-inside-its-version-day",
        "containerbuild",
        "2024-03-26",
        1_711_463_669.0,
        1_711_463_669.0,
        AgainstVersionDay::Inside,
    ),
    (
        "another-lens-published-inside-its-version-day",
        "dataanalytics",
        "2024-03-26",
        1_711_460_006.0,
        1_711_460_006.0,
        AgainstVersionDay::Inside,
    ),
];

/// One member of a JSON object as text, empty when the object carries none.
fn text(value: &Value, name: &str) -> String {
    value
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The instant `stamp` names, in epoch seconds — how restJson1 carries a `Timestamp`.
fn epoch_seconds(stamp: &str) -> f64 {
    ::aws_smithy_types::DateTime::from_str(stamp, ::aws_smithy_types::date_time::Format::DateTime)
        .unwrap_or_else(|error| panic!("a published instant must parse: {stamp:?} ({error})"))
        .as_secs_f64()
}

/// `ListLenses` over the AWS-official half of the catalog, in one page.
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
    let summaries = answer
        .body
        .get("LensSummaries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        summaries.len(),
        state::OFFICIAL_LENS_CATALOG.len(),
        "case {case:?}: expected one summary per catalog row, got {summaries:?}"
    );
    summaries
}

/// The summary of ONE lens among `summaries`, by the `LensAlias` that names it.
fn summary_of(summaries: &[Value], alias: &str, case: &str) -> Value {
    summaries
        .iter()
        .find(|summary| text(summary, "LensAlias") == alias)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: {alias:?} must be listed, got {summaries:?}"))
}

/// Rules 1 and 2, over [`PUBLISHED_CATALOG_DATA`].
#[tokio::test]
async fn a_published_lens_reports_the_version_and_instants_aws_publishes_for_it() {
    let client = Client::new();
    let summaries = official_summaries(&client, "published-data").await;
    // Where the instants each row reported fall relative to the day its version names,
    // read off the responses: the catalog must show all three.
    let mut reported_cases: Vec<AgainstVersionDay> = Vec::new();

    for (case, alias, version, created, updated, against) in PUBLISHED_CATALOG_DATA {
        let summary = summary_of(&summaries, alias, case);
        assert_eq!(
            text(&summary, "LensVersion"),
            version,
            "case {case:?}: expected the version AWS publishes this lens at, got {summary:?}"
        );

        let reported_created = summary
            .get("CreatedAt")
            .and_then(Value::as_f64)
            .unwrap_or_else(|| panic!("case {case:?}: expected a CreatedAt, got {summary:?}"));
        let reported_updated = summary
            .get("UpdatedAt")
            .and_then(Value::as_f64)
            .unwrap_or_else(|| panic!("case {case:?}: expected an UpdatedAt, got {summary:?}"));
        assert_eq!(
            reported_created, created,
            "case {case:?}: expected CreatedAt {created}, got {summary:?}"
        );
        assert_eq!(
            reported_updated, updated,
            "case {case:?}: expected UpdatedAt {updated}, got {summary:?}"
        );
        assert!(
            reported_created <= reported_updated,
            "case {case:?}: a lens is created no later than it is revised, got {summary:?}"
        );

        // Neither instant is the start of a day, so neither can have been read off a date
        // string; and each falls where AWS published it relative to the day its version
        // names, which is what makes the pair independent of that string in both
        // directions.
        let version_day = epoch_seconds(&format!("{version}T00:00:00Z"));
        for (member, at) in [
            ("CreatedAt", reported_created),
            ("UpdatedAt", reported_updated),
        ] {
            assert!(
                at % SECONDS_PER_DAY != 0.0,
                "case {case:?}: {member} is an instant inside a day, got {at} in {summary:?}"
            );
        }
        let reported_against = if reported_updated >= version_day + SECONDS_PER_DAY {
            AgainstVersionDay::RevisedAfter
        } else if reported_created < version_day {
            AgainstVersionDay::Before
        } else {
            AgainstVersionDay::Inside
        };
        assert_eq!(
            reported_against, against,
            "case {case:?}: expected the published instants to fall {against:?} the day \
             {version:?} names, got {summary:?}"
        );
        reported_cases.push(reported_against);
    }

    // All three cases are present in what the catalog reported, so the independence holds
    // in both directions rather than in one.
    for wanted in [
        AgainstVersionDay::Before,
        AgainstVersionDay::Inside,
        AgainstVersionDay::RevisedAfter,
    ] {
        assert!(
            reported_cases.contains(&wanted),
            "case {wanted:?}: the catalog must report a lens whose instants fall {wanted:?} \
             the day its version names, got {reported_cases:?}"
        );
    }
}
