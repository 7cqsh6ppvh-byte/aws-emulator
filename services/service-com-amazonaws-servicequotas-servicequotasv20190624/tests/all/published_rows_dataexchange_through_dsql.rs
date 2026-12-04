// SPDX-License-Identifier: CC0-1.0

//! What the default-quota catalog publishes for the `dataexchange`, `datapipeline`,
//! `datasync`, `devicefarm`, `discovery`, `drs` and `dsql` service codes, over the wire.
//!
//! THE RULE: for a `ServiceCode`, `ListAWSDefaultServiceQuotas` reports one row per quota
//! AWS publishes for that service, each under the `QuotaCode` AWS mints for the quota and
//! carrying every fact published UNDER THAT CODE — the name as AWS words it, the default
//! value, the unit, the adjustability, whether the quota is counted account-wide, the
//! window it is measured over, the usage series it is metered through, the resource plane
//! it is counted on and the sentence AWS publishes for it. A member AWS publishes is not
//! optional output: a row that omits one is a row a client cannot render or meter from.
//! A quota whose code or published facts this catalog cannot cite is published under no
//! row at all, so a code the catalog publishes nothing under resolves nothing.
//!
//! The table spans the class rather than one recorded row: seven `ServiceCode` values;
//! units `Gigabits`, `Gigabytes` and the unitless `None`; values from 1 to 25 000 000;
//! rows published both ways round on `Adjustable`; rows whose sentence is a full
//! paragraph, rows whose sentence is the quota's own name again, and rows AWS publishes
//! no citable sentence for; rows with no window beside rows measured over a one-second
//! rate window and over the five-minute window a resource count is published at; rows
//! metered through three different `AWS/Usage` series and rows metered through none; and
//! rows counted on a RESOURCE plane beside rows counted for the account.
//!
//! SOURCE for every expectation: the recorded `ListAWSDefaultServiceQuotas` response of
//! each of these service codes — AWS's published default-quota data for the code (what
//! `aws service-quotas list-aws-default-service-quotas --service-code <code>` reports),
//! the same source `src/state/quota_rows/` carries.
//!
//! The harness (`client`, `emulator`, `default_quotas_by_code`, `resource_count`) is the
//! one `quota_workflow.rs` owns, and the minted-code shape is `catalog_identity.rs`'s, so
//! this suite keeps no second copy of either.

use serde_json::{json, Value};

use crate::catalog_identity::is_aws_minted_shape;
use crate::quota_workflow::{
    client, default_quotas_by_code, emulator, resource_count, Metric,
};

/// One published row: the quota as AWS publishes it under its own code.
struct Row {
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
    unit: &'static str,
    adjustable: bool,
    /// The sentence AWS publishes for the quota, or `None` where no source available
    /// states one — such a row publishes no description rather than wording of the
    /// catalog's own.
    description: Option<&'static str>,
    /// `(PeriodValue, PeriodUnit)` where AWS publishes a window for the quota.
    period: Option<(i64, &'static str)>,
    /// The `AWS/Usage` series AWS publishes the quota's usage in, where it publishes one.
    metric: Option<Metric>,
    /// The resource type the quota's per-resource plane applies to, for a quota AWS
    /// publishes as a quota OF A RESOURCE; `None` for one counted for the account.
    context_scope_type: Option<&'static str>,
}

/// A row published with no window, no usage series and no resource plane, which is the
/// shape most of these services' rows have.
const fn row(
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
    unit: &'static str,
    adjustable: bool,
    description: Option<&'static str>,
) -> Row {
    Row {
        service_code,
        quota_code,
        quota_name,
        value,
        unit,
        adjustable,
        description,
        period: None,
        metric: None,
        context_scope_type: None,
    }
}

/// The resource type the Aurora DSQL per-cluster rows are counted on, as their published
/// `QuotaContextInfo$ContextScopeType` names it.
const DSQL_CLUSTER: &str = "AWS::DSQL::Cluster";

/// The table this suite pins: every row these seven service codes publish.
const ROWS: &[Row] = &[
    // Data Exchange publishes two revision planes under two codes — the revisions one
    // data set holds, and the revisions one catalog change set may publish — so a client
    // reading one never reads the other's limit.
    row(
        "dataexchange",
        "L-70B0F91E",
        "Revisions per Amazon S3 data access data set",
        5.0,
        "None",
        true,
        Some(
            "The maximum number of revisions that a single Amazon S3 data access data set \
             can contain.",
        ),
    ),
    row(
        "dataexchange",
        "L-916D9CEE",
        "Revisions per addRevisions change set",
        5.0,
        "None",
        false,
        Some(
            "The maximum number of revisions that can be published to a product in a \
             single AWS Marketplace Catalog API ChangeSet of type addRevisions.",
        ),
    ),
    row(
        "dataexchange",
        "L-D05CF9CD",
        "Products per data set",
        100.0,
        "None",
        true,
        None,
    ),
    row(
        "dataexchange",
        "L-D470FF0C",
        "AWS Lake Formation data permission assets per revision",
        20.0,
        "None",
        true,
        None,
    ),
    row(
        "dataexchange",
        "L-F1756D86",
        "Concurrent in progress jobs to create data grants",
        5.0,
        "None",
        false,
        Some(
            "The maximum number of concurrently running jobs (i.e jobs IN_PROGRESS) to \
             create data grants.",
        ),
    ),
    // Data Pipeline publishes the same measure — UTF-8 bytes — on a field's VALUE and on
    // its NAME, each under its own code with its own limit, beside the retry and
    // scheduling floors of a pipeline activity. All of them are published as fixed; only
    // the active-instance plane of an object is adjustable.
    row(
        "datapipeline",
        "L-064F8D6F",
        "Number of UTF8 bytes per field name or identifier",
        256.0,
        "None",
        false,
        Some("The maximum number of UTF8 bytes per field name or identifier."),
    ),
    row(
        "datapipeline",
        "L-38666D85",
        "Number of active instances per object",
        5.0,
        "None",
        true,
        Some("The maximum number of active instances per object."),
    ),
    row(
        "datapipeline",
        "L-6F30EEA5",
        "Retries of a pipeline activity per task",
        5.0,
        "None",
        false,
        None,
    ),
    row(
        "datapipeline",
        "L-8BA2F77F",
        "Minimum scheduling interval in minutes",
        15.0,
        "None",
        false,
        None,
    ),
    row(
        "datapipeline",
        "L-F1DEF7D4",
        "Number of UTF8 bytes per field",
        10_240.0,
        "None",
        false,
        Some("The maximum number of UTF8 bytes per field."),
    ),
    row(
        "datapipeline",
        "L-FB27F190",
        "Minimum delay between retry attempts in minutes",
        2.0,
        "None",
        false,
        None,
    ),
    // DataSync's throughput plane is a RATE: gigabits over a one-second window, so the row
    // publishes the window its own name does not state. Its two counts publish none.
    Row {
        period: Some((1, "SECOND")),
        ..row(
            "datasync",
            "L-1FEC79AD",
            "Throughput per task",
            10.0,
            "Gigabits",
            true,
            Some("The maximum throughput per task."),
        )
    },
    row(
        "datasync",
        "L-74E04279",
        "Tasks",
        100.0,
        "None",
        true,
        Some(
            "The maximum number of tasks that you can create in this account in the \
             current Region.",
        ),
    ),
    row(
        "datasync",
        "L-DF42D66D",
        "Files per task",
        25_000_000.0,
        "None",
        true,
        Some("The maximum number of files per task."),
    ),
    // Device Farm publishes two concurrency planes of its metered device pool and two
    // run-length ceilings, the ceilings as fixed, beside a size measured in gigabytes.
    row(
        "devicefarm",
        "L-4FE0AE8D",
        "Test run timeout per device in minutes",
        150.0,
        "None",
        false,
        None,
    ),
    row(
        "devicefarm",
        "L-681D859E",
        "Concurrency for automation tests on metered devices",
        5.0,
        "None",
        true,
        Some("The maximum number of concurrent metered devices running automation tests."),
    ),
    row(
        "devicefarm",
        "L-89F640E1",
        "Uploaded file size",
        4.0,
        "Gigabytes",
        false,
        Some("The maximum size of a file to be uploaded."),
    ),
    row(
        "devicefarm",
        "L-BEA71E6C",
        "Remote access session length in minutes",
        150.0,
        "None",
        false,
        None,
    ),
    row(
        "devicefarm",
        "L-F73D98D4",
        "Concurrency for remote access on metered devices",
        2.0,
        "None",
        true,
        None,
    ),
    // Application Discovery Service publishes the two agent planes of an account under
    // two codes, and words its application-plane sentence as a whole paragraph — the
    // longest published sentence in this table.
    row(
        "discovery",
        "L-5BC4442B",
        "Inactive agents heartbeating but not collecting data",
        10_000.0,
        "None",
        false,
        None,
    ),
    row(
        "discovery",
        "L-AD9963F2",
        "Active agents sending data to the service",
        1_000.0,
        "None",
        false,
        None,
    ),
    row(
        "discovery",
        "L-B88D303A",
        "Servers per application",
        400.0,
        "None",
        false,
        None,
    ),
    row(
        "discovery",
        "L-E92F1B88",
        "Imported servers per account",
        10_000.0,
        "None",
        true,
        Some("The maximum number of imported servers per account."),
    ),
    row(
        "discovery",
        "L-F2981287",
        "Applications per account",
        1_000.0,
        "None",
        false,
        Some(
            "The maximum number of applications per account. If you reach this quota, and \
             want to import new applications, you can delete existing applications in the \
             Migration Hub console or by using the DeleteApplications API action.",
        ),
    ),
    // Elastic Disaster Recovery publishes every sentence of its catalog as the quota's own
    // name again, which is what it publishes: a sentence is reproduced as AWS words it, not
    // rewritten here because it reads like a label. Two of its planes are published as
    // adjustable and the rest as fixed.
    row(
        "drs",
        "L-05AFA8C6",
        "Max source servers in all Jobs",
        500.0,
        "None",
        false,
        Some("Max source servers in all Jobs"),
    ),
    row(
        "drs",
        "L-1F3FAE4D",
        "Max number of launch configuration templates per AWS account",
        1.0,
        "None",
        false,
        Some("Max number of launch configuration templates per AWS account"),
    ),
    row(
        "drs",
        "L-4B0323BD",
        "Max number of source networks per AWS account",
        100.0,
        "None",
        true,
        Some("Max number of source networks per AWS account"),
    ),
    row(
        "drs",
        "L-C1D14A2B",
        "Max Total replicating source servers Per AWS Account",
        300.0,
        "None",
        false,
        Some("Max Total replicating source servers Per AWS Account"),
    ),
    row(
        "drs",
        "L-D88FAC3A",
        "Concurrent jobs in progress",
        20.0,
        "None",
        false,
        Some("Concurrent jobs in progress"),
    ),
    row(
        "drs",
        "L-E28BE5E0",
        "Max Total source servers Per AWS Account",
        4_000.0,
        "None",
        true,
        Some("Max Total source servers Per AWS Account"),
    ),
    // Aurora DSQL is the metered service of this table: each of its rows publishes the
    // `AWS/Usage` resource count its usage is read from, over the five-minute window those
    // counts are published at. The two per-cluster planes also publish the cluster
    // resource type they are counted on; the account's count of multi-Region clusters is
    // counted for the account, so it publishes no resource plane.
    Row {
        period: Some((5, "MINUTE")),
        metric: Some(resource_count("AuroraDSQL", "ClusterConnectionCount")),
        context_scope_type: Some(DSQL_CLUSTER),
        ..row(
            "dsql",
            "L-AA07A0EE",
            "Connections per cluster",
            10_000.0,
            "None",
            true,
            Some(
                "The maximum number of active connections per cluster that you can have \
                 in this account in the current Region.",
            ),
        )
    },
    Row {
        period: Some((5, "MINUTE")),
        metric: Some(resource_count("AuroraDSQL", "ClusterStorageSize")),
        context_scope_type: Some(DSQL_CLUSTER),
        ..row(
            "dsql",
            "L-9A50E9F1",
            "Cluster size",
            10_000.0,
            "Gigabytes",
            true,
            Some(
                "The maximum capacity (in GB) for an Aurora DSQL cluster. This quota \
                 applies to both single-Region and multi-Region clusters.",
            ),
        )
    },
    Row {
        period: Some((5, "MINUTE")),
        metric: Some(resource_count("AuroraDSQL", "MultiRegionClusterCount")),
        ..row(
            "dsql",
            "L-DCF93F11",
            "Multi-Region clusters",
            5.0,
            "None",
            true,
            None,
        )
    },
];

/// The service codes whose whole published set this suite walks.
const SERVICE_CODES: &[&str] = &[
    "dataexchange",
    "datapipeline",
    "datasync",
    "devicefarm",
    "discovery",
    "drs",
    "dsql",
];

/// The modelled bound on `ServiceQuota$Description`
/// (`smithy_query(query="shape", shape="ServiceQuota")`: `QuotaDescription` length
/// 0..350).
const MAX_DESCRIPTION_LENGTH: usize = 350;

/// RULE: every row these services publish carries the facts AWS publishes under its own
/// code — the sentence, the window, the usage series and the resource plane among them —
/// and the single read of the pair returns exactly the record the listing carries.
#[tokio::test]
async fn a_published_row_carries_every_fact_aws_publishes_under_its_code() {
    let engine = emulator();
    let region = "eu-west-2";
    let caller = client(&engine, region);

    for service_code in SERVICE_CODES {
        let catalog = default_quotas_by_code(&caller, service_code).await;
        for expected in ROWS.iter().filter(|row| row.service_code == *service_code) {
            let case = format!("{service_code}/{}", expected.quota_code);
            let quota = catalog.get(expected.quota_code).unwrap_or_else(|| {
                panic!(
                    "case {case}: expected the quota published under this code, got the codes \
                     {:?}",
                    catalog.keys().collect::<Vec<_>>()
                )
            });

            assert_eq!(
                (
                    quota["QuotaName"].as_str(),
                    quota["Value"].as_f64(),
                    quota["Unit"].as_str(),
                    quota["Adjustable"].as_bool(),
                    quota["GlobalQuota"].as_bool(),
                ),
                (
                    Some(expected.quota_name),
                    Some(expected.value),
                    Some(expected.unit),
                    Some(expected.adjustable),
                    // None of these quotas is counted account-wide: every one of these
                    // planes is counted per Region.
                    Some(false),
                ),
                "case {case}: expected the facts AWS publishes under this code, got {quota}"
            );
            assert_eq!(
                quota["QuotaArn"],
                json!(format!(
                    "arn:aws:servicequotas:{region}::{service_code}/{}",
                    expected.quota_code
                )),
                "case {case}: a default quota's ARN names the Region and no account, got {quota}"
            );

            match expected.description {
                Some(description) => {
                    assert_eq!(
                        quota["Description"],
                        json!(description),
                        "case {case}: expected the sentence AWS publishes for the quota, got \
                         {quota}"
                    );
                    // The sentence the CATALOG serves has to fit the modelled bound, so the
                    // length is read off the response rather than off the table above.
                    let served = quota["Description"].as_str().unwrap_or_default();
                    assert!(
                        (1..=MAX_DESCRIPTION_LENGTH).contains(&served.chars().count()),
                        "case {case}: a published sentence must fit the modelled bound, got {} \
                         characters",
                        served.chars().count()
                    );
                }
                None => assert_eq!(
                    quota["Description"],
                    Value::Null,
                    "case {case}: a row whose published sentence is not citable carries none, \
                     got {quota}"
                ),
            }
            match expected.period {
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
            match expected.metric.as_ref() {
                Some(metric) => assert_eq!(
                    quota["UsageMetric"],
                    metric.published(),
                    "case {case}: expected the series the quota's usage is published in, got \
                     {quota}"
                ),
                None => assert_eq!(
                    quota["UsageMetric"],
                    Value::Null,
                    "case {case}: a quota whose usage series this catalog cannot cite reports \
                     no metric, got {quota}"
                ),
            }
            match expected.context_scope_type {
                // A quota AWS publishes as a quota OF A RESOURCE reports the resource plane
                // it is counted on even on the record that names no resource.
                Some(scope_type) => assert_eq!(
                    (
                        quota["QuotaContext"]["ContextScope"].as_str(),
                        quota["QuotaContext"]["ContextScopeType"].as_str(),
                    ),
                    (Some("RESOURCE"), Some(scope_type)),
                    "case {case}: expected the resource plane the quota is counted on, got \
                     {quota}"
                ),
                None => assert_eq!(
                    quota["QuotaContext"],
                    Value::Null,
                    "case {case}: a quota counted for the account publishes no context, got \
                     {quota}"
                ),
            }

            // The single read of the pair and the listing are one record, so a client that
            // resolves the code and one that enumerates the service read the same quota.
            let single = caller
                .ok(
                    "GetAWSDefaultServiceQuota",
                    json!({"ServiceCode": service_code, "QuotaCode": expected.quota_code}),
                )
                .await["Quota"]
                .clone();
            assert_eq!(
                &single, quota,
                "case {case}: the single read must return the record the listing carries, got \
                 {single}"
            );
        }
    }
}

/// RULE: the rows a service publishes are exactly the quotas whose published facts this
/// catalog can cite — each under a code AWS minted, none under a code of this emulator's
/// own, and no row the table above does not account for.
#[tokio::test]
async fn these_services_publish_exactly_their_sourced_rows_under_aws_minted_codes() {
    let engine = emulator();
    let caller = client(&engine, "ap-southeast-2");

    for service_code in SERVICE_CODES {
        let catalog = default_quotas_by_code(&caller, service_code).await;
        let expected: std::collections::BTreeSet<&str> = ROWS
            .iter()
            .filter(|row| row.service_code == *service_code)
            .map(|row| row.quota_code)
            .collect();
        let published: std::collections::BTreeSet<&str> =
            catalog.keys().map(String::as_str).collect();
        assert_eq!(
            published, expected,
            "case {service_code}: expected exactly the rows this catalog can cite"
        );
        for code in &published {
            assert!(
                is_aws_minted_shape(code),
                "case {service_code}/{code}: every row of this service is published under the \
                 code AWS mints for the quota"
            );
        }
    }
}
