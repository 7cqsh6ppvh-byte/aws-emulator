// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the published METADATA columns a `DescribeDBParameters` row carries
//! for the MySQL-compatible families: `Description` and `MinimumEngineVersion`.
//!
//! RULE: both columns are published facts about the parameter rather than prose this service
//! writes — the description is the engine's own published text for the parameter, reported as
//! published rather than re-worded, and `MinimumEngineVersion` is "the earliest engine version
//! to which the parameter can apply", which for a parameter the MANAGED engine only carries
//! from a later release than the one upstream introduced the variable in is that managed
//! release. One parameter has one published record, so every family of the engine whose list
//! carries it reports the same two columns for it, and a family whose release line is before
//! that minimum does not carry the parameter at all.
//!
//! The sibling suites own the neighbouring halves: `db_parameter_catalog_text` the published
//! text and domain of the `innodb_*` rows, `engine_default_catalog_head` the head of the
//! family-level report of the same catalogue, and `pagination_marker_positions` that a
//! `MinimumEngineVersion` is reported only where the family publishes one. What is pinned HERE
//! is the published record of the rows whose text or minimum was authored rather than
//! published.
//!
//! The table spans what the rule generalises over: a parameter whose published text is a noun
//! phrase, one whose text is a sentence naming the server program, one the engine has carried
//! since before any release this service serves (so no minimum at all), one whose minimum is
//! the release the engine itself introduced it in, and one whose minimum is a LATER release
//! than that — the managed engine's — plus a row no issue cited.

use service_com_amazonaws_rds_amazonrdsv19::state::PARAMETER_SOURCE_ENGINE_DEFAULT;
use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{emulator, expect_ok, optional_text};
use crate::db_parameters::{create_group, describe};
use crate::engine_default_parameters::{reported, Reported};

/// The families the rows below are published by: two release lines of the MySQL engine, both
/// past every minimum the table names, so the one published record is asserted through each of
/// them.
const FAMILIES: [&str; 2] = ["mysql8.0", "mysql8.4"];

/// A release line BEFORE the minimum of the last row, which therefore does not carry it.
const EARLIER_LINE: &str = "mysql5.7";

/// One named row: the parameter, its published `Description`, and the
/// `MinimumEngineVersion` the report must carry for it (`None` where the engine has carried
/// the parameter since before any release this service serves).
struct MetadataRow {
    case: &'static str,
    name: &'static str,
    description: &'static str,
    minimum_engine_version: Option<&'static str>,
    /// Whether a family of an earlier release line carries it at all.
    carried_by_the_earlier_line: bool,
}

/// The named rows, written as LITERALS so a drift in the catalogue fails this test rather than
/// moving with it.
///
/// Source: the published parameter list of the MySQL families — the list
/// `DescribeEngineDefaultParameters` reports for them, which is what Amazon RDS reports as
/// `Parameter$Description` and `Parameter$MinimumEngineVersion` for a group of such a family.
const ROWS: &[MetadataRow] = &[
    MetadataRow {
        case: "a published text that is a noun phrase, on a parameter with no minimum",
        name: "div_precision_increment",
        description: "Number of digits by which to increase the scale of the result of \
                      division operations.",
        minimum_engine_version: None,
        carried_by_the_earlier_line: true,
    },
    MetadataRow {
        // The published sentence spells the server program `MySQLd` and carries a double
        // space after it; a report carries the text as published rather than tidied.
        case: "a published text that is a sentence naming the server program",
        name: "connect_timeout",
        description: "The number of seconds that the MySQLd  server waits for a connect \
                      packet before responding with Bad handshake.",
        minimum_engine_version: None,
        carried_by_the_earlier_line: true,
    },
    MetadataRow {
        case: "a minimum that is the release the engine introduced the parameter in",
        name: "default_password_lifetime",
        description: "Defines the global automatic password expiration policy.",
        minimum_engine_version: Some("5.7.4"),
        carried_by_the_earlier_line: true,
    },
    MetadataRow {
        // The variable itself arrived in 8.0.13; the release the managed engine carries the
        // Group Replication plugin from is the one the report names, and a 5.7-line family
        // carries no such parameter at all.
        case: "a minimum later than the release the engine introduced the variable in",
        name: "group_replication_member_expel_timeout",
        description: "This option specifies the period of time in seconds that a Group \
                      Replication group member waits after creating a suspicion, before \
                      expelling from the group the member suspected of having failed.",
        minimum_engine_version: Some("8.0.35"),
        carried_by_the_earlier_line: false,
    },
    MetadataRow {
        // A row the published list of the earlier release line does not carry at all, and
        // whose bound is the published CATALOG's rather than an engine release: no
        // `MinimumEngineVersion` is published for it, so none is reported.
        case: "a row no issue cited",
        name: "activate_all_roles_on_login",
        description: "Automatically set all granted roles as active after the user has \
                      authenticated successfully.",
        minimum_engine_version: None,
        carried_by_the_earlier_line: false,
    },
    MetadataRow {
        // The published text states what the setting is FOR and carries the caveat the list
        // carries with it, rather than describing the mechanism the engine manual describes.
        case: "a published text that states a purpose and a caveat",
        name: "flush_time",
        description: "Frees up resources and synchronize unflushed data to disk. Recommended \
                      only on systems with minimal resources.",
        minimum_engine_version: None,
        carried_by_the_earlier_line: true,
    },
];

/// Every row of `group`'s engine-default report, paged to the end.
async fn rows_of(router: &MultiServiceRouter, case: &str, group: &str) -> Vec<Reported> {
    let mut rows: Vec<Reported> = Vec::new();
    let mut marker: Option<String> = None;
    // A family's published list is a few hundred rows and a page carries a hundred, so the
    // walk is bounded; the cap makes a marker that never clears fail rather than hang.
    for _ in 0..64 {
        let mut extra: Vec<(&str, String)> = vec![(
            "Source",
            PARAMETER_SOURCE_ENGINE_DEFAULT.to_string(),
        )];
        if let Some(marker) = &marker {
            extra.push(("Marker", marker.clone()));
        }
        let body = expect_ok(case, describe(router, group, &extra).await);
        rows.extend(reported(&body));
        marker = optional_text(&body, "Marker");
        if marker.is_none() {
            return rows;
        }
    }
    panic!("case {case:?}: the parameter report of {group} never finished paging");
}

/// Every named parameter reports its family's published description and minimum engine
/// version, and reports the SAME pair through each family of the engine whose list carries it.
#[tokio::test]
async fn a_parameter_reports_its_published_description_and_minimum_engine_version() {
    let router = emulator();

    for (index, family) in FAMILIES.into_iter().enumerate() {
        let group = create_group(
            &router,
            family,
            &format!("published-metadata-{index}"),
            family,
        )
        .await;
        let rows = rows_of(&router, family, &group).await;
        for row in ROWS {
            let case = format!("{} ({}, {family})", row.case, row.name);
            let found = rows
                .iter()
                .find(|reported| reported.name == row.name)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the report must carry {}", row.name)
                });
            assert_eq!(
                (
                    found.description.as_deref(),
                    found.minimum_engine_version.as_deref()
                ),
                (Some(row.description), row.minimum_engine_version),
                "case {case:?}: expected the published description and minimum engine \
                 version ({:?}, {:?}), got {found:?}",
                row.description,
                row.minimum_engine_version
            );
        }
    }
}

/// A family whose release line precedes a parameter's published minimum carries no row for it
/// at all, and every row the line does carry still reports the published pair: a minimum is a
/// claim about which releases have the parameter, so it decides membership of the family's list
/// as well as what the row reports.
#[tokio::test]
async fn an_earlier_release_line_carries_only_the_parameters_its_releases_have() {
    let router = emulator();
    let group = create_group(
        &router,
        EARLIER_LINE,
        "published-metadata-earlier",
        EARLIER_LINE,
    )
    .await;
    let rows = rows_of(&router, EARLIER_LINE, &group).await;

    for row in ROWS {
        let case = format!("{} on {EARLIER_LINE}", row.name);
        let found = rows.iter().find(|reported| reported.name == row.name);
        match (row.carried_by_the_earlier_line, found) {
            (true, Some(found)) => assert_eq!(
                found.description.as_deref(),
                Some(row.description),
                "case {case:?}: expected the published description {:?}, got {found:?}",
                row.description
            ),
            (true, None) => panic!(
                "case {case:?}: the published list of {EARLIER_LINE} carries this parameter"
            ),
            (false, Some(found)) => panic!(
                "case {case:?}: {EARLIER_LINE} precedes the parameter's published minimum, so \
                 its list carries no row for it, got {found:?}"
            ),
            (false, None) => (),
        }
    }
}
