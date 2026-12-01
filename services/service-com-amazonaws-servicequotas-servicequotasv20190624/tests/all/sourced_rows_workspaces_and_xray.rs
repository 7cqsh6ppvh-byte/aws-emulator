// SPDX-License-Identifier: CC0-1.0

//! WHICH quota the desktop (`workspaces`) and tracing (`xray`) default catalogs publish
//! under each `QuotaCode` a source available here binds, and the sentence each of those
//! rows is described with.
//!
//! `QuotaCode` is the only stable key Service Quotas exposes — `GetAWSDefaultServiceQuota`,
//! `GetServiceQuota` and `RequestServiceQuotaIncrease` all take it — so the row served
//! under a code is a claim about the quota the service publishes UNDER THAT CODE. The rules
//! driven here over a TABLE of those codes:
//!
//! * the row published under a code carries that quota's own `QuotaName`, `Value`, `Unit`,
//!   `Adjustable`, `Period`, `UsageMetric` and `Description`, never a neighbouring quota's,
//!   and the single read and the listing report the identical record;
//! * the SHAPE of a row follows what the quota measures rather than the code it is keyed
//!   on: a counted plane is metered by that plane's `AWS/Usage` `ResourceCount` over the
//!   five-minute window those counts are published on, while a measured limit publishes its
//!   unit and no window at all — so a plane row can never be served as a per-second API
//!   rate;
//! * `Adjustable` is a fact of the code: the row the service publishes as fixed refuses
//!   `RequestServiceQuotaIncrease` and the adjustable one takes it;
//! * and a plane left with no code of its own is published under NO row rather than under a
//!   neighbouring row's key.
//!
//! The table spans what those rules generalise over: two `ServiceCode`s; counted planes
//! beside measured limits (`None` and `Kilobytes`); no window beside the five-minute window
//! a resource count is published over; unmetered rows beside `ResourceCount` rows;
//! adjustable and fixed rows; limits from zero to the hundreds; and two rows of one service
//! that share a single published sentence while differing in every other member.
//!
//! The harness (`client`, `emulator`, `default_quotas_by_code`, `codes_publishing`) and the
//! `Metric` shape are the ones `quota_workflow.rs` owns.

use serde_json::{json, Value};

use crate::quota_workflow::{
    client, codes_publishing, default_quotas_by_code, emulator, resource_count, Metric,
};

/// One published row: the code, and the members of the quota the service publishes under
/// it.
struct Row {
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
    unit: &'static str,
    adjustable: bool,
    /// The sentence the service publishes for the quota, as it words it.
    description: &'static str,
    /// The `AWS/Usage` series the quota is metered by, for a row that publishes one. A
    /// metered row also publishes the window those counts arrive on.
    metric: Option<Metric>,
}

/// The `Service` dimension `AWS/Usage` publishes Amazon WorkSpaces' counts under.
const WORKSPACES_USAGE: &str = "WorkSpaces";

/// The window the `AWS/Usage` resource counts of a plane are published over, which a
/// metered row carries as its `Period`.
const RESOURCE_COUNT_WINDOW: (i32, &str) = (5, "MINUTE");

/// The rows this suite pins.
///
/// SOURCE: the recorded `ListAWSDefaultServiceQuotas` responses of `workspaces` and `xray`,
/// which state which quota each of these codes publishes, that quota's limit and
/// adjustability, the `AWS/Usage` series it is metered by and the sentence the service
/// describes it with. The catalog these are seeded from is
/// `src/state/quota_rows/{workspaces,xray}.rs`, which names the source of every member
/// beside it.
const ROWS: &[Row] = &[
    // The hardware-bundle planes of the desktop catalog: every one of them starts at the
    // zero a new account gets, and is counted on its own `AWS/Usage` series.
    Row {
        service_code: "workspaces",
        quota_code: "L-40A36AF9",
        quota_name: "Graphics.g6.4xlarge WorkSpaces",
        value: 0.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of Graphics.g6.4xlarge WorkSpaces in this account in \
                      the current Region.",
        metric: Some(resource_count(WORKSPACES_USAGE, "GraphicsG64xlargeWorkSpace")),
    },
    Row {
        service_code: "workspaces",
        quota_code: "L-BD784BE1",
        quota_name: "Graphics.g6.16xlarge WorkSpaces",
        value: 0.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of Graphics.g6.16xlarge WorkSpaces in this account in \
                      the current Region.",
        metric: Some(resource_count(WORKSPACES_USAGE, "GraphicsG616xlargeWorkSpace")),
    },
    Row {
        service_code: "workspaces",
        quota_code: "L-63F14199",
        quota_name: "Graphics.g7.2xlarge WorkSpaces",
        value: 0.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of Graphics.g7.2xlarge WorkSpaces in this account in \
                      the current Region.",
        metric: Some(resource_count(WORKSPACES_USAGE, "GraphicsG72xlargeWorkSpace")),
    },
    Row {
        service_code: "workspaces",
        quota_code: "L-F64A92CF",
        quota_name: "Graphics.g7.4xlarge WorkSpaces",
        value: 0.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of Graphics.g7.4xlarge WorkSpaces in this account in \
                      the current Region.",
        metric: Some(resource_count(WORKSPACES_USAGE, "GraphicsG74xlargeWorkSpace")),
    },
    // Two further planes of the same catalog: the standby desktops of the account, and the
    // streaming instances its pools may use. Both are counted planes, so neither is a
    // per-second API rate, and the sentence of the second names what it counts rather than
    // repeating the quota's name.
    Row {
        service_code: "workspaces",
        quota_code: "L-9A67B5CB",
        quota_name: "Standby WorkSpaces",
        value: 5.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of Standby WorkSpaces in this account in the current \
                      Region.",
        metric: Some(resource_count(WORKSPACES_USAGE, "StandbyWorkSpace")),
    },
    Row {
        service_code: "workspaces",
        quota_code: "L-8C70C791",
        quota_name: "General Purpose Value streaming instances for WorkSpaces Pools",
        value: 50.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of General Purpose Value streaming instances that can \
                      be used for WorkSpaces Pools in this account in the current Region.",
        metric: Some(resource_count(
            WORKSPACES_USAGE,
            "GeneralPurposeValueStreamingInstancesForWorkSpacesPool",
        )),
    },
    // The tracing catalog's two limits on ONE trace document: a lower limit and a dynamic
    // upper one, measured in Kilobytes, published as fixed, and described with the same
    // sentence while differing in name and limit.
    Row {
        service_code: "xray",
        quota_code: "L-3B8EFF88",
        quota_name: "Trace document size (lower limit)",
        value: 100.0,
        unit: "Kilobytes",
        adjustable: false,
        description: "The maximum size of a trace document.",
        metric: None,
    },
    Row {
        service_code: "xray",
        quota_code: "L-428FB8E0",
        quota_name: "Trace document size (dynamic upper limit)",
        value: 500.0,
        unit: "Kilobytes",
        adjustable: false,
        description: "The maximum size of a trace document.",
        metric: None,
    },
    // The sampling, grouping and retention planes of the tracing catalog, each with the
    // sentence the service words it with: per REGION, per ACCOUNT and in DAYS respectively.
    Row {
        service_code: "xray",
        quota_code: "L-8C0C998A",
        quota_name: "Custom sampling rules per region",
        value: 25.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of custom sampling rules per region.",
        metric: None,
    },
    Row {
        service_code: "xray",
        quota_code: "L-DB51D338",
        quota_name: "Tags per custom sampling rule",
        value: 50.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of tags per custom sampling rule.",
        metric: None,
    },
    Row {
        service_code: "xray",
        quota_code: "L-7F259013",
        quota_name: "Groups in an account",
        value: 25.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of groups per account.",
        metric: None,
    },
    Row {
        service_code: "xray",
        quota_code: "L-998BFF16",
        quota_name: "Trace and service graph retention in days",
        value: 30.0,
        unit: "None",
        adjustable: false,
        description: "The number of days to retain trace and service map data.",
        metric: None,
    },
    Row {
        service_code: "xray",
        quota_code: "L-5DB17969",
        quota_name: "Trace data modification period in days",
        value: 7.0,
        unit: "None",
        adjustable: false,
        description: "The number of days to update recorded data at no additional cost.",
        metric: None,
    },
];

/// The quota NAMES these two catalogs publish no row under: the planes the bindings above
/// displaced, whose own code no source available here states.
const UNPUBLISHED: &[(&str, &str)] = &[
    ("xray", "Rate of GetSamplingRules requests"),
    ("workspaces", "Rate of StartWorkspaces requests"),
];

/// The members a row publishes, as the wire renders them.
fn published(row: &Row) -> Value {
    json!({
        "QuotaCode": row.quota_code,
        "ServiceCode": row.service_code,
        "QuotaName": row.quota_name,
        "Value": row.value,
        "Unit": row.unit,
        "Adjustable": row.adjustable,
        "Description": row.description,
        "Period": match &row.metric {
            Some(_) => json!({
                "PeriodValue": RESOURCE_COUNT_WINDOW.0,
                "PeriodUnit": RESOURCE_COUNT_WINDOW.1,
            }),
            None => Value::Null,
        },
        "UsageMetric": match &row.metric {
            Some(metric) => metric.published(),
            None => Value::Null,
        },
    })
}

/// The same members, read off a served record.
fn served(quota: &Value) -> Value {
    json!({
        "QuotaCode": quota["QuotaCode"],
        "ServiceCode": quota["ServiceCode"],
        "QuotaName": quota["QuotaName"],
        "Value": quota["Value"],
        "Unit": quota["Unit"],
        "Adjustable": quota["Adjustable"],
        "Description": quota["Description"],
        "Period": quota["Period"],
        "UsageMetric": quota["UsageMetric"],
    })
}

/// The table has to span the classes a binding can get wrong, or the rows below prove
/// nothing about rows of another shape.
#[test]
fn the_table_spans_the_classes_a_row_can_get_wrong() {
    let services: std::collections::BTreeSet<&str> =
        ROWS.iter().map(|row| row.service_code).collect();
    let units: std::collections::BTreeSet<&str> = ROWS.iter().map(|row| row.unit).collect();
    let shared_sentences = ROWS
        .iter()
        .filter(|row| {
            ROWS.iter()
                .any(|other| other.quota_code != row.quota_code && other.description == row.description)
        })
        .count();
    assert_eq!(
        (
            services.len(),
            units.len(),
            ROWS.iter().any(|row| row.metric.is_some()),
            ROWS.iter().any(|row| row.metric.is_none()),
            ROWS.iter().any(|row| row.adjustable),
            ROWS.iter().any(|row| !row.adjustable),
            ROWS.iter().any(|row| row.value == 0.0),
            ROWS.iter().any(|row| row.value >= 100.0),
            shared_sentences,
        ),
        (2, 2, true, true, true, true, true, true, 2),
        "case table: expected two services, two units {units:?}, metered and unmetered rows, \
         both adjustabilities, a limit of zero beside one in the hundreds, and two rows \
         sharing one sentence"
    );
}

/// RULE: the row published under a code carries the published members of the quota the
/// service publishes UNDER THAT CODE — name, limit, unit, adjustability, window, usage
/// series and sentence — and the listing and the single read report the identical record.
#[tokio::test]
async fn a_code_publishes_the_members_of_its_own_quota() {
    let engine = emulator();
    // Two Regions: a binding is a fact of the published catalog rather than of one Region's
    // view of it.
    for region in ["us-east-2", "eu-west-3"] {
        let caller = client(&engine, region);
        let mut catalogs: std::collections::BTreeMap<&str, _> =
            std::collections::BTreeMap::new();

        for row in ROWS {
            let case = format!("{region} {}/{}", row.service_code, row.quota_code);
            let pair = json!({"ServiceCode": row.service_code, "QuotaCode": row.quota_code});
            let quota = caller.ok("GetAWSDefaultServiceQuota", pair.clone()).await["Quota"].clone();
            assert_eq!(
                served(&quota),
                published(row),
                "case {case}: expected the members the service publishes under this code, got \
                 {quota}"
            );

            let catalog = match catalogs.get(row.service_code) {
                Some(catalog) => catalog,
                None => {
                    let listed = default_quotas_by_code(&caller, row.service_code).await;
                    catalogs.entry(row.service_code).or_insert(listed)
                }
            };
            let listed = catalog.get(row.quota_code).unwrap_or_else(|| {
                panic!("case {case}: the listing must publish a row under this code")
            });
            assert_eq!(
                listed, &quota,
                "case {case}: the listing must carry the record the single read returned, got \
                 {listed}"
            );

            // The quota is published under THAT code and no other, so a client that
            // resolved the name once reads one key for it.
            let carrying = codes_publishing(catalog, row.quota_name);
            assert_eq!(
                carrying,
                vec![&row.quota_code.to_string()],
                "case {case}: the quota is published under its own code alone, got {carrying:?}"
            );

            // The applied plane resolves the same key to the same quota while nothing is
            // applied over the default.
            let applied = caller.ok("GetServiceQuota", pair).await["Quota"].clone();
            for member in ["QuotaName", "Value", "Unit", "Adjustable", "Description", "Period"] {
                assert_eq!(
                    applied[member], quota[member],
                    "case {case}: the applied read must report the same {member}, got {applied}"
                );
            }
        }
    }
}

/// RULE: `Adjustable` is a fact of the code — the service takes an increase on the row it
/// publishes as adjustable and refuses one on the row it publishes as fixed.
#[tokio::test]
async fn adjustability_decides_whether_an_increase_is_accepted() {
    let engine = emulator();
    let caller = client(&engine, "us-west-2");

    for row in ROWS {
        let case = format!("{}/{}", row.service_code, row.quota_code);
        // Above the limit in force, so the only thing left to refuse the request for is the
        // quota's published adjustability.
        let desired = row.value.max(1.0) * 2.0;
        let body = json!({
            "ServiceCode": row.service_code,
            "QuotaCode": row.quota_code,
            "DesiredValue": desired,
        });

        if row.adjustable {
            let accepted = caller.ok("RequestServiceQuotaIncrease", body).await;
            let requested = &accepted["RequestedQuota"];
            assert_eq!(
                (
                    requested["QuotaCode"].as_str(),
                    requested["QuotaName"].as_str(),
                    requested["DesiredValue"].as_f64(),
                ),
                (
                    Some(row.quota_code),
                    Some(row.quota_name),
                    Some(desired),
                ),
                "case {case}: an adjustable quota takes the increase, got {accepted}"
            );
            continue;
        }

        let (status, error) = caller.refused("RequestServiceQuotaIncrease", body).await;
        assert_eq!(
            (status, error.as_str()),
            (400, "IllegalArgumentException"),
            "case {case}: a quota the service publishes as fixed refuses an increase"
        );
    }
}

/// RULE: a plane left with no code of its own is published under no row, rather than under
/// a neighbouring row's key.
#[tokio::test]
async fn a_plane_with_no_code_of_its_own_is_published_under_no_row() {
    let engine = emulator();
    let caller = client(&engine, "ap-southeast-2");

    for (service_code, quota_name) in UNPUBLISHED {
        let catalog = default_quotas_by_code(&caller, service_code).await;
        let carrying = codes_publishing(&catalog, quota_name);
        assert!(
            carrying.is_empty(),
            "case {service_code}/{quota_name:?}: a plane whose own code no source states is \
             published under none, got it under {carrying:?}"
        );
    }
}

/// RULE, read from the code's end: a code the catalog publishes keeps a row — one that
/// resolves nowhere would make a quota that exists in AWS look nonexistent — and the members
/// of it a source states are the sourced ones, whatever row the code carries for the rest.
///
/// `L-158CE743` is the workspaces code whose own quota no source available here names: the
/// recorded listing fixes its limit (0) and its adjustability, so those are what the row
/// reports while the plane it carries supplies the members no source states.
#[tokio::test]
async fn a_code_with_no_sourced_quota_still_resolves_with_its_sourced_members() {
    let engine = emulator();
    let caller = client(&engine, "us-east-2");
    let unbound = json!({"ServiceCode": "workspaces", "QuotaCode": "L-158CE743"});

    let quota = caller.ok("GetAWSDefaultServiceQuota", unbound.clone()).await["Quota"].clone();
    assert_eq!(
        (
            quota["Value"].as_f64(),
            quota["Adjustable"].as_bool(),
            quota["Unit"].as_str(),
            quota["QuotaName"].as_str().map(str::is_empty),
        ),
        (Some(0.0), Some(true), Some("None"), Some(false)),
        "case workspaces/L-158CE743: the code keeps a row reporting the limit and the \
         adjustability the listing states for it, got {quota}"
    );

    // And the listing publishes that same row, so the code resolves through either read.
    let catalog = default_quotas_by_code(&caller, "workspaces").await;
    let listed = catalog
        .get("L-158CE743")
        .unwrap_or_else(|| panic!("case workspaces/L-158CE743: the listing must keep a row"));
    assert_eq!(
        listed, &quota,
        "case workspaces/L-158CE743: the listing must carry the record the single read \
         returned, got {listed}"
    );
}
