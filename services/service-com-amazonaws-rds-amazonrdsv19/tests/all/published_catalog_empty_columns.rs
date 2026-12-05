// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the columns a published parameter list leaves EMPTY, and for which
//! settings each LEVEL of a cluster engine publishes.
//!
//! Every call goes over the wire through `db_instances::emulator`, the one mounting helper
//! this test target has, as a real awsQuery form POST carrying the SigV4 credential scope the
//! router keys on, so every assertion reads the XML the emulator itself produced.
//!
//! The rules under test:
//!
//! * a parameter is reported with the record its engine's published list carries, and a column
//!   that list leaves empty is reported as an ABSENT member rather than as an empty string or
//!   as a value this emulator picked: a row the list carries no text for reports no
//!   `Description`, a row it pins no value for reports no `ParameterValue`, and a row it names
//!   no introducing release for reports no `MinimumEngineVersion` — while a row whose value the
//!   managed SERVICE imposes is reported under `system` with that value;
//! * the published CLUSTER list of a family carries the settings that apply to the cluster as a
//!   whole, and not the ones that are settled per DB instance, whichever name they start with.
//!
//! The tables span what the rules generalise over rather than one request: both engines that
//! share the MySQL vocabulary, two release lines of each, every combination of "empty" column
//! the catalog carries (no text, no value, no domain, no release), a control row whose columns
//! are all published, and both levels of a cluster engine.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{call, emulator, expect_ok, optional_text};
use crate::engine_default_parameters::{reported, Reported};
use crate::published_parameter_descriptions::parameter_name_filter;

/// The per-instance engine-default door.
const DEFAULTS: &str = "DescribeEngineDefaultParameters";

/// The cluster-level engine-default door.
const CLUSTER_DEFAULTS: &str = "DescribeEngineDefaultClusterParameters";

/// `Parameter$Source` for a value the managed service imposes.
const SYSTEM: &str = "system";

/// `Parameter$Source` for a value the engine's own build settles.
const ENGINE_DEFAULT: &str = "engine-default";

/// One expected published record: the parameter, the families that publish it, and the four
/// columns this suite is about — the text, the value, the source and whether a caller may set
/// it. `None` for the value is "the published list pins none, so no member is reported", and
/// `described` is false for a row the list carries no text for.
struct Row {
    case: &'static str,
    name: &'static str,
    families: &'static [&'static str],
    /// Whether the published list carries a sentence for the row at all; the sentence ITSELF
    /// belongs to the suite that pins published text (`published_parameter_descriptions`).
    described: bool,
    value: Option<&'static str>,
    source: &'static str,
    is_modifiable: bool,
}

/// The rows the first rule is asserted over.
///
/// Source: the published parameter lists of the MySQL-compatible engines (the Amazon RDS and
/// Amazon Aurora User Guides' MySQL parameter tables), which carry no text for the deprecated
/// on-disk temporary-table switch and for the address the managed server listens on, pin no
/// value for the auto-increment pair, and report the installation directory — a path the
/// managed service owns — under `system`, while the listen address runs at the engine's own
/// published default and is reported under `engine-default`.
const ROWS: &[Row] = &[
    Row {
        case: "a row the published list carries no text for, and does not let a caller set",
        name: "big_tables",
        families: &["mysql8.0", "aurora-mysql8.0"],
        described: false,
        value: Some("0"),
        source: ENGINE_DEFAULT,
        is_modifiable: false,
    },
    Row {
        case: "a row with no text whose value is the engine's own default",
        name: "bind_address",
        families: &["mysql8.0", "aurora-mysql8.0", "mariadb10.11"],
        described: false,
        value: Some("*"),
        source: ENGINE_DEFAULT,
        is_modifiable: false,
    },
    Row {
        case: "a row the published list pins no value for",
        name: "auto_increment_increment",
        families: &["mysql5.7", "mysql8.0", "mariadb10.11", "aurora-mysql8.0"],
        described: true,
        value: None,
        source: ENGINE_DEFAULT,
        is_modifiable: true,
    },
    Row {
        case: "the second row of that same pair",
        name: "auto_increment_offset",
        families: &["mysql5.7", "mysql8.0", "mariadb10.11", "aurora-mysql8.0"],
        described: true,
        value: None,
        source: ENGINE_DEFAULT,
        is_modifiable: true,
    },
    Row {
        case: "a row whose value the managed service imposes, with its text published",
        name: "basedir",
        families: &["mysql5.7", "mysql8.0", "aurora-mysql8.0"],
        described: true,
        value: Some("/rdsdbbin/mysql"),
        source: SYSTEM,
        is_modifiable: false,
    },
    Row {
        case: "a control row no column of which is left empty",
        name: "autocommit",
        families: &["mysql5.7", "mysql8.0", "mariadb10.11", "aurora-mysql8.0"],
        described: true,
        value: Some("1"),
        source: ENGINE_DEFAULT,
        is_modifiable: true,
    },
];

/// The rows whose published record names NO introducing release, beside the families that
/// publish the row: a bound that belongs to the published catalog rather than to an engine
/// release is no `MinimumEngineVersion`, and a family whose list does not carry the row at all
/// reports no such parameter.
///
/// Source: the published defaults of these families — the 5.7-line list carries neither entry,
/// while the 8.0-line list carries both and names no engine version for either.
const NO_RELEASE_NAMED: [(&str, &[&str], &[&str]); 2] = [
    (
        "activate_all_roles_on_login",
        &["mysql8.0", "aurora-mysql8.0"],
        &["mysql5.7", "aurora-mysql5.7"],
    ),
    (
        "bind_address",
        &["mysql8.0", "aurora-mysql8.0"],
        &["mysql5.7", "aurora-mysql5.7"],
    ),
];

/// The row the family's engine-default door reports for `name`, or `None` where that family
/// publishes no such parameter.
async fn published(
    router: &MultiServiceRouter,
    case: &str,
    family: &str,
    name: &str,
) -> Option<Reported> {
    let mut params = vec![("DBParameterGroupFamily".to_string(), family.to_string())];
    params.extend(parameter_name_filter(name));
    let body = expect_ok(case, call(router, DEFAULTS, &params).await);
    reported(&body).into_iter().find(|row| row.name == name)
}

/// Every row of the cluster-level page of `family`, with the `Marker` the answer carried.
async fn cluster_page(
    router: &MultiServiceRouter,
    case: &str,
    family: &str,
    page: usize,
    marker: Option<&str>,
) -> (Vec<Reported>, Option<String>) {
    let mut params = vec![
        ("DBParameterGroupFamily".to_string(), family.to_string()),
        ("MaxRecords".to_string(), page.to_string()),
    ];
    if let Some(marker) = marker {
        params.push(("Marker".to_string(), marker.to_string()));
    }
    let body = expect_ok(case, call(router, CLUSTER_DEFAULTS, &params).await);
    (reported(&body), optional_text(&body, "Marker"))
}

/// A column the published list leaves empty is reported as an absent member, and a column it
/// fills is reported with the published value — read through the family's engine-default door.
#[tokio::test]
async fn an_empty_published_column_is_reported_as_an_absent_member() {
    let router = emulator();

    for row in ROWS {
        for family in row.families {
            let case = format!("{} ({} of {family})", row.case, row.name);
            let found = published(&router, &case, family, row.name)
                .await
                .unwrap_or_else(|| panic!("case {case:?}: the family publishes this parameter"));
            assert_eq!(
                found.value.as_deref(),
                row.value,
                "case {case:?}: expected ParameterValue {:?}, got {:?}",
                row.value,
                found.value
            );
            assert_eq!(
                found.description.as_ref().is_some_and(|t| !t.is_empty()),
                row.described,
                "case {case:?}: the published list carries a Description for this row: {}, \
                 got {:?}",
                row.described,
                found.description
            );
            assert_eq!(
                found.source.as_deref(),
                Some(row.source),
                "case {case:?}: expected Source {:?}, got {:?}",
                row.source,
                found.source
            );
            assert_eq!(
                found.is_modifiable.as_deref(),
                Some(if row.is_modifiable { "true" } else { "false" }),
                "case {case:?}: expected IsModifiable {}, got {:?}",
                row.is_modifiable,
                found.is_modifiable
            );
        }
    }
}

/// A row the published lists only carry from the later release line reports no
/// `MinimumEngineVersion` at the lines that do carry it, and is no parameter of the earlier
/// ones at all.
#[tokio::test]
async fn a_catalog_bound_is_no_minimum_engine_version() {
    let router = emulator();

    for (name, carried_by, not_carried_by) in NO_RELEASE_NAMED {
        for family in carried_by {
            let case = format!("{name} of {family}");
            let found = published(&router, &case, family, name)
                .await
                .unwrap_or_else(|| panic!("case {case:?}: the family publishes this parameter"));
            assert_eq!(
                found.minimum_engine_version, None,
                "case {case:?}: the bound is the published catalog's, so no release is named, \
                 got {:?}",
                found.minimum_engine_version
            );
        }
        for family in not_carried_by {
            let case = format!("{name} of {family}");
            let found = published(&router, &case, family, name).await;
            assert!(
                found.is_none(),
                "case {case:?}: the published list of this line does not carry the row, got \
                 {found:?}"
            );
        }
    }
}

/// The cluster-level list of an Aurora MySQL family is the cluster-WIDE settings of its
/// engine: the per-instance restart settings are not in it, the cluster-wide ones are, and the
/// page boundary follows that membership.
#[tokio::test]
async fn the_cluster_list_carries_the_cluster_wide_settings_alone() {
    let router = emulator();

    /// The smallest page `MaxRecords` admits ("Constraints: Minimum 20, maximum 100").
    const PAGE: usize = 20;
    /// Settings of ONE DB instance of the cluster — whether it keeps its client connections
    /// across a restart, and whether the readers restart together — which a DB parameter
    /// group carries and the published CLUSTER list does not, although they share the
    /// `aurora_` prefix of the cluster-wide ones.
    const PER_INSTANCE: [&str; 2] = ["aurora_enable_zdr", "aurora_enable_staggered_replica_restart"];
    /// Cluster-wide settings the list does carry, each with the release the published record
    /// names for it (empty for a row that names none).
    const CLUSTER_WIDE: [(&str, &str); 4] = [
        ("aurora_binlog_read_buffer_size", "5.7.mysql_aurora.2.04.5"),
        ("aurora_full_double_precision_in_json", "5.7.mysql_aurora.2.10.2"),
        ("aurora_fwd_master_idle_timeout", "5.7.mysql_aurora.2.08.1"),
        ("aurora_load_from_s3_role", ""),
    ];

    for family in ["aurora-mysql5.7", "aurora-mysql8.0"] {
        let case = format!("the cluster defaults of {family}");
        // The whole published list, read at the largest page the model admits.
        let (whole, _) = cluster_page(&router, &case, family, 100, None).await;
        let names: Vec<&str> = whole.iter().map(|row| row.name.as_str()).collect();
        for setting in PER_INSTANCE {
            assert!(
                !names.contains(&setting),
                "case {case:?}: {setting} is settled per DB instance, so the published cluster \
                 list does not carry it, got {names:?}"
            );
        }
        for (setting, release) in CLUSTER_WIDE {
            let found = whole
                .iter()
                .find(|row| row.name == setting)
                .unwrap_or_else(|| panic!("case {case:?}: expected {setting} in {names:?}"));
            let expected = (!release.is_empty()).then(|| release.to_string());
            assert_eq!(
                found.minimum_engine_version, expected,
                "case {case:?}: {setting} reports the release its published record names, got \
                 {:?}",
                found.minimum_engine_version
            );
        }

        // The page boundary is a position in that same list: the smallest page the model
        // admits stops at the twentieth row of it and the Marker continues from there.
        let (first, marker) = cluster_page(&router, &case, family, PAGE, None).await;
        let page_names: Vec<&str> = first.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(
            page_names,
            names.iter().take(PAGE).copied().collect::<Vec<&str>>(),
            "case {case:?}: the first page is the head of the published list, got {page_names:?}"
        );
        assert!(
            marker.is_some(),
            "case {case:?}: rows are left after the first page, so a Marker is owed"
        );
        let (next, _) = cluster_page(&router, &case, family, PAGE, marker.as_deref()).await;
        assert_eq!(
            next.first().map(|row| row.name.as_str()),
            names.get(PAGE).copied(),
            "case {case:?}: the page after the Marker continues the published order, got {:?}",
            next.first().map(|row| row.name.as_str())
        );
    }
}
