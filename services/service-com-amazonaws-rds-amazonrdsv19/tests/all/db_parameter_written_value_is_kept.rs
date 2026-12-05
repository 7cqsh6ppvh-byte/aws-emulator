// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHAT a parameter group keeps of a value a caller writes on it, on both
//! parameter-group levels of this one `rds` front door.
//!
//! RULE: a modify records the `ParameterValue` it was sent byte for byte under the parameter's
//! own name, and the group reports it under `Source` `user` at that exact value, for as long as
//! the group carries the setting — how the submitted value compares with the previous one or
//! with the value the family publishes decides nothing. Only `ResetDBParameterGroup` takes the
//! setting away, after which the parameter reports under the source its published value comes
//! from again.
//!
//! The tables span what the rule generalises over: both levels (a DB parameter group and a DB
//! cluster parameter group), three engine vocabularies, a parameter whose published value the
//! managed SERVICE supplies rather than the engine, a sequence of writes that differ from each
//! other ONLY IN CASE (upper, lower and mixed), a write of exactly the value the family
//! publishes, and a write of a value that differs from it. Each row's published value is read
//! from the catalogue the report itself serves, so a drift in that catalogue cannot make these
//! rows vacuous.
//!
//! The sibling suites own the neighbouring halves: `parameter_value_source_of_a_setting` which
//! source a parameter reports under before and after a caller writes on it,
//! `db_parameter_user_report_composition` the row set and the paging of the caller's half, and
//! `db_parameter_group_reset` the reset's own request rules.

use service_com_amazonaws_rds_amazonrdsv19::state::{
    published_cluster_parameter_at_any_level, published_db_parameter, published_spec_for_family,
    ClusterParameterSpec, PARAMETER_SOURCE_ENGINE_DEFAULT, PARAMETER_SOURCE_USER,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::cluster_parameter_groups::{create_group as create_cluster_group, modify as modify_cluster};
use crate::db_instances::{call, emulator, expect_ok, REGION};
use crate::db_parameters::{create_group, modify_in};
use crate::engine_default_parameters::published_source;
use crate::parameter_value_source_of_a_setting::{one_row, Level};

/// One row: the case, the level, the family, the parameter, and the values a caller writes on
/// it in order — a sequence carrying two neighbours that differ only in case, which is what the
/// table is asserted to span.
type Row = (&'static str, Level, &'static str, &'static str, &'static [&'static str]);

/// The rows the rule is asserted over.
///
/// Source of every value: the `AllowedValues` the parameter's own published record carries (the
/// catalogue `DescribeEngineDefaultParameters` and `DescribeEngineDefaultClusterParameters`
/// report), which the test asserts admits each one before it is written.
const ROWS: [Row; 4] = [
    // A word enumeration of the MySQL vocabulary whose published default is the lower-case
    // spelling, so the second write differs from the first ONLY IN CASE and is at the same
    // time the value the family publishes.
    (
        "a word enumeration written in three spellings of one word",
        Level::Instance,
        "mysql8.0",
        "binlog_row_image",
        &["FULL", "full", "Full", "minimal"],
    ),
    // A parameter whose published value the managed SERVICE supplies rather than the engine, so
    // the half a set parameter leaves is the service's own.
    (
        "a value the managed service supplies the published default of",
        Level::Instance,
        "mysql8.0",
        "binlog_format",
        &["ROW", "row", "MIXED"],
    ),
    // The cluster level, over two more vocabularies.
    (
        "a word enumeration of a document engine's cluster catalogue",
        Level::Cluster,
        "docdb5.0",
        "tls",
        &["disabled", "DISABLED", "enabled"],
    ),
    (
        "a word enumeration of an Aurora cluster catalogue",
        Level::Cluster,
        "aurora-mysql8.0",
        "binlog_format",
        &["ROW", "row", "OFF"],
    ),
];

/// The record `family` publishes for `name` at `level`, resolved for that family
/// ([`published_spec_for_family`]), or `None` where the family publishes no record of the name.
fn published(level: Level, family: &str, name: &str) -> Option<ClusterParameterSpec> {
    let spec = match level {
        Level::Instance => published_db_parameter(family, name),
        Level::Cluster => published_cluster_parameter_at_any_level(family, name),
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

/// `ResetDBParameterGroup` on `group`, naming `name` and nothing else.
async fn reset(router: &MultiServiceRouter, case: &str, group: &str, name: &str) {
    let answered = call(
        router,
        "ResetDBParameterGroup",
        &[
            ("DBParameterGroupName", group),
            ("Parameters.Parameter.1.ParameterName", name),
        ],
    )
    .await;
    expect_ok(case, answered);
}

/// Every value a caller writes is recorded as it was sent and reported back as the caller's
/// own, write after write — including one that differs from the stored value only in case and
/// one that is exactly the value the family publishes.
#[tokio::test]
async fn each_written_value_is_reported_as_the_caller_sent_it() {
    let router = emulator();

    for (index, (case, level, family, name, values)) in ROWS.into_iter().enumerate() {
        let case = format!("{case} ({family} {name})");
        let spec = published(level, family, name).unwrap_or_else(|| {
            panic!("case {case:?}: this family must publish a record for the parameter")
        });
        // The row spans the class it is here for: two neighbouring writes that differ ONLY in
        // case, and a write of exactly the value the family publishes.
        assert!(
            values.windows(2).any(|pair| pair[0] != pair[1]
                && pair[0].eq_ignore_ascii_case(pair[1])),
            "case {case:?}: this row must write two values that differ only in case, got \
             {values:?}"
        );
        assert!(
            values
                .iter()
                .any(|value| **value == *spec.default_value),
            "case {case:?}: this row must write the value {:?} the family publishes, got \
             {values:?}",
            spec.default_value
        );
        for value in values {
            assert!(
                spec.admits(value),
                "case {case:?}: {value:?} must be a value the published domain {:?} admits",
                spec.allowed_values
            );
        }

        let group = create(
            &router,
            level,
            &case,
            &format!("emu-kept-value-{index}"),
            family,
        )
        .await;
        let published_source = source_of_the_published_value(level, name);

        for value in values {
            let case = format!("{case}, after writing {value:?}");
            write(&router, level, &case, &group, name, value).await;

            // The caller's half carries the parameter at the value the request sent, byte for
            // byte, under the caller's source.
            let own = one_row(
                &router,
                level,
                &case,
                &group,
                name,
                Some(PARAMETER_SOURCE_USER),
            )
            .await;
            assert_eq!(
                own.as_ref()
                    .map(|row| (row.value.clone(), row.source.clone())),
                Some((
                    Some((*value).to_string()),
                    Some(PARAMETER_SOURCE_USER.to_string())
                )),
                "case {case:?}: the caller's half must carry the value the request sent, got \
                 {own:?}"
            );
            // So does the whole report, once: a parameter has ONE source, and this one's value
            // is the caller's.
            let whole = one_row(&router, level, &case, &group, name, None).await;
            assert_eq!(
                whole
                    .as_ref()
                    .map(|row| (row.value.clone(), row.source.clone())),
                Some((
                    Some((*value).to_string()),
                    Some(PARAMETER_SOURCE_USER.to_string())
                )),
                "case {case:?}: the whole report must carry the caller's value under the \
                 caller's source, got {whole:?}"
            );
            // And the half the published value would come from carries it not at all.
            let half = one_row(&router, level, &case, &group, name, Some(published_source)).await;
            assert!(
                half.is_none(),
                "case {case:?}: a parameter the group sets is reported under the caller's \
                 source and not under {published_source:?}, got {half:?}"
            );
        }
    }
}

/// What takes the caller's value away is the RESET and nothing else: after it the parameter
/// reports under the source its published value comes from, at that published value.
///
/// The rows span the two kinds of setting a reset clears: one whose value repeats the value the
/// family publishes (which is where the value-versus-default comparison would have gone wrong)
/// and one that differs from it.
#[tokio::test]
async fn only_a_reset_takes_the_callers_value_away() {
    let router = emulator();
    let family = "mysql8.0";
    let name = "binlog_row_image";
    let spec = published(Level::Instance, family, name)
        .unwrap_or_else(|| panic!("{family} must publish a record for {name}"));
    let published_value = spec.default_value;
    let published_source = source_of_the_published_value(Level::Instance, name);

    for (index, written) in [published_value, "minimal"].into_iter().enumerate() {
        let case = format!("a setting of {written:?} on {family} {name}");
        let group = create(
            &router,
            Level::Instance,
            &case,
            &format!("emu-reset-kept-{index}"),
            family,
        )
        .await;
        write(&router, Level::Instance, &case, &group, name, written).await;
        let own = one_row(
            &router,
            Level::Instance,
            &case,
            &group,
            name,
            Some(PARAMETER_SOURCE_USER),
        )
        .await;
        assert_eq!(
            own.as_ref().and_then(|row| row.value.clone()),
            Some(written.to_string()),
            "case {case:?}: the write must be the caller's own value, got {own:?}"
        );

        reset(&router, &case, &group, name).await;
        let own = one_row(
            &router,
            Level::Instance,
            &case,
            &group,
            name,
            Some(PARAMETER_SOURCE_USER),
        )
        .await;
        assert!(
            own.is_none(),
            "case {case:?}: the reset takes the caller's value away, got {own:?}"
        );
        let half = one_row(
            &router,
            Level::Instance,
            &case,
            &group,
            name,
            Some(published_source),
        )
        .await;
        assert_eq!(
            half.as_ref()
                .map(|row| (row.value.clone(), row.source.clone())),
            Some((
                Some(published_value.to_string()),
                Some(published_source.to_string())
            )),
            "case {case:?}: after the reset the parameter reports under {published_source:?} at \
             the published value, got {half:?}"
        );
    }
}
