// SPDX-License-Identifier: CC0-1.0

//! The instant `GetTraceSummaries` labels a page with, read against the window
//! the request named, end to end over the wire (the `Xray` harness in
//! [`super::xray_wire`]).
//!
//! One rule: `ApproximateTime` is "the start time of this page of results"
//! (`smithy_query(query="shape",shape="GetTraceSummariesResult",
//! model_path="services/service-com-amazonaws-xray-awsxray/smithy-model/com-amazonaws-xray-awsxray.json")`)
//! — the start of the RESULTS THAT PAGE SERVES, which is the start of the page's
//! own step of the requested window: the `StartTime` the request named for a
//! window no longer than one step, and one step-length per page back from the
//! requested `EndTime` beyond that. It is therefore an instant the request's own
//! bounds name, never a boundary of a clock grid the query did not ask about and
//! never later than the window asked about.
//!
//! The rows differ along what the rule generalises over: how the window sits
//! relative to the absolute hour grid (a boundary inside it, a boundary just
//! past its end, wholly inside one hour, starting on a boundary), its width (a
//! minute, ten minutes, part of an hour, two steps) and whether the window holds
//! a stored trace at all. The grid value each row would be labelled with is
//! written out beside the rule's own label, so a row only passes when the two
//! differ and the rule's one is reported.

use super::xray_wire::{
    array, close, root_document, summaries_body, trace_id, Xray, ALIGNED, HOUR,
};

/// One requested window, and what the rule says its first page is labelled with.
struct Case {
    label: &'static str,
    /// The window's bounds, as offsets from the hour boundary [`ALIGNED`].
    start: f64,
    end: f64,
    /// Whether a trace is stored inside the window.
    seeded: bool,
}

/// The windows every row below asks about: each is minutes to hours wide and
/// placed so the hour boundary it is near is NOT the instant the rule labels it
/// with, except where the request's own `StartTime` is that boundary.
fn cases() -> Vec<Case> {
    vec![
        Case {
            label: "a minute straddling an hour boundary",
            start: -30.0,
            end: 30.0,
            seeded: true,
        },
        Case {
            label: "ten minutes ending just before an hour boundary",
            start: -601.0,
            end: -1.0,
            seeded: true,
        },
        Case {
            label: "ten minutes beginning just after an hour boundary",
            start: 1.0,
            end: 601.0,
            seeded: true,
        },
        Case {
            label: "part of an hour, holding no trace",
            start: 1_234.0,
            end: 2_345.0,
            seeded: false,
        },
        Case {
            label: "a window starting exactly on an hour boundary",
            start: 0.0,
            end: 900.0,
            seeded: true,
        },
        Case {
            label: "two steps, off the grid by ten minutes",
            start: 600.0,
            end: 600.0 + 2.0 * HOUR,
            seeded: true,
        },
    ]
}

/// What the rule says the `index`th page of `[start, end)` is labelled with: the
/// start of the step that page serves, clipped to the requested `StartTime`.
///
/// Written out here rather than imported from the service, so the assertion
/// cannot agree with an implementation that is wrong.
fn served_start(start: f64, end: f64, index: usize) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let steps = (index + 1) as f64;
    let step_start = end - HOUR * steps;
    if step_start < start {
        return start;
    }
    step_start
}

/// The start of the absolute hour bucket the window ending at `end` closes in —
/// the label this read must NOT carry, written out so each row proves the two
/// values differ.
fn hour_bucket(end: f64) -> f64 {
    let floor = (end / HOUR).floor() * HOUR;
    if close(floor, end) {
        floor - HOUR
    } else {
        floor
    }
}

#[tokio::test]
async fn a_page_is_labelled_with_the_start_of_the_results_it_serves() {
    for case in cases() {
        let xray = Xray::new();
        let label = case.label;
        let start = ALIGNED + case.start;
        let end = ALIGNED + case.end;
        if case.seeded {
            let id = trace_id(11);
            let at = (start + end) / 2.0;
            let put = xray
                .put_segments(&[root_document(
                    "00000000000000b1",
                    &id,
                    "svc",
                    at,
                    Some(at + 0.25),
                )
                .to_string()])
                .await;
            assert_eq!(
                put.status, 200,
                "case {label:?}: seeding the trace must succeed, got {put:?}"
            );
        }

        let pages = xray
            .trace_summary_pages(&summaries_body(start, end, None))
            .await;
        for (index, page) in pages.iter().enumerate() {
            let at = page
                .get("ApproximateTime")
                .as_f64()
                .unwrap_or_else(|| panic!("case {label:?}: page {index} reports an instant"));
            let expected = served_start(start, end, index);
            assert!(
                close(at, expected),
                "case {label:?}: page {index} must be labelled {expected} (the start of the \
                 results it serves), got {at}"
            );
            assert!(
                at >= start && at <= end,
                "case {label:?}: page {index} must be labelled inside [{start}, {end}], got {at}"
            );
            // The defect this pins: the label is read off the requested bounds,
            // so it is not the absolute hour bucket the window closes in unless
            // the request itself named that instant.
            let bucket = hour_bucket(end);
            assert!(
                close(at, expected) && (!close(bucket, at) || close(bucket, start)),
                "case {label:?}: page {index} must not be labelled by the hour bucket {bucket}, \
                 got {at}"
            );
        }

        // The traces the window holds are still served, so labelling the answer
        // moved nothing off its page.
        let served: usize = pages
            .iter()
            .map(|page| array(&page.body, "TraceSummaries").len())
            .sum();
        assert_eq!(
            served,
            usize::from(case.seeded),
            "case {label:?}: the window must still serve its own traces, got {pages:?}"
        );
    }
}
