// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the catalog rows a Redis OSS-compatible line KEEPS, and
//! for the ones a later generation renamed.
//!
//! The rule under test: a family's published parameter table carries a row for
//! every setting its engine line still has, so a line is never short of one, and
//! a setting the engine RENAMED is published under the spelling its own line uses
//! while keeping the rest of the row — the catalog's own default, value set,
//! modifiability, change type and description text — because it is the same
//! setting of the same engine under a later name. A client that indexes the
//! reported list by position therefore reads the parameter the service reports
//! there, and one that looks a setting up by name finds it on every line that has
//! it.
//!
//! Every assertion goes over the wire through the same router the production
//! emulator mounts, reusing the harness in [`crate::harness`], the parameter
//! scanners in [`crate::describe_cache_parameters`], the engine-default read in
//! [`crate::custom_group_parameter_catalog`] and the writer drivers in
//! [`crate::modify_cache_parameter_group`]; only the HTTP status and the XML body
//! are inspected, so a row that is not projected from the persisted catalog
//! cannot pass. The tables range over what the rule generalises over — the
//! SETTING (one kept under a single name by every line of its engine, two the
//! listpack generation renamed, and two flags that generation introduced), the
//! version line (four Redis OSS-compatible lines plus the other engine's, most of
//! which no recorded call names), the read that reports a catalog
//! (`DescribeEngineDefaultParameters` and `DescribeCacheParameters` on a group of
//! one's own) and, for the rows a customer may set, whether the value a write
//! asks for is inside the published range or is the other value of the published
//! set — so the one family and the one row a recorded call happens to name are
//! each one row of many.

use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::custom_group_parameter_catalog::engine_defaults;
use crate::describe_cache_parameters::{create_group, describe_ok, one, paged_names};
use crate::harness::{Emulator, Reply};
use crate::modify_cache_parameter_group::{effective, modify, modify_ok, refused};

/// The published columns of one row, as `(default value, data type, value set,
/// modifiable, change type)`.
///
/// Source: the published catalog's own columns for that setting. Each is a
/// LITERAL here, so a row whose value, type, bound, modifiability or change type
/// drifts fails this test rather than being echoed back by comparing the catalog
/// against itself.
type Columns = (&'static str, &'static str, &'static str, bool, &'static str);

/// The count of logical databases: one spelling, published by every line of its
/// engine, bounded at both ends and applied at the next reboot of the nodes.
const DATABASE_COUNT: Columns = (
    "16",
    "integer",
    "1-10000",
    true,
    state::CHANGE_TYPE_REQUIRES_REBOOT,
);

/// The published description of the count of logical databases.
const DATABASE_COUNT_DESCRIPTION: &str = "Set the number of databases.";

/// The compact-encoding entry bound of a hash, and of a sorted set: the two rows
/// the listpack generation renamed. The columns are the same on both sides of the
/// rename — only the spelling and the published stop of the description differ.
const HASH_ENTRY_BOUND: Columns = ("512", "integer", "0-", true, state::CHANGE_TYPE_IMMEDIATE);
/// See [`HASH_ENTRY_BOUND`].
const SORTED_SET_ENTRY_BOUND: Columns = ("128", "integer", "0-", true, state::CHANGE_TYPE_IMMEDIATE);

/// One renamed setting: the spelling the lines below the rename publish it under
/// with that row's published description, the spelling the lines from the rename
/// on publish with theirs, and the columns both sides carry.
#[allow(clippy::type_complexity)]
const RENAMED_ROWS: [(&str, &str, &str, &str, Columns); 2] = [
    (
        "hash-max-ziplist-entries",
        "The maximum number of hash entries in order for the dataset to be compressed",
        "hash-max-listpack-entries",
        "The maximum number of hash entries in order for the dataset to be compressed.",
        HASH_ENTRY_BOUND,
    ),
    (
        "zset-max-ziplist-entries",
        "The maximum number of sorted set entries in order for the dataset to be compressed",
        "zset-max-listpack-entries",
        "The maximum number of sorted set entries in order for the dataset to be compressed.",
        SORTED_SET_ENTRY_BOUND,
    ),
];

/// The lines this suite reads, each with whether its engine is the Redis
/// OSS-compatible one (so its table carries these settings at all) and whether
/// its generation is the one the listpack rename arrived with.
const LINES: [(&str, bool, bool); 5] = [
    ("redis2.6", true, false),
    ("redis6.x", true, false),
    ("redis7", true, true),
    ("valkey9", true, true),
    ("memcached1.6", false, false),
];

/// The published default and value set of two flags the listpack generation's
/// line introduced, as `(parameter, default value, value set, the other value of
/// the set)`.
///
/// Source: the published catalog's own columns for those rows. The default is a
/// LITERAL here, so a row whose published default drifts to the other value of
/// its set fails this test rather than being echoed back by comparing the catalog
/// against itself.
const INTRODUCED_FLAGS: [(&str, &str, &str, &str); 2] = [
    ("latency-tracking", "no", "yes,no", "yes"),
    ("cluster-allow-pubsubshard-when-down", "yes", "yes,no", "no"),
];

/// The group this suite creates from `family`.
fn group_of(family: &str) -> String {
    format!("kept-rows-{}", family.replace('.', ""))
}

/// Assert the row `parameter` of `reply` carries `columns` and `description`.
fn assert_row(reply: &Reply, case: &str, parameter: &str, columns: Columns, description: &str) {
    let (value, data_type, allowed_values, modifiable, change_type) = columns;
    let row = one(reply, case, parameter);
    for (field, expected) in [
        ("ParameterValue", value),
        ("DataType", data_type),
        ("AllowedValues", allowed_values),
        ("IsModifiable", if modifiable { "true" } else { "false" }),
        ("ChangeType", change_type),
        ("Description", description),
    ] {
        assert_eq!(
            row.field(field),
            Some(expected),
            "case {case}: expected {field} {expected:?}, got {:?}",
            row.field(field)
        );
    }
}

#[tokio::test]
async fn every_line_of_the_engine_keeps_the_logical_database_count_row() {
    let emulator = Emulator::new();

    // The axes: the version line (including the newest ones and the other
    // engine's) and the read that reports the catalog.
    for (family, redis_compatible, _) in LINES {
        let group = group_of(family);
        create_group(&emulator, &group, family).await;
        for (read, reply) in [
            ("EngineDefaults", engine_defaults(&emulator, family).await),
            (
                "CacheParameters",
                describe_ok(&emulator, &group, &[("MaxRecords", "100")]).await,
            ),
        ] {
            let case = format!("{family}/{read}/databases");
            let names = paged_names(&reply);
            if !redis_compatible {
                assert!(
                    !names.iter().any(|name| name == "databases"),
                    "case {case}: another engine's table carries no such row, got {names:?}"
                );
                continue;
            }
            assert_row(
                &reply,
                &case,
                "databases",
                DATABASE_COUNT,
                DATABASE_COUNT_DESCRIPTION,
            );
        }
    }
}

#[tokio::test]
async fn a_renamed_row_is_published_under_its_own_line_s_spelling() {
    let emulator = Emulator::new();

    // The axes: the renamed setting, the version line (lines below the rename and
    // lines from it on, plus the other engine's) and the read that reports the
    // catalog.
    for (family, redis_compatible, renamed) in LINES {
        let group = group_of(family);
        create_group(&emulator, &group, family).await;
        for (read, reply) in [
            ("EngineDefaults", engine_defaults(&emulator, family).await),
            (
                "CacheParameters",
                describe_ok(&emulator, &group, &[("MaxRecords", "100")]).await,
            ),
        ] {
            let names = paged_names(&reply);
            for (older, older_description, newer, newer_description, columns) in RENAMED_ROWS {
                let case = format!("{family}/{read}/{newer}");
                let (published, withheld, description) = match (redis_compatible, renamed) {
                    (false, _) => {
                        for spelling in [older, newer] {
                            assert!(
                                !names.iter().any(|name| name == spelling),
                                "case {case}: another engine's table carries no {spelling} row, \
                                 got {names:?}"
                            );
                        }
                        continue;
                    }
                    (true, true) => (newer, older, newer_description),
                    (true, false) => (older, newer, older_description),
                };
                assert!(
                    !names.iter().any(|name| name == withheld),
                    "case {case}: a line publishes one spelling of a renamed setting, not \
                     {withheld}, got {names:?}"
                );
                assert_row(&reply, &case, published, columns, description);
            }
        }
    }
}

#[tokio::test]
async fn a_flag_the_newest_generation_introduced_publishes_its_own_default() {
    let emulator = Emulator::new();

    // The axes: the flag, the line publishing it (both lines of the generation
    // that introduced the row, one of which no recorded call names), the read
    // that reports the catalog, and whether the value asked for is the published
    // default or the other value of the set.
    for family in ["redis7", "valkey9"] {
        let group = group_of(family);
        create_group(&emulator, &group, family).await;
        for (parameter, default, allowed_values, other) in INTRODUCED_FLAGS {
            for (read, reply) in [
                ("EngineDefaults", engine_defaults(&emulator, family).await),
                (
                    "CacheParameters",
                    describe_ok(&emulator, &group, &[("MaxRecords", "100")]).await,
                ),
            ] {
                let case = format!("{family}/{read}/{parameter}");
                let row = one(&reply, &case, parameter);
                for (field, expected) in [
                    ("ParameterValue", default),
                    ("AllowedValues", allowed_values),
                    ("Source", state::PARAMETER_SOURCE_SYSTEM),
                ] {
                    assert_eq!(
                        row.field(field),
                        Some(expected),
                        "case {case}: expected {field} {expected:?}, got {:?}",
                        row.field(field)
                    );
                }
            }
            // The other value of the published set is the customer's once set,
            // which is what tells a default apart from a value a write left.
            let case = format!("{family}/{parameter}={other}");
            modify_ok(&emulator, &case, &group, &[(parameter, other)]).await;
            assert_eq!(
                effective(&emulator, &case, &group, parameter).await,
                (
                    other.to_string(),
                    state::PARAMETER_SOURCE_USER.to_string()
                ),
                "case {case}: expected the value the write set, reported as the customer's"
            );
        }
    }
}

#[tokio::test]
async fn the_kept_row_takes_a_value_inside_its_published_range() {
    let emulator = Emulator::new();
    let parameter = "databases";
    let (_, _, allowed_values, _, _) = DATABASE_COUNT;

    // The axes: the line the row is read and written on (one below the listpack
    // rename and one from it on, so the newest line's row is driven through the
    // writer too) and where the value the write asks for sits relative to the
    // published range — inside it, at each published bound, and one past each.
    for family in ["redis6.x", "redis7"] {
        let group = group_of(family);
        create_group(&emulator, &group, family).await;
        for value in ["1", "10000", "64"] {
            let case = format!("{family}/{parameter}/{value}");
            modify_ok(&emulator, &case, &group, &[(parameter, value)]).await;
            assert_eq!(
                effective(&emulator, &case, &group, parameter).await,
                (
                    value.to_string(),
                    state::PARAMETER_SOURCE_USER.to_string()
                ),
                "case {case}: expected the value the write set, reported as the customer's"
            );
        }
        for value in ["0", "10001"] {
            let case = format!("{family}/{parameter}/{value}");
            let reply = modify(&emulator, &group, &[(parameter, value)]).await;
            let message = refused(&case, &reply, 400, "InvalidParameterValue").to_string();
            assert!(
                message.contains(allowed_values),
                "case {case}: the refusal must name the published range {allowed_values}, got \
                 {message}"
            );
            assert_eq!(
                effective(&emulator, &case, &group, parameter).await,
                ("64".to_string(), state::PARAMETER_SOURCE_USER.to_string()),
                "case {case}: a refused request leaves the stored value alone"
            );
        }
    }
}
