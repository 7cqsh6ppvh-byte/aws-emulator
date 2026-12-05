// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the ROW SET a cache parameter group family's published
//! table carries.
//!
//! The rule under test: a family's parameter catalog is its engine's own set of
//! settings as the service publishes them for that line, so a setting is
//! published by every line from the generation that introduced it up to the last
//! line whose published table still carries a row for it, and by no other line —
//! and each row it publishes carries that setting's own published columns.
//!
//! Every assertion goes over the wire through the same router the production
//! emulator mounts, reusing the harness in [`crate::harness`], the parameter
//! scanners in [`crate::describe_cache_parameters`], the engine-default read in
//! [`crate::custom_group_parameter_catalog`] and the writer drivers in
//! [`crate::modify_cache_parameter_group`]; only the HTTP status and the XML body
//! are inspected, so a row that is not projected from the persisted catalog
//! cannot pass. The tables range over what the rule generalises over — the
//! SETTING (the cluster's slot-coverage flag, which the cluster-mode generation
//! introduced, and the count of logical databases, which every line of its own
//! engine carries and no line of the other engine does), the version line (lines
//! that publish each setting and lines that do not, over both engine catalogs), the
//! read that reports a catalog (`DescribeEngineDefaultParameters` and
//! `DescribeCacheParameters` on a group of one's own) and, for the row's own
//! columns, whether the value a write asks for is one the published set covers —
//! so the one family and the one row a recorded call happens to name are each one
//! row of many.

use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::custom_group_parameter_catalog::engine_defaults;
use crate::describe_cache_parameters::{create_group, describe_ok, one, paged_names, unpaged_names};
use crate::harness::Emulator;
use crate::modify_cache_parameter_group::{effective, modify, modify_ok, refused};

/// One publication row: a family, a setting, and whether that family's published
/// table carries a row for it.
///
/// Source: the published tables themselves — the cluster's slot-coverage flag is
/// published by the lines whose engine has the cluster mode this service
/// publishes, and the count of logical databases by every Redis OSS-compatible
/// line, whose tables all carry it (`state::WITHDRAWN_PARAMETERS` is this crate's
/// statement of where a table stops carrying a row); the Memcached catalog is
/// another engine's and carries neither. Each setting is asserted on lines that
/// publish it AND on lines that do not, including lines no recorded call names.
const PUBLICATION_ROWS: [(&str, &str, bool); 11] = [
    ("redis2.8", "cluster-require-full-coverage", false),
    ("redis3.2", "cluster-require-full-coverage", true),
    ("redis6.x", "cluster-require-full-coverage", true),
    ("redis7", "cluster-require-full-coverage", true),
    ("valkey9", "cluster-require-full-coverage", true),
    ("memcached1.6", "cluster-require-full-coverage", false),
    ("redis2.6", "databases", true),
    ("redis6.x", "databases", true),
    ("redis7", "databases", true),
    ("valkey9", "databases", true),
    ("memcached1.6", "databases", false),
];

/// The published columns of the cluster's slot-coverage flag, as `(default
/// value, data type, value set, modifiable, change type)`.
///
/// Source: the published catalog's own columns for that row. Each is a LITERAL
/// here, so a row whose value, type, bound, modifiability or change type drifts
/// fails this test rather than being echoed back by comparing the catalog
/// against itself.
const SLOT_COVERAGE: (&str, &str, &str, bool, &str) = (
    "no",
    "string",
    "yes,no",
    true,
    state::CHANGE_TYPE_IMMEDIATE,
);

/// The group this suite creates from `family`.
fn group_of(family: &str) -> String {
    format!("published-set-{}", family.replace('.', ""))
}

#[tokio::test]
async fn each_line_publishes_the_rows_its_table_carries() {
    let emulator = Emulator::new();

    // The axes: the setting, the version line (lines that publish it and lines
    // that do not, over both engine catalogs) and the read that reports the
    // catalog.
    let mut created: Vec<&str> = Vec::new();
    for (family, parameter, published) in PUBLICATION_ROWS {
        let group = group_of(family);
        if !created.contains(&family) {
            create_group(&emulator, &group, family).await;
            created.push(family);
        }
        for (read, reply) in [
            ("EngineDefaults", engine_defaults(&emulator, family).await),
            (
                "CacheParameters",
                describe_ok(&emulator, &group, &[("MaxRecords", "100")]).await,
            ),
        ] {
            let mut reported = paged_names(&reply);
            reported.extend(unpaged_names(&reply));
            assert_eq!(
                reported.iter().filter(|row| *row == parameter).count(),
                usize::from(published),
                "case {family}/{read}/{parameter}: expected published={published}, got {reported:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_slot_coverage_row_carries_its_published_columns() {
    let emulator = Emulator::new();
    let parameter = "cluster-require-full-coverage";
    let (value, data_type, allowed_values, modifiable, change_type) = SLOT_COVERAGE;

    // The axes: the family publishing the row (three lines, two of which no
    // recorded call names) and the read that reports it.
    for family in ["redis3.2", "redis7", "valkey9"] {
        let group = group_of(family);
        create_group(&emulator, &group, family).await;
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
                ("ParameterValue", value),
                ("DataType", data_type),
                ("AllowedValues", allowed_values),
                ("IsModifiable", if modifiable { "true" } else { "false" }),
                ("ChangeType", change_type),
            ] {
                assert_eq!(
                    row.field(field),
                    Some(expected),
                    "case {case}: expected {field} {expected:?}, got {:?}",
                    row.field(field)
                );
            }
        }
    }

    // The axis: whether the value the write asks for is one the published set
    // covers. A covered value round-trips as the customer's; one outside the set
    // is refused, naming the set a client may choose from.
    let group = group_of("valkey9");
    let case = format!("valkey9/{parameter}");
    modify_ok(&emulator, &case, &group, &[(parameter, "yes")]).await;
    assert_eq!(
        effective(&emulator, &case, &group, parameter).await,
        (
            "yes".to_string(),
            state::PARAMETER_SOURCE_USER.to_string()
        ),
        "case {case}: expected the value the write set, reported as the customer's"
    );
    let reply = modify(&emulator, &group, &[(parameter, "always")]).await;
    let message = refused(&case, &reply, 400, "InvalidParameterValue").to_string();
    assert!(
        message.contains(allowed_values),
        "case {case}: the refusal must name the published set {allowed_values}, got {message}"
    );
}
