// SPDX-License-Identifier: CC0-1.0

//! What the LINEAR aggregate `CompleteSnapshot` recomputes is composed OF.
//!
//! Every test drives real HTTP through the same `MultiServiceRouter` the production router
//! uses, over the harness `snapshot_block_loop` owns.
//!
//! RULE: the aggregate the completion of a snapshot declares is the SHA256, reported
//! Base64, of the concatenation of the per-block CHECKSUMS of the blocks written into it,
//! ascending by block index ("arrange the checksums for each written block in ascending
//! order of their block index, concatenate them to form a single string, and then generate
//! the checksum on the entire string using the SHA256 algorithm",
//! `smithy_query(query="doc",shape="com.amazonaws.ebs#CompleteSnapshotRequest",member="Checksum")`).
//! A checksum IS its digest — the 32 raw SHA256 bytes — and Base64 is only how one travels
//! in a header, so the parts concatenated are those digest bytes and not their renderings:
//! a producer that hashes the concatenated digests is served, and the completion it declares
//! seals the snapshot so the whole read path resolves it, while the same producer hashing
//! the concatenated Base64 texts is refused.
//!
//! The rows differ along what the aggregation ranges over: how many blocks were written
//! (one, two, three, four), where they sit (adjacent, sparse, the last index the volume
//! addresses), and the order they were WRITTEN in (ascending, descending, interleaved) —
//! the aggregation order is the block INDEX, so the same set of blocks produces the same
//! aggregate whichever order its writes arrived in, which the last test asserts directly.

use std::collections::BTreeMap;

use smithy_server_runtime::MultiServiceRouter;

use crate::aggregate_checksum_of_a_completion::linear_aggregate;
use crate::declared_block_inputs::assert_validation;
// The two checksums a mismatch names, worded once by the suite that owns that sentence for
// the `x-amz-Checksum` header.
use crate::payload_checksum_integrity::mismatch_message;
use crate::snapshot_block_loop::{
    block_bytes, checksum, complete_snapshot, get_block, list_blocks, listed_blocks, member,
    put_block, router, send, start_snapshot, Reply, BLOCK_SIZE,
};

/// The reason a refused aggregate carries: the value of a parameter is not one the service
/// accepts for it (`ValidationExceptionReason`,
/// `smithy_query(query="shape",shape="com.amazonaws.ebs#ValidationExceptionReason")`).
const REFUSAL_REASON: &str = "INVALID_PARAMETER_VALUE";

/// The composition this rule rejects: the same per-block checksums hashed as the Base64
/// TEXT a header carries them in rather than as the digests they encode.
fn aggregate_of_base64_text(block_checksums: &[String]) -> String {
    checksum(block_checksums.concat().as_bytes())
}

/// One row: the writes a producer makes, in the order it makes them.
struct Row {
    case: &'static str,
    volume_size: i64,
    /// `(block index, byte seed)` writes, in write order.
    writes: &'static [(i32, u8)],
}

impl Row {
    /// The blocks the snapshot ends up holding, ascending by block index: one entry per
    /// index whatever the write order.
    fn held(&self) -> BTreeMap<i32, u8> {
        self.writes
            .iter()
            .map(|(index, seed)| (*index, *seed))
            .collect()
    }

    /// The per-block checksums the aggregation ranges over, ascending by block index: the
    /// values `linear_aggregate` concatenates the digests of.
    fn block_checksums(&self) -> Vec<String> {
        self.held()
            .values()
            .map(|seed| checksum(&block_bytes(*seed)))
            .collect()
    }

    fn written_count(&self) -> i32 {
        i32::try_from(self.held().len()).expect("a row writes few blocks")
    }
}

/// The last index a 1 GiB volume addresses is `2047`: `BlockIndex` counts 524288-byte
/// blocks, so one GiB addresses 2048 of them.
const ROWS: &[Row] = &[
    Row {
        case: "one block",
        volume_size: 1,
        writes: &[(0, 11)],
    },
    Row {
        case: "two blocks written in descending index order, as the recording's producer did",
        volume_size: 1,
        writes: &[(7, 12), (2, 13)],
    },
    Row {
        case: "two adjacent blocks written in ascending index order",
        volume_size: 1,
        writes: &[(0, 14), (1, 15)],
    },
    Row {
        case: "three sparse blocks written interleaved",
        volume_size: 1,
        writes: &[(100, 16), (2, 17), (37, 18)],
    },
    Row {
        case: "four blocks, one of them the last index the volume addresses",
        volume_size: 1,
        writes: &[(2047, 19), (3, 20), (1, 21), (512, 22)],
    },
];

/// Start a snapshot of `row`'s volume size, write its writes and answer its id.
async fn pending_snapshot(router: &MultiServiceRouter, row: &Row) -> String {
    let started = start_snapshot(router, &serde_json::json!({ "VolumeSize": row.volume_size })).await;
    assert_eq!(
        started.status, 201,
        "case {:?}: StartSnapshot must answer 201, got {} with body {}",
        row.case,
        started.status,
        String::from_utf8_lossy(&started.body)
    );
    let snapshot_id = member(&started, "SnapshotId");

    for (block_index, seed) in row.writes {
        let data = block_bytes(*seed);
        let digest = checksum(&data);
        let written =
            put_block(router, &snapshot_id, *block_index, data, BLOCK_SIZE, &digest).await;
        assert_eq!(
            written.status, 201,
            "case {:?}: PutSnapshotBlock at index {block_index} must answer 201, got {} with \
             body {}",
            row.case,
            written.status,
            String::from_utf8_lossy(&written.body)
        );
    }
    snapshot_id
}

/// `CompleteSnapshot` declaring `aggregate` beside the algorithm and the aggregation method
/// that name how it was computed.
async fn complete_with_aggregate(
    router: &MultiServiceRouter,
    snapshot_id: &str,
    changed_blocks_count: i32,
    aggregate: &str,
) -> Reply {
    send(
        router,
        "POST",
        &format!("/snapshots/completion/{snapshot_id}"),
        &[
            (
                "x-amz-ChangedBlocksCount",
                changed_blocks_count.to_string(),
            ),
            ("x-amz-Checksum", aggregate.to_string()),
            ("x-amz-Checksum-Algorithm", "SHA256".to_string()),
            ("x-amz-Checksum-Aggregation-Method", "LINEAR".to_string()),
        ],
        Vec::new(),
    )
    .await
}

/// RULE, served: the aggregate over the concatenated per-block DIGESTS seals the snapshot,
/// and the whole read path then resolves it — the status reads back `completed`, the listing
/// reports exactly the indexes written, and each block serves the bytes it was written with
/// under its own per-block checksum.
#[tokio::test]
async fn an_aggregate_over_the_concatenated_digests_seals_the_snapshot() {
    for row in ROWS {
        let router = router();
        let snapshot_id = pending_snapshot(&router, row).await;

        let aggregate = linear_aggregate(&row.block_checksums());
        let sealed =
            complete_with_aggregate(&router, &snapshot_id, row.written_count(), &aggregate).await;
        assert_eq!(
            sealed.status, 202,
            "case {:?}: the completion declaring the digest aggregate {aggregate} must answer \
             202, got {} with body {}",
            row.case,
            sealed.status,
            String::from_utf8_lossy(&sealed.body)
        );
        assert_eq!(
            member(&sealed, "Status"),
            "pending",
            "case {:?}: the 202 must report the status the snapshot was in when the completion \
             was accepted, got {}",
            row.case,
            sealed.json()
        );

        // The seal the completion applied is what every later call reads off the record.
        let repeated = complete_snapshot(&router, &snapshot_id, row.written_count()).await;
        assert_eq!(
            member(&repeated, "Status"),
            "completed",
            "case {:?}: the sealed snapshot must read back completed, got {}",
            row.case,
            repeated.json()
        );

        // Every block the aggregate was taken over is listable and serves its bytes back.
        let listing = list_blocks(&router, &snapshot_id, "").await;
        assert_eq!(
            listing.status, 200,
            "case {:?}: the sealed snapshot must be listable, got {} with body {}",
            row.case,
            listing.status,
            String::from_utf8_lossy(&listing.body)
        );
        let listed = listed_blocks(&listing);
        let indexes: Vec<i32> = listed.iter().map(|(index, _)| *index).collect();
        let held: Vec<i32> = row.held().keys().copied().collect();
        assert_eq!(
            indexes, held,
            "case {:?}: the sealed snapshot must list the blocks written into it, got \
             {indexes:?}",
            row.case
        );
        for (index, token) in &listed {
            let seed = row.held()[index];
            let fetched = get_block(&router, &snapshot_id, *index, token).await;
            assert_eq!(
                fetched.status, 200,
                "case {:?}: GetSnapshotBlock at index {index} must answer 200, got {} with body \
                 {}",
                row.case,
                fetched.status,
                String::from_utf8_lossy(&fetched.body)
            );
            assert_eq!(
                fetched.body,
                block_bytes(seed),
                "case {:?}: the block at index {index} must serve the bytes written into it",
                row.case
            );
            assert_eq!(
                fetched.header("x-amz-Checksum"),
                checksum(&block_bytes(seed)),
                "case {:?}: the block at index {index} must report the checksum of its bytes, \
                 got {}",
                row.case,
                fetched.header("x-amz-Checksum")
            );
        }
    }
}

/// RULE, refused: the same per-block checksums hashed as the Base64 TEXT they travel in is
/// not the aggregate the snapshot's content produces, so it is refused with the modelled
/// `ValidationException` naming the digest aggregate as the computed value — and it seals
/// nothing, which the accepted completion afterwards proves by still reporting `pending`.
#[tokio::test]
async fn an_aggregate_over_the_base64_renderings_is_refused_and_seals_nothing() {
    for row in ROWS {
        let router = router();
        let snapshot_id = pending_snapshot(&router, row).await;

        let block_checksums = row.block_checksums();
        let computed = linear_aggregate(&block_checksums);
        let over_text = aggregate_of_base64_text(&block_checksums);
        assert_ne!(
            over_text, computed,
            "case {:?}: the two compositions must differ for a row to mean anything",
            row.case
        );

        let refused =
            complete_with_aggregate(&router, &snapshot_id, row.written_count(), &over_text).await;
        assert_validation(
            row.case,
            &refused,
            REFUSAL_REASON,
            &mismatch_message(&computed, &over_text),
        );

        let accepted =
            complete_with_aggregate(&router, &snapshot_id, row.written_count(), &computed).await;
        assert_eq!(
            accepted.status, 202,
            "case {:?}: the digest aggregate must still be served after the refusal, got {} with \
             body {}",
            row.case,
            accepted.status,
            String::from_utf8_lossy(&accepted.body)
        );
        assert_eq!(
            member(&accepted, "Status"),
            "pending",
            "case {:?}: the refusal must have sealed nothing, so the accepted completion still \
             reports pending, got {}",
            row.case,
            accepted.json()
        );
    }
}

/// RULE, the order the aggregation uses: ascending block INDEX, not write order — so the
/// same set of blocks written in two different orders produces one and the same accepted
/// aggregate, and the aggregate of the digests in write (descending-index) order is refused.
#[tokio::test]
async fn the_aggregate_is_ordered_by_block_index_not_by_write_order() {
    let ascending = Row {
        case: "written ascending",
        volume_size: 1,
        writes: &[(2, 31), (7, 32)],
    };
    let descending = Row {
        case: "the same blocks written descending",
        volume_size: 1,
        writes: &[(7, 32), (2, 31)],
    };
    let expected = linear_aggregate(&ascending.block_checksums());
    assert_eq!(
        linear_aggregate(&descending.block_checksums()),
        expected,
        "case \"the same blocks in either write order\": the aggregation ranges over the blocks \
         by index, so both rows must expect one value"
    );

    for row in [&ascending, &descending] {
        let router = router();
        let snapshot_id = pending_snapshot(&router, row).await;
        let accepted =
            complete_with_aggregate(&router, &snapshot_id, row.written_count(), &expected).await;
        assert_eq!(
            accepted.status, 202,
            "case {:?}: the index-ordered aggregate {expected} must answer 202, got {} with body \
             {}",
            row.case,
            accepted.status,
            String::from_utf8_lossy(&accepted.body)
        );
        let repeated = complete_snapshot(&router, &snapshot_id, row.written_count()).await;
        assert_eq!(
            member(&repeated, "Status"),
            "completed",
            "case {:?}: the sealed snapshot must read back completed, got {}",
            row.case,
            repeated.json()
        );
    }

    // The digests concatenated in the OTHER order are a different value, and refused.
    let mut reversed = ascending.block_checksums();
    reversed.reverse();
    let over_reversed = linear_aggregate(&reversed);
    assert_ne!(
        over_reversed, expected,
        "case \"the digests in descending index order\": the row must declare another value"
    );
    let router = router();
    let snapshot_id = pending_snapshot(&router, &ascending).await;
    let refused = complete_with_aggregate(
        &router,
        &snapshot_id,
        ascending.written_count(),
        &over_reversed,
    )
    .await;
    assert_validation(
        "the digests concatenated in descending index order",
        &refused,
        REFUSAL_REASON,
        &mismatch_message(&expected, &over_reversed),
    );
}
