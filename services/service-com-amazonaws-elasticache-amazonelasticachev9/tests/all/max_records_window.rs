// SPDX-License-Identifier: CC0-1.0

//! The window each paginated describe serves its `MaxRecords` in, over the wire.
//!
//! The rule under test: a `MaxRecords` outside the window its own operation serves is refused
//! as the bad parameter value it is — HTTP 400, `InvalidParameterValue` — with the sentence
//! ElastiCache words for a page size, naming THAT operation's two bounds; a count inside the
//! window is served, and the page it answers with holds at most that many records. The window
//! is per operation: its minimum is the one the member documents, twenty where it documents
//! one and a single record where it documents none, and its maximum is the hundred records a
//! page of this service carries, which no member widens.
//!
//! The bounds below are written out rather than read from the service's own constants — a test
//! that built them from the constant the handler reads would pass whatever that constant said —
//! and their source is each member's own documentation: "Default: 100. Constraints: minimum 20;
//! maximum 100." for the cluster, engine-version and subnet-group describes
//! (`smithy_query(query="doc", shape="DescribeCacheClustersMessage", member="MaxRecords")`),
//! and "The maximum number of records to include in the response" alone for the service-update,
//! update-action and user describes (`smithy_query(query="doc",
//! shape="DescribeServiceUpdatesMessage", member="MaxRecords")`).
//!
//! The table is two-dimensional: one axis is the describe asked, the other is where the count
//! falls relative to that describe's bounds — each bound, one past each bound, no records at
//! all, a negative count and the largest integer the member can carry. So the rows span both
//! what the rule generalises over and the fact that two operations of one service publish
//! different windows.
//!
//! Every assertion goes over the wire through the same router the production emulator mounts,
//! with the shared [`crate::harness`] request builder and XML reader.

use crate::harness::{assert_refusal, params, Emulator};

/// One describe and the window its `MaxRecords` serves.
struct Window {
    /// The `Action` the request names.
    action: &'static str,
    /// An element every record of this describe's page carries, so a served page can be
    /// counted.
    record: &'static str,
    /// The smallest page it serves: the minimum the member documents, or one record when it
    /// documents none.
    min: i32,
    /// The largest page it serves.
    max: i32,
}

/// Every paginated describe whose page size this suite judges: the three whose `MaxRecords`
/// documents no minimum, and two of the ones that document the twenty-record minimum — so the
/// rows show the ceiling holding everywhere and the floor differing per operation.
const WINDOWS: &[Window] = &[
    Window {
        action: "DescribeServiceUpdates",
        record: "ServiceUpdateName",
        min: 1,
        max: 100,
    },
    Window {
        action: "DescribeUpdateActions",
        record: "ServiceUpdateName",
        min: 1,
        max: 100,
    },
    Window {
        action: "DescribeUsers",
        record: "UserId",
        min: 1,
        max: 100,
    },
    Window {
        action: "DescribeCacheEngineVersions",
        record: "EngineVersion",
        min: 20,
        max: 100,
    },
    Window {
        action: "DescribeCacheClusters",
        record: "CacheClusterId",
        min: 20,
        max: 100,
    },
];

/// Where a requested count falls relative to a window's bounds.
#[derive(Debug, Clone, Copy)]
enum At {
    /// The count itself, whatever the window is.
    Count(i32),
    /// One below the window's minimum.
    BelowMinimum,
    /// Exactly the window's minimum.
    Minimum,
    /// Exactly the window's maximum.
    Maximum,
    /// One above the window's maximum.
    AboveMaximum,
}

impl At {
    /// The count a row sends for `window`.
    fn count(self, window: &Window) -> i32 {
        match self {
            At::Count(count) => count,
            At::BelowMinimum => window.min - 1,
            At::Minimum => window.min,
            At::Maximum => window.max,
            At::AboveMaximum => window.max + 1,
        }
    }
}

/// The axis every window is walked along.
const POSITIONS: &[(&str, At)] = &[
    ("one below the minimum", At::BelowMinimum),
    ("at the minimum", At::Minimum),
    ("at the maximum", At::Maximum),
    ("one above the maximum", At::AboveMaximum),
    ("no records at all", At::Count(0)),
    ("a negative count", At::Count(-5)),
    ("the largest integer the member carries", At::Count(i32::MAX)),
];

/// How ElastiCache words a page size outside the window an operation serves: fixed text around
/// that operation's own two bounds.
fn invalid_page_size(min: i32, max: i32) -> String {
    format!("Invalid value for max records. Must be between {min} and {max}")
}

#[tokio::test]
async fn a_page_size_outside_the_operations_window_names_that_operations_bounds() {
    let emulator = Emulator::new();

    for window in WINDOWS {
        for &(position, at) in POSITIONS {
            let count = at.count(window);
            let case = format!("{} / MaxRecords {count} ({position})", window.action);
            let reply = emulator
                .call(window.action, &params(&[("MaxRecords", &count.to_string())]))
                .await;
            if (window.min..=window.max).contains(&count) {
                assert_eq!(
                    reply.status, 200,
                    "case {case:?}: a page size inside the window must be served, got {} {}",
                    reply.status, reply.body
                );
                let page = reply.all(window.record).len();
                assert!(
                    page <= usize::try_from(count).expect("a positive page size"),
                    "case {case:?}: a page holds at most the records asked for, got {page}"
                );
                continue;
            }
            assert_refusal(
                &case,
                &reply,
                400,
                "InvalidParameterValue",
                &invalid_page_size(window.min, window.max),
            );
        }
    }
}

#[tokio::test]
async fn the_smallest_page_a_window_serves_pages_the_whole_catalog() {
    let emulator = Emulator::new();

    // The floor is a page size the service really serves, not merely one it accepts: a walk at
    // the smallest page each window admits reports every record the unpaged answer holds,
    // exactly once and in the same order.
    for window in WINDOWS {
        let case = format!("{} at MaxRecords {}", window.action, window.min);
        let whole = emulator
            .call(
                window.action,
                &params(&[("MaxRecords", &window.max.to_string())]),
            )
            .await;
        assert_eq!(
            whole.status, 200,
            "case {case:?}: the unpaged read must be served, got {} {}",
            whole.status, whole.body
        );
        let expected: Vec<String> = whole
            .all(window.record)
            .into_iter()
            .map(str::to_string)
            .collect();

        let mut walked: Vec<String> = Vec::new();
        let mut marker: Option<String> = None;
        // The catalogues this service publishes are small, so a walk at the smallest page it
        // serves terminates well inside this bound; a walk that does not is the defect.
        for _ in 0..512 {
            let mut pairs = params(&[("MaxRecords", &window.min.to_string())]);
            if let Some(token) = marker.as_deref() {
                pairs.extend(params(&[("Marker", token)]));
            }
            let page = emulator.call(window.action, &pairs).await;
            assert_eq!(
                page.status, 200,
                "case {case:?}: every page must be served, got {} {}",
                page.status, page.body
            );
            let records = page.all(window.record);
            assert!(
                records.len() <= usize::try_from(window.min).expect("a positive page size"),
                "case {case:?}: a page holds at most {} records, got {}",
                window.min,
                records.len()
            );
            walked.extend(records.into_iter().map(str::to_string));
            marker = page.marker().map(str::to_string);
            if marker.is_none() {
                break;
            }
        }
        assert!(
            marker.is_none(),
            "case {case:?}: the walk must terminate, got {walked:?}"
        );
        assert_eq!(
            walked, expected,
            "case {case:?}: the walk must report every record once, in order"
        );
    }
}
