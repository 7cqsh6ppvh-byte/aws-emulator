// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the published catalog ROWS a Redis OSS-compatible
//! family reports for its cluster-facing settings.
//!
//! The rule under test: a family's parameter catalog is its engine's own
//! published set, so every setting that engine line has is reported — none of
//! them missing — and each row carries the catalog's own columns, its
//! `Parameter$Description` in the published wording rather than a sentence this
//! crate composed about the setting; the rows are reported in the catalog's one
//! published order, which compares a parameter name by the WORDS it is made of
//! rather than by the hyphens between them, so a client that indexes the list by
//! position reads the same parameter the service reports there.
//!
//! Every assertion goes over the wire through the same router the production
//! emulator mounts, reusing the harness in [`crate::harness`], the parameter
//! scanners in [`crate::describe_cache_parameters`] and the writer drivers in
//! [`crate::modify_cache_parameter_group`]; only the HTTP status and the XML body
//! are inspected, so a row that is not projected from the persisted catalog
//! cannot pass. The tables range over what the rule generalises over — the
//! FAMILY (five version lines across both engine catalogs), the setting and the
//! engine generation that introduced it, the form of its published value set, and
//! both reads that report a catalog (`DescribeEngineDefaultParameters` and
//! `DescribeCacheParameters` on a group of one's own) — so the one family and the
//! one row a recorded call happens to name are each one row of many.

use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::describe_cache_parameters::{create_group, describe_ok, one, paged_names};
use crate::harness::{params, Emulator, Reply};
use crate::modify_cache_parameter_group::{effective, modify, modify_ok, refused};

/// One published row, as `(parameter, default value, data type, value set,
/// modifiable, change type, published description)`.
///
/// Source: the published parameter catalog's own columns for the cluster-facing
/// settings of the Redis OSS-compatible engines — the per-client query buffer,
/// the two flags that decide what a node still serves while its cluster is down,
/// and the endpoint type a redirected client is handed. Each column is a LITERAL
/// here, so a row whose value, type, bound, modifiability, change type or
/// published wording drifts fails this test rather than being echoed back by
/// comparing the catalog against itself.
#[allow(clippy::type_complexity)]
const PUBLISHED_ROWS: [(&str, &str, &str, &str, bool, &str, &str); 4] = [
    (
        "client-query-buffer-limit",
        "1073741824",
        "integer",
        "1048576-1073741824",
        true,
        state::CHANGE_TYPE_IMMEDIATE,
        "Max size of a single client query buffer",
    ),
    (
        "cluster-allow-pubsubshard-when-down",
        "yes",
        "string",
        "yes,no",
        true,
        state::CHANGE_TYPE_IMMEDIATE,
        "When set to yes, allows nodes to serve sharded pubsub commands while the cluster is in a \
         down state as long as it believes it owns the slots.",
    ),
    (
        "cluster-allow-reads-when-down",
        "no",
        "string",
        "yes,no",
        true,
        state::CHANGE_TYPE_IMMEDIATE,
        "Whether to allow nodes containing slots to serve read traffic when Redis cluster is in a \
         down state",
    ),
    (
        "cluster-preferred-endpoint-type",
        "tls-dynamic",
        "string",
        "tls-dynamic,ip",
        true,
        state::CHANGE_TYPE_IMMEDIATE,
        "This value controls what endpoint is returned for MOVED/ASKING requests as well as the \
         endpoint field for CLUSTER SLOTS and CLUSTER SHARDS.",
    ),
];

/// Which of the [`PUBLISHED_ROWS`] each family's catalog publishes.
///
/// A family's catalog is its ENGINE's set of settings for that line: the
/// per-client query buffer is as old as the published Redis OSS catalog itself,
/// the read-while-down flag arrived with the Redis OSS 5 line, and the sharded
/// pubsub flag and the preferred endpoint type arrived with the Redis OSS 7
/// generation, so the lines below it publish neither; the Memcached catalog is a
/// different engine's and publishes none of them.
const LINES: [(&str, &[&str]); 5] = [
    (
        "redis5.0",
        &["client-query-buffer-limit", "cluster-allow-reads-when-down"],
    ),
    (
        "redis6.x",
        &["client-query-buffer-limit", "cluster-allow-reads-when-down"],
    ),
    (
        "redis7",
        &[
            "client-query-buffer-limit",
            "cluster-allow-pubsubshard-when-down",
            "cluster-allow-reads-when-down",
            "cluster-preferred-endpoint-type",
        ],
    ),
    (
        "valkey9",
        &[
            "client-query-buffer-limit",
            "cluster-allow-pubsubshard-when-down",
            "cluster-allow-reads-when-down",
            "cluster-preferred-endpoint-type",
        ],
    ),
    ("memcached1.6", &[]),
];

/// The group this suite creates from `family`.
fn group_of(family: &str) -> String {
    format!("published-rows-{}", family.replace('.', ""))
}

/// Read `family`'s engine defaults in one page: the documented maximum
/// `MaxRecords` is 100, which is above every published family's record count.
async fn engine_defaults(emulator: &Emulator, family: &str) -> Reply {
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

#[tokio::test]
async fn every_line_reports_its_cluster_rows_with_the_published_columns() {
    let emulator = Emulator::new();

    // The axes: the family (five lines over both engine catalogs), the setting
    // and the generation that introduced it, and the READ that reports the
    // catalog.
    for (family, published) in LINES {
        let group = group_of(family);
        create_group(&emulator, &group, family).await;
        let reads = [
            ("EngineDefaults", engine_defaults(&emulator, family).await),
            (
                "CacheParameters",
                describe_ok(&emulator, &group, &[("MaxRecords", "100")]).await,
            ),
        ];
        for (read, reply) in &reads {
            let names = paged_names(reply);
            for (parameter, value, data_type, allowed_values, modifiable, change_type, description) in
                PUBLISHED_ROWS
            {
                let case = format!("{family}/{read}/{parameter}");
                if !published.contains(&parameter) {
                    assert!(
                        !names.iter().any(|name| name == parameter),
                        "case {case}: a line whose engine has no such setting publishes no row \
                         for it, got {names:?}"
                    );
                    continue;
                }
                let row = one(reply, &case, parameter);
                let modifiable = if modifiable { "true" } else { "false" };
                for (field, expected) in [
                    ("ParameterValue", value),
                    ("DataType", data_type),
                    ("AllowedValues", allowed_values),
                    ("IsModifiable", modifiable),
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
        }
    }
}

#[tokio::test]
async fn the_catalog_is_reported_in_the_published_word_order() {
    let emulator = Emulator::new();

    // The axis: the family, so the order is held on every line rather than on
    // the one a recorded call names.
    for (family, published) in LINES {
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
            // The published order compares the WORDS of a name, so the hyphens
            // that separate them do not decide the position of a row.
            let words = |name: &str| name.replace('-', "");
            for pair in names.windows(2) {
                assert!(
                    words(&pair[0]) < words(&pair[1]),
                    "case {family}/{read}: expected {:?} before {:?} in the published order, got \
                     {names:?}",
                    pair[0],
                    pair[1]
                );
            }
            // The row this ordering decides the position of: a name whose words
            // put it between the cluster-mode flag and the slot-coverage flag,
            // which comparing the raw names would not.
            if published.contains(&"cluster-preferred-endpoint-type") {
                let position = |name: &str| {
                    names
                        .iter()
                        .position(|reported| reported == name)
                        .unwrap_or_else(|| {
                            panic!("case {family}/{read}: {name} must be reported, got {names:?}")
                        })
                };
                let endpoint_type = position("cluster-preferred-endpoint-type");
                assert_eq!(
                    (
                        position("cluster-enabled"),
                        position("cluster-require-full-coverage")
                    ),
                    (endpoint_type - 1, endpoint_type + 1),
                    "case {family}/{read}: expected the endpoint-type row between the \
                     cluster-mode flag and the slot-coverage flag, got {names:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_value_the_endpoint_type_row_publishes_round_trips_and_one_outside_it_is_refused() {
    let emulator = Emulator::new();
    let parameter = "cluster-preferred-endpoint-type";

    // The axes: the family publishing the row, and whether the value asked for
    // is one of the row's published set.
    for family in ["redis7", "valkey9"] {
        let group = format!("endpoint-type-{}", family.replace('.', ""));
        create_group(&emulator, &group, family).await;
        let case = format!("{family}/{parameter}");

        // A value the published set covers is stored verbatim and reported back
        // as the customer's.
        modify_ok(&emulator, &case, &group, &[(parameter, "ip")]).await;
        assert_eq!(
            effective(&emulator, &case, &group, parameter).await,
            (
                "ip".to_string(),
                state::PARAMETER_SOURCE_USER.to_string()
            ),
            "case {case}: expected the value the write set, reported as the customer's"
        );

        // A value outside the published set is refused, and the refusal names
        // the set a client may choose from; the stored value does not move.
        let reply = modify(&emulator, &group, &[(parameter, "hostname")]).await;
        let message = refused(&case, &reply, 400, "InvalidParameterValue").to_string();
        let allowed = one(
            &describe_ok(&emulator, &group, &[("MaxRecords", "100")]).await,
            &case,
            parameter,
        )
        .field("AllowedValues")
        .unwrap_or_default()
        .to_string();
        assert!(
            message.contains(&allowed),
            "case {case}: the refusal must name the published set {allowed}, got {message}"
        );
        assert_eq!(
            effective(&emulator, &case, &group, parameter).await,
            (
                "ip".to_string(),
                state::PARAMETER_SOURCE_USER.to_string()
            ),
            "case {case}: a refused request leaves the stored value alone"
        );
    }
}
