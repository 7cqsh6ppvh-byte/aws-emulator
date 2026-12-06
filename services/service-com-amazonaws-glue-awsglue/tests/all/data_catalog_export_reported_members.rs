// SPDX-License-Identifier: CC0-1.0

//! The members a read of the Data Catalog's EXPORT configuration reports for each of its
//! export FAMILIES.
//!
//! RULE: `GetDataCatalogExportConfiguration` reports a SETTING and a STATUS for every export
//! family the configuration carries — the unprefixed pair for the asset metadata export, the
//! `Lineage`-prefixed pair for the lineage export and the `DataQuality`-prefixed pair for the
//! data quality export — on every read, whether or not anything was ever configured on the
//! account, so a client can tell a disabled export from an export the service did not report.
//! Each of those members is the same value the nested structure of that family reports, read
//! off the one stored record, and the status is the one the clock has reached.
//!
//! The rows differ along what the rule generalises over: which of the three families the
//! write named, which published `ExportSetting` it asked for, how many families one write
//! changed, and which side of the due instant the read lands on.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler. The due instant the
//! transitional status turns on is moved THROUGH THE STORE rather than slept for, so no
//! outcome depends on how fast the host runs.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_glue_awsglue::state::EXPORT_CONFIGURATION_SETTLES_AFTER;
use smithy_server_runtime::MultiServiceRouter;

use crate::data_catalog_export_configuration::rewind;
use crate::wire::{emulator_on, ok};

/// The three export families one configuration carries, each under the member a write names
/// it at and the pair of members a read reports it as.
///
/// Source: the member list of `PutDataCatalogExportConfigurationInput` for the write
/// (`smithy_query(query="operation", operation="PutDataCatalogExportConfiguration")`), and
/// the setting/status pair the service answers per family on the read — the unprefixed pair
/// for the asset metadata export, the prefixed pairs for the other two.
const FAMILIES: [Family; 3] = [
    Family {
        written_at: "Assets",
        setting: "ExportSetting",
        status: "Status",
        settles_at_once: false,
    },
    Family {
        written_at: "Lineage",
        setting: "LineageExportSetting",
        status: "LineageExportStatus",
        settles_at_once: false,
    },
    Family {
        written_at: "DataQuality",
        setting: "DataQualityExportSetting",
        status: "DataQualityExportStatus",
        // "Data quality results are exported as they are produced, so this export has no
        // ENABLING state" (`DataQualityExportResult$S3TablesExportState`).
        settles_at_once: true,
    },
];

/// One export family: the member a write names it at, and the two members a read reports it
/// as.
struct Family {
    /// The member of the write that turns this family's export on or off.
    written_at: &'static str,
    /// The member a read reports this family's setting at.
    setting: &'static str,
    /// The member a read reports the status of this family's export at.
    status: &'static str,
    /// Whether this family's export has no transitional state of its own.
    settles_at_once: bool,
}

/// The `ExportSetting` that asks for a family's metadata to be exported, and the one that
/// asks for it not to be. Source: `smithy_query(query="shape", shape="ExportSetting")`.
const ENABLED: &str = "ENABLED";
const DISABLED: &str = "DISABLED";

/// The `ExportStatus` values a family's export is reported in. Source:
/// `smithy_query(query="shape", shape="ExportStatus")`.
const ENABLING: &str = "ENABLING";
const DISABLING: &str = "DISABLING";

/// Read the account's export configuration.
async fn read_configuration(router: &MultiServiceRouter) -> Value {
    ok(router, "GetDataCatalogExportConfiguration", &json!({})).await
}

/// Write the setting `asked_for` for every family named in `families`, leaving the rest where
/// they stand.
async fn write_configuration(router: &MultiServiceRouter, families: &[&str], asked_for: &str) {
    let mut body = json!({});
    for family in families {
        body[*family] = json!({ "S3TablesExport": asked_for });
    }
    ok(router, "PutDataCatalogExportConfiguration", &body).await;
}

/// The value `member` carries on `read`, which must be reported.
fn reported(case: &str, read: &Value, member: &str) -> String {
    read.get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case}: the read must report {member}, got {read}"))
        .to_string()
}

/// Assert that every family's flat setting and status agree with the nested structure the
/// model binds for that family, so the two halves of one answer cannot disagree.
fn assert_agrees_with_the_nested_structure(case: &str, read: &Value) {
    for family in &FAMILIES {
        let nested = &read[family.written_at];
        assert_eq!(
            Some(reported(case, read, family.setting)),
            nested
                .get("S3TablesExport")
                .and_then(Value::as_str)
                .map(str::to_string),
            "case {case}: {} must be the setting {} reports, got {read}",
            family.setting,
            family.written_at
        );
        assert_eq!(
            Some(reported(case, read, family.status)),
            nested
                .get("S3TablesExportState")
                .and_then(|state| state.get("Status"))
                .and_then(Value::as_str)
                .map(str::to_string),
            "case {case}: {} must be the status {} reports, got {read}",
            family.status,
            family.written_at
        );
    }
}

/// A read of a catalog NOTHING has configured reports a setting and a status for every
/// family: off, and settled there — not an empty body.
#[tokio::test]
async fn an_unconfigured_catalog_reports_a_setting_and_a_status_for_every_family() {
    let router = emulator_on(Arc::new(engine::InMemoryEngine::new()));

    // Reporting only: the second read answers what the first did, so nothing the read did
    // changed what a later caller sees.
    for case in ["the first read", "a second read"] {
        let read = read_configuration(&router).await;
        for family in &FAMILIES {
            assert_eq!(
                reported(case, &read, family.setting),
                DISABLED,
                "case {case}: {} must report the disabled default, got {read}",
                family.setting
            );
            assert_eq!(
                reported(case, &read, family.status),
                DISABLED,
                "case {case}: {} must report the disabled default, got {read}",
                family.status
            );
        }
        assert_agrees_with_the_nested_structure(case, &read);
    }
}

/// One row of the write table: which families a write names, what it asks for, and the
/// status each family is then reported in on the two sides of the due instant.
struct WriteCase {
    /// What this row varies, named in every assertion it drives.
    case: &'static str,
    /// The families the write names.
    families: &'static [&'static str],
    /// The setting it asks for.
    asked_for: &'static str,
}

/// The rows: one per family on its own, every family at once, and a write that turns an
/// export back off — spanning both published settings.
const WRITES: &[WriteCase] = &[
    WriteCase {
        case: "the asset metadata export turned on",
        families: &["Assets"],
        asked_for: ENABLED,
    },
    WriteCase {
        case: "the lineage export turned on",
        families: &["Lineage"],
        asked_for: ENABLED,
    },
    WriteCase {
        case: "the data quality export turned on",
        families: &["DataQuality"],
        asked_for: ENABLED,
    },
    WriteCase {
        case: "every family turned on by one write",
        families: &["Assets", "Lineage", "DataQuality"],
        asked_for: ENABLED,
    },
];

/// After a write, the read reports the setting that write asked for and the status the clock
/// has reached, for every family — the ones the write named and the ones it did not.
#[tokio::test]
async fn a_written_configuration_reports_a_setting_and_a_status_for_every_family() {
    for row in WRITES {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = emulator_on(Arc::clone(&engine));
        let case = row.case;

        write_configuration(&router, row.families, row.asked_for).await;
        let read = read_configuration(&router).await;
        assert_agrees_with_the_nested_structure(case, &read);
        for family in &FAMILIES {
            let named = row.families.contains(&family.written_at);
            let expected_setting = if named { row.asked_for } else { DISABLED };
            assert_eq!(
                reported(case, &read, family.setting),
                expected_setting,
                "case {case}: {} must report what the write left, got {read}",
                family.setting
            );
            // A family the write CHANGED is in the transitional status of that direction
            // until the clock reaches the due instant the write stored; one with no
            // transitional state of its own is settled at once, and one the write did not
            // name has not moved.
            let expected_status = match (named, family.settles_at_once) {
                (true, false) => ENABLING,
                (true, true) => ENABLED,
                (false, _) => DISABLED,
            };
            assert_eq!(
                reported(case, &read, family.status),
                expected_status,
                "case {case}: {} must report the status the clock has reached, got {read}",
                family.status
            );
        }

        // Past the due instant the write stored, every family the write turned on is
        // reported as settled there. The instant is moved through the store, so nothing
        // sleeps for the span.
        rewind(&engine, EXPORT_CONFIGURATION_SETTLES_AFTER);
        let settled = read_configuration(&router).await;
        assert_agrees_with_the_nested_structure(case, &settled);
        for family in &FAMILIES {
            let named = row.families.contains(&family.written_at);
            assert_eq!(
                reported(case, &settled, family.status),
                if named { ENABLED } else { DISABLED },
                "case {case}: {} must report the settled status once the span has passed, \
                 got {settled}",
                family.status
            );
        }

        // And a write that turns the same families back off leaves each of them in the
        // transitional status of THAT direction, reported at the same members.
        write_configuration(&router, row.families, DISABLED).await;
        let turned_off = read_configuration(&router).await;
        assert_agrees_with_the_nested_structure(case, &turned_off);
        for family in &FAMILIES {
            let named = row.families.contains(&family.written_at);
            assert_eq!(
                reported(case, &turned_off, family.setting),
                DISABLED,
                "case {case}: {} must report the setting the second write left, got \
                 {turned_off}",
                family.setting
            );
            let expected_status = if named && !family.settles_at_once {
                DISABLING
            } else {
                DISABLED
            };
            assert_eq!(
                reported(case, &turned_off, family.status),
                expected_status,
                "case {case}: {} must report the status of the change the second write asked \
                 for, got {turned_off}",
                family.status
            );
        }
    }
}
