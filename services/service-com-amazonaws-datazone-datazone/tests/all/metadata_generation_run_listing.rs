// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `ListMetadataGenerationRuns`, the reporting operation that
//! reads a domain's metadata generation runs back out of the store.
//!
//! [`crate::metadata_generation_runs`] drives the family's lifecycle (start, read, cancel)
//! and covers the listing with one filter at a time and one row per page. This suite pins
//! the parts of the listing rule that leaves open, each over a TABLE of inputs:
//!
//! 1. A page carries at most `maxResults` rows and a `nextToken` only while rows are left,
//!    so walking the pages at ANY page size reports every run of the domain exactly once,
//!    in the one order the unpaged listing reports them.
//! 2. `maxResults` outside the range the model declares on it is refused, and both
//!    published bounds are accepted.
//! 3. The filters narrow JOINTLY: a run is reported only when it satisfies every filter the
//!    request carries, and a combination no run satisfies reports an empty page.
//! 4. A listing is scoped to the domain it addresses: no run of another domain is reported
//!    in it, and a domain holding no runs reports an empty page.
//! 5. A listing reports the status the CLOCK owes a run — the one write a reporting
//!    operation makes — so a run the clock has finished is found by the status filter of
//!    the status it has reached, and not by the one it was accepted in.
//!
//! Every case asserts on the HTTP answer alone, so a handler that answered from anything
//! other than the stored runs fails here.

use crate::harness::Emulator;
use crate::metadata_generation_runs::{asset, cancel, list, listed_ids, start};
use serde_json::{json, Value};
use service_com_amazonaws_datazone_datazone::state::{
    METADATA_GENERATION_RUN_STATUS_CANCELED, METADATA_GENERATION_RUN_STATUS_IN_PROGRESS,
    METADATA_GENERATION_RUN_STATUS_SUBMITTED, METADATA_GENERATION_RUN_STATUS_SUCCEEDED,
};
use std::time::{Duration, Instant};

/// A GENEROUS deadline for the statuses the clock owes a run, far longer than the spans
/// the service gives them, so a loaded host still reaches them. The wait is for the
/// CONDITION; this only bounds how long it is looked for.
const RUN_DEADLINE: Duration = Duration::from_secs(90);

/// How long to wait between two looks at a condition the clock owes.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The statuses a started run of this emulator passes through, in order: what a listing
/// may report for a run nobody canceled.
const STARTED_RUN_STATUSES: &[&str] = &[
    METADATA_GENERATION_RUN_STATUS_SUBMITTED,
    METADATA_GENERATION_RUN_STATUS_IN_PROGRESS,
    METADATA_GENERATION_RUN_STATUS_SUCCEEDED,
];

/// Two asset types metadata generation supports, so a `targetIdentifier` filter has more
/// than one kind of target to choose between.
const GLUE_TABLE: &str = "amazon.datazone.GlueTableAssetType";
const RELATIONAL_TABLE: &str = "amazon.datazone.RelationalTable";

/// The `id` of the asset a create answered with.
fn created_id(created: &Value) -> String {
    created
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("<absent>")
        .to_string()
}

/// Start one run against `target` generating `types`, answering the run's own id.
async fn started_run(
    dz: &Emulator,
    domain: &str,
    project: &str,
    target: &str,
    types: &[&str],
) -> String {
    let started = start(
        dz,
        domain,
        json!({
            "owningProjectIdentifier": project,
            "target": { "type": "ASSET", "identifier": target },
            "types": types,
        }),
    )
    .await;
    assert_eq!(
        started.status, 200,
        "starting a run of {types:?} against {target}: expected 200, got {} {:?}",
        started.status, started.body
    );
    started.s("id")
}

/// The `(id, status)` of every row of a listing, in the order the listing reported them.
fn listed_statuses(body: &Value) -> Vec<(String, String)> {
    body.get("items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    (
                        item.get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("<absent>")
                            .to_string(),
                        item.get("status")
                            .and_then(Value::as_str)
                            .unwrap_or("<absent>")
                            .to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The `nextToken` a listing answered with, if it carried one.
fn next_token(body: &Value) -> Option<String> {
    body.get("nextToken")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// A domain with a project and two supported targets, plus four runs over them — two per
/// target, with types that overlap between targets so no single filter isolates a run.
///
/// Answers `(domain, project, [targets], [runs])`, the runs in the order they were started.
async fn fixture(dz: &Emulator, name: &str) -> (String, String, Vec<String>, Vec<String>) {
    let domain = dz.available_domain(name).await;
    let project = dz.project(&domain, &format!("{name} owner")).await;
    let mut targets = Vec::new();
    for (asset_name, asset_type) in [
        (format!("{name} first target"), GLUE_TABLE),
        (format!("{name} second target"), RELATIONAL_TABLE),
    ] {
        let created = asset(dz, &domain, &project, &asset_name, asset_type).await;
        targets.push(created_id(&created));
    }
    let mut runs = Vec::new();
    for (target_index, types) in [
        (0usize, vec!["BUSINESS_DESCRIPTIONS"]),
        (0, vec!["BUSINESS_NAMES", "BUSINESS_GLOSSARY_ASSOCIATIONS"]),
        (1, vec!["BUSINESS_DESCRIPTIONS"]),
        (1, vec!["BUSINESS_NAMES"]),
    ] {
        runs.push(started_run(dz, &domain, &project, &targets[target_index], &types).await);
    }
    (domain, project, targets, runs)
}

#[tokio::test]
async fn every_page_size_walks_the_domains_runs_exactly_once() {
    let dz = Emulator::new();
    let (domain, _project, _targets, runs) = fixture(&dz, "metadata-generation-paging").await;

    // The order the listing reports, read once without a page size: the order every walk
    // of the pages has to reproduce.
    let unpaged = list(&dz, &domain, "").await;
    assert_eq!(
        unpaged.status, 200,
        "the unpaged listing expected 200, got {} {:?}",
        unpaged.status, unpaged.body
    );
    let order = listed_ids(&unpaged.body);
    let mut sorted_runs = runs.clone();
    sorted_runs.sort();
    let mut sorted_order = order.clone();
    sorted_order.sort();
    assert_eq!(
        sorted_order, sorted_runs,
        "the unpaged listing expected every run of the domain, got {:?}",
        unpaged.body
    );
    assert!(
        next_token(&unpaged.body).is_none(),
        "a listing that reported every run expected no token, got {:?}",
        unpaged.body
    );

    // Every page size from one row to more rows than the domain holds, plus the top of the
    // modelled range: whichever it is, the pages together are the listing.
    for page_size in [1usize, 2, 3, 4, 5, 50] {
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0usize;
        loop {
            let query = match &token {
                Some(token) => format!("?maxResults={page_size}&nextToken={token}"),
                None => format!("?maxResults={page_size}"),
            };
            let answer = list(&dz, &domain, &query).await;
            assert_eq!(
                answer.status, 200,
                "page size {page_size}, page {pages}: expected 200, got {} {:?}",
                answer.status, answer.body
            );
            let ids = listed_ids(&answer.body);
            assert!(
                ids.len() <= page_size,
                "page size {page_size}, page {pages}: expected at most {page_size} rows, got {ids:?}"
            );
            token = next_token(&answer.body);
            assert!(
                token.is_none() || ids.len() == page_size,
                "page size {page_size}, page {pages}: a token came with a short page {ids:?}"
            );
            walked.extend(ids);
            pages += 1;
            assert!(
                pages <= order.len() + 1,
                "page size {page_size}: the pages never ran out after {pages} of them, walked {walked:?}"
            );
            if token.is_none() {
                break;
            }
        }
        assert_eq!(
            walked, order,
            "page size {page_size}: walking the pages expected the listing's own order, got {walked:?}"
        );
    }
}

/// One `maxResults` a request names, and the page size the listing admits it as.
///
/// The bounds are the `@range` the model declares on this operation's `maxResults` (min 1,
/// max 50, smithy_query operation="ListMetadataGenerationRuns"); the rows are each
/// published bound, one step past each of them, and a value no page size at all.
struct PageSizeCase {
    /// The value as it travels on the query string.
    named: &'static str,
    /// The page size that value asks for, or `None` when it is outside the modelled range
    /// and so refused. Carried as a number rather than parsed back out of `named`, so a
    /// row cannot degrade into an expectation of no rows.
    page_size: Option<usize>,
}

#[tokio::test]
async fn max_results_outside_the_modelled_range_is_refused() {
    let dz = Emulator::new();
    let (domain, _project, _targets, runs) = fixture(&dz, "metadata-generation-page-size").await;

    for case in [
        PageSizeCase {
            named: "1",
            page_size: Some(1),
        },
        PageSizeCase {
            named: "50",
            page_size: Some(50),
        },
        PageSizeCase {
            named: "0",
            page_size: None,
        },
        PageSizeCase {
            named: "51",
            page_size: None,
        },
        PageSizeCase {
            named: "-1",
            page_size: None,
        },
    ] {
        let label = case.named;
        let answer = list(&dz, &domain, &format!("?maxResults={label}")).await;
        match case.page_size {
            Some(page_size) => {
                assert_eq!(
                    answer.status, 200,
                    "maxResults={label}: expected 200, got {} {:?}",
                    answer.status, answer.body
                );
                let rows = listed_ids(&answer.body).len();
                let expected = page_size.min(runs.len());
                assert_eq!(
                    rows, expected,
                    "maxResults={label}: expected {expected} rows, got {:?}",
                    answer.body
                );
            }
            None => assert_eq!(
                (answer.status, answer.error_code.as_str()),
                (400, "ValidationException"),
                "maxResults={label}: expected a 400 ValidationException, got {} {:?}",
                answer.status,
                answer.body
            ),
        }
    }
}

/// One listing request and the runs it must report, named by their index in the fixture.
struct FilterCase {
    label: &'static str,
    /// The filters, as the query of the listing's URI: `{0}` and `{1}` stand for the
    /// fixture's two targets, so a row names a target without knowing its minted id.
    query: &'static str,
    expect: &'static [usize],
}

#[tokio::test]
async fn the_filters_narrow_the_listing_jointly() {
    let dz = Emulator::new();
    let (domain, _project, targets, runs) = fixture(&dz, "metadata-generation-filters").await;

    // The three runs the cases name a status for are CANCELED, which is terminal, so their
    // status cannot drift under the clock while the cases run. The fourth is left alone.
    for index in [0usize, 1, 2] {
        let canceled = cancel(&dz, &domain, &runs[index]).await;
        assert_eq!(
            canceled.status, 200,
            "canceling run {index}: expected 200, got {} {:?}",
            canceled.status, canceled.body
        );
    }

    for case in [
        FilterCase {
            label: "a status and a type, over both targets",
            query: "?status=CANCELED&type=BUSINESS_DESCRIPTIONS",
            expect: &[0, 2],
        },
        FilterCase {
            label: "a status, a type and the first target",
            query: "?status=CANCELED&type=BUSINESS_DESCRIPTIONS&targetIdentifier={0}",
            expect: &[0],
        },
        FilterCase {
            label: "a status and the second target",
            query: "?status=CANCELED&targetIdentifier={1}",
            expect: &[2],
        },
        FilterCase {
            label: "one of the several types of one run, with that run's target",
            query: "?status=CANCELED&type=BUSINESS_GLOSSARY_ASSOCIATIONS&targetIdentifier={0}",
            expect: &[1],
        },
        FilterCase {
            label: "a type and a target, with no status named",
            query: "?type=BUSINESS_NAMES&targetIdentifier={1}",
            expect: &[3],
        },
        FilterCase {
            label: "a type one run generates and a target it is not against",
            query: "?type=BUSINESS_GLOSSARY_ASSOCIATIONS&targetIdentifier={1}",
            expect: &[],
        },
        FilterCase {
            label: "a status no run of that type is in",
            query: "?status=SUCCEEDED&type=BUSINESS_DESCRIPTIONS",
            expect: &[],
        },
        FilterCase {
            label: "a target that names no asset of the domain",
            query: "?targetIdentifier=nosuchtarget",
            expect: &[],
        },
    ] {
        let query = case
            .query
            .replace("{0}", &targets[0])
            .replace("{1}", &targets[1]);
        let answer = list(&dz, &domain, &query).await;
        assert_eq!(
            answer.status, 200,
            "case {:?}: expected 200, got {} {:?}",
            case.label, answer.status, answer.body
        );
        let mut reported = listed_ids(&answer.body);
        reported.sort();
        let mut expected: Vec<String> = case.expect.iter().map(|index| runs[*index].clone()).collect();
        expected.sort();
        assert_eq!(
            reported, expected,
            "case {:?} ({query}): expected {expected:?}, got {:?}",
            case.label, answer.body
        );
        assert!(
            next_token(&answer.body).is_none(),
            "case {:?}: a page that reported every match expected no token, got {:?}",
            case.label,
            answer.body
        );
    }
}

#[tokio::test]
async fn a_listing_reports_only_the_addressed_domains_runs() {
    let dz = Emulator::new();
    let (first_domain, _project, _targets, first_runs) =
        fixture(&dz, "metadata-generation-scope-one").await;
    let (second_domain, _second_project, _second_targets, second_runs) =
        fixture(&dz, "metadata-generation-scope-two").await;

    for (domain, own, other) in [
        (&first_domain, &first_runs, &second_runs),
        (&second_domain, &second_runs, &first_runs),
    ] {
        let answer = list(&dz, domain, "").await;
        assert_eq!(
            answer.status, 200,
            "listing {domain}: expected 200, got {} {:?}",
            answer.status, answer.body
        );
        let mut reported = listed_ids(&answer.body);
        reported.sort();
        let mut expected = own.to_vec();
        expected.sort();
        assert_eq!(
            reported, expected,
            "listing {domain}: expected its own runs {expected:?}, got {:?}",
            answer.body
        );
        for run in other {
            assert!(
                !reported.contains(run),
                "listing {domain}: reported {run}, which belongs to the other domain: {:?}",
                answer.body
            );
        }
        for row in answer
            .body
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            assert_eq!(
                row.get("domainId").and_then(Value::as_str),
                Some(domain.as_str()),
                "listing {domain}: a row named another domain: {row:?}"
            );
        }
    }

    // A domain of its own, holding no runs at all: an empty page, not a refusal.
    let empty_domain = dz.available_domain("metadata-generation-scope-empty").await;
    let empty = list(&dz, &empty_domain, "").await;
    assert_eq!(
        (empty.status, listed_ids(&empty.body)),
        (200, Vec::<String>::new()),
        "a domain holding no runs expected an empty page, got {} {:?}",
        empty.status,
        empty.body
    );
    assert!(
        next_token(&empty.body).is_none(),
        "an empty page expected no token, got {:?}",
        empty.body
    );
}

#[tokio::test]
async fn a_listing_reports_the_status_the_clock_owes_a_run() {
    let dz = Emulator::new();
    let domain = dz.available_domain("metadata-generation-listed-clock").await;
    let project = dz.project(&domain, "metadata generation listed clock").await;
    let created = asset(&dz, &domain, &project, "clocked target", GLUE_TABLE).await;
    let target = created_id(&created);
    let run = started_run(&dz, &domain, &project, &target, &["BUSINESS_DESCRIPTIONS"]).await;

    // The run is listed from the moment it is started, in one of the statuses a run of
    // this emulator goes through — never in a status nothing put it in.
    let accepted = list(&dz, &domain, "").await;
    let listed = listed_statuses(&accepted.body);
    assert_eq!(
        listed.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(),
        vec![run.clone()],
        "the listing expected the started run, got {:?}",
        accepted.body
    );
    assert!(
        listed
            .iter()
            .all(|(_, status)| STARTED_RUN_STATUSES.contains(&status.as_str())),
        "the listed run expected a status a started run reaches, got {listed:?}"
    );

    // Look again until the listing filtered by the status the clock owes the run reports
    // it: the wait is for that CONDITION, never for a fixed time.
    let started_at = Instant::now();
    let finished = loop {
        let answer = list(
            &dz,
            &domain,
            &format!("?status={METADATA_GENERATION_RUN_STATUS_SUCCEEDED}"),
        )
        .await;
        if answer.status == 200 && listed_ids(&answer.body) == vec![run.clone()] {
            break answer;
        }
        assert!(
            started_at.elapsed() < RUN_DEADLINE,
            "the run was never listed as {METADATA_GENERATION_RUN_STATUS_SUCCEEDED}: last answer {} {:?}",
            answer.status,
            answer.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };
    assert_eq!(
        listed_statuses(&finished.body),
        vec![(
            run.clone(),
            METADATA_GENERATION_RUN_STATUS_SUCCEEDED.to_string()
        )],
        "the filtered listing expected the run in the status the clock owed it, got {:?}",
        finished.body
    );

    // And it is no longer found by the status it was accepted in, nor by any other.
    for status in [
        METADATA_GENERATION_RUN_STATUS_SUBMITTED,
        METADATA_GENERATION_RUN_STATUS_CANCELED,
    ] {
        let answer = list(&dz, &domain, &format!("?status={status}")).await;
        assert_eq!(
            (answer.status, listed_ids(&answer.body)),
            (200, Vec::<String>::new()),
            "the run has moved on, so the {status} filter expected nothing, got {} {:?}",
            answer.status,
            answer.body
        );
    }
}
