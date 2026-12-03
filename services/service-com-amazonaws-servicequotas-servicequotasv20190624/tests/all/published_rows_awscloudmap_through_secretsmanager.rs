// SPDX-License-Identifier: CC0-1.0

//! The WHOLE published row of every `QuotaCode` the discovery, shell, scheduling and
//! secret catalogs publish — the rows and the members a client resolves a limit by.
//!
//! `QuotaCode` is the only stable key Service Quotas exposes, so a catalog has to hold a
//! row for EVERY code its service publishes, and that row has to carry every member the
//! service publishes under it. The rule driven here over a TABLE of codes: the row served
//! under a code carries that quota's own `QuotaName`, `Value`, `Unit`, `Adjustable`,
//! `GlobalQuota`, `Period`, `UsageMetric`, `QuotaContext` and `Description` — a sentence
//! always, never a neighbouring quota's, never shortened — and `GetAWSDefaultServiceQuota`
//! and `ListAWSDefaultServiceQuotas` report the identical record. A code with no row, or a
//! row with a member left out, makes a quota that exists in AWS look nonexistent or
//! undescribed.
//!
//! The table spans what the rule generalises over: four `ServiceCode`s; counted planes and
//! request rates; a unitless row and a row measured in gigabytes; adjustable and fixed
//! rows; no window beside the one-second window a rate is published over; metered and
//! unmetered rows; a rate published over SEVERAL operations at once; and limits from one
//! to five hundred thousand. Rows the reported instances never cited are pinned beside the
//! ones they did, and the invariant suites below walk the four catalogs WHOLE rather than
//! only the pinned rows.
//!
//! SOURCE: the catalog data in `src/state/quota_rows/{aws_cloud_map,cloudshell,scheduler,
//! secretsmanager}.rs`, which names the source of every member beside it. The harness
//! (`client`, `emulator`, `default_quotas_by_code`, `call_count`) is the one
//! `quota_workflow.rs` owns.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::quota_workflow::{
    call_count, client, default_quotas_by_code, emulator, Metric,
};

/// One published row: the code, and the members of the quota published under it.
struct Published {
    service_code: &'static str,
    /// `ServiceName`, as the inventory publishes it for that code.
    service_name: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
    unit: &'static str,
    adjustable: bool,
    /// The sentence the service publishes for the quota. Every published row carries one.
    description: &'static str,
    /// `(PeriodValue, PeriodUnit)`, for a row published over a window.
    period: Option<(i32, &'static str)>,
    /// The `AWS/Usage` series the row is metered by, for a row that publishes one.
    metric: Option<Metric>,
}

/// The rows this suite pins.
const PUBLISHED: &[Published] = &[
    // The discovery catalog's INSTANCE planes: counted per NAMESPACE and per SERVICE under
    // codes of their own, each worded by the plane it counts, so a namespace lookup never
    // reads the service plane's sentence or limit. The per-service row is one the reported
    // instances never cited.
    Published {
        service_code: "AWSCloudMap",
        service_name: "AWS Cloud Map",
        quota_code: "L-D95E8A57",
        quota_name: "Instances per namespace",
        value: 2_000.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of service instances that you can register using \
                      the same namespace.",
        period: None,
        metric: None,
    },
    Published {
        service_code: "AWSCloudMap",
        service_name: "AWS Cloud Map",
        quota_code: "L-2DA90E5C",
        quota_name: "Instances per service",
        value: 1_000.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of instances that you can register in a Region \
                      using the same service.",
        period: None,
        metric: None,
    },
    // The shell catalog: the concurrency plane and the retention window, each worded by
    // what its figure counts — shells running at once against DAYS of retained data —
    // beside the gigabyte-measured directory size the reported instances never cited.
    Published {
        service_code: "cloudshell",
        service_name: "AWS CloudShell",
        quota_code: "L-C2A56602",
        quota_name: "Concurrent shells",
        value: 10.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of concurrent shells that you can run at the same \
                      time in this account in the current Region.",
        period: None,
        metric: None,
    },
    Published {
        service_code: "cloudshell",
        service_name: "AWS CloudShell",
        quota_code: "L-AFB6CE78",
        quota_name: "Data retention",
        value: 120.0,
        unit: "None",
        adjustable: false,
        description: "The number of days that the data in the home directory will be \
                      retained after a shell was last accessed.",
        period: None,
        metric: None,
    },
    Published {
        service_code: "cloudshell",
        service_name: "AWS CloudShell",
        quota_code: "L-91D31FC1",
        quota_name: "Home directory size",
        value: 1.0,
        unit: "Gigabytes",
        adjustable: false,
        description: "The maximum size of your shell's home directory.",
        period: None,
        metric: None,
    },
    // The scheduling catalog's schedule-GROUP writes and TAGGING rates: the class's
    // `<api> request rate` name and throttle sentence, published without the window or the
    // usage metric the schedule rates carry — and the tagging pair at one request per
    // second, the smallest limit of this table.
    Published {
        service_code: "scheduler",
        service_name: "Amazon EventBridge Scheduler",
        quota_code: "L-21ED5C4A",
        quota_name: "CreateScheduleGroup request rate",
        value: 10.0,
        unit: "None",
        adjustable: true,
        description: "Maximum CreateScheduleGroup requests per second. When you reach this \
                      quota, EventBridge Scheduler rejects requests for this operation for \
                      the remainder of the interval.",
        period: None,
        metric: None,
    },
    Published {
        service_code: "scheduler",
        service_name: "Amazon EventBridge Scheduler",
        quota_code: "L-4F80D7BE",
        quota_name: "DeleteScheduleGroup request rate",
        value: 10.0,
        unit: "None",
        adjustable: true,
        description: "Maximum DeleteScheduleGroup requests per second. When you reach this \
                      quota, EventBridge Scheduler rejects requests for this operation for \
                      the remainder of the interval.",
        period: None,
        metric: None,
    },
    Published {
        service_code: "scheduler",
        service_name: "Amazon EventBridge Scheduler",
        quota_code: "L-E7A3E659",
        quota_name: "TagResource request rate",
        value: 1.0,
        unit: "None",
        adjustable: true,
        description: "Assigns one or more tags (key-value pairs) to the specified Scheduler \
                      resource.",
        period: None,
        metric: None,
    },
    Published {
        service_code: "scheduler",
        service_name: "Amazon EventBridge Scheduler",
        quota_code: "L-44A0C1A0",
        quota_name: "UntagResource request rate",
        value: 1.0,
        unit: "None",
        adjustable: true,
        description: "Removes one or more tags from the specified Scheduler resource.",
        period: None,
        metric: None,
    },
    // A SCHEDULE rate of the same service, which the reported instances never cited: it
    // publishes the one-second window and the API's own call count, so adding the
    // unmetered rows above leaves the metered class of the catalog as it was.
    Published {
        service_code: "scheduler",
        service_name: "Amazon EventBridge Scheduler",
        quota_code: "L-03C881B9",
        quota_name: "ListScheduleGroups request rate",
        value: 10.0,
        unit: "None",
        adjustable: true,
        description: "Maximum ListScheduleGroups requests per second. When you reach this \
                      quota, EventBridge Scheduler rejects requests for this operation for \
                      the remainder of the interval.",
        period: Some((1, "SECOND")),
        metric: Some(call_count("EventBridge Scheduler", "ListScheduleGroups")),
    },
    // The secret catalog's planes: the resource-policy LENGTH in characters, the
    // staging-label count of one secret across its versions, and the version plane — all
    // three published as fixed, none of them over a window.
    Published {
        service_code: "secretsmanager",
        service_name: "AWS Secrets Manager",
        quota_code: "L-7AA14F8F",
        quota_name: "Resource-based policy length",
        value: 20_480.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of characters in a resource-based permissions \
                      policy attached to a secret.",
        period: None,
        metric: None,
    },
    Published {
        service_code: "secretsmanager",
        service_name: "AWS Secrets Manager",
        quota_code: "L-06876EE2",
        quota_name: "Staging labels attached across all versions of a secret",
        value: 20.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of staging labels attached across all versions of \
                      a secret.",
        period: None,
        metric: None,
    },
    Published {
        service_code: "secretsmanager",
        service_name: "AWS Secrets Manager",
        quota_code: "L-7823223D",
        quota_name: "Versions per secret",
        value: 100.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of versions of a secret.",
        period: None,
        metric: None,
    },
    // The secret catalog's rates: one published over SIX operations at once — so no single
    // operation's call count meters it — beside two single-operation rates, which publish
    // the API's own call count.
    Published {
        service_code: "secretsmanager",
        service_name: "AWS Secrets Manager",
        quota_code: "L-8D63BBB6",
        quota_name: "Combined rate of PutSecretValue, RemoveRegionsFromReplication, \
                     ReplicateSecretToRegion, StopReplicationToReplica, UpdateSecret, and \
                     UpdateSecretVersionStage API requests",
        value: 50.0,
        unit: "None",
        adjustable: false,
        description: "The maximum transactions per second for PutSecretValue, \
                      RemoveRegionsFromReplication, ReplicateSecretToRegion, \
                      StopReplicationToReplica, UpdateSecret, and UpdateSecretVersionStage \
                      API requests combined.",
        period: Some((1, "SECOND")),
        metric: None,
    },
    Published {
        service_code: "secretsmanager",
        service_name: "AWS Secrets Manager",
        quota_code: "L-7DA53705",
        quota_name: "Rate of ListSecretVersionIds API requests",
        value: 50.0,
        unit: "None",
        adjustable: false,
        description: "The maximum transactions per second for ListSecretVersionIds API \
                      requests.",
        period: Some((1, "SECOND")),
        metric: Some(call_count("Secrets Manager", "ListSecretVersionIds")),
    },
    // The RESTORE rate, the one row of this catalog AWS publishes under a COMBINED name
    // over a SINGLE operation while wording it with the single-operation sentence — and,
    // like the other combined rows, with no usage metric.
    Published {
        service_code: "secretsmanager",
        service_name: "AWS Secrets Manager",
        quota_code: "L-7E29BE3F",
        quota_name: "Combined rate of RestoreSecret API requests",
        value: 50.0,
        unit: "None",
        adjustable: false,
        description: "The maximum transactions per second for RestoreSecret API requests.",
        period: Some((1, "SECOND")),
        metric: None,
    },
    // The account's SECRET plane, which the reported instances never cited: the largest
    // limit of this table, published as fixed and worded per Region of the account.
    Published {
        service_code: "secretsmanager",
        service_name: "AWS Secrets Manager",
        quota_code: "L-2F66C23C",
        quota_name: "Secrets",
        value: 500_000.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of secrets in each AWS Region of this AWS account.",
        period: None,
        metric: None,
    },
];

/// The `ServiceCode`s this suite walks whole.
const CATALOGS: &[&str] = &["AWSCloudMap", "cloudshell", "scheduler", "secretsmanager"];

/// The record the service must publish under a row's code, as the wire renders it.
fn expected(row: &Published, region: &str) -> Value {
    json!({
        "ServiceCode": row.service_code,
        "ServiceName": row.service_name,
        "QuotaCode": row.quota_code,
        "QuotaArn": format!(
            "arn:aws:servicequotas:{region}::{}/{}",
            row.service_code, row.quota_code
        ),
        "QuotaName": row.quota_name,
        "Value": row.value,
        "Unit": row.unit,
        "Adjustable": row.adjustable,
        "GlobalQuota": false,
        "Description": row.description,
        "Period": match row.period {
            Some((value, unit)) => json!({"PeriodValue": value, "PeriodUnit": unit}),
            None => Value::Null,
        },
        "UsageMetric": match &row.metric {
            Some(metric) => metric.published(),
            None => Value::Null,
        },
        // Every row of this table is managed for the account, which publishes no plane of
        // its own.
        "QuotaContext": Value::Null,
    })
}

/// The same members, read off a served record.
fn served(quota: &Value) -> Value {
    json!({
        "ServiceCode": quota["ServiceCode"],
        "ServiceName": quota["ServiceName"],
        "QuotaCode": quota["QuotaCode"],
        "QuotaArn": quota["QuotaArn"],
        "QuotaName": quota["QuotaName"],
        "Value": quota["Value"],
        "Unit": quota["Unit"],
        "Adjustable": quota["Adjustable"],
        "GlobalQuota": quota["GlobalQuota"],
        "Description": quota["Description"],
        "Period": quota["Period"],
        "UsageMetric": quota["UsageMetric"],
        "QuotaContext": quota["QuotaContext"],
    })
}

/// The table spans the classes the rule generalises over, so the rows below say something
/// about a row of another shape too.
#[test]
fn the_table_spans_the_published_row_classes() {
    let services: BTreeSet<&str> = PUBLISHED.iter().map(|row| row.service_code).collect();
    let units: BTreeSet<&str> = PUBLISHED.iter().map(|row| row.unit).collect();
    let windows: BTreeSet<Option<&str>> = PUBLISHED
        .iter()
        .map(|row| row.period.map(|(_, unit)| unit))
        .collect();
    let actual = (
        services.len(),
        units.len(),
        windows.len(),
        PUBLISHED.iter().any(|row| row.metric.is_some()),
        PUBLISHED.iter().any(|row| row.metric.is_none()),
        PUBLISHED.iter().any(|row| row.adjustable),
        PUBLISHED.iter().any(|row| !row.adjustable),
        PUBLISHED.iter().any(|row| row.value <= 1.0),
        PUBLISHED.iter().any(|row| row.value >= 20_480.0),
    );
    assert_eq!(
        actual,
        (4, 2, 2, true, true, true, true, true, true),
        "case table: expected the four catalogs {services:?}, two units {units:?}, two \
         windows {windows:?}, metered and unmetered rows, both adjustabilities, a limit of \
         one and a limit in the tens of thousands, got {actual:?}"
    );
    assert!(
        PUBLISHED.iter().all(|row| !row.description.is_empty()),
        "case table: every row of this table pins a published sentence"
    );
    assert_eq!(
        services.into_iter().collect::<Vec<&str>>(),
        {
            let mut walked = CATALOGS.to_vec();
            walked.sort_unstable();
            walked
        },
        "case table: the pinned rows must cover the catalogs this suite walks whole"
    );
}

/// RULE: the row published under a `QuotaCode` carries the `QuotaName`, `Value`, `Unit`,
/// `Adjustable`, `GlobalQuota`, `Period`, `UsageMetric`, `QuotaContext` and `Description`
/// of the quota the service publishes UNDER THAT CODE, and the single default read and the
/// listing report the identical record.
#[tokio::test]
async fn a_code_publishes_the_whole_row_of_its_own_quota() {
    let engine = emulator();
    // Two Regions: the published catalog is the same set of rows in each, and only the
    // ARN's Region slot differs.
    for region in ["us-west-2", "eu-central-1"] {
        let caller = client(&engine, region);
        for service_code in CATALOGS {
            let listed = default_quotas_by_code(&caller, service_code).await;
            for row in PUBLISHED.iter().filter(|row| row.service_code == *service_code) {
                let case = format!("{region} {service_code}/{}", row.quota_code);
                let found = listed.get(row.quota_code).unwrap_or_else(|| {
                    panic!(
                        "case {case}: the catalog must publish a row under this code, got \
                         the codes {:?}",
                        listed.keys().collect::<Vec<&String>>()
                    )
                });
                assert_eq!(
                    served(found),
                    expected(row, region),
                    "case {case}: expected the members the service publishes under this \
                     code, got {found}"
                );

                let read = caller
                    .ok(
                        "GetAWSDefaultServiceQuota",
                        json!({"ServiceCode": service_code, "QuotaCode": row.quota_code}),
                    )
                    .await["Quota"]
                    .clone();
                assert_eq!(
                    &read, found,
                    "case {case}: the single read must return the record the listing \
                     carries, got {read}"
                );
            }
        }
    }
}

/// RULE: every row these catalogs publish carries a `Description` — the member AWS
/// populates for every quota it publishes — within the modelled length, and no row
/// publishes an empty one.
#[tokio::test]
async fn every_published_row_of_these_catalogs_carries_its_sentence() {
    let engine = emulator();
    let caller = client(&engine, "ap-south-1");

    for service_code in CATALOGS {
        let listed = default_quotas_by_code(&caller, service_code).await;
        for (code, quota) in &listed {
            let case = format!("{service_code}/{code}");
            let description = quota["Description"].as_str().unwrap_or_default();
            assert!(
                !description.trim().is_empty(),
                "case {case}: every published row carries the quota's own sentence, got \
                 {quota}"
            );
            // `QuotaDescription` is `@length 0..350`
            // (`smithy_query(query="shape", shape="ServiceQuota")`).
            assert!(
                description.len() <= 350,
                "case {case}: a published sentence is at most 350 characters, got {} in \
                 {description:?}",
                description.len()
            );
        }
    }
}

/// RULE: a code the catalog publishes resolves the SAME quota through the single default
/// read, and a quota name is published under exactly one code of a service, so a client
/// holding a code reads one limit back and never two.
#[tokio::test]
async fn a_published_code_resolves_one_quota_of_its_service() {
    let engine = emulator();
    let caller = client(&engine, "us-east-1");

    for service_code in CATALOGS {
        let listed = default_quotas_by_code(&caller, service_code).await;
        let mut names: BTreeSet<&str> = BTreeSet::new();
        for (code, quota) in &listed {
            let case = format!("{service_code}/{code}");
            let name = quota["QuotaName"].as_str().unwrap_or_default();
            assert!(
                names.insert(name),
                "case {case}: one plane of a service is published under one code, got a \
                 second row named {name:?}"
            );
            let read = caller
                .ok(
                    "GetAWSDefaultServiceQuota",
                    json!({"ServiceCode": service_code, "QuotaCode": code}),
                )
                .await["Quota"]
                .clone();
            assert_eq!(
                &read, quota,
                "case {case}: the single read must resolve the listed row, got {read}"
            );
        }
    }
}
