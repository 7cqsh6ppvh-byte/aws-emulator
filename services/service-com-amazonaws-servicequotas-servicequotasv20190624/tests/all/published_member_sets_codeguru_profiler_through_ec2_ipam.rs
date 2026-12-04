// SPDX-License-Identifier: CC0-1.0

//! The WHOLE MEMBER SET a published default-quota row carries, for the ten service codes
//! between `codeguru-profiler` and `ec2-ipam`, over the wire.
//!
//! THE RULE: for a given `ServiceCode`, `ListAWSDefaultServiceQuotas` reports every
//! published `(ServiceCode, QuotaCode)` row, and each row carries the FULL member set the
//! service publishes under that code — the `Description` wherever AWS publishes a sentence
//! for the quota, and the `Period`, `UsageMetric` and `QuotaContext` wherever the quota is
//! rate-, usage- or resource-scoped — never a row stripped to its name and value. A client
//! that renders a catalog, resolves a quota to its CloudWatch usage series or reads the
//! resource scope a quota applies at has to find those members on the row; a row that
//! drops one makes a published fact look nonexistent.
//!
//! The table below spans the class rather than one recorded row: rows differ in
//! `ServiceCode` (ten of them), in `Unit` (`Gigabits`, `Gigabytes` and the unitless
//! `None`), in the magnitude of the published value (from 1 to 25 000 000), in
//! adjustability, in whether a sentence is published for the quota at all, in whether the
//! quota publishes a RATE window or the window of a usage metric, in whether it is metered
//! by an `AWS/Usage` series, and in whether it is counted on a RESOURCE plane or
//! account-wide.
//!
//! SOURCE for every expectation: the recorded `ListAWSDefaultServiceQuotas` response of
//! each of these service codes — AWS's published default-quota data for the code (what
//! `aws service-quotas list-aws-default-service-quotas --service-code <code>` reports), the
//! same source `src/state/quota_rows/` carries. A row whose own sentence that data does not
//! state publishes none, which is what `description: None` pins: the catalog does not word
//! one here.
//!
//! The harness (`client`, `emulator`, `default_quotas_by_code`, `resource_count`, `Metric`)
//! is the one `quota_workflow.rs` owns, so this suite keeps no second copy of it.

use serde_json::{json, Value};

use crate::quota_workflow::{
    client, default_quotas_by_code, emulator, resource_count, Client, Metric,
};

/// One published row and the whole member set it carries.
struct Row {
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
    unit: &'static str,
    adjustable: bool,
    /// The sentence AWS publishes for the quota, or `None` for a quota whose own published
    /// sentence this catalog cannot cite.
    description: Option<&'static str>,
    /// The window AWS publishes the quota over — `(PeriodValue, PeriodUnit)`.
    period: Option<(i64, &'static str)>,
    /// The `AWS/Usage` series the quota's usage is read from.
    metric: Option<Metric>,
    /// The resource type the quota's per-resource plane applies to, for a quota AWS
    /// publishes as a quota OF A RESOURCE.
    context_scope_type: Option<&'static str>,
}

/// A countable, adjustable, per-region row with no window, no usage metric and no resource
/// plane: the shape most of these published quotas have.
const fn row(
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
) -> Row {
    Row {
        service_code,
        quota_code,
        quota_name,
        value,
        unit: "None",
        adjustable: true,
        description: None,
        period: None,
        metric: None,
        context_scope_type: None,
    }
}

impl Row {
    /// AWS publishes this quota as NOT adjustable.
    const fn fixed(mut self) -> Self {
        self.adjustable = false;
        self
    }

    /// The `Unit` AWS reports for a measured quota.
    const fn unit(mut self, unit: &'static str) -> Self {
        self.unit = unit;
        self
    }

    /// The sentence AWS publishes for this quota.
    const fn describe(mut self, description: &'static str) -> Self {
        self.description = Some(description);
        self
    }

    /// The window AWS publishes this quota over.
    const fn period(mut self, value: i64, unit: &'static str) -> Self {
        self.period = Some((value, unit));
        self
    }

    /// The `AWS/Usage` series this quota's usage is read from, and the five-minute window
    /// those resource counts are published over.
    const fn metered(mut self, metric: Metric) -> Self {
        self.metric = Some(metric);
        self.period = Some((5, "MINUTE"));
        self
    }

    /// The resource type this quota's per-resource plane applies to.
    const fn on_resource(mut self, context_scope_type: &'static str) -> Self {
        self.context_scope_type = Some(context_scope_type);
        self
    }
}

/// The resource type Aurora DSQL's per-cluster quotas are counted on.
const DSQL_CLUSTER: &str = "AWS::DSQL::Cluster";

/// The table this suite pins: every row these ten service codes publish, with the member
/// set published under each code.
const ROWS: &[Row] = &[
    // CodeGuru Profiler: one plane, whose published name carries its own closing full stop
    // while its sentence words the same plane with a comma.
    row(
        "codeguru-profiler",
        "L-DA8D4E8D",
        "Number of profiling groups per account and region.",
        500.0,
    )
    .describe("The maximum number of profiling groups per account, per region."),
    // Data Exchange: three described rows — one of them a job concurrency published as NOT
    // adjustable — beside two whose own sentences this catalog cannot cite.
    row(
        "dataexchange",
        "L-F1756D86",
        "Concurrent in progress jobs to create data grants",
        5.0,
    )
    .fixed()
    .describe(
        "The maximum number of concurrently running jobs (i.e jobs IN_PROGRESS) to create \
         data grants.",
    ),
    row(
        "dataexchange",
        "L-70B0F91E",
        "Revisions per Amazon S3 data access data set",
        5.0,
    )
    .describe(
        "The maximum number of revisions that a single Amazon S3 data access data set can \
         contain.",
    ),
    row(
        "dataexchange",
        "L-916D9CEE",
        "Revisions per addRevisions change set",
        5.0,
    )
    .fixed()
    .describe(
        "The maximum number of revisions that can be published to a product in a single \
         AWS Marketplace Catalog API ChangeSet of type addRevisions.",
    ),
    row("dataexchange", "L-D05CF9CD", "Products per data set", 100.0),
    row(
        "dataexchange",
        "L-D470FF0C",
        "AWS Lake Formation data permission assets per revision",
        20.0,
    ),
    // Data Pipeline: the two UTF-8 byte-size planes of one class, each worded with that
    // class's sentence around its own part of a definition, and the retry and scheduling
    // floors whose own sentences this catalog cannot cite.
    row(
        "datapipeline",
        "L-F1DEF7D4",
        "Number of UTF8 bytes per field",
        10_240.0,
    )
    .fixed()
    .describe("The maximum number of UTF8 bytes per field."),
    row(
        "datapipeline",
        "L-064F8D6F",
        "Number of UTF8 bytes per field name or identifier",
        256.0,
    )
    .fixed()
    .describe("The maximum number of UTF8 bytes per field name or identifier."),
    row(
        "datapipeline",
        "L-38666D85",
        "Number of active instances per object",
        5.0,
    )
    .describe("The maximum number of active instances per object."),
    row(
        "datapipeline",
        "L-FB27F190",
        "Minimum delay between retry attempts in minutes",
        2.0,
    )
    .fixed(),
    row(
        "datapipeline",
        "L-6F30EEA5",
        "Retries of a pipeline activity per task",
        5.0,
    )
    .fixed(),
    row(
        "datapipeline",
        "L-8BA2F77F",
        "Minimum scheduling interval in minutes",
        15.0,
    )
    .fixed(),
    // DataSync: a RATE measured in gigabits over a one-second window, beside two plain
    // counts — one of them the largest value in this table.
    row("datasync", "L-1FEC79AD", "Throughput per task", 10.0)
        .unit("Gigabits")
        .period(1, "SECOND")
        .describe("The maximum throughput per task."),
    row("datasync", "L-74E04279", "Tasks", 100.0).describe(
        "The maximum number of tasks that you can create in this account in the current \
         Region.",
    ),
    row("datasync", "L-DF42D66D", "Files per task", 25_000_000.0)
        .describe("The maximum number of files per task."),
    // Device Farm: a size measured in gigabytes, a described concurrency plane, and the
    // remote-access planes whose own sentences this catalog cannot cite.
    row("devicefarm", "L-89F640E1", "Uploaded file size", 4.0)
        .unit("Gigabytes")
        .fixed()
        .describe("The maximum size of a file to be uploaded."),
    row(
        "devicefarm",
        "L-681D859E",
        "Concurrency for automation tests on metered devices",
        5.0,
    )
    .describe("The maximum number of concurrent metered devices running automation tests."),
    row(
        "devicefarm",
        "L-4FE0AE8D",
        "Test run timeout per device in minutes",
        150.0,
    )
    .fixed(),
    row(
        "devicefarm",
        "L-BEA71E6C",
        "Remote access session length in minutes",
        150.0,
    )
    .fixed(),
    row(
        "devicefarm",
        "L-F73D98D4",
        "Concurrency for remote access on metered devices",
        2.0,
    ),
    // Application Discovery Service: the longest published sentence in this table, which
    // states what a client can do on reaching the quota, beside the agent-fleet planes.
    row("discovery", "L-E92F1B88", "Imported servers per account", 10_000.0)
        .describe("The maximum number of imported servers per account."),
    row("discovery", "L-F2981287", "Applications per account", 1_000.0)
        .fixed()
        .describe(
            "The maximum number of applications per account. If you reach this quota, and \
             want to import new applications, you can delete existing applications in the \
             Migration Hub console or by using the DeleteApplications API action.",
        ),
    row(
        "discovery",
        "L-AD9963F2",
        "Active agents sending data to the service",
        1_000.0,
    )
    .fixed(),
    row(
        "discovery",
        "L-5BC4442B",
        "Inactive agents heartbeating but not collecting data",
        10_000.0,
    )
    .fixed(),
    row("discovery", "L-B88D303A", "Servers per application", 400.0).fixed(),
    // Data Lifecycle Manager: two counted planes, each worded with its own sentence.
    row("dlm", "L-5407D8DA", "Policies per Region", 100.0)
        .describe("The maximum number of policies per Region."),
    row("dlm", "L-DCA05F2F", "Target accounts per sharing rule", 50.0)
        .describe("The maximum number of target accounts per sharing rule."),
    // Elastic Disaster Recovery, the one service here that publishes each quota's sentence
    // as the quota's NAME, verbatim — capitalisation included.
    row("drs", "L-D88FAC3A", "Concurrent jobs in progress", 20.0)
        .fixed()
        .describe("Concurrent jobs in progress"),
    row(
        "drs",
        "L-E28BE5E0",
        "Max Total source servers Per AWS Account",
        4_000.0,
    )
    .describe("Max Total source servers Per AWS Account"),
    row(
        "drs",
        "L-C1D14A2B",
        "Max Total replicating source servers Per AWS Account",
        300.0,
    )
    .fixed()
    .describe("Max Total replicating source servers Per AWS Account"),
    row("drs", "L-05AFA8C6", "Max source servers in all Jobs", 500.0)
        .fixed()
        .describe("Max source servers in all Jobs"),
    row(
        "drs",
        "L-4B0323BD",
        "Max number of source networks per AWS account",
        100.0,
    )
    .describe("Max number of source networks per AWS account"),
    row(
        "drs",
        "L-1F3FAE4D",
        "Max number of launch configuration templates per AWS account",
        1.0,
    )
    .fixed()
    .describe("Max number of launch configuration templates per AWS account"),
    // Aurora DSQL: the metered rows of this table — two counted on ONE cluster, each with
    // its own `AWS/Usage` series and the resource plane it applies at, and the
    // multi-Region cluster count of the account, metered but counted account-wide.
    row("dsql", "L-AA07A0EE", "Connections per cluster", 10_000.0)
        .metered(resource_count("AuroraDSQL", "ClusterConnectionCount"))
        .on_resource(DSQL_CLUSTER)
        .describe(
            "The maximum number of active connections per cluster that you can have in \
             this account in the current Region.",
        ),
    row("dsql", "L-9A50E9F1", "Cluster size", 10_000.0)
        .unit("Gigabytes")
        .metered(resource_count("AuroraDSQL", "ClusterStorageSize"))
        .on_resource(DSQL_CLUSTER)
        .describe(
            "The maximum capacity (in GB) for an Aurora DSQL cluster. This quota applies \
             to both single-Region and multi-Region clusters.",
        ),
    row("dsql", "L-DCF93F11", "Multi-Region clusters", 5.0)
        .metered(resource_count("AuroraDSQL", "MultiRegionClusterCount")),
    // IP Address Manager: the two described planes of the IPv4 space and the pool nesting
    // depth, beside the CIDR, pool and block-size planes a client sizing IPAM reads.
    row("ec2-ipam", "L-E9C7F47C", "Max IPv4 Contig Blocks", 2.0).describe(
        "The maximum number of IPv4 contiguous blocks that you can allocate in this \
         region.",
    ),
    row("ec2-ipam", "L-047C0565", "IPAM pool depth", 10.0)
        .describe("The maximum depth of pools in IPAM."),
    row("ec2-ipam", "L-0BC051D6", "CIDRs per IPAM pool", 50.0),
    row("ec2-ipam", "L-7319AFC3", "Pools per IPAM scope", 50.0),
    row("ec2-ipam", "L-9661390E", "Max IPv4 Contig Block Size", 28.0).fixed(),
    row("ec2-ipam", "L-67900804", "Max IPv6 Contig Block Size", 52.0).fixed(),
];

/// The member set `row` publishes, as the wire renders it.
fn published(row: &Row) -> Value {
    json!({
        "QuotaCode": row.quota_code,
        "QuotaName": row.quota_name,
        "Value": row.value,
        "Unit": row.unit,
        "Adjustable": row.adjustable,
        "GlobalQuota": false,
        "Description": match row.description {
            Some(text) => json!(text),
            None => Value::Null,
        },
        "Period": match row.period {
            Some((value, unit)) => json!({"PeriodValue": value, "PeriodUnit": unit}),
            None => Value::Null,
        },
        "UsageMetric": match &row.metric {
            Some(metric) => metric.published(),
            None => Value::Null,
        },
        "QuotaContext": match row.context_scope_type {
            // A quota AWS publishes as a quota OF A RESOURCE reports the resource plane it
            // is counted on even on the record that names no resource, and an increase may
            // be asked for at either level.
            Some(scope_type) => json!({
                "ContextScope": "RESOURCE",
                "ContextScopeType": scope_type,
                "AdjustableAtLevel": "ALL",
            }),
            None => Value::Null,
        },
    })
}

/// The same member set, read off a served row.
fn served(quota: &Value) -> Value {
    json!({
        "QuotaCode": quota["QuotaCode"],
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

/// The row `quota_code` is published under, from the catalog of its service.
async fn published_row(caller: &Client, row: &Row) -> Value {
    let catalog = default_quotas_by_code(caller, row.service_code).await;
    catalog
        .get(row.quota_code)
        .unwrap_or_else(|| {
            panic!(
                "case {}/{}: expected the service to publish this quota, got the codes {:?}",
                row.service_code,
                row.quota_code,
                catalog.keys().collect::<Vec<_>>()
            )
        })
        .clone()
}

/// Every row of the table is published by its service, carrying the whole member set
/// published under its code — the sentence, the window, the usage series and the resource
/// plane included.
#[tokio::test]
async fn a_published_row_carries_the_whole_member_set_of_its_code() {
    let engine = emulator();
    let caller = client(&engine, "eu-central-1");

    for row in ROWS {
        let case = format!("{}/{}", row.service_code, row.quota_code);
        let quota = published_row(&caller, row).await;
        assert_eq!(
            served(&quota),
            published(row),
            "case {case}: expected the whole member set AWS publishes under this code, got \
             {quota}"
        );
    }
}

/// The single default read reports exactly the listed row, and the applied read reports the
/// same catalog members over it: a client that resolves one code sees what the enumeration
/// showed it.
#[tokio::test]
async fn the_single_reads_report_the_members_the_listing_published() {
    let engine = emulator();
    let caller = client(&engine, "us-east-2");

    for row in ROWS {
        let case = format!("{}/{}", row.service_code, row.quota_code);
        let pair = json!({"ServiceCode": row.service_code, "QuotaCode": row.quota_code});
        let listed = published_row(&caller, row).await;

        let default = caller.ok("GetAWSDefaultServiceQuota", pair.clone()).await["Quota"].clone();
        assert_eq!(
            default, listed,
            "case {case}: the single default read must report the listed row, got {default}"
        );

        let applied = caller.ok("GetServiceQuota", pair).await["Quota"].clone();
        for member in [
            "QuotaName",
            "Unit",
            "Adjustable",
            "Description",
            "Period",
            "UsageMetric",
        ] {
            assert_eq!(
                applied[member], listed[member],
                "case {case}: the applied read must report the catalog's {member}, got {applied}"
            );
        }
    }
}

/// Both halves of the rule are exercised by the table, and the described rows are a real
/// majority of it: a table that happened to pin only undescribed rows would make the
/// `Description` half of this suite vacuous.
#[test]
fn the_table_spans_the_member_sets_the_rule_is_about() {
    let described = ROWS.iter().filter(|row| row.description.is_some()).count();
    let metered = ROWS.iter().filter(|row| row.metric.is_some()).count();
    let windowed = ROWS.iter().filter(|row| row.period.is_some()).count();
    let on_resource = ROWS
        .iter()
        .filter(|row| row.context_scope_type.is_some())
        .count();
    let fixed = ROWS.iter().filter(|row| !row.adjustable).count();
    let measured = ROWS.iter().filter(|row| row.unit != "None").count();

    assert!(
        described >= 25 && described < ROWS.len(),
        "case table: expected described rows beside undescribed ones, got {described} of {}",
        ROWS.len()
    );
    assert!(
        metered >= 3 && windowed > metered && on_resource >= 2,
        "case table: expected metered rows, a rate window beside them and rows counted per \
         resource, got {metered}, {windowed} and {on_resource}"
    );
    assert!(
        fixed > 5 && measured >= 3,
        "case table: expected fixed and measured rows in the table, got {fixed} and {measured}"
    );
}
