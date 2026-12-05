// SPDX-License-Identifier: CC0-1.0

//! What a parallel-scan CLIENT reads: every worker PAGES its own segment, and the workers
//! together read the table exactly once.
//!
//! The rule the suites beside this one read one request at a time — a parallel `Scan`
//! divides the key space it walks into one contiguous block of PARTITIONS per segment
//! (`scan_segment_partitions`, `scan_segment_key_types_and_fan_out`), and the walk of that
//! space is the order a `LastEvaluatedKey` resumes from
//! (`scan_unfiltered_walk_order`) — is read HERE in the two stages together, which is the
//! protocol a fan-out actually runs: "In a parallel scan, a Scan request that includes
//! ExclusiveStartKey must specify the same segment whose previous Scan returned the
//! corresponding value of LastEvaluatedKey" (`Scan$ExclusiveStartKey`), so one worker per
//! segment pages its own share to its end. What that composition has to answer:
//!
//! 1. a worker's pages carry its segment's own order — the same items, in the same
//!    sequence, as the one page that worker reads with no `Limit` at all;
//! 2. the workers in segment order read exactly the unsegmented walk, so no row is read by
//!    two workers and none is read by none of them;
//! 3. the segmentation is applied to the scanned SET, before the page bound and before the
//!    filter: the `ScannedCount` of every page of every worker sums to the rows the table
//!    holds, whatever `Limit` the workers used and whatever filter they carried, and the
//!    rows the filter keeps are the ones an unsegmented filtered scan keeps;
//! 4. all of it again gives the same answer, because a segment's share and the walk's order
//!    follow the key values alone.
//!
//! WHERE a given key lands — which segment NUMBER owns it, and which position in the walk
//! it takes — is the service's own internal placement, which the model does not state and no
//! caller can derive, so no row here asserts a key's segment or position; the rules above are
//! what a fan-out depends on. The rows span what those rules generalise over: the attribute
//! type the partition key is declared with and whether a partition holds one row or several
//! ([`PAGED`]), how many segments the scan is divided into, the page size each worker reads
//! with, and whether the workers carry a filter.
//!
//! Every call goes over the wire through the same `MultiServiceRouter` the emulator's front
//! doors use, from `crate::emulator`.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{describe_when_active, emulator, ok};
// The readers of the keys a page reports, in the order it reported them, and the typed value
// a row's key is written as, are the ones the suites beside this one state for this test
// binary: the composite reader for a table with a sort key, the partition reader for a
// hash-only one.
use crate::scan_segment_key_types_and_fan_out::{partition_keys, typed};
use crate::scan_segment_partitions::item_keys;

/// One seeded table a fan-out is paged over: the attribute type its partition key is
/// declared with, the key values it holds, and how many rows sit in each of them.
struct Paged {
    case: &'static str,
    table: &'static str,
    /// The member a value of that type is carried in on the wire (`AttributeValue`).
    wire: &'static str,
    keys: &'static [&'static str],
    /// How many rows each partition holds. More than one means a partition's rows can
    /// straddle a page boundary, which is where a resume token inside a partition is read.
    rows: usize,
}

/// The tables the composition is read over: one row per partition under a NUMBER key and
/// several rows per partition under a STRING key — the two key types whose walks a paging
/// client reads, and the two shapes a page bound can fall inside.
const PAGED: [Paged; 2] = [
    Paged {
        case: "seven number partitions of one row",
        table: "ParPageNumber",
        wire: "N",
        keys: &["-2.5", "0", "7", "64", "250000", "1.5e4", "123456789"],
        rows: 1,
    },
    Paged {
        case: "four string partitions of three rows",
        table: "ParPageString",
        wire: "S",
        keys: &["alpha", "bravo", "charlie", "delta"],
        rows: 3,
    },
];

impl Paged {
    /// How many rows this table holds.
    fn total_rows(&self) -> usize {
        self.keys.len() * self.rows
    }

    /// The keys one page reports, in the order it reported them: the `partition/sort` pair
    /// where this table has a sort key, the partition key alone where it does not.
    fn read(&self, page: &Value) -> Vec<String> {
        if self.rows > 1 {
            item_keys(page, self.wire)
        } else {
            partition_keys(page, self.wire)
        }
    }
}

/// Create every [`PAGED`] table and seed its rows. The creates are issued together and
/// awaited afterwards, so the suite waits out ONE clock-owed `CREATING` -> `ACTIVE` span
/// rather than one per table.
async fn seed_paged(router: &MultiServiceRouter) {
    for row in &PAGED {
        let mut schema = vec![json!({"AttributeName": "pk", "KeyType": "HASH"})];
        let mut definitions = vec![json!({"AttributeName": "pk", "AttributeType": row.wire})];
        if row.rows > 1 {
            schema.push(json!({"AttributeName": "sk", "KeyType": "RANGE"}));
            definitions.push(json!({"AttributeName": "sk", "AttributeType": "N"}));
        }
        ok(
            router,
            "CreateTable",
            json!({
                "TableName": row.table,
                "KeySchema": schema,
                "AttributeDefinitions": definitions,
                "BillingMode": "PAY_PER_REQUEST",
            }),
        )
        .await;
    }
    for row in &PAGED {
        describe_when_active(router, row.case, row.table).await;
        for key in row.keys {
            for sort in 0..row.rows {
                let mut item = json!({"probe": {"S": keep_or_drop(sort)}});
                item["pk"] = typed(row.wire, key);
                if row.rows > 1 {
                    item["sk"] = json!({"N": sort.to_string()});
                }
                ok(
                    router,
                    "PutItem",
                    json!({"TableName": row.table, "Item": item}),
                )
                .await;
            }
        }
    }
}

/// What the probe attribute of each row of a partition carries, by the row's sort key:
/// alternating, so a page the filter below is read over can come back empty, full, or
/// anything between. As long as [`PAGED`] holds, a row past the end is one the filter keeps.
const PROBES: [&str; 3] = ["keep", "drop", "keep"];

/// The value the probe attribute of the row at `sort` carries, which is what the filter
/// below keeps or drops.
fn keep_or_drop(sort: usize) -> &'static str {
    PROBES.get(sort).copied().unwrap_or("keep")
}

/// The filter the workers carry in the filtered rows: the rows whose probe says keep.
///
/// "A filter expression is applied after a Scan finishes but before the results are
/// returned" (`Scan$FilterExpression`), so it changes `Count` and `Items` and never which
/// rows a segment or a page EVALUATED — which is what rule 3 reads.
fn keeping_filter(request: &mut Value) {
    request["FilterExpression"] = json!("probe = :keep");
    request["ExpressionAttributeValues"] = json!({":keep": {"S": "keep"}});
}

/// What one worker read: the keys its pages carried in order, and the `ScannedCount` those
/// pages reported in total.
struct Worked {
    keys: Vec<String>,
    scanned: usize,
}

/// Page `segment` of `total` to its end with `limit` rows a page, the way one worker of a
/// fan-out does: each page resumed strictly after the `LastEvaluatedKey` the one before it
/// reported, under this worker's own segment.
///
/// The loop is bounded by the rows the table holds — a page that reports a resume token
/// carries at least one row unless the filter dropped them all, so a worker's walk ENDS —
/// and panics naming the row rather than paging for ever.
async fn page_segment(
    router: &MultiServiceRouter,
    case: &str,
    row: &Paged,
    segment: usize,
    total: usize,
    limit: usize,
    filtered: bool,
) -> Worked {
    let mut worked = Worked {
        keys: Vec::new(),
        scanned: 0,
    };
    let mut start: Option<Value> = None;
    let mut pages = 0usize;
    loop {
        let mut request = json!({
            "TableName": row.table,
            "Segment": segment,
            "TotalSegments": total,
            "Limit": limit,
        });
        if filtered {
            keeping_filter(&mut request);
        }
        if let Some(key) = start.clone() {
            request["ExclusiveStartKey"] = key;
        }
        let page = ok(router, "Scan", request).await;
        let reported = page["ScannedCount"].as_i64().unwrap_or(-1);
        assert!(
            reported >= 0,
            "case {case} segment {segment}: every page reports what it evaluated, got {page}"
        );
        let scanned = usize::try_from(reported).unwrap_or(0);
        assert!(
            scanned <= limit,
            "case {case} segment {segment}: a page evaluates at most the Limit it asked \
             for, got {page}"
        );
        let keys = row.read(&page);
        assert_eq!(
            page["Count"].clone(),
            json!(keys.len()),
            "case {case} segment {segment}: Count is the number of rows the page carries, \
             got {page}"
        );
        worked.keys.extend(keys);
        worked.scanned += scanned;
        pages += 1;
        assert!(
            pages <= row.total_rows() + 2,
            "case {case} segment {segment}: paging a segment of {} row(s) ends, got {pages} \
             pages so far carrying {:?}",
            row.total_rows(),
            worked.keys
        );
        match page.get("LastEvaluatedKey").filter(|key| !key.is_null()) {
            Some(key) => start = Some(key.clone()),
            None => return worked,
        }
    }
}

/// Read every worker of a `total`-way fan-out over `row`, each paging its own segment with
/// `limit` rows a page: the keys they read in segment order, and what they evaluated in
/// total.
async fn fan_out(
    router: &MultiServiceRouter,
    case: &str,
    row: &Paged,
    total: usize,
    limit: usize,
    filtered: bool,
) -> Worked {
    let mut all = Worked {
        keys: Vec::new(),
        scanned: 0,
    };
    for segment in 0..total {
        let worked =
            page_segment(router, case, row, segment, total, limit, filtered).await;
        // Rule 1: the pages of one worker carry that segment's own order — what the same
        // worker reads in ONE page when no `Limit` bounds it.
        let mut unpaged = json!({
            "TableName": row.table,
            "Segment": segment,
            "TotalSegments": total,
        });
        if filtered {
            keeping_filter(&mut unpaged);
        }
        let whole = row.read(&ok(router, "Scan", unpaged).await);
        assert_eq!(
            worked.keys, whole,
            "case {case} segment {segment}: the worker's pages carry its segment's own \
             order, got {:?} against {whole:?}",
            worked.keys
        );
        all.keys.extend(worked.keys);
        all.scanned += worked.scanned;
    }
    all
}

/// The page sizes the workers read with: one row at a time, a size that falls inside a
/// partition's rows, and one larger than anything a segment holds.
const LIMITS: [usize; 3] = [1, 2, 9];

/// The fan-outs the workers are divided into: the sequential scan, fewer segments than the
/// table has partitions, as many, and more than it has rows.
const TOTALS: [usize; 4] = [1, 2, 4, 9];

#[tokio::test]
async fn every_worker_pages_its_own_segment_and_the_workers_read_the_table_once() {
    let router = emulator();
    seed_paged(&router).await;

    for row in &PAGED {
        let walk = row.read(&ok(&router, "Scan", json!({"TableName": row.table})).await);
        assert_eq!(
            walk.len(),
            row.total_rows(),
            "case {:?}: the unsegmented walk carries every row, got {walk:?}",
            row.case
        );
        for total in TOTALS {
            for limit in LIMITS {
                let case = format!(
                    "{:?}, {total} worker(s) reading {limit} row(s) a page",
                    row.case
                );
                let read = fan_out(&router, &case, row, total, limit, false).await;
                // Rule 2: the workers in segment order read exactly the unsegmented walk.
                let distinct: BTreeSet<&String> = read.keys.iter().collect();
                assert_eq!(
                    distinct.len(),
                    read.keys.len(),
                    "case {case}: no row is read by two workers, got {:?}",
                    read.keys
                );
                assert_eq!(
                    read.keys, walk,
                    "case {case}: the workers in segment order read the whole walk, got {:?} \
                     against {walk:?}",
                    read.keys
                );
                // Rule 3: the division is of the scanned SET, so every row is evaluated
                // once however the workers paged it.
                assert_eq!(
                    read.scanned,
                    row.total_rows(),
                    "case {case}: the pages of every worker evaluate every row exactly \
                     once, got {}",
                    read.scanned
                );
                // Rule 4: the same fan-out, paged again, answers the same thing. Read at
                // one page size, since what the rule is about is the placement the walk
                // and the division both follow and not how the pages were cut.
                if limit == LIMITS[0] {
                    let again = fan_out(&router, &case, row, total, limit, false).await;
                    assert_eq!(
                        again.keys, read.keys,
                        "case {case}: the fan-out read again answers the same rows in the \
                         same order, got {:?} against {:?}",
                        again.keys, read.keys
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn a_filter_the_workers_carry_changes_what_they_answer_and_not_what_they_read() {
    let router = emulator();
    seed_paged(&router).await;

    for row in &PAGED {
        let mut unsegmented = json!({"TableName": row.table});
        keeping_filter(&mut unsegmented);
        let kept = row.read(&ok(&router, "Scan", unsegmented).await);
        let keeps_per_partition = (0..row.rows)
            .filter(|sort| keep_or_drop(*sort) == "keep")
            .count();
        assert_eq!(
            kept.len(),
            row.keys.len() * keeps_per_partition,
            "case {:?}: the unsegmented filtered scan keeps the rows the filter matches, got \
             {kept:?}",
            row.case
        );
        for total in TOTALS {
            for limit in LIMITS {
                let case = format!(
                    "{:?} filtered, {total} worker(s) reading {limit} row(s) a page",
                    row.case
                );
                let read = fan_out(&router, &case, row, total, limit, true).await;
                assert_eq!(
                    read.keys, kept,
                    "case {case}: the workers together answer the rows the filter keeps, in \
                     the walk's order, got {:?} against {kept:?}",
                    read.keys
                );
                // The filter runs after each page was read, so what the workers EVALUATED
                // is still every row the table holds — the figure a fan-out's capacity and
                // progress are computed from.
                assert_eq!(
                    read.scanned,
                    row.total_rows(),
                    "case {case}: a filter does not change which rows the workers evaluate, \
                     got {}",
                    read.scanned
                );
            }
        }
    }
}
