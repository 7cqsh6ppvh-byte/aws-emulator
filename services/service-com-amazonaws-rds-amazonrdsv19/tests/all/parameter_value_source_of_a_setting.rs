// SPDX-License-Identifier: CC0-1.0

//! WHICH source a parameter group reports a parameter under once a caller has written a value
//! on it, on both parameter-group levels of this one `rds` front door.
//!
//! The rule: a parameter group is a DELTA over the values its family publishes — it holds what a
//! caller APPLIED to it, and only resetting a parameter takes that entry away — so
//! `Parameter$Source`, "the source of the parameter value", is the caller's (`user`) for every
//! parameter the group carries a setting for, under the value the caller submitted, and the
//! source the family's published value comes from for every parameter it carries none for. How
//! the submitted value COMPARES with the published one decides nothing: a caller that writes the
//! value its family already publishes has still applied a value of its own, and the parameter
//! reports under the caller's source until a reset removes the setting.
//!
//! The rows span what the rule generalises over: both levels (a DB parameter group and a DB
//! cluster parameter group), four engine vocabularies, the published-domain forms a value can
//! come from (a numeric range, an integer run, a word enumeration, a boolean switch and a
//! default published as a FORMULA over the instance class's hardware), a parameter whose
//! published source is the managed SERVICE's rather than the engine's, a parameter whose
//! published record moves with the engine version (so the default is the FAMILY's own), a
//! parameter the family publishes no default for, and a name the family publishes no record of.
//! Each row's published value is read from the catalogue the report itself serves, so a drift in
//! that catalogue cannot make these rows vacuous; only the second value — one of the caller's
//! own that differs from it — is named here.

use service_com_amazonaws_rds_amazonrdsv19::state::{
    parameter_formula, published_cluster_parameters, published_db_parameter,
    published_spec_for_family, ClusterParameterSpec, APPLY_METHOD_PENDING_REBOOT,
    PARAMETER_SOURCE_ENGINE_DEFAULT, PARAMETER_SOURCE_USER,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::cluster_parameter_groups::{
    create_group as create_cluster_group, modify as modify_cluster,
};
use crate::db_instances::{call, emulator, expect_ok, optional_text, REGION};
use crate::db_parameters::{create_group, describe, modify_in};
use crate::engine_default_parameters::{published_source, reported, Reported};

/// Which parameter-group level a row drives: the two groups a value can be written on, over the
/// two catalogues a family publishes.
///
/// `pub(crate)` with [`one_row`] because the sibling suite for the caller's half of the report
/// (`db_parameter_user_report_composition`) reads a named row of a group through the SAME reader
/// rather than growing a second copy of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Level {
    /// A DB (instance) parameter group: `ModifyDBParameterGroup` / `DescribeDBParameters`.
    Instance,
    /// A DB CLUSTER parameter group: `ModifyDBClusterParameterGroup` /
    /// `DescribeDBClusterParameters`.
    Cluster,
}

/// One row: the case, the level, the family, the parameter, and a value of the CALLER's own —
/// one that parameter's published domain admits and that is not the value its family publishes.
type Row = (&'static str, Level, &'static str, &'static str, &'static str);

/// The rows the rule is asserted over.
///
/// Source of every "caller's own" value: the `AllowedValues` the parameter's own published
/// record carries (the catalogue `DescribeEngineDefaultParameters` and
/// `DescribeEngineDefaultClusterParameters` report), which the test asserts admits it before it
/// is written — and the formula grammar of the Amazon RDS User Guide for the row whose published
/// default is a formula over the DB instance class's hardware.
const ROWS: [Row; 8] = [
    // The InnoDB buffer pool: the parameter whose published default IS a formula, so the row
    // spans a published value that is no number at all. The caller's own value is another
    // formula of the same grammar.
    (
        "a default published as a formula over the instance class",
        Level::Instance,
        "mysql8.0",
        "innodb_buffer_pool_size",
        "{DBInstanceClassMemory/2}",
    ),
    // An integer run published as a range.
    (
        "an integer run",
        Level::Instance,
        "mysql8.0",
        "innodb_flush_neighbors",
        "2",
    ),
    // A parameter whose published value the managed SERVICE supplies, so the source it falls
    // back to is `system` rather than the engine's own default.
    (
        "a value the managed service supplies",
        Level::Instance,
        "mysql8.0",
        "binlog_format",
        "ROW",
    ),
    // A switch, on a second engine vocabulary of the same level.
    (
        "a boolean switch of another engine's vocabulary",
        Level::Instance,
        "mariadb10.11",
        "slow_query_log",
        "1",
    ),
    // The one entry whose published record MOVES with the engine version: the default this
    // family publishes is the one `published_spec_for_family` resolves for it, not the
    // catalogue's own column.
    (
        "a record whose published default is the family's own",
        Level::Instance,
        "postgres16",
        "rds.force_ssl",
        "0",
    ),
    // The cluster level, over three more vocabularies: a word enumeration, a switch and a
    // numeric range.
    (
        "a word enumeration of a cluster catalogue",
        Level::Cluster,
        "docdb5.0",
        "tls",
        "disabled",
    ),
    (
        "a switch of a cluster catalogue",
        Level::Cluster,
        "aurora-mysql8.0",
        "aurora_enhanced_binlog",
        "1",
    ),
    (
        "a numeric range of a graph engine's cluster catalogue",
        Level::Cluster,
        "neptune1.3",
        "neptune_streams_expiry_days",
        "90",
    ),
];

/// Whether `spec` admits `value` as this front door does: the published domain, plus the
/// FORMULAS a numeric parameter takes — a value written as an expression over the DB instance
/// class's hardware is no number, so the published range says nothing about it.
fn admits(spec: &ClusterParameterSpec, value: &str) -> bool {
    spec.admits(value)
        || (matches!(spec.data_type, "integer" | "float")
            && parameter_formula::is_formula(value))
}

/// The record `family` publishes for `name` at `level`, resolved for that family
/// ([`published_spec_for_family`]), or `None` where the family publishes no record of the name.
fn published(level: Level, family: &str, name: &str) -> Option<ClusterParameterSpec> {
    let spec = match level {
        Level::Instance => published_db_parameter(family, name),
        Level::Cluster => published_cluster_parameters(family)
            .and_then(|catalog| catalog.iter().find(|spec| spec.name == name)),
    };
    spec.map(|spec| published_spec_for_family(family, spec))
}

/// The `Source` a report carries for the published parameter `name` at `level`: the source the
/// value that level's catalogue publishes comes from. A cluster catalogue names no value the
/// managed service supplies, so every entry of one is the engine's own.
fn source_of_the_published_value(level: Level, name: &str) -> &'static str {
    match level {
        Level::Instance => published_source(name),
        Level::Cluster => PARAMETER_SOURCE_ENGINE_DEFAULT,
    }
}

/// Create a parameter group of `family` at `level` and answer the name the store keys it under.
async fn create(
    router: &MultiServiceRouter,
    level: Level,
    case: &str,
    name: &str,
    family: &str,
) -> String {
    match level {
        Level::Instance => create_group(router, case, name, family).await,
        Level::Cluster => create_cluster_group(router, case, name, family).await,
    }
}

/// Write `value` on `name` in `group` at `level`, asserted to answer 200.
async fn write(
    router: &MultiServiceRouter,
    level: Level,
    case: &str,
    group: &str,
    name: &str,
    value: &str,
) {
    let answered = match level {
        Level::Instance => modify_in(router, REGION, group, &[(name, value, None)]).await,
        Level::Cluster => modify_cluster(router, group, name, value, None).await,
    };
    expect_ok(case, answered);
}

/// Every row `group`'s report carries for the parameter `name` at `level`, under `source` where
/// the request names one and over the whole report where it does not.
///
/// The instance-level report is narrowed by the `parameter-name` filter its own `Filters` member
/// documents; the cluster-level report supports no filter, so it is paged to the end and the rows
/// of that one parameter are collected — which is also how a row of more than one entry for the
/// same parameter would surface.
async fn rows_for(
    router: &MultiServiceRouter,
    level: Level,
    case: &str,
    group: &str,
    name: &str,
    source: Option<&str>,
) -> Vec<Reported> {
    if level == Level::Instance {
        let mut extra: Vec<(&str, String)> = vec![
            ("Filters.Filter.1.Name", "parameter-name".to_string()),
            ("Filters.Filter.1.Values.Value.1", name.to_string()),
        ];
        if let Some(source) = source {
            extra.push(("Source", source.to_string()));
        }
        let body = expect_ok(case, describe(router, group, &extra).await);
        return reported(&body);
    }
    let mut found: Vec<Reported> = Vec::new();
    let mut marker: Option<String> = None;
    // The longest catalogue this front door publishes is well inside eight pages of a hundred;
    // the loop is bounded so a marker that never clears fails rather than hangs.
    for _ in 0..8 {
        let mut params: Vec<(&str, String)> =
            vec![("DBClusterParameterGroupName", group.to_string())];
        if let Some(source) = source {
            params.push(("Source", source.to_string()));
        }
        if let Some(marker) = &marker {
            params.push(("Marker", marker.clone()));
        }
        let body = expect_ok(case, call(router, "DescribeDBClusterParameters", &params).await);
        found.extend(
            reported(&body)
                .into_iter()
                .filter(|entry| entry.name == name),
        );
        marker = optional_text(&body, "Marker");
        if marker.is_none() {
            return found;
        }
    }
    panic!("case {case:?}: the parameter report of {group} never finished paging");
}

/// The one row `group`'s report carries for `name` under `source`, or `None` where it carries
/// none — and a panic where it carries the same parameter twice, since each parameter of a group
/// has ONE source.
///
/// `pub(crate)`; see [`Level`].
pub(crate) async fn one_row(
    router: &MultiServiceRouter,
    level: Level,
    case: &str,
    group: &str,
    name: &str,
    source: Option<&str>,
) -> Option<Reported> {
    let rows = rows_for(router, level, case, group, name, source).await;
    assert!(
        rows.len() <= 1,
        "case {case:?}: a parameter is reported once, under the one source its value comes \
         from, got {rows:?}"
    );
    rows.into_iter().next()
}

/// Every value a caller sets is the CALLER's own — including one that repeats the value the
/// parameter's family publishes — while a parameter no caller has set reports under the source
/// its published value comes from.
#[tokio::test]
async fn a_set_value_is_the_callers_whatever_the_published_value_is() {
    let router = emulator();

    for (index, (case, level, family, name, own)) in ROWS.into_iter().enumerate() {
        let case = format!("{case} ({family} {name})");
        let spec = published(level, family, name).unwrap_or_else(|| {
            panic!("case {case:?}: this family must publish a record for the parameter")
        });
        let value_published = spec.default_value;
        assert!(
            !value_published.is_empty(),
            "case {case:?}: this row is about a parameter the family publishes a value for, \
             got {spec:?}"
        );
        assert!(
            admits(&spec, own) && own != value_published,
            "case {case:?}: {own:?} must be a value the published domain {:?} admits and not \
             the published value {value_published:?}",
            spec.allowed_values
        );
        let group = create(
            &router,
            level,
            &case,
            &format!("emu-value-source-{index}"),
            family,
        )
        .await;
        let published_source = source_of_the_published_value(level, name);

        // 1. Before any write the group carries no setting for the parameter, so it reports
        //    under the source its published value comes from — at that value and at the method
        //    a change to a parameter nobody has changed would take — and the caller-scoped
        //    report carries nothing for it.
        let own_half = one_row(
            &router,
            level,
            &case,
            &group,
            name,
            Some(PARAMETER_SOURCE_USER),
        )
        .await;
        assert!(
            own_half.is_none(),
            "case {case:?}: a group nobody has written on carries no value of the caller's, got \
             {own_half:?}"
        );
        let whole = one_row(&router, level, &case, &group, name, None).await;
        assert_eq!(
            whole.as_ref().map(|row| {
                (
                    row.value.clone(),
                    row.source.clone(),
                    row.apply_method.clone(),
                )
            }),
            Some((
                Some(value_published.to_string()),
                Some(published_source.to_string()),
                Some(APPLY_METHOD_PENDING_REBOOT.to_string())
            )),
            "case {case:?}: the whole report must carry the published value under \
             {published_source:?}, got {whole:?}"
        );
        let published_half =
            one_row(&router, level, &case, &group, name, Some(published_source)).await;
        assert_eq!(
            published_half.and_then(|row| row.value),
            Some(value_published.to_string()),
            "case {case:?}: a report narrowed to {published_source:?} must carry the parameter"
        );

        // 2. The caller writes the value the family already publishes. The group now carries a
        //    setting a caller applied, so the parameter is the CALLER's: the caller-scoped
        //    report carries it at that value, the whole report carries it once under the
        //    caller's source, and the published half carries it no more — the sources partition
        //    the group's parameters.
        for (step, value) in [
            ("the published value", value_published),
            // 3. A value of the caller's own: the same rule, at a value that differs from the
            //    published one.
            ("a value of the caller's own", own),
            // 4. And the published value again: how the submitted value compares with the
            //    published one decides nothing, so the parameter stays the caller's.
            ("the published value again", value_published),
        ] {
            let case = format!("{case}, writing {step}");
            write(&router, level, &case, &group, name, value).await;
            let own_half = one_row(
                &router,
                level,
                &case,
                &group,
                name,
                Some(PARAMETER_SOURCE_USER),
            )
            .await;
            assert_eq!(
                own_half
                    .as_ref()
                    .map(|row| (row.value.clone(), row.source.clone())),
                Some((
                    Some(value.to_string()),
                    Some(PARAMETER_SOURCE_USER.to_string())
                )),
                "case {case:?}: a value the caller applied is reported as the caller's, got \
                 {own_half:?}"
            );
            let whole = one_row(&router, level, &case, &group, name, None).await;
            assert_eq!(
                whole
                    .as_ref()
                    .map(|row| (row.value.clone(), row.source.clone())),
                Some((
                    Some(value.to_string()),
                    Some(PARAMETER_SOURCE_USER.to_string())
                )),
                "case {case:?}: the whole report carries the caller's value under the caller's \
                 source, got {whole:?}"
            );
            let published_half =
                one_row(&router, level, &case, &group, name, Some(published_source)).await;
            assert!(
                published_half.is_none(),
                "case {case:?}: a parameter the group sets is reported under the caller's source \
                 and not under {published_source:?}, got {published_half:?}"
            );
        }
    }
}

/// The complement: where the family publishes NO value for a parameter, every value a caller
/// writes is that parameter's own source.
///
/// The rows span the two ways a family publishes no value: an entry whose published default is
/// empty because the engine autosizes the setting at startup, and a name the family's published
/// list carries no record of at all (its vocabulary is a sample of the engine's, so the name is
/// carried without invented metadata).
#[tokio::test]
async fn a_parameter_the_family_publishes_no_value_for_is_always_the_callers() {
    let router = emulator();

    // (case, level, family, parameter, whether the family publishes a record of it, a value)
    let rows: [(&str, Level, &str, &str, bool, &str); 4] = [
        // Autosized by the engine from the permitted connection count, so the catalogue
        // publishes no default for it.
        (
            "an entry the engine autosizes",
            Level::Instance,
            "mysql8.0",
            "back_log",
            true,
            "128",
        ),
        (
            "another autosized entry",
            Level::Instance,
            "mysql8.0",
            "host_cache_size",
            true,
            "256",
        ),
        // A setting the engine HAS and this front door publishes no record for.
        (
            "a name the published list carries no record of",
            Level::Instance,
            "postgres16",
            "autovacuum_naptime",
            false,
            "60",
        ),
        (
            "a name no cluster catalogue carries",
            Level::Cluster,
            "aurora-postgresql16",
            "wal_buffers",
            false,
            "4096",
        ),
    ];

    for (index, (case, level, family, name, publishes, value)) in rows.into_iter().enumerate() {
        let case = format!("{case} ({family} {name})");
        let spec = published(level, family, name);
        assert_eq!(
            spec.is_some(),
            publishes,
            "case {case:?}: expected the family to publish a record == {publishes}, got {spec:?}"
        );
        assert!(
            spec.is_none_or(|spec| spec.default_value.is_empty()),
            "case {case:?}: this row is about a parameter the family publishes no value for"
        );

        let group = create(
            &router,
            level,
            &case,
            &format!("emu-unpublished-value-{index}"),
            family,
        )
        .await;
        write(&router, level, &case, &group, name, value).await;
        let own_half = one_row(
            &router,
            level,
            &case,
            &group,
            name,
            Some(PARAMETER_SOURCE_USER),
        )
        .await;
        assert_eq!(
            own_half
                .as_ref()
                .map(|row| (row.value.clone(), row.source.clone())),
            Some((
                Some(value.to_string()),
                Some(PARAMETER_SOURCE_USER.to_string())
            )),
            "case {case:?}: with no published value to repeat, the caller's value is the \
             parameter's own source, got {own_half:?}"
        );
    }
}
