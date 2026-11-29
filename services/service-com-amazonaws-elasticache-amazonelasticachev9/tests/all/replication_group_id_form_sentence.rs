// SPDX-License-Identifier: CC0-1.0

//! The one sentence both halves of this service state a malformed `ReplicationGroupId` with.
//!
//! The rule under test: the FORM refusal of an identifier is worded per MEMBER, not per
//! operation, so the create that STORES a replication group id and the describe that RESOLVES
//! one answer a value outside the grammar with the same `InvalidParameterValue` and the same
//! sentence — the lead-in ElastiCache words for this member, which names the resource
//! identifier the request SPECIFIED rather than any parameter label, followed by the grammar
//! every identifier of this service shares. Neither half interpolates the value, so a client
//! reads the same sentence whichever id it sent.
//!
//! The wording of the describe is pinned beside the other members' lead-ins in
//! [`crate::refusal_wording_per_class`]; what this suite adds is the CREATE, the operation a
//! caller meets the refusal at first, and the other half of the rule — that a create the
//! grammar refuses provisions nothing, so a client that retries with a well-formed id is not
//! told the malformed one is already taken.
//!
//! The axis is which clause of the grammar the value breaks, applied to both operations; the
//! sentence is written out here on purpose, because a test that built it from the constant the
//! handlers read would pass whatever that constant said.

use crate::harness::{assert_refusal, params, Emulator};

/// The whole sentence both operations refuse a malformed id with.
const REPLICATION_GROUP_ID_FORM: &str =
    "Replication Group ID specified is not a valid identifier. Identifiers must begin with a \
     letter; must contain only ASCII letters, digits, and hyphens; and must not end with a \
     hyphen or contain two consecutive hyphens.";

/// Every way a value can miss that grammar: each clause of it, one at a time, plus the dotted
/// and underscored spellings callers reach for.
const MALFORMED: &[(&str, &str)] = &[
    ("a leading digit", "9group-one"),
    ("a leading hyphen", "-group-one"),
    ("a trailing hyphen", "group-one-"),
    ("two consecutive hyphens", "group--one"),
    ("an underscore", "group_one"),
    ("a dot", "group.one"),
    ("a space", "group one"),
    ("a character outside ASCII", "caf\u{e9}-group"),
];

/// The rest of a `CreateReplicationGroup` request, so the call reaches the identifier rule
/// rather than being refused for something it is missing.
fn create_params(id: &str) -> Vec<(String, String)> {
    params(&[
        ("ReplicationGroupId", id),
        ("ReplicationGroupDescription", "a group named badly"),
        ("Engine", "redis"),
        ("CacheNodeType", "cache.t3.micro"),
        ("NumCacheClusters", "1"),
    ])
}

#[tokio::test]
async fn the_create_and_the_lookup_state_one_identifier_sentence() {
    let emulator = Emulator::new();

    for &(how, value) in MALFORMED {
        let created = emulator
            .call("CreateReplicationGroup", &create_params(value))
            .await;
        assert_refusal(
            &format!("a create with {how} ({value:?})"),
            &created,
            400,
            "InvalidParameterValue",
            REPLICATION_GROUP_ID_FORM,
        );

        // The lookup validates the form BEFORE it resolves anything, so the same value is the
        // same refusal there rather than a group that does not exist.
        let described = emulator
            .call(
                "DescribeReplicationGroups",
                &params(&[("ReplicationGroupId", value)]),
            )
            .await;
        assert_refusal(
            &format!("a lookup with {how} ({value:?})"),
            &described,
            400,
            "InvalidParameterValue",
            REPLICATION_GROUP_ID_FORM,
        );

        // And the refused create provisioned nothing: the account still holds no replication
        // group at all, so nothing is waiting under the id that was refused.
        let page = emulator.call("DescribeReplicationGroups", &params(&[])).await;
        assert_eq!(
            page.all("ReplicationGroupId"),
            Vec::<&str>::new(),
            "case {how:?}: a refused create must provision nothing, got {}",
            page.body
        );
    }
}

#[tokio::test]
async fn an_id_the_grammar_admits_is_stored_and_reads_back() {
    let emulator = Emulator::new();
    // The positive control: the grammar admits letters, digits and interior hyphens, and such
    // an id is stored rather than refused for its form.
    let well_formed = "group-one-9";
    let created = emulator
        .call("CreateReplicationGroup", &create_params(well_formed))
        .await;
    assert_eq!(
        created.status, 200,
        "an id the grammar admits must be accepted, got {} {}",
        created.status, created.body
    );
    let described = emulator
        .call(
            "DescribeReplicationGroups",
            &params(&[("ReplicationGroupId", well_formed)]),
        )
        .await;
    assert_eq!(
        (described.status, described.text("ReplicationGroupId")),
        (200, Some(well_formed)),
        "the stored group must read back under its id, got {} {}",
        described.status,
        described.body
    );
}
