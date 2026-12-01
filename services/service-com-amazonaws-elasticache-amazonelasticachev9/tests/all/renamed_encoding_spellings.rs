// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SPELLING a cache parameter group family publishes a
//! renamed engine setting under.
//!
//! The rule under test: a family's parameter catalog is its engine's own set of
//! settings for that line, so each setting is published ONCE, under the spelling
//! that line has — the lines below a rename publish the old name, the lines from
//! it on the new one, and no line publishes both. Two consequences this suite
//! holds the service to: a write may name only the spelling its family
//! publishes, and the position at which a read reports a row — including a row
//! the customer set a value on, reported under `Parameter$Source` `user` — is the
//! one the family's own row set gives it, so a second spelling sitting beside a
//! setting would move every row after it.
//!
//! Every assertion goes over the wire through the same router the production
//! emulator mounts, reusing the harness in [`crate::harness`], the parameter
//! scanners in [`crate::describe_cache_parameters`], the engine-default read in
//! [`crate::custom_group_parameter_catalog`] and the writer drivers in
//! [`crate::modify_cache_parameter_group`]; only the HTTP status and the XML body
//! are inspected, so a row that is not projected from the persisted catalog
//! cannot pass. The tables range over what the rule generalises over — the
//! COLLECTION whose encoding bound the rename covers (hash, list and sorted set),
//! the version line (three below the rename and three from it on, under both the
//! Redis OSS and the Valkey naming), the read that reports a catalog
//! (`DescribeEngineDefaultParameters` and `DescribeCacheParameters` on a group of
//! one's own) and the direction of the write (the published spelling and the
//! withdrawn one) — so the one family and the one row a recorded call happens to
//! name are each one row of many.

use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::custom_group_parameter_catalog::engine_defaults;
use crate::describe_cache_parameters::{create_group, describe_ok, one, paged_names, unpaged_names};
use crate::harness::Emulator;
use crate::modify_cache_parameter_group::{effective, modify, modify_ok, refused};

/// One renamed setting, as `(the spelling the lines below the rename publish,
/// the spelling the lines from it on publish, a value the setting takes)`.
///
/// Source: the engine configuration history behind the published catalogs, which
/// this crate states in `state::WITHDRAWN_PARAMETERS` — the listpack encoding
/// that replaced the ziplist one in Redis OSS 7.0 renamed the encoding bound of
/// every collection it covers, the hash and the sorted set exactly as the list.
/// All three collections are rows here, so the rule is asserted over the whole
/// rename rather than over the collection a recorded call names.
const RENAMED: [(&str, &str, &str); 5] = [
    (
        "hash-max-ziplist-entries",
        "hash-max-listpack-entries",
        "256",
    ),
    ("hash-max-ziplist-value", "hash-max-listpack-value", "96"),
    ("list-max-ziplist-size", "list-max-listpack-size", "64"),
    (
        "zset-max-ziplist-entries",
        "zset-max-listpack-entries",
        "192",
    ),
    ("zset-max-ziplist-value", "zset-max-listpack-value", "32"),
];

/// The version lines every row of [`RENAMED`] is asserted on, each with whether
/// its engine has the setting under the NEW spelling: three lines below the
/// Redis OSS 7.0 rename and three from it on, the latter under both the Redis
/// OSS and the Valkey naming of those lines.
const LINES: [(&str, bool); 6] = [
    ("redis4.0", false),
    ("redis5.0", false),
    ("redis6.x", false),
    ("redis7", true),
    ("valkey8", true),
    ("valkey9", true),
];

/// The pairs one write sets on a group, and which of them a read must then
/// report as the customer's.
///
/// Two rows every published Redis OSS-compatible line carries, so the write is
/// held to reporting back the rows it set — and only those — at the positions the
/// published order gives them.
const WRITTEN: [(&str, &str); 2] = [("maxmemory-policy", "allkeys-lru"), ("maxmemory-samples", "5")];

#[tokio::test]
async fn each_line_publishes_one_spelling_of_a_renamed_setting() {
    let emulator = Emulator::new();

    // The axes: the version line, the collection whose encoding bound was
    // renamed, and the read that reports the catalog.
    for (family, renamed_in_line) in LINES {
        let group = format!("renamed-spelling-{}", family.replace('.', ""));
        create_group(&emulator, &group, family).await;
        let reads = [
            ("EngineDefaults", engine_defaults(&emulator, family).await),
            (
                "CacheParameters",
                describe_ok(&emulator, &group, &[("MaxRecords", "100")]).await,
            ),
        ];
        for (read, reply) in &reads {
            let mut reported = paged_names(reply);
            reported.extend(unpaged_names(reply));
            for (old, new, _) in RENAMED {
                let case = format!("{family}/{read}/{old}");
                let published = |name: &str| reported.iter().filter(|row| *row == name).count();
                let (expected_old, expected_new) = if renamed_in_line { (0, 1) } else { (1, 0) };
                assert_eq!(
                    (published(old), published(new)),
                    (expected_old, expected_new),
                    "case {case}: expected the line to publish {} exactly once and the other \
                     spelling not at all, got {reported:?}",
                    if renamed_in_line { new } else { old }
                );
            }
        }
    }
}

#[tokio::test]
async fn a_write_names_only_the_spelling_its_family_publishes() {
    let emulator = Emulator::new();

    // The axes: the version line, the collection whose encoding bound was
    // renamed, and which of the two spellings the write names.
    for (family, renamed_in_line) in LINES {
        let group = format!("renamed-write-{}", family.replace('.', ""));
        create_group(&emulator, &group, family).await;
        for (old, new, value) in RENAMED {
            let (published, withdrawn) = if renamed_in_line { (new, old) } else { (old, new) };
            let case = format!("{family}/{published}");

            // The spelling the family publishes is set and read back as the
            // customer's value for that row.
            modify_ok(&emulator, &case, &group, &[(published, value)]).await;
            assert_eq!(
                effective(&emulator, &case, &group, published).await,
                (value.to_string(), state::PARAMETER_SOURCE_USER.to_string()),
                "case {case}: expected the value the write set, reported as the customer's"
            );

            // The spelling the family does NOT publish names no parameter of
            // this group's family, which is what the service refuses it for, and
            // the refusal names the parameter that was asked for.
            let reply = modify(&emulator, &group, &[(withdrawn, value)]).await;
            let message = refused(&case, &reply, 400, "InvalidParameterValue").to_string();
            assert_eq!(
                message,
                state::unknown_parameter_message(withdrawn),
                "case {case}: expected the refusal for a parameter the family publishes none of, \
                 got {message}"
            );
            let reply = describe_ok(&emulator, &group, &[("MaxRecords", "100")]).await;
            let mut reported = paged_names(&reply);
            reported.extend(unpaged_names(&reply));
            assert!(
                !reported.iter().any(|row| row == withdrawn),
                "case {case}: a refused write publishes no row for {withdrawn}, got {reported:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_written_row_is_reported_as_the_customer_s_at_its_published_position() {
    let emulator = Emulator::new();

    // The axes: the version line (both namings of the lines from the rename on,
    // and three below it, so no position turns on the one family a recorded call
    // names) and the row the write sets.
    for (family, _) in LINES {
        let group = format!("renamed-position-{}", family.replace('.', ""));
        create_group(&emulator, &group, family).await;
        let before = paged_names(&describe_ok(&emulator, &group, &[("MaxRecords", "100")]).await);
        let case = format!("{family}/{WRITTEN:?}");
        modify_ok(&emulator, &case, &group, &WRITTEN).await;
        let reply = describe_ok(&emulator, &group, &[("MaxRecords", "100")]).await;
        let after = paged_names(&reply);

        // The write moves no row: every row keeps the position the published
        // order gives it, which is the position a client that indexes the list
        // reads it at.
        assert_eq!(
            after, before,
            "case {case}: expected the published order to be unchanged by the write, got {after:?}"
        );
        // Every published name is reported once, so no row of the catalog has a
        // second spelling of the same setting sitting beside it in the list.
        for name in &after {
            assert_eq!(
                after.iter().filter(|row| *row == name).count(),
                1,
                "case {case}: expected {name} to be reported once, got {after:?}"
            );
        }
        for (position, name) in after.iter().enumerate() {
            let row = one(&reply, &case, name);
            let written = WRITTEN
                .iter()
                .find(|(parameter, _)| parameter == name)
                .map(|(_, value)| *value);
            let expected_source = match written {
                Some(_) => state::PARAMETER_SOURCE_USER,
                None => state::PARAMETER_SOURCE_SYSTEM,
            };
            assert_eq!(
                row.field("Source"),
                Some(expected_source),
                "case {case}: expected {name} at position {position} to be reported under source \
                 {expected_source}, got {:?}",
                row.field("Source")
            );
            if let Some(value) = written {
                assert_eq!(
                    row.field("ParameterValue"),
                    Some(value),
                    "case {case}: expected {name} at position {position} to report the value the \
                     write set, got {:?}",
                    row.field("ParameterValue")
                );
            }
        }
    }
}
