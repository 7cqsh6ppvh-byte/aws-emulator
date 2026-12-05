// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the CATALOG a cache parameter group of one's own
//! reports.
//!
//! The rule under test: a group created from a published family reports that
//! family's whole published parameter catalog — the same rows as the family's
//! engine defaults, in the catalog's own order, each row carrying that
//! parameter's published default value, description, data type, value set,
//! modifiability, minimum engine version and change type — and a row is reported
//! under `Parameter$Source` `system` until a write sets a value on it, after
//! which that row alone reports `user` with the value it was given; the row set,
//! the order and every other row's metadata are untouched by the write. A
//! family's catalog is its ENGINE's own set of settings, so a setting a later
//! engine release withdrew — renamed, or dropped from the published table — is
//! published by the lines that still have it and by no later one.
//!
//! Every assertion goes over the wire through the same router the production
//! emulator mounts, reusing the harness in [`crate::harness`], the parameter
//! scanners in [`crate::describe_cache_parameters`] and the writer driver in
//! [`crate::modify_cache_parameter_group`]; only the HTTP status and the XML body
//! are inspected, so a catalog that is not projected from the persisted
//! reference data cannot pass. The tables range over what the rule generalises
//! over — the FAMILY (both engine catalogs and four version lines), the number of
//! rows one write changes, the parameter's data type and the FORM of its value
//! set, the version line a setting belongs to, and the published columns of the
//! rows this fix transcribed or corrected — so the one family and the one pair of
//! parameters a recorded call happens to name are each one row of many.

use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::describe_cache_parameters::{
    create_group, describe_ok, one, paged_names, reported, unpaged_names,
};
use crate::harness::{params, Emulator, Reply};
use crate::modify_cache_parameter_group::modify_ok;

/// The families every row of the catalog projection is asserted on: both engine
/// catalogs and four of the version lines they publish, so no rule turns on the
/// one family a recorded call names.
const CATALOG_FAMILIES: [&str; 5] = [
    "memcached1.4",
    "redis5.0",
    "redis6.x",
    "redis7",
    "valkey9",
];

/// One write row: the family the group is created from and the pairs one
/// `ModifyCacheParameterGroup` sets on it.
///
/// The rows differ in how MANY rows one write changes, in the data type of the
/// parameters it changes and in the form of their published value sets (a
/// counter with a closed range, an enumeration of literal words), and they span
/// both engine catalogs.
const WRITE_ROWS: [(&str, &[(&str, &str)]); 3] = [
    (
        "redis7",
        &[
            ("maxmemory-eviction-tenacity", "20"),
            ("maxmemory-policy", "allkeys-lru"),
        ],
    ),
    ("redis5.0", &[("slowlog-max-len", "256")]),
    ("memcached1.6", &[("binding_protocol", "ascii")]),
];

/// One publication row: a family, a parameter and whether that family's catalog
/// publishes it.
///
/// Source: the engine configuration history behind the published catalogs
/// (`state::WITHDRAWN_PARAMETERS` is this crate's statement of it) — the pair
/// that bounded a list's compact encoding by entry count and entry size became
/// one entry-count setting in Redis OSS 3.2, which the listpack encoding renamed
/// in Redis OSS 7.0, and the rehashing flag and the flush lazyfree flag, which a
/// 7.x catalog carries no row for — plus the append-only, query-buffer and
/// script-busy rows the published catalog carries for every Redis OSS-compatible
/// line. Each setting is asserted on the line that has it AND on a line that does
/// not, including lines no recorded call names.
const PUBLICATION_ROWS: [(&str, &str, bool); 24] = [
    // The AOF rows: published by every Redis OSS-compatible line.
    ("redis2.6", "appendonly", true),
    ("redis5.0", "appendonly", true),
    ("redis7", "appendfsync", true),
    ("valkey9", "appendfsync", true),
    // The per-client query buffer: published by every Redis OSS-compatible line.
    ("redis5.0", "client-query-buffer-limit", true),
    ("redis7", "client-query-buffer-limit", true),
    // The list encoding: one spelling per line, the one its engine has.
    ("redis2.8", "list-max-ziplist-entries", true),
    ("redis2.8", "list-max-ziplist-value", true),
    ("redis3.2", "list-max-ziplist-entries", false),
    ("redis7", "list-max-ziplist-value", false),
    ("redis3.2", "list-max-ziplist-size", true),
    ("redis6.x", "list-max-ziplist-size", true),
    ("redis7", "list-max-ziplist-size", false),
    ("redis7", "list-max-listpack-size", true),
    ("redis6.x", "list-max-listpack-size", false),
    // The script-busy threshold: published by every Redis OSS-compatible line,
    // the newest included.
    ("redis6.x", "lua-time-limit", true),
    ("redis7", "lua-time-limit", true),
    ("valkey9", "lua-time-limit", true),
    // The rehashing flag and the flush lazyfree flag: the lines a 7.x catalog
    // carries no row for them on do not publish them.
    ("redis2.6", "activerehashing", true),
    ("redis6.x", "activerehashing", true),
    ("redis7", "activerehashing", false),
    ("valkey9", "activerehashing", false),
    ("redis6.x", "lazyfree-lazy-user-flush", true),
    ("redis7", "lazyfree-lazy-user-flush", false),
];

/// The published metadata of the rows this fix transcribed or corrected, as
/// `(parameter, default value, data type, value set, modifiable, published
/// description or `None` where the published wording is not transcribed yet)`.
///
/// Source: the published parameter catalog's own columns — the two rows that
/// govern append-only persistence (the fsync policy and the persistence flag),
/// the per-client query buffer, and two of the output-buffer counts: the NORMAL
/// client class, which a customer tunes, and the replication class's soft
/// window, which the service holds. Each is a LITERAL here, so a row whose value,
/// type, bound or modifiability drifts fails this test rather than being echoed
/// back by comparing the catalog against itself.
#[allow(clippy::type_complexity)]
const PUBLISHED_ROWS: [(&str, &str, &str, &str, bool, Option<&str>); 5] = [
    (
        "appendfsync",
        "everysec",
        "string",
        "always,everysec,no",
        false,
        Some("fsync policy for AOF persistence"),
    ),
    (
        "appendonly",
        "no",
        "string",
        "yes,no",
        false,
        Some("Enable Redis persistence."),
    ),
    (
        "client-query-buffer-limit",
        "1073741824",
        "integer",
        "1048576-1073741824",
        true,
        None,
    ),
    (
        "client-output-buffer-limit-normal-hard-limit",
        "0",
        "integer",
        "0-",
        true,
        Some("Normal client output buffer hard limit in bytes."),
    ),
    (
        "client-output-buffer-limit-replica-soft-seconds",
        "60",
        "integer",
        "0-",
        false,
        Some("Replica client output buffer soft limit in seconds."),
    ),
];

/// Read `family`'s engine defaults in one page: the documented maximum
/// `MaxRecords` is 100, which is above every published family's record count.
///
/// `pub(crate)` for the reason the scanners in
/// [`crate::describe_cache_parameters`] are: the suite covering the SPELLING a
/// family publishes a renamed setting under reads a family's engine defaults
/// exactly this way, and a second copy of this driver would be a second thing to
/// keep correct.
pub(crate) async fn engine_defaults(emulator: &Emulator, family: &str) -> Reply {
    let reply = emulator
        .call(
            "DescribeEngineDefaultParameters",
            &params(&[
                ("CacheParameterGroupFamily", family),
                ("MaxRecords", "100"),
            ]),
        )
        .await;
    assert_eq!(
        reply.status, 200,
        "case {family}: DescribeEngineDefaultParameters must answer 200, got {} {}",
        reply.status, reply.body
    );
    reply
}

/// The group this suite creates from `family`.
fn group_of(family: &str) -> String {
    format!("own-catalog-{}", family.replace('.', ""))
}

#[tokio::test]
async fn a_group_reports_its_family_s_whole_published_catalog_row_for_row() {
    let emulator = Emulator::new();

    // The axis: the family the group is created from, so the projection is held
    // on both engine catalogs and several version lines.
    for family in CATALOG_FAMILIES {
        let group = group_of(family);
        create_group(&emulator, &group, family).await;
        let defaults = engine_defaults(&emulator, family).await;
        let own = describe_ok(&emulator, &group, &[("MaxRecords", "100")]).await;
        for (list, published, reported_rows) in [
            ("Parameters", paged_names(&defaults), paged_names(&own)),
            (
                "CacheNodeTypeSpecificParameters",
                unpaged_names(&defaults),
                unpaged_names(&own),
            ),
        ] {
            assert!(
                !published.is_empty(),
                "case {family}/{list}: a published family reports rows, got {}",
                defaults.body
            );
            assert_eq!(
                reported_rows, published,
                "case {family}/{list}: expected the family's whole published catalog in its \
                 published order {published:?}, got {reported_rows:?}"
            );
        }
        for published in reported(&defaults) {
            let case = format!("{family}/{}", published.name);
            let own_row = one(&own, &case, &published.name);
            assert_eq!(
                own_row.fields, published.fields,
                "case {case}: expected the published row {:?}, got {:?}",
                published.fields, own_row.fields
            );
            assert_eq!(
                own_row.field("Source"),
                Some(state::PARAMETER_SOURCE_SYSTEM),
                "case {case}: an untouched row reports the service's own value, got {:?}",
                own_row.field("Source")
            );
        }
    }
}

#[tokio::test]
async fn a_write_flips_only_the_rows_it_set_and_leaves_the_catalog_alone() {
    let emulator = Emulator::new();

    // The axes: the family, the number of rows one write changes, and the data
    // type and value-set form of the parameters it changes.
    for (family, pairs) in WRITE_ROWS {
        let group = format!("written-catalog-{}", family.replace('.', ""));
        create_group(&emulator, &group, family).await;
        let before = describe_ok(&emulator, &group, &[("MaxRecords", "100")]).await;
        let case = format!("{family}/{pairs:?}");
        modify_ok(&emulator, &case, &group, pairs).await;
        let after = describe_ok(&emulator, &group, &[("MaxRecords", "100")]).await;

        assert_eq!(
            paged_names(&after),
            paged_names(&before),
            "case {case}: a write changes no row of the catalog, got {:?}",
            paged_names(&after)
        );
        for row in reported(&after) {
            let row_case = format!("{case}/{}", row.name);
            let written = pairs
                .iter()
                .find(|(parameter, _)| *parameter == row.name)
                .map(|(_, value)| *value);
            let was = one(&before, &row_case, &row.name);
            match written {
                Some(value) => {
                    assert_eq!(
                        row.field("ParameterValue"),
                        Some(value),
                        "case {row_case}: expected the value the write set, got {:?}",
                        row.field("ParameterValue")
                    );
                    assert_eq!(
                        row.field("Source"),
                        Some(state::PARAMETER_SOURCE_USER),
                        "case {row_case}: a row a write set reports the customer's source, got \
                         {:?}",
                        row.field("Source")
                    );
                }
                None => {
                    assert_eq!(
                        row.fields, was.fields,
                        "case {row_case}: a row the write did not name is reported as before, \
                         got {:?}",
                        row.fields
                    );
                    assert_eq!(
                        row.field("Source"),
                        Some(state::PARAMETER_SOURCE_SYSTEM),
                        "case {row_case}: a row no write set reports the service's own source, \
                         got {:?}",
                        row.field("Source")
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn each_line_publishes_the_settings_its_engine_has() {
    let emulator = Emulator::new();

    // The axes: the version line and the setting, each asserted on a line that
    // publishes it and on a line that does not.
    let mut created: Vec<&str> = Vec::new();
    for (family, parameter, published) in PUBLICATION_ROWS {
        let group = group_of(family);
        if !created.contains(&family) {
            create_group(&emulator, &group, family).await;
            created.push(family);
        }
        let reply = describe_ok(&emulator, &group, &[("MaxRecords", "100")]).await;
        let mut names = paged_names(&reply);
        names.extend(unpaged_names(&reply));
        assert_eq!(
            names.iter().any(|name| name == parameter),
            published,
            "case {family}/{parameter}: expected published={published}, got {names:?}"
        );
    }
}

#[tokio::test]
async fn the_transcribed_rows_carry_their_published_metadata() {
    let emulator = Emulator::new();

    // The axes: the family publishing the row and the row itself — asserted on
    // two lines no recorded call of this fixture names beside the one it does.
    for family in ["redis5.0", "redis7", "valkey9"] {
        let group = group_of(family);
        create_group(&emulator, &group, family).await;
        let reply = describe_ok(&emulator, &group, &[("MaxRecords", "100")]).await;
        for (parameter, value, data_type, allowed_values, modifiable, description) in
            PUBLISHED_ROWS
        {
            let case = format!("{family}/{parameter}");
            let row = one(&reply, &case, parameter);
            let modifiable = if modifiable { "true" } else { "false" };
            let fields = [
                ("ParameterValue", Some(value)),
                ("DataType", Some(data_type)),
                ("AllowedValues", Some(allowed_values)),
                ("IsModifiable", Some(modifiable)),
                // A row whose published wording this crate has not transcribed
                // yet carries no expectation here: what it must not do is drift
                // in the columns above.
                ("Description", description),
            ];
            for (field, expected) in fields {
                let Some(expected) = expected else {
                    continue;
                };
                assert_eq!(
                    row.field(field),
                    Some(expected),
                    "case {case}: expected {field} {expected:?}, got {:?}",
                    row.field(field)
                );
            }
        }
    }
}
