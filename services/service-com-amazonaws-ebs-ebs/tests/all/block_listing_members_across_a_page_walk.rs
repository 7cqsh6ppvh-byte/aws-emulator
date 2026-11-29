// SPDX-License-Identifier: CC0-1.0

//! Which members a block listing reports on EVERY page of a whole paginated walk, over both
//! listings of this service.
//!
//! RULE: an optional output member of a block listing is reported from what the model says it
//! describes, so the page an answer happens to carry decides only the members that are OF
//! that page.
//!
//! * `ExpiryTime` ("The time when the BlockToken expires"), `VolumeSize` ("The size of the
//!   volume in GB") and `BlockSize` ("The size of the blocks in the snapshot, in bytes")
//!   — `smithy_query(query="operation",operation="ListSnapshotBlocks,ListChangedBlocks")` —
//!   all describe the SNAPSHOT a listing resolved, so a SNAPSHOT listing reports all three on
//!   every answer that resolved the snapshot: the first page of a walk, every continuation
//!   page reached through a `NextToken`, the last page, and a page that reports no block at
//!   all, which `MaxResults` ("Even if additional blocks can be retrieved from the snapshot,
//!   the request can return less blocks than MaxResults or an empty array of blocks") makes a
//!   page of any listing.
//! * A COMPARISON reports the three only on an answer that reports a changed block: an answer
//!   that reports none states that the two snapshots hold the same content over the range it
//!   covers and nothing about the geometry of either (recorded behaviour).
//!
//! The VALUE of `ExpiryTime` is asserted too, not only its presence: it is the one deadline
//! the listing's snapshot carries, so every page of ONE walk must report the same instant —
//! a client that reads the deadline off whichever page it is holding gets the same answer.
//!
//! The sibling suite `output_members_of_a_block_listing` asserts the same rule on SINGLE
//! answers, over a table of why a page reports nothing; this one asserts it across a walk
//! that really paginates, whose rows differ along the `MaxResults` the walk is bounded by
//! (named or not, at each modelled bound and inside the range), along how many pages that
//! makes, and along pages reached by a `NextToken` rather than by a `StartingBlockIndex`.

use crate::changed_blocks_between_snapshots::{compared, sealed_snapshot};
use crate::snapshot_block_loop::{
    list_blocks, router, timestamp_member, write_snapshot, Reply, BLOCK_SIZE,
};

/// The three optional members both listings describe their snapshot(s) with.
const SNAPSHOT_DESCRIBING_MEMBERS: [&str; 3] = ["ExpiryTime", "VolumeSize", "BlockSize"];

/// `MaxResults` is modelled `range 100..10000`
/// (`smithy_query(query="shape",shape="com.amazonaws.ebs#MaxResults")`), and a request that
/// names none is paged at this service's default, which is that smallest admitted page.
const SMALLEST_MAX_RESULTS: i32 = 100;

/// The largest `MaxResults` the model admits.
const LARGEST_MAX_RESULTS: i32 = 10_000;

/// The block indexes the walked snapshot holds: a dense run plus one sparse high index, so a
/// walk bounded by the smallest admitted page takes a full page and then a short one.
fn walked_indexes() -> Vec<i32> {
    let mut indexes: Vec<i32> = (0..SMALLEST_MAX_RESULTS).collect();
    indexes.push(1_500);
    indexes
}

/// The blocks to write at `indexes`, each index carrying its own payload.
fn blocks_at(indexes: &[i32]) -> Vec<(i32, u8)> {
    indexes
        .iter()
        .map(|index| {
            let seed = u8::try_from(index % 251).expect("a value below 251 fits a u8");
            (*index, seed)
        })
        .collect()
}

/// The indexes the walked lineage's child writes of its own: one more than the smallest
/// admitted page, so the comparison against its parent also takes a full page and a short
/// one, and none of them is the index it inherits.
fn changed_walk_indexes() -> Vec<i32> {
    let mut indexes: Vec<i32> = (1..=SMALLEST_MAX_RESULTS).collect();
    indexes.push(1_500);
    indexes
}

/// No walk of these fixtures can take more pages than this; a walk that does is not
/// converging, so the loop stops instead of running forever.
const PAGE_LIMIT: usize = 16;

/// The block indexes an answer of `array` reported, in the order it reported them.
fn page_indexes(case: &str, reply: &Reply, array: &str) -> Vec<i32> {
    let answer = reply.json();
    let reported = answer.get(array).and_then(serde_json::Value::as_array);
    assert!(
        reported.is_some(),
        "case {case:?}: every answer must report {array}, got {answer}"
    );
    reported
        .map(|entries| {
            entries
                .iter()
                .map(|entry| {
                    entry
                        .get("BlockIndex")
                        .and_then(serde_json::Value::as_i64)
                        .and_then(|index| i32::try_from(index).ok())
                        .unwrap_or(-1)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The `NextToken` an answer carries, or `None` when it carries none.
fn next_token(reply: &Reply) -> Option<String> {
    reply
        .json()
        .get("NextToken")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

/// The `ExpiryTime` an answer reported, as the epoch seconds restJson1 puts a timestamp on
/// the wire as.
fn reported_expiry(case: &str, reply: &Reply) -> f64 {
    timestamp_member(reply, "ExpiryTime").unwrap_or_else(|| {
        panic!(
            "case {case:?}: every answer that resolved a snapshot must report an ExpiryTime, \
             got {}",
            reply.json()
        )
    })
}

/// RULE, asserted on one answer of a SNAPSHOT listing: the geometry of the snapshot the
/// listing is of and the expiry of its block tokens, whatever the page reported. Answers the
/// expiry instant it reported, so a caller can compare it across the pages of one walk.
fn assert_snapshot_members(case: &str, reply: &Reply, volume_size: i64) -> f64 {
    let answer = reply.json();
    assert_eq!(
        answer.get("VolumeSize").and_then(serde_json::Value::as_i64),
        Some(volume_size),
        "case {case:?}: every answer must report the volume size of the snapshot it is of, \
         got {answer}"
    );
    assert_eq!(
        answer.get("BlockSize").and_then(serde_json::Value::as_i64),
        Some(i64::from(BLOCK_SIZE)),
        "case {case:?}: every answer must report the block size of the snapshot it is of, \
         got {answer}"
    );
    reported_expiry(case, reply)
}

/// RULE, asserted on one answer of a COMPARISON: an answer that reports a changed block
/// reports the geometry of the snapshots it compared and the expiry of the tokens it handed
/// out; one that reports none reports the empty list alone.
fn assert_comparison_members(
    case: &str,
    reply: &Reply,
    reports_changed_blocks: bool,
    volume_size: i64,
) -> Option<f64> {
    let answer = reply.json();
    if !reports_changed_blocks {
        for member in SNAPSHOT_DESCRIBING_MEMBERS {
            assert!(
                answer.get(member).is_none(),
                "case {case:?}: an answer that reports no changed block must omit {member}, \
                 got {answer}"
            );
        }
        return None;
    }
    assert_eq!(
        answer.get("VolumeSize").and_then(serde_json::Value::as_i64),
        Some(volume_size),
        "case {case:?}: an answer reporting a changed block must report the volume size of \
         the snapshots it compared, got {answer}"
    );
    assert_eq!(
        answer.get("BlockSize").and_then(serde_json::Value::as_i64),
        Some(i64::from(BLOCK_SIZE)),
        "case {case:?}: an answer reporting a changed block must report the block size of \
         the snapshots it compared, got {answer}"
    );
    Some(reported_expiry(case, reply))
}

/// Append `bound` as a `maxResults` query parameter, where the row names one.
fn max_results_query(bound: Option<i32>, extra: &str) -> String {
    let mut query = match bound {
        Some(max_results) => format!("maxResults={max_results}"),
        None => String::new(),
    };
    if !extra.is_empty() {
        if !query.is_empty() {
            query.push('&');
        }
        query.push_str(extra);
    }
    query
}

/// One row of the walk table: the case, the `MaxResults` each page of the walk is bounded by
/// (`None` for a walk that names none), and the number of pages the walk must take.
type WalkRow = (&'static str, Option<i32>, usize);

/// Rows differ along where the page bound comes from and therefore along how many pages the
/// same listing takes: the default a request naming no `MaxResults` is paged at, that same
/// bound named explicitly (the modelled minimum), a bound inside the modelled range that
/// fits the whole listing, and the modelled maximum.
const WALK_ROWS: &[WalkRow] = &[
    (
        "a walk that names no MaxResults, paged at this service's default",
        None,
        2,
    ),
    (
        "a walk bounded by the smallest MaxResults the model admits",
        Some(SMALLEST_MAX_RESULTS),
        2,
    ),
    (
        "a walk bounded inside the modelled range, wide enough for the whole listing",
        Some(SMALLEST_MAX_RESULTS + 50),
        1,
    ),
    (
        "a walk bounded by the largest MaxResults the model admits",
        Some(LARGEST_MAX_RESULTS),
        1,
    ),
];

/// RULE through `ListSnapshotBlocks`: every page of a walk — the first, each continuation
/// reached through the `NextToken` the previous page carried, and the last — reports the
/// snapshot's geometry and the one instant its block tokens expire at.
#[tokio::test]
async fn every_page_of_a_snapshot_walk_reports_the_snapshot_it_resolved() {
    let router = router();
    let volume_size = 1;
    let held = walked_indexes();
    let snapshot_id = write_snapshot(
        &router,
        "the walked snapshot",
        volume_size,
        &blocks_at(&held),
    )
    .await;
    let past_every_index = held.last().copied().unwrap_or_default() + 1;

    for (case, bound, pages) in WALK_ROWS {
        let mut walked: Vec<i32> = Vec::new();
        let mut expiries: Vec<f64> = Vec::new();
        let mut page_count = 0_usize;
        let mut resume: Option<String> = None;

        loop {
            let extra = match &resume {
                Some(token) => format!("pageToken={token}"),
                None => String::new(),
            };
            let reply = list_blocks(&router, &snapshot_id, &max_results_query(*bound, &extra)).await;
            assert_eq!(
                reply.status,
                200,
                "case {case:?}: page {page_count} of the walk must answer 200, got {} with \
                 body {}",
                reply.status,
                String::from_utf8_lossy(&reply.body)
            );
            walked.extend(page_indexes(case, &reply, "Blocks"));
            expiries.push(assert_snapshot_members(case, &reply, volume_size));
            page_count += 1;
            assert!(
                page_count <= PAGE_LIMIT,
                "case {case:?}: the walk must terminate within {PAGE_LIMIT} pages, and had \
                 reported {walked:?}"
            );
            resume = next_token(&reply);
            if resume.is_none() {
                break;
            }
        }

        assert_eq!(
            page_count, *pages,
            "case {case:?}: expected the walk to take {pages} page(s), it took {page_count}"
        );
        assert_eq!(
            walked, held,
            "case {case:?}: expected the walk to report every index the snapshot holds, got \
             {walked:?}"
        );

        // A page of that same snapshot that reports no block: the walk's own deadline, on an
        // answer whose page carries nothing at all.
        let empty = list_blocks(
            &router,
            &snapshot_id,
            &max_results_query(*bound, &format!("startingBlockIndex={past_every_index}")),
        )
        .await;
        assert_eq!(
            empty.status,
            200,
            "case {case:?}: a page past every index the snapshot holds must answer 200, got \
             {} with body {}",
            empty.status,
            String::from_utf8_lossy(&empty.body)
        );
        let on_the_empty_page = assert_snapshot_members(case, &empty, volume_size);
        assert_eq!(
            page_indexes(case, &empty, "Blocks"),
            Vec::<i32>::new(),
            "case {case:?}: a page past every index the snapshot holds must report no block, \
             got {}",
            empty.json()
        );
        assert!(
            next_token(&empty).is_none(),
            "case {case:?}: a page past every index the snapshot holds must carry no \
             NextToken, got {}",
            empty.json()
        );

        expiries.push(on_the_empty_page);
        let first = expiries[0];
        assert!(
            expiries.iter().all(|reported| *reported == first),
            "case {case:?}: every page of one walk must report the one instant the snapshot's \
             block tokens expire at, got {expiries:?}"
        );
    }
}

/// RULE through `ListChangedBlocks`: every page of a walk that reports a changed block
/// reports the geometry of the snapshots compared and the one expiry of the tokens it hands
/// out, while an answer that reports no changed block reports the empty list alone.
#[tokio::test]
async fn every_page_of_a_comparison_walk_reports_what_it_handed_out() {
    let router = router();
    let case = "the walked lineage";
    let volume_size = 1;

    // The parent holds one block at index 0; the child inherits it unchanged and writes its
    // own blocks at other indexes, so the comparison reports exactly what the child wrote.
    let parent = sealed_snapshot(&router, case, volume_size, None, &[(0, 1)]).await;
    let changed = changed_walk_indexes();
    let child =
        sealed_snapshot(&router, case, volume_size, Some(&parent), &blocks_at(&changed)).await;
    let past_every_changed_index = changed.last().copied().unwrap_or_default() + 1;

    for (case, bound, pages) in WALK_ROWS {
        let mut walked: Vec<i32> = Vec::new();
        let mut expiries: Vec<f64> = Vec::new();
        let mut page_count = 0_usize;
        let mut resume: Option<String> = None;

        loop {
            let extra = match &resume {
                Some(token) => format!("pageToken={token}"),
                None => String::new(),
            };
            let reply = compared(
                &router,
                case,
                &parent,
                &child,
                &max_results_query(*bound, &extra),
            )
            .await;
            let page = page_indexes(case, &reply, "ChangedBlocks");
            let reported_any = !page.is_empty();
            walked.extend(page);
            if let Some(expiry) = assert_comparison_members(case, &reply, reported_any, volume_size)
            {
                expiries.push(expiry);
            }
            page_count += 1;
            assert!(
                page_count <= PAGE_LIMIT,
                "case {case:?}: the walk must terminate within {PAGE_LIMIT} pages, and had \
                 reported {walked:?}"
            );
            resume = next_token(&reply);
            if resume.is_none() {
                break;
            }
        }

        assert_eq!(
            page_count, *pages,
            "case {case:?}: expected the comparison walk to take {pages} page(s), it took \
             {page_count}"
        );
        assert_eq!(
            walked, changed,
            "case {case:?}: expected the walk to report every changed index of the lineage, \
             got {walked:?}"
        );
        let first = expiries[0];
        assert!(
            expiries.iter().all(|reported| *reported == first),
            "case {case:?}: every page that handed out block tokens of one lineage must \
             report the one instant they expire at, got {expiries:?}"
        );

        // Two answers of the same comparison that report no changed block: one whose range
        // starts past every changed index, and the snapshot compared against itself.
        let past = compared(
            &router,
            case,
            &parent,
            &child,
            &max_results_query(
                *bound,
                &format!("startingBlockIndex={past_every_changed_index}"),
            ),
        )
        .await;
        assert_comparison_members(case, &past, false, volume_size);
        let self_diff = compared(&router, case, &child, &child, &max_results_query(*bound, "")).await;
        assert_comparison_members(case, &self_diff, false, volume_size);
        for (answer, reply) in [
            ("a range past every changed index", &past),
            ("the snapshot compared against itself", &self_diff),
        ] {
            assert_eq!(
                page_indexes(case, reply, "ChangedBlocks"),
                Vec::<i32>::new(),
                "case {case:?}: {answer} must report no changed block, got {}",
                reply.json()
            );
        }
    }
}
