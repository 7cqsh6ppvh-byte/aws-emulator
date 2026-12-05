// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH rows a `DescribeDBParameters` report narrowed to the caller's
//! source carries, and for the pages and the continuation `Marker` that follow from them.
//!
//! RULE: the report selecting `Source` `user` carries every parameter the GROUP carries a
//! setting for — each under the value the caller submitted — because a parameter group is a
//! delta over what its family publishes and the entry a caller applied is what makes the value
//! in force the caller's. How that value compares with the one the published list states
//! decides nothing: a value repeating the published one is as much the caller's as any other,
//! and a parameter whose value the engine's own build settles publishes no value at all. That
//! full set is what the report's order and its paging are over: a page carries the parameters
//! that follow the `Marker` it resumed from, in ascending `ParameterName` order, filled to
//! `MaxRecords` while rows remain, and the `Marker` it answers encodes the LAST parameter it
//! served, so the next page continues at the next one and the final page carries the remaining
//! rows and no marker.
//!
//! The sibling suites own the neighbouring halves: `parameter_value_source_of_a_setting` which
//! source a parameter is reported under before and after a caller writes on it,
//! `db_parameter_catalog_rows` the catalogue record each row carries and the page size's own
//! bounds, `engine_default_parameters` that a published row reports a `ParameterValue` unless it
//! is one of the named rows the list states none for, and `pagination_marker_positions` the
//! marker form every paginated report of this front door shares. What is pinned HERE is the row
//! SET a user-scoped report is built from — including the rows whose published half states no
//! value at all — and the page composition and marker that set decides.
//!
//! Each rule is asserted over a TABLE spanning what it generalises over: NAMED rows written as
//! literals (so a drift in the catalogue fails this test rather than moving with it), the same
//! class DERIVED from the catalogues of five families of the MySQL-compatible vocabulary and
//! driven across each row's published domain, and the paging rule over a group filled with
//! every kind of setting at once (settings of parameters that publish no value, settings that
//! differ from a published value, and settings that repeat one) at both published `MaxRecords`
//! bounds.

use service_com_amazonaws_rds_amazonrdsv19::state::{
    encode_marker, published_spec_for_family, ClusterParameterSpec, MAX_PARAMETERS_PER_GROUP,
    MAX_RECORDS_RANGE, PARAMETER_SOURCE_ENGINE_DEFAULT, PARAMETER_SOURCE_USER,
};

use crate::db_instances::{emulator, expect_ok, REGION};
use crate::db_parameter_catalog_rows::{page, writable, write_all};
use crate::db_parameters::{admitted_and_refused, create_group, modify_in};
use crate::parameter_value_source_of_a_setting::{one_row, Level};
use smithy_server_runtime::MultiServiceRouter;

/// The families the derived table is read from: the MySQL-compatible vocabulary, whose
/// published lists carry the parameters the list states no value for, over three release lines
/// of the engine itself and the two other engines that run the vocabulary.
const FAMILIES: [&str; 5] = [
    "mysql8.0",
    "mysql5.7",
    "mysql8.4",
    "mariadb10.11",
    "aurora-mysql8.0",
];

/// The family the paging rule is driven on: one release line of the engine whose published list
/// is longer than the largest page `MaxRecords` admits.
const PAGED_FAMILY: &str = "mysql8.0";

/// One named row of the class: the case, the family, the parameter, the published domain its
/// family reports under `AllowedValues`, and a value inside that domain a caller writes.
///
/// Source: the published parameter list of the MySQL-compatible families — the list
/// `DescribeEngineDefaultParameters` reports for them. Each row is a parameter that list states
/// NO value for: the server's own build settles the setting and the managed service pins
/// nothing over it, or the engine autosizes it at startup. The written value is the value the
/// engine's own manual gives the setting, which is exactly the value a published default would
/// have collided with.
type NamedRow = (&'static str, &'static str, &'static str, &'static str, &'static str);

/// The named rows; see [`NamedRow`].
const NAMED_ROWS: [NamedRow; 4] = [
    (
        "the transaction completion type",
        "mysql8.0",
        "completion_type",
        "0-2",
        "0",
    ),
    (
        "the MyISAM concurrent-insert mode",
        "mysql5.7",
        "concurrent_insert",
        "0-2",
        "1",
    ),
    // Two rows no issue cited, autosized by the engine at startup from the permitted
    // connection count.
    (
        "the outstanding-connection backlog",
        "mariadb10.11",
        "back_log",
        "1-65535",
        "128",
    ),
    (
        "the internal host cache",
        "aurora-mysql8.0",
        "host_cache_size",
        "0-65536",
        "256",
    ),
];

/// The published records of `family` a caller may write, resolved for that family — because a
/// record the engine moved between versions is that family's own, and it is the family's
/// published VALUE a setting is compared against.
fn published_writable(family: &str) -> Vec<(ClusterParameterSpec, String)> {
    writable(family)
        .into_iter()
        .map(|(spec, value)| (published_spec_for_family(family, spec), value))
        .collect()
}

/// Assert that `group`'s published half states no value for `name` — read before any caller has
/// written on it, since a parameter the group SETS is reported under the caller's source alone.
async fn assert_the_published_half_states_no_value(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    name: &str,
) {
    let published = one_row(
        router,
        Level::Instance,
        case,
        group,
        name,
        Some(PARAMETER_SOURCE_ENGINE_DEFAULT),
    )
    .await
    .unwrap_or_else(|| panic!("case {case:?}: the published half must report {name}"));
    assert_eq!(
        published.value, None,
        "case {case:?}: the published list states no value for {name}, so the row carries no \
         ParameterValue, got {:?}",
        published.value
    );
}

/// Assert that the value a caller writes for `name` comes back as the caller's own.
async fn assert_written_value_is_the_callers(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    name: &str,
    value: &str,
) {
    expect_ok(
        case,
        modify_in(router, REGION, group, &[(name, value, None)]).await,
    );
    let own = one_row(
        router,
        Level::Instance,
        case,
        group,
        name,
        Some(PARAMETER_SOURCE_USER),
    )
    .await;
    assert_eq!(
        own.as_ref()
            .map(|row| (row.value.clone(), row.source.clone())),
        Some((
            Some(value.to_string()),
            Some(PARAMETER_SOURCE_USER.to_string())
        )),
        "case {case:?}: the written value is reported as the caller's own, got {own:?}"
    );
}

// ---------------------------------------------------------------------------
// Rule 1: a parameter the published list gives no value for, by name
// ---------------------------------------------------------------------------

/// Each NAMED parameter the published list states no value for publishes none — its row
/// carries the published domain and no `ParameterValue` — and the value the engine's own
/// manual gives the setting, written by a caller, comes back as the caller's own under
/// `Source` `user`.
#[tokio::test]
async fn a_named_parameter_with_no_published_value_reports_a_written_value_as_the_callers() {
    let router = emulator();

    for (index, (case, family, name, allowed_values, value)) in NAMED_ROWS.into_iter().enumerate()
    {
        let case = format!("{case} ({family} {name} = {value})");
        let group = create_group(&router, &case, &format!("named-unvalued-{index}"), family).await;

        let published = one_row(
            &router,
            Level::Instance,
            &case,
            &group,
            name,
            Some(PARAMETER_SOURCE_ENGINE_DEFAULT),
        )
        .await
        .unwrap_or_else(|| panic!("case {case:?}: the published half must report {name}"));
        assert_eq!(
            (
                published.allowed_values.as_deref(),
                published.value.as_deref()
            ),
            (Some(allowed_values), None),
            "case {case:?}: the published list bounds {name} by {allowed_values} and states no \
             value for it, got {published:?}"
        );

        assert_the_published_half_states_no_value(&router, &case, &group, name).await;
        assert_written_value_is_the_callers(&router, &case, &group, name, value).await;
    }
}

/// The same class DERIVED from the catalogues, so every such row of every family in the table
/// is held to the rule and not only the named ones, driven across each row's published
/// domain — both published bounds for a range, every value of an enumeration, a value of no
/// published domain's concern where the list bounds the parameter by nothing.
#[tokio::test]
async fn every_parameter_with_no_published_value_reports_each_written_value_as_the_callers() {
    let router = emulator();
    let mut driven = 0usize;

    for (index, family) in FAMILIES.into_iter().enumerate() {
        let unvalued: Vec<ClusterParameterSpec> = published_writable(family)
            .into_iter()
            .map(|(spec, _)| spec)
            .filter(|spec| spec.default_value.is_empty())
            .collect();
        assert!(
            unvalued.len() >= 2,
            "case {family:?}: the published list of this family carries parameters it states no \
             value for, got {} of them",
            unvalued.len()
        );
        // The derived table cannot silently SHRINK past the named rows: a published column
        // that regressed to a value would drop its row out of this table, so every named row
        // is required to be in it, for every family of the vocabulary.
        for (_, _, named, _, _) in NAMED_ROWS {
            assert!(
                unvalued.iter().any(|spec| spec.name == named),
                "case {family:?}: the published list states no value for {named}, so the \
                 derived table must carry it, got {:?}",
                unvalued.iter().map(|spec| spec.name).collect::<Vec<&str>>()
            );
        }

        let group = create_group(&router, family, &format!("unvalued-rows-{index}"), family).await;
        for spec in &unvalued {
            // The published half is read before any value is written on this parameter: once
            // the group sets it, it is reported under the caller's source alone.
            assert_the_published_half_states_no_value(&router, family, &group, spec.name).await;
            let (admitted, _) = admitted_and_refused(spec);
            for value in admitted {
                let case = format!("{family} {} = {value}", spec.name);
                assert!(
                    spec.admits(&value),
                    "case {case:?}: this row is driven with values the published domain admits"
                );
                assert_written_value_is_the_callers(&router, &case, &group, spec.name, &value)
                    .await;
                driven += 1;
            }
        }
    }

    assert!(
        driven > 0,
        "case the derived table: the catalogues must drive at least one row, got {driven}"
    );
}

// ---------------------------------------------------------------------------
// Rule 2: the pages and the Marker of the caller's half
// ---------------------------------------------------------------------------

/// One setting written on the group under test: the parameter, the value written, and whether
/// that value REPEATS the one the family publishes — which the report treats no differently,
/// and which is here so the table is known to span both kinds.
struct Written {
    name: &'static str,
    value: String,
    repeats_the_published_value: bool,
}

/// The settings the paged group is filled with: every parameter of its family a caller may
/// write, spanning the three kinds of setting at once — a parameter the published list states
/// no value for (written with a value its domain admits), a parameter it states a value for
/// written with a DIFFERENT value, and one written with exactly the value it publishes.
fn settings_of_every_kind(family: &str) -> Vec<Written> {
    published_writable(family)
        .into_iter()
        .take(MAX_PARAMETERS_PER_GROUP)
        .enumerate()
        .map(|(index, (spec, admitted))| {
            // Every third row that publishes a value it admits as a value is written with that
            // published value, so the group carries settings of both kinds wherever the page
            // boundaries fall.
            let repeat = index % 3 == 0
                && !spec.default_value.is_empty()
                && spec.admits(spec.default_value);
            let value = if repeat {
                spec.default_value.to_string()
            } else {
                admitted
            };
            Written {
                // Classified by COMPARISON rather than by intent: a domain publishing a single
                // admitted value can only be written with it.
                repeats_the_published_value: !spec.default_value.is_empty()
                    && value == spec.default_value,
                name: spec.name,
                value,
            }
        })
        .collect()
}

/// A group carrying settings of every kind reports EVERY parameter it was written on, in name
/// order, paged to `MaxRecords` with a `Marker` that encodes the last parameter each page
/// served — so the page after a marker opens at the next parameter and the last page carries
/// the rows that remain.
#[tokio::test]
async fn the_user_report_pages_every_caller_set_parameter_and_marks_the_last_one_served() {
    let router = emulator();
    let settings = settings_of_every_kind(PAGED_FAMILY);
    let mut expected: Vec<&str> = settings.iter().map(|written| written.name).collect();
    expected.sort_unstable();
    let repeating: Vec<&str> = settings
        .iter()
        .filter(|written| written.repeats_the_published_value)
        .map(|written| written.name)
        .collect();
    let low = *MAX_RECORDS_RANGE.start() as usize;
    let high = *MAX_RECORDS_RANGE.end() as usize;
    assert!(
        expected.len() > low && !repeating.is_empty(),
        "case {PAGED_FAMILY:?}: the group must carry more than one minimum-sized page of \
         settings and at least one setting that repeats a published value, got {} and {}",
        expected.len(),
        repeating.len()
    );

    let group = create_group(&router, PAGED_FAMILY, "user-report-pages", PAGED_FAMILY).await;
    let written: Vec<(String, String)> = settings
        .iter()
        .map(|written| (written.name.to_string(), written.value.clone()))
        .collect();
    write_all(&router, PAGED_FAMILY, &group, &written).await;

    for max_records in [low, high] {
        let case = format!("{PAGED_FAMILY} paged at MaxRecords {max_records}");
        let mut served: Vec<String> = Vec::new();
        let mut marker: Option<String> = None;
        // Every page carries at least the published minimum, so the walk is bounded; the cap
        // makes a marker that never clears fail rather than hang.
        let pages = MAX_PARAMETERS_PER_GROUP / low + 2;
        let mut walked = 0usize;
        loop {
            assert!(
                walked < pages,
                "case {case:?}: the report never finished paging, got {} rows so far",
                served.len()
            );
            walked += 1;
            let mut extra: Vec<(&str, String)> = vec![
                ("Source", PARAMETER_SOURCE_USER.to_string()),
                ("MaxRecords", max_records.to_string()),
            ];
            if let Some(marker) = &marker {
                extra.push(("Marker", marker.clone()));
            }
            let (rows, next) = page(&router, &case, &group, &extra).await;
            let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();

            // The page holds the parameters that FOLLOW the marker it resumed from, in the
            // report's own order, filled to MaxRecords while rows remain.
            let from = served.len();
            let wanted: Vec<&str> = expected
                .iter()
                .skip(from)
                .take(max_records)
                .copied()
                .collect();
            assert_eq!(
                names, wanted,
                "case {case:?}: the page resumed from {marker:?} must carry the caller's own \
                 parameters that follow it, got {names:?}"
            );
            for row in &rows {
                assert_eq!(
                    row.source.as_deref(),
                    Some(PARAMETER_SOURCE_USER),
                    "case {case:?}: every row of this report is the caller's own, got {row:?}"
                );
            }

            served.extend(names.iter().map(|name| (*name).to_string()));
            match &next {
                // A marker is owed only while rows remain, and it names the last row SERVED.
                Some(token) => {
                    assert_eq!(
                        rows.len(),
                        max_records,
                        "case {case:?}: a page that owes a marker is filled to MaxRecords, got \
                         {} rows",
                        rows.len()
                    );
                    assert_eq!(
                        Some(token.as_str()),
                        served.last().map(|name| encode_marker(name)).as_deref(),
                        "case {case:?}: the Marker must encode the last parameter the page \
                         served ({:?}), got {token:?}",
                        served.last()
                    );
                }
                None => {
                    assert_eq!(
                        served.len(),
                        expected.len(),
                        "case {case:?}: the last page carries the rows that remain, got {} of \
                         {} parameters",
                        served.len(),
                        expected.len()
                    );
                }
            }
            marker = next;
            if marker.is_none() {
                break;
            }
        }

        assert_eq!(
            served,
            expected
                .iter()
                .map(|name| (*name).to_string())
                .collect::<Vec<String>>(),
            "case {case:?}: the walk must serve every parameter the group was written on, once, \
             in name order"
        );
        for name in &repeating {
            assert!(
                served.iter().any(|served| served == name),
                "case {case:?}: {name} was written with the value its family publishes, which \
                 the caller applied all the same, so the caller's half carries it, got {served:?}"
            );
        }
    }
}
