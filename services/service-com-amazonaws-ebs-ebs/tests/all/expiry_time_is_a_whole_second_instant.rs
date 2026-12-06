// SPDX-License-Identifier: CC0-1.0

//! The granularity of the expiry instant this service reports.
//!
//! RULE: the deadline a snapshot's `Timeout` fixes is an instant at WHOLE-SECOND
//! granularity — a count of whole MINUTES (`StartSnapshotRequest$Timeout`,
//! `smithy_query(query="operation",operation="StartSnapshot")`) measured from the second its
//! anchor falls in — so the member that reports it is an integral number of epoch seconds on
//! the wire: `ExpiryTime` targets the bare `timestamp` `TimeStamp` in both listings
//! (`smithy_query(query="operation",operation="ListSnapshotBlocks,ListChangedBlocks")`) and
//! restJson1 puts a `timestamp` carrying no `@timestampFormat` on the wire as epoch seconds.
//! No sub-second remainder of the clock the anchor was read from is part of that instant, so
//! a response can carry none.
//!
//! The anchored arithmetic is asserted from the response's own members: a snapshot whose
//! deadline is still the one its start anchored reports exactly the second its `StartTime`
//! falls in plus its `Timeout`, and a snapshot whose deadline a write re-anchored reports a
//! whole second at or after that. Nothing here reads the host clock, and no row waits.
//!
//! Rows differ along where the window comes from — the modelled minimum `Timeout`, a value
//! inside the modelled range, the default a request that names none takes, and the modelled
//! maximum — crossed with what anchored the deadline (the call that started the snapshot, or
//! the last block written into it), with how the snapshot came to hold its blocks (inherited
//! from the parent it was started from, or written into it), and with which listing reports
//! the instant (`ListSnapshotBlocks` of one snapshot, `ListChangedBlocks` of two).

use crate::changed_blocks_between_snapshots::compared;
use crate::snapshot_block_loop::{
    block_bytes, checksum, complete_snapshot, list_blocks, member, put_block, router_with_engine,
    start_snapshot, timestamp_member, write_snapshot, Reply, BLOCK_SIZE,
};

use smithy_server_runtime::MultiServiceRouter;

/// One row of the window table: the `Timeout` the `StartSnapshot` request carries (`None` for
/// a request that names none) and the number of minutes that request gives the snapshot.
///
/// The bounds are `StartSnapshotRequest$Timeout`'s `range` 10..4320 minutes
/// (`smithy_query(query="operation",operation="StartSnapshot")`) and the default is the one
/// its documentation states: "If no value is specified, the timeout defaults to `60`
/// minutes."
struct Row {
    case: &'static str,
    timeout: Option<i32>,
    minutes: i64,
}

const ROWS: &[Row] = &[
    Row {
        case: "the modelled minimum Timeout",
        timeout: Some(10),
        minutes: 10,
    },
    Row {
        case: "a Timeout inside the modelled range",
        timeout: Some(90),
        minutes: 90,
    },
    Row {
        case: "the documented default Timeout, which no request names",
        timeout: None,
        minutes: 60,
    },
    Row {
        case: "the modelled maximum Timeout",
        timeout: Some(4320),
        minutes: 4320,
    },
];

impl Row {
    /// The `StartSnapshot` body this row sends for a snapshot started from `parent`.
    fn request(&self, parent: Option<&str>) -> serde_json::Value {
        let mut body = serde_json::json!({ "VolumeSize": 1 });
        if let Some(parent_snapshot_id) = parent {
            body["ParentSnapshotId"] = serde_json::json!(parent_snapshot_id);
        }
        if let Some(timeout) = self.timeout {
            body["Timeout"] = serde_json::json!(timeout);
        }
        body
    }

    /// The window this row asks for, in seconds: its `Timeout` is a count of whole minutes.
    fn window_seconds(&self) -> i64 {
        self.minutes * 60
    }
}

/// The instant `name` reports, in whole epoch seconds.
///
/// The member must be an INTEGRAL JSON number: that is the wire form of an `epoch-seconds`
/// timestamp whose value is a whole second, and the form a number carrying a sub-second
/// remainder is not — `serde_json` parses the latter as a float, which `as_i64` answers
/// `None` for, so a fractional value fails here with the value it reported.
fn whole_second_instant(case: &str, reply: &Reply, name: &str) -> i64 {
    let reported = reply
        .json()
        .get(name)
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    reported.as_i64().unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected {name} to be a whole number of epoch seconds, got {reported} \
             (in body {})",
            reply.json()
        )
    })
}

/// Start the row's snapshot from `parent` with no write of its own, seal it, and answer
/// `(its id, the second its reported `StartTime` falls in)`.
///
/// A snapshot that writes no block of its own keeps the deadline its START anchored, and
/// inheriting every block of a sealed parent is how it still holds content for a listing to
/// report: "The number of blocks that were written to the snapshot"
/// (`smithy_query(query="operation",operation="CompleteSnapshot")`) is zero for it, which is
/// the count its completion declares.
async fn sealed_child(router: &MultiServiceRouter, row: &Row, parent: &str) -> (String, i64) {
    let started = start_snapshot(router, &row.request(Some(parent))).await;
    assert_eq!(
        started.status, 201,
        "case {:?}: StartSnapshot must answer 201, got {} with body {}",
        row.case,
        started.status,
        String::from_utf8_lossy(&started.body)
    );
    let snapshot_id = member(&started, "SnapshotId");
    let start_time = timestamp_member(&started, "StartTime").unwrap_or_else(|| {
        panic!(
            "case {:?}: StartSnapshot must report a StartTime, got {}",
            row.case,
            started.json()
        )
    });

    let sealed = complete_snapshot(router, &snapshot_id, 0).await;
    assert_eq!(
        sealed.status, 202,
        "case {:?}: CompleteSnapshot must answer 202, got {} with body {}",
        row.case,
        sealed.status,
        String::from_utf8_lossy(&sealed.body)
    );

    // The second the start instant falls in, which is the second the deadline is anchored at.
    // `StartTime` is the instant the call was served and carries the precision the clock
    // reported it with; the deadline is a whole number of minutes from the second it fell in.
    (snapshot_id, start_time.floor() as i64)
}

/// Write the block `seed` fills at `block_index` of `snapshot_id`, asserting it was accepted.
async fn accepted_write(
    router: &MultiServiceRouter,
    case: &str,
    snapshot_id: &str,
    block_index: i32,
    seed: u8,
) {
    let data = block_bytes(seed);
    let expected = checksum(&data);
    let written = put_block(router, snapshot_id, block_index, data, BLOCK_SIZE, &expected).await;
    assert_eq!(
        written.status, 201,
        "case {case:?}: PutSnapshotBlock at index {block_index} must answer 201, got {} with \
         body {}",
        written.status,
        String::from_utf8_lossy(&written.body)
    );
}

/// `ListSnapshotBlocks` of `snapshot_id`, asserted to have answered 200.
async fn listed(router: &MultiServiceRouter, case: &str, snapshot_id: &str) -> Reply {
    let listing = list_blocks(router, snapshot_id, "").await;
    assert_eq!(
        listing.status, 200,
        "case {case:?}: ListSnapshotBlocks must answer 200, got {} with body {}",
        listing.status,
        String::from_utf8_lossy(&listing.body)
    );
    listing
}

/// RULE, with the arithmetic exact: a snapshot whose deadline is still the one its start
/// anchored reports an `ExpiryTime` of exactly the second its `StartTime` fell in plus the
/// whole minutes its `Timeout` names.
#[tokio::test]
async fn a_start_anchored_expiry_is_the_start_second_plus_the_timeout() {
    for row in ROWS {
        let (router, _engine) = router_with_engine();
        // A sealed parent holding one block, so the child holds content without writing any.
        let parent = write_snapshot(&router, row.case, 1, &[(0, 41)]).await;
        let (snapshot_id, start_second) = sealed_child(&router, row, &parent).await;

        let listing = listed(&router, row.case, &snapshot_id).await;
        let expiry = whole_second_instant(row.case, &listing, "ExpiryTime");
        assert_eq!(
            expiry,
            start_second + row.window_seconds(),
            "case {:?}: expected the reported ExpiryTime to be the start second \
             {start_second} plus {} second(s) of Timeout, got {expiry}",
            row.case,
            row.window_seconds()
        );

        // A listing is a read: the instant it reports does not move between reads.
        let again = listed(&router, row.case, &snapshot_id).await;
        assert_eq!(
            whole_second_instant(row.case, &again, "ExpiryTime"),
            expiry,
            "case {:?}: a second listing must report the same instant as the first ({expiry})",
            row.case
        );
    }
}

/// RULE, for the other anchor: a deadline a block write re-anchored is a whole second too,
/// and it is at or after the one the start anchored, because the write happened at or after
/// the start.
#[tokio::test]
async fn a_write_re_anchored_expiry_is_a_whole_second_at_or_after_the_start_anchored_one() {
    for row in ROWS {
        let (router, _engine) = router_with_engine();
        let started = start_snapshot(&router, &row.request(None)).await;
        assert_eq!(
            started.status, 201,
            "case {:?}: StartSnapshot must answer 201, got {} with body {}",
            row.case,
            started.status,
            String::from_utf8_lossy(&started.body)
        );
        let snapshot_id = member(&started, "SnapshotId");
        let start_second = timestamp_member(&started, "StartTime")
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: StartSnapshot must report a StartTime, got {}",
                    row.case,
                    started.json()
                )
            })
            .floor() as i64;

        // Two writes, so the deadline is re-anchored more than once before it is reported.
        accepted_write(&router, row.case, &snapshot_id, 0, 42).await;
        accepted_write(&router, row.case, &snapshot_id, 1, 43).await;
        let sealed = complete_snapshot(&router, &snapshot_id, 2).await;
        assert_eq!(
            sealed.status, 202,
            "case {:?}: CompleteSnapshot must answer 202, got {} with body {}",
            row.case,
            sealed.status,
            String::from_utf8_lossy(&sealed.body)
        );

        let listing = listed(&router, row.case, &snapshot_id).await;
        let expiry = whole_second_instant(row.case, &listing, "ExpiryTime");
        let start_anchored = start_second + row.window_seconds();
        assert!(
            expiry >= start_anchored,
            "case {:?}: expected the reported ExpiryTime to be at or after the deadline the \
             start anchored ({start_anchored} in epoch seconds), got {expiry}",
            row.case
        );
    }
}

/// RULE, over the OTHER listing that reports this instant: `ListChangedBlocks` reports the
/// expiry of the tokens it handed out, which is the instant of the snapshots under
/// comparison, so it is a whole second as well — and the one that expires first, because a
/// token handed out by either side stops naming a block then.
#[tokio::test]
async fn a_comparison_reports_a_whole_second_expiry_of_the_snapshots_it_compared() {
    for row in ROWS {
        let (router, _engine) = router_with_engine();
        // The first snapshot of the comparison, sealed and holding one block.
        let first = write_snapshot(&router, row.case, 1, &[(0, 51)]).await;
        // The second, started from it and holding one block of its own, so the comparison
        // reports a changed block and therefore hands out tokens.
        let started = start_snapshot(&router, &row.request(Some(&first))).await;
        assert_eq!(
            started.status, 201,
            "case {:?}: StartSnapshot must answer 201, got {} with body {}",
            row.case,
            started.status,
            String::from_utf8_lossy(&started.body)
        );
        let second = member(&started, "SnapshotId");
        accepted_write(&router, row.case, &second, 1, 52).await;
        let sealed = complete_snapshot(&router, &second, 1).await;
        assert_eq!(
            sealed.status, 202,
            "case {:?}: CompleteSnapshot must answer 202, got {} with body {}",
            row.case,
            sealed.status,
            String::from_utf8_lossy(&sealed.body)
        );

        let first_expiry =
            whole_second_instant(row.case, &listed(&router, row.case, &first).await, "ExpiryTime");
        let second_expiry = whole_second_instant(
            row.case,
            &listed(&router, row.case, &second).await,
            "ExpiryTime",
        );

        let comparison = compared(&router, row.case, &first, &second, "").await;
        let expiry = whole_second_instant(row.case, &comparison, "ExpiryTime");
        assert_eq!(
            expiry,
            first_expiry.min(second_expiry),
            "case {:?}: expected the comparison to report the earlier of the two snapshots' \
             expiry instants ({first_expiry} and {second_expiry}), got {expiry}",
            row.case
        );
    }
}
