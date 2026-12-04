// SPDX-License-Identifier: CC0-1.0

//! What the default-quota catalog publishes for the ten service codes between
//! `codeguru-profiler` and `ec2-ipam`, over the wire.
//!
//! THE RULE: a `ServiceCode` AWS publishes default quotas for answers
//! `ListAWSDefaultServiceQuotas` with the quotas published for it — one row per quota,
//! keyed on the `QuotaCode` AWS mints for it and carrying the facts published UNDER THAT
//! CODE (the name as AWS words it, the default value, the unit, the adjustability, whether
//! the quota is counted account-wide, the window it is measured over and the resource plane
//! it is counted on) — never with an empty `Quotas` list, which would make every quota of
//! that service look nonexistent to a client that enumerates or resolves one.
//!
//! The table spans the class rather than one recorded row: rows differ in `ServiceCode`
//! (ten of them, two of which are sibling codes of a larger service's own code), in `Unit`
//! (`Gigabits`, `Gigabytes` and the unitless `None`), in the magnitude of the published
//! value (from 2 to 25 000 000), in adjustability, in whether a window is published, and in
//! whether the quota is counted on a RESOURCE plane or account-wide.
//!
//! SOURCE for every expectation: the recorded `ListAWSDefaultServiceQuotas` response of
//! each of these service codes — AWS's published default-quota data for the code (what
//! `aws service-quotas list-aws-default-service-quotas --service-code <code>` reports), the
//! same source `src/state.rs::seed_quota_catalog` carries.
//!
//! The harness (`client`, `emulator`, `default_quotas`, `walk_pages`) is the one
//! `quota_workflow.rs` owns, and the minted-code rule is `catalog_identity.rs`'s, so this
//! suite keeps no second copy of either.

use serde_json::{json, Value};
use service_com_amazonaws_servicequotas_servicequotasv20190624::state::descriptive_quota_code;

use crate::catalog_identity::is_aws_minted_shape;
use crate::quota_workflow::{client, default_quotas, emulator, walk_pages, Client};

/// One published row: the quota as AWS publishes it under its own code.
struct Row {
    service_code: &'static str,
    /// The display name the integrated-service inventory gives the code, which every row
    /// of the service repeats as its `ServiceName`.
    service_name: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
    unit: &'static str,
    adjustable: bool,
    /// The window AWS publishes the quota over — `(PeriodValue, PeriodUnit)` — or `None`
    /// for a quota published with no window.
    period: Option<(i64, &'static str)>,
    /// The resource type the quota's per-resource plane applies to, for a quota AWS
    /// publishes as a quota OF A RESOURCE; `None` for one managed for the account.
    context_scope_type: Option<&'static str>,
}

/// The table this suite pins: one row per quota these ten service codes publish.
const ROWS: &[Row] = &[
    // The profiling-group plane of an account in one Region, published with the closing
    // full stop AWS words the name with.
    Row {
        service_code: "codeguru-profiler",
        service_name: "Amazon CodeGuru Profiler",
        quota_code: "L-DA8D4E8D",
        quota_name: "Number of profiling groups per account and region.",
        value: 500.0,
        unit: "None",
        adjustable: true,
        period: None,
        context_scope_type: None,
    },
    // Data Exchange: a job-concurrency plane published as NOT adjustable beside a revision
    // plane of the same magnitude that IS adjustable, so a client reading adjustability to
    // decide whether an increase can be asked for is told the truth about each.
    Row {
        service_code: "dataexchange",
        service_name: "AWS Data Exchange",
        quota_code: "L-F1756D86",
        quota_name: "Concurrent in progress jobs to create data grants",
        value: 5.0,
        unit: "None",
        adjustable: false,
        period: None,
        context_scope_type: None,
    },
    Row {
        service_code: "dataexchange",
        service_name: "AWS Data Exchange",
        quota_code: "L-70B0F91E",
        quota_name: "Revisions per Amazon S3 data access data set",
        value: 5.0,
        unit: "None",
        adjustable: true,
        period: None,
        context_scope_type: None,
    },
    // Data Pipeline: a field-size plane published as fixed, and the active-instance plane
    // of one object.
    Row {
        service_code: "datapipeline",
        service_name: "AWS Data Pipeline",
        quota_code: "L-F1DEF7D4",
        quota_name: "Number of UTF8 bytes per field",
        value: 10_240.0,
        unit: "None",
        adjustable: false,
        period: None,
        context_scope_type: None,
    },
    Row {
        service_code: "datapipeline",
        service_name: "AWS Data Pipeline",
        quota_code: "L-38666D85",
        quota_name: "Number of active instances per object",
        value: 5.0,
        unit: "None",
        adjustable: true,
        period: None,
        context_scope_type: None,
    },
    // DataSync: a RATE measured in gigabits over a one-second window, beside two plain
    // counts — one of them the largest value in this table.
    Row {
        service_code: "datasync",
        service_name: "AWS DataSync",
        quota_code: "L-1FEC79AD",
        quota_name: "Throughput per task",
        value: 10.0,
        unit: "Gigabits",
        adjustable: true,
        period: Some((1, "SECOND")),
        context_scope_type: None,
    },
    Row {
        service_code: "datasync",
        service_name: "AWS DataSync",
        quota_code: "L-74E04279",
        quota_name: "Tasks",
        value: 100.0,
        unit: "None",
        adjustable: true,
        period: None,
        context_scope_type: None,
    },
    Row {
        service_code: "datasync",
        service_name: "AWS DataSync",
        quota_code: "L-DF42D66D",
        quota_name: "Files per task",
        value: 25_000_000.0,
        unit: "None",
        adjustable: true,
        period: None,
        context_scope_type: None,
    },
    // Device Farm: a size measured in gigabytes and published as fixed, beside a
    // concurrency plane published as adjustable.
    Row {
        service_code: "devicefarm",
        service_name: "AWS Device Farm",
        quota_code: "L-89F640E1",
        quota_name: "Uploaded file size",
        value: 4.0,
        unit: "Gigabytes",
        adjustable: false,
        period: None,
        context_scope_type: None,
    },
    Row {
        service_code: "devicefarm",
        service_name: "AWS Device Farm",
        quota_code: "L-681D859E",
        quota_name: "Concurrency for automation tests on metered devices",
        value: 5.0,
        unit: "None",
        adjustable: true,
        period: None,
        context_scope_type: None,
    },
    // Application Discovery Service: the imported-server plane of an account (adjustable)
    // and its application plane (fixed).
    Row {
        service_code: "discovery",
        service_name: "AWS Application Discovery Service",
        quota_code: "L-E92F1B88",
        quota_name: "Imported servers per account",
        value: 10_000.0,
        unit: "None",
        adjustable: true,
        period: None,
        context_scope_type: None,
    },
    Row {
        service_code: "discovery",
        service_name: "AWS Application Discovery Service",
        quota_code: "L-F2981287",
        quota_name: "Applications per account",
        value: 1_000.0,
        unit: "None",
        adjustable: false,
        period: None,
        context_scope_type: None,
    },
    // Data Lifecycle Manager: the policy plane of a Region, and the account plane of one
    // sharing rule inside a policy.
    Row {
        service_code: "dlm",
        service_name: "Amazon Data Lifecycle Manager",
        quota_code: "L-5407D8DA",
        quota_name: "Policies per Region",
        value: 100.0,
        unit: "None",
        adjustable: true,
        period: None,
        context_scope_type: None,
    },
    Row {
        service_code: "dlm",
        service_name: "Amazon Data Lifecycle Manager",
        quota_code: "L-DCA05F2F",
        quota_name: "Target accounts per sharing rule",
        value: 50.0,
        unit: "None",
        adjustable: true,
        period: None,
        context_scope_type: None,
    },
    // Elastic Disaster Recovery, whose inventory display name is one unspaced word: a job
    // concurrency published as fixed, and the source-server plane of the account.
    Row {
        service_code: "drs",
        service_name: "ElasticDisasterRecovery",
        quota_code: "L-D88FAC3A",
        quota_name: "Concurrent jobs in progress",
        value: 20.0,
        unit: "None",
        adjustable: false,
        period: None,
        context_scope_type: None,
    },
    Row {
        service_code: "drs",
        service_name: "ElasticDisasterRecovery",
        quota_code: "L-E28BE5E0",
        quota_name: "Max Total source servers Per AWS Account",
        value: 4_000.0,
        unit: "None",
        adjustable: true,
        period: None,
        context_scope_type: None,
    },
    // Aurora DSQL: the connection plane of ONE cluster and the size of one cluster — the
    // rows of this table counted on a RESOURCE plane and published over the five-minute
    // window their usage is read at — the size measured in gigabytes rather than counted.
    Row {
        service_code: "dsql",
        service_name: "Amazon Aurora DSQL",
        quota_code: "L-AA07A0EE",
        quota_name: "Connections per cluster",
        value: 10_000.0,
        unit: "None",
        adjustable: true,
        period: Some((5, "MINUTE")),
        context_scope_type: Some("AWS::DSQL::Cluster"),
    },
    // The storage plane of the same cluster resource: a quota counted on the RESOURCE
    // plane too, measured in gigabytes and published over the window its usage is read at.
    Row {
        service_code: "dsql",
        service_name: "Amazon Aurora DSQL",
        quota_code: "L-9A50E9F1",
        quota_name: "Cluster size",
        value: 10_000.0,
        unit: "Gigabytes",
        adjustable: true,
        period: Some((5, "MINUTE")),
        context_scope_type: Some("AWS::DSQL::Cluster"),
    },
    // The IP Address Manager plane of EC2, listed under the bare feature name: the
    // contiguous-block plane of the IPv4 space, and the depth one pool may be nested to.
    Row {
        service_code: "ec2-ipam",
        service_name: "IPAM",
        quota_code: "L-E9C7F47C",
        quota_name: "Max IPv4 Contig Blocks",
        value: 2.0,
        unit: "None",
        adjustable: true,
        period: None,
        context_scope_type: None,
    },
    Row {
        service_code: "ec2-ipam",
        service_name: "IPAM",
        quota_code: "L-047C0565",
        quota_name: "IPAM pool depth",
        value: 10.0,
        unit: "None",
        adjustable: true,
        period: None,
        context_scope_type: None,
    },
];

/// The service codes whose whole published set this suite walks.
const SERVICE_CODES: &[&str] = &[
    "codeguru-profiler",
    "dataexchange",
    "datapipeline",
    "datasync",
    "devicefarm",
    "discovery",
    "dlm",
    "drs",
    "dsql",
    "ec2-ipam",
];

/// The `QuotaCode`s `service_code` publishes, in listing order.
async fn listed_codes(caller: &Client, service_code: &str) -> Vec<String> {
    default_quotas(caller, service_code)
        .await
        .iter()
        .filter_map(|quota| quota["QuotaCode"].as_str().map(str::to_string))
        .collect()
}

/// A service code AWS publishes defaults for never answers with an empty set: every one of
/// these codes reports the quotas published for it, each under a code AWS minted.
#[tokio::test]
async fn a_published_service_code_answers_with_its_quotas_not_an_empty_list() {
    let engine = emulator();
    let caller = client(&engine, "us-east-1");

    for service_code in SERVICE_CODES {
        let listed = default_quotas(&caller, service_code).await;
        assert!(
            !listed.is_empty(),
            "case {service_code}: expected the service's published default quotas, got no rows"
        );
        for quota in &listed {
            let code = quota["QuotaCode"].as_str().unwrap_or_default();
            assert!(
                is_aws_minted_shape(code),
                "case {service_code}/{code}: every row of this service is published under the \
                 code AWS mints for the quota, got {quota}"
            );
        }
    }
}

/// Each row reports the facts AWS publishes under its own code — through the listing and
/// the single default read alike — and the value in force reads the same while nothing is
/// applied over it.
#[tokio::test]
async fn a_published_row_carries_the_facts_aws_publishes_under_its_code() {
    let engine = emulator();
    let region = "eu-west-2";
    let caller = client(&engine, region);

    for row in ROWS {
        let case = format!("{}/{}", row.service_code, row.quota_code);
        let pair = json!({"ServiceCode": row.service_code, "QuotaCode": row.quota_code});
        let quota = caller.ok("GetAWSDefaultServiceQuota", pair.clone()).await["Quota"].clone();

        assert_eq!(
            (
                quota["ServiceCode"].as_str(),
                quota["ServiceName"].as_str(),
                quota["QuotaCode"].as_str(),
                quota["QuotaName"].as_str(),
                quota["Value"].as_f64(),
                quota["Unit"].as_str(),
                quota["Adjustable"].as_bool(),
                quota["GlobalQuota"].as_bool(),
            ),
            (
                Some(row.service_code),
                Some(row.service_name),
                Some(row.quota_code),
                Some(row.quota_name),
                Some(row.value),
                Some(row.unit),
                Some(row.adjustable),
                // None of these services publishes a quota counted account-wide: each of
                // these planes is counted per Region.
                Some(false),
            ),
            "case {case}: expected the facts AWS publishes under this code, got {quota}"
        );
        assert_eq!(
            quota["QuotaArn"],
            json!(format!(
                "arn:aws:servicequotas:{region}::{}/{}",
                row.service_code, row.quota_code
            )),
            "case {case}: a default quota's ARN names the Region and no account, got {quota}"
        );
        match row.period {
            Some((value, unit)) => assert_eq!(
                quota["Period"],
                json!({"PeriodValue": value, "PeriodUnit": unit}),
                "case {case}: expected the window AWS publishes the quota over, got {quota}"
            ),
            None => assert_eq!(
                quota["Period"],
                Value::Null,
                "case {case}: a quota AWS publishes no window for reports none, got {quota}"
            ),
        }
        match row.context_scope_type {
            // A quota AWS publishes as a quota OF A RESOURCE reports the resource plane it
            // is counted on even on the record that names no resource.
            Some(scope_type) => assert_eq!(
                (
                    quota["QuotaContext"]["ContextScope"].as_str(),
                    quota["QuotaContext"]["ContextScopeType"].as_str(),
                ),
                (Some("RESOURCE"), Some(scope_type)),
                "case {case}: expected the resource plane the quota is counted on, got {quota}"
            ),
            None => assert_eq!(
                quota["QuotaContext"],
                Value::Null,
                "case {case}: a quota managed for the account publishes no context, got {quota}"
            ),
        }

        // The listing carries exactly the record the single read returned, so a client that
        // enumerates the service and one that resolves the code see one quota.
        let listed = default_quotas(&caller, row.service_code).await;
        assert!(
            listed.contains(&quota),
            "case {case}: the listing must carry the record the single read returned, got \
             {listed:?}"
        );

        // With nothing applied over it, the value in force is the published default.
        let applied = caller.ok("GetServiceQuota", pair).await["Quota"].clone();
        for member in ["QuotaCode", "QuotaName", "Value", "Unit", "Adjustable"] {
            assert_eq!(
                applied[member], quota[member],
                "case {case}: with nothing applied the value in force must agree on {member}, \
                 got {applied}"
            );
        }
    }
}

/// Nothing these services publish answers to the descriptive code a quota's own name would
/// yield: a client never reads a code AWS would reject out of one of these listings, and
/// one service's code resolves nothing under another's.
#[tokio::test]
async fn these_services_publish_only_codes_aws_mints() {
    let engine = emulator();
    let caller = client(&engine, "ap-southeast-2");

    for row in ROWS {
        let stand_in = descriptive_quota_code(row.quota_name);
        let case = format!("{}/{stand_in}", row.service_code);
        let codes = listed_codes(&caller, row.service_code).await;
        assert!(
            !codes.contains(&stand_in),
            "case {case}: a code built from the quota's name is not one AWS publishes, got \
             {codes:?}"
        );
        for operation in ["GetAWSDefaultServiceQuota", "GetServiceQuota"] {
            let (status, error) = caller
                .refused(
                    operation,
                    json!({"ServiceCode": row.service_code, "QuotaCode": stand_in.clone()}),
                )
                .await;
            assert_eq!(
                (status, error.as_str()),
                (400, "NoSuchResourceException"),
                "case {case}: {operation} must refuse a code the service publishes nothing under"
            );
        }
    }

    // A quota belongs to ONE service: the first of these codes publishes nothing the
    // others' rows answer to.
    let owner = "dsql";
    let own = listed_codes(&caller, owner).await;
    for row in ROWS.iter().filter(|row| row.service_code != owner) {
        assert!(
            !own.contains(&row.quota_code.to_string()),
            "case {owner}/{}: a code publishes its own quotas only, got {own:?}",
            row.quota_code
        );
        let (status, error) = caller
            .refused(
                "GetAWSDefaultServiceQuota",
                json!({"ServiceCode": owner, "QuotaCode": row.quota_code}),
            )
            .await;
        assert_eq!(
            (status, error.as_str()),
            (400, "NoSuchResourceException"),
            "case {owner}/{}: another service's quota code must resolve nothing here",
            row.quota_code
        );
    }
}

/// The published set does not depend on how it is paged: the same rows, in the same order,
/// whatever page size the walk asks for.
#[tokio::test]
async fn the_published_set_is_the_same_however_it_is_paged() {
    let engine = emulator();
    let caller = client(&engine, "ap-northeast-1");

    for service_code in SERVICE_CODES {
        let whole = default_quotas(&caller, service_code).await;
        for size in [1_i64, 2, 100] {
            let paged = walk_pages(
                &caller,
                "ListAWSDefaultServiceQuotas",
                &json!({"ServiceCode": service_code}),
                "Quotas",
                Some(size),
            )
            .await;
            assert_eq!(
                paged,
                whole,
                "case {service_code} MaxResults={size}: paging must yield the one published set \
                 of {} quotas, got {}",
                whole.len(),
                paged.len()
            );
        }
    }
}
