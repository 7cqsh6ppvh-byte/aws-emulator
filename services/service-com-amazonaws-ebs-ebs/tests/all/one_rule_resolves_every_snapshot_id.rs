// SPDX-License-Identifier: CC0-1.0

//! How EVERY operation of this service turns a snapshot id a request carried into a stored
//! snapshot.
//!
//! RULE: there is ONE resolution rule, and the id's FORM alone decides which refusal an id
//! that resolves to no snapshot earns — a value that is not even shaped like a snapshot id
//! this service mints is a malformed PARAMETER, HTTP 400 `ValidationException` with
//! `Reason` `INVALID_SNAPSHOT_ID` and the template naming the rejected value and the member
//! it arrived in, while a well-formed id the store holds no snapshot under is HTTP 404
//! `ResourceNotFoundException` with `Reason` `SNAPSHOT_NOT_FOUND` and the template naming
//! the id. Which operation asked, and which member the id travelled in, change only the
//! parameter the malformed sentence names.
//!
//! That matters to a caller because it branches on the class: an operation answering 404
//! where its siblings answer 400 tells a client its snapshot was deleted when the truth is
//! that it spelled an id no snapshot could ever have, and the reverse tells it to correct a
//! value that was never wrong.
//!
//! Asserted over a table of ids crossed with every operation that resolves one — the read
//! path (`ListSnapshotBlocks`, `GetSnapshotBlock`, and BOTH members of
//! `ListChangedBlocks`'s comparison) and the operations that act on a snapshot still being
//! assembled (`PutSnapshotBlock`, `CompleteSnapshot`, and `StartSnapshot`'s
//! `ParentSnapshotId`). Rows differ along the hex width of the id, which digits it carries
//! and whether that width is one this service mints, so no row is the specification. A
//! second test drives every one of those operations against an id the store DOES hold a
//! snapshot under, so the rows above are about resolution and not about operations that
//! refuse everything.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::declared_block_inputs::assert_validation;
use crate::read_path_requires_a_completed_snapshot::assert_not_found;
use crate::snapshot_block_loop::{
    block_bytes, checksum, complete_snapshot, get_block, list_blocks, listed_blocks, member,
    put_block, router, send, start_snapshot, write_snapshot, Reply, BLOCK_SIZE,
};

/// The `ValidationExceptionReason` a value that is not shaped like a snapshot id is refused
/// under, a member of `ValidationExceptionReason`
/// (`smithy_query(query="shape",shape="com.amazonaws.ebs#ValidationExceptionReason")`).
const INVALID_SNAPSHOT_ID_REASON: &str = "INVALID_SNAPSHOT_ID";

/// The sentence a malformed snapshot id earns: fixed text around the two variable parts,
/// the rejected value and the member it arrived in.
fn malformed_message(parameter: &str, snapshot_id: &str) -> String {
    format!("Value ({snapshot_id}) for parameter {parameter} is invalid. Expected: 'snap-...'.")
}

/// Which refusal an id that resolved to no snapshot earns, decided by its form alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    /// Not shaped like a snapshot id of this service: the modelled `ValidationException`.
    Malformed,
    /// Well formed, but no snapshot is stored under it: `ResourceNotFoundException`.
    NotFound,
}

/// One id of the table: a value the modelled `SnapshotId` pattern `^snap-[0-9a-f]+$` with
/// `@length` 1..64 admits, so every row reaches a handler rather than the request boundary.
struct IdCase {
    case: &'static str,
    snapshot_id: &'static str,
    refusal: Refusal,
}

/// The ids, differing along their hex width, which digits they carry and whether the width
/// is one this service's own ids have.
///
/// The accepted widths are the 8-digit original EC2 form and the 17-digit one minted today
/// (`crate::state::SNAPSHOT_ID_HEX_WIDTHS`), and a suffix is a resource number, so an
/// all-zero suffix of an accepted width is as malformed as one of the wrong width.
const IDS: &[IdCase] = &[
    IdCase {
        case: "a single hex digit",
        snapshot_id: "snap-0",
        refusal: Refusal::Malformed,
    },
    IdCase {
        case: "one digit short of the 8-digit width",
        snapshot_id: "snap-aaaaaaa",
        refusal: Refusal::Malformed,
    },
    IdCase {
        case: "one digit past the 8-digit width",
        snapshot_id: "snap-1234abcde",
        refusal: Refusal::Malformed,
    },
    IdCase {
        case: "one digit short of the 17-digit width",
        snapshot_id: "snap-0123456789abcdef",
        refusal: Refusal::Malformed,
    },
    IdCase {
        case: "an all-zero suffix of the 8-digit width",
        snapshot_id: "snap-00000000",
        refusal: Refusal::Malformed,
    },
    IdCase {
        case: "an all-zero suffix of the 17-digit width",
        snapshot_id: "snap-00000000000000000",
        refusal: Refusal::Malformed,
    },
    IdCase {
        case: "an 8-digit id nothing holds",
        snapshot_id: "snap-1234abcd",
        refusal: Refusal::NotFound,
    },
    IdCase {
        case: "a 17-digit id nothing holds",
        snapshot_id: "snap-0123456789abcdef0",
        refusal: Refusal::NotFound,
    },
    IdCase {
        case: "a 17-digit id of only letters nothing holds",
        snapshot_id: "snap-abcdefabcdefabcde",
        refusal: Refusal::NotFound,
    },
];

/// One operation that resolves a snapshot id, as the member the id travels in.
#[derive(Debug, Clone, Copy)]
enum Target {
    /// `StartSnapshot`'s `ParentSnapshotId`, the snapshot a new one starts from.
    StartSnapshotParent,
    /// `PutSnapshotBlock`'s `snapshotId`.
    PutBlock,
    /// `CompleteSnapshot`'s `snapshotId`.
    Complete,
    /// `GetSnapshotBlock`'s `snapshotId`.
    GetBlock,
    /// `ListSnapshotBlocks`'s `snapshotId`.
    ListBlocks,
    /// `ListChangedBlocks`'s `secondSnapshotId`, the snapshot the URI names.
    ChangedBlocksSecond,
    /// `ListChangedBlocks`'s `firstSnapshotId`, the baseline of the comparison.
    ChangedBlocksFirst,
}

/// Every operation of this service that resolves a snapshot id.
const TARGETS: &[Target] = &[
    Target::StartSnapshotParent,
    Target::PutBlock,
    Target::Complete,
    Target::GetBlock,
    Target::ListBlocks,
    Target::ChangedBlocksSecond,
    Target::ChangedBlocksFirst,
];

impl Target {
    /// The member's wire name, lower-camelled, which is what the malformed sentence names.
    fn parameter(self) -> &'static str {
        match self {
            Target::StartSnapshotParent => "parentSnapshotId",
            Target::ChangedBlocksSecond => "secondSnapshotId",
            Target::ChangedBlocksFirst => "firstSnapshotId",
            Target::PutBlock | Target::Complete | Target::GetBlock | Target::ListBlocks => {
                "snapshotId"
            }
        }
    }

    /// The status this operation answers a request it accepts with, as the model declares
    /// it (`@http(code:)`): the control asserts the very same calls succeed for an id the
    /// store resolves.
    fn success_status(self) -> u16 {
        match self {
            Target::StartSnapshotParent | Target::PutBlock => 201,
            Target::Complete => 202,
            Target::GetBlock
            | Target::ListBlocks
            | Target::ChangedBlocksSecond
            | Target::ChangedBlocksFirst => 200,
        }
    }

    /// How the operation reads in a case description.
    fn case(self) -> &'static str {
        match self {
            Target::StartSnapshotParent => "StartSnapshot's ParentSnapshotId",
            Target::PutBlock => "PutSnapshotBlock",
            Target::Complete => "CompleteSnapshot",
            Target::GetBlock => "GetSnapshotBlock",
            Target::ListBlocks => "ListSnapshotBlocks",
            Target::ChangedBlocksSecond => "ListChangedBlocks' SecondSnapshotId",
            Target::ChangedBlocksFirst => "ListChangedBlocks' FirstSnapshotId",
        }
    }
}

/// `ListChangedBlocks` comparing `first` against `second`.
async fn changed_blocks(router: &MultiServiceRouter, second: &str, first: &str) -> Reply {
    send(
        router,
        "GET",
        &format!("/snapshots/{second}/changedblocks?firstSnapshotId={first}"),
        &[],
        Vec::new(),
    )
    .await
}

/// Drive `target` with `snapshot_id` in the member it owns.
///
/// `other` is the snapshot the comparison's OTHER side names (a sealed one, so it resolves)
/// and `block_token` a token this service really minted, so a `GetSnapshotBlock` row is not
/// explained by a token no snapshot could have.
async fn drive(
    router: &MultiServiceRouter,
    target: Target,
    snapshot_id: &str,
    other: &str,
    block_token: &str,
) -> Reply {
    match target {
        Target::StartSnapshotParent => {
            start_snapshot(
                router,
                &json!({ "VolumeSize": 1, "ParentSnapshotId": snapshot_id }),
            )
            .await
        }
        Target::PutBlock => {
            let data = block_bytes(23);
            let supplied = checksum(&data);
            put_block(router, snapshot_id, 0, data, BLOCK_SIZE, &supplied).await
        }
        Target::Complete => complete_snapshot(router, snapshot_id, 1).await,
        Target::GetBlock => get_block(router, snapshot_id, 0, block_token).await,
        Target::ListBlocks => list_blocks(router, snapshot_id, "").await,
        Target::ChangedBlocksSecond => changed_blocks(router, snapshot_id, other).await,
        Target::ChangedBlocksFirst => changed_blocks(router, other, snapshot_id).await,
    }
}

/// A snapshot left PENDING with one block written into it: what the operations that act on
/// a snapshot still being assembled resolve.
async fn pending_with_a_block(router: &MultiServiceRouter, case: &str, seed: u8) -> String {
    let started = start_snapshot(router, &json!({ "VolumeSize": 1 })).await;
    assert_eq!(
        started.status, 201,
        "case {case:?}: StartSnapshot must answer 201, got {} with body {}",
        started.status,
        String::from_utf8_lossy(&started.body)
    );
    let snapshot_id = member(&started, "SnapshotId");
    let data = block_bytes(seed);
    let supplied = checksum(&data);
    let written = put_block(router, &snapshot_id, 0, data, BLOCK_SIZE, &supplied).await;
    assert_eq!(
        written.status, 201,
        "case {case:?}: the fixture block must be written, got {} with body {}",
        written.status,
        String::from_utf8_lossy(&written.body)
    );
    snapshot_id
}

/// The block token this service minted for the first block of the sealed `snapshot_id`.
async fn minted_token(router: &MultiServiceRouter, snapshot_id: &str) -> String {
    let listing = list_blocks(router, snapshot_id, "").await;
    listed_blocks(&listing)
        .first()
        .map(|(_, token)| token.clone())
        .unwrap_or_else(|| panic!("the sealed fixture must list a block, got {}", listing.json()))
}

#[tokio::test]
async fn one_rule_decides_which_refusal_an_unresolvable_snapshot_id_earns() {
    let router = router();
    // The other side every comparison names, and the provenance of the token the read rows
    // present: a snapshot that really is stored and readable.
    let sealed = write_snapshot(&router, "the sealed fixture", 1, &[(0, 17)]).await;
    let token = minted_token(&router, &sealed).await;

    for IdCase {
        case,
        snapshot_id,
        refusal,
    } in IDS
    {
        for target in TARGETS {
            let reply = drive(&router, *target, snapshot_id, &sealed, &token).await;
            let case = format!("{case} in {}", target.case());
            match refusal {
                Refusal::Malformed => assert_validation(
                    &case,
                    &reply,
                    INVALID_SNAPSHOT_ID_REASON,
                    &malformed_message(target.parameter(), snapshot_id),
                ),
                Refusal::NotFound => assert_not_found(&case, &reply, snapshot_id),
            }
        }
    }
}

#[tokio::test]
async fn every_operation_resolves_an_id_the_store_holds_a_snapshot_under() {
    let router = router();
    let sealed = write_snapshot(&router, "the sealed fixture", 1, &[(0, 31)]).await;
    let token = minted_token(&router, &sealed).await;

    for target in TARGETS {
        // The operations that act on a snapshot still being assembled each get their own
        // pending snapshot, so no row is answered by what another row did to a shared one;
        // every other operation resolves the sealed fixture, which the read path can see.
        let resolvable = match target {
            Target::PutBlock | Target::Complete => {
                pending_with_a_block(&router, target.case(), 41).await
            }
            _ => sealed.clone(),
        };
        let reply = drive(&router, *target, &resolvable, &sealed, &token).await;
        assert_eq!(
            reply.status,
            target.success_status(),
            "case {:?}: an id the store holds a snapshot under must be resolved, expected \
             HTTP {}, got {} with body {}",
            target.case(),
            target.success_status(),
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
    }
}
