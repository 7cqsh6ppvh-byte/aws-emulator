// SPDX-License-Identifier: CC0-1.0

//! Which quota a `QuotaCode` resolves, and in whose words, for the six `ServiceCode`s whose
//! default-quota rows this change rebound and re-worded: `cassandra`, `cloudhsm`,
//! `cloudtrail`, `codeartifact`, `codedeploy` and `codepipeline`.
//!
//! THE RULE: a default-quota row is identified by the `QuotaCode` AWS mints for the quota,
//! and every member of that row — `QuotaName`, `Value`, `Unit`, `Adjustable`, `Period`,
//! `UsageMetric` and `Description` — is the one AWS publishes for THAT quota, in AWS's own
//! words. `QuotaCode` is the only key Service Quotas exposes, so a row that carries a
//! neighbouring quota's name, ceiling, unit, window or metric makes every client that
//! resolves a limit by code read the wrong limit, and a re-worded sentence shows a console
//! text AWS never returns.
//!
//! The table spans what the rule generalises over rather than one recorded response: six
//! services; counted planes, measured sizes (`Bytes`, `Megabytes`, `Gigabytes`) and spans
//! the row's own sentence names while its `Unit` states none; per-second rates that carry a
//! window and an `AWS/Usage` `CallCount` series beside rates that carry a window and no
//! series and rows published over no window at all; a resource count metered by an
//! `AWS/Usage` `ResourceCount` series; values from 1 to 50,000; adjustable rows beside
//! fixed ones; and both of the voices a service uses for one plane. Rows no report cited
//! (the Keyspaces UDT planes, the CloudHSM key and HSM planes, CloudTrail's import
//! throttles, CodeArtifact's domain plane, CodeDeploy's ECS listener plane and
//! CodePipeline's webhook plane) are pinned beside the rebound ones, so the rule is
//! asserted past the rows that motivated it.
//!
//! The second test asserts the per-service VOICE over every row of the six catalogs, and
//! the third that each catalog's codes are AWS-minted, unique and resolve one row each, so
//! neither rule hides on a row no table names.
//!
//! SOURCE for every expectation: AWS's published Service Quotas data for that service code
//! (what `aws service-quotas list-aws-default-service-quotas --service-code <code>`
//! reports), and the recorded `ListAWSDefaultServiceQuotas` response of that code for which
//! `QuotaCode` publishes which quota and for the text, window, metric, unit and
//! adjustability of the rows it states.
//!
//! The harness (`client`, `emulator`, `default_quotas`, `default_quotas_by_code`,
//! `codes_publishing`) and the `AWS/Usage` series constructors are the ones
//! `quota_workflow.rs` owns.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::quota_workflow::{
    call_count, client, codes_publishing, default_quotas, default_quotas_by_code, emulator,
    resource_count, Client, Metric,
};

/// The quotas-page reference Amazon Keyspaces ends the descriptions of its throughput rows
/// with.
const KEYSPACES_MORE_INFORMATION: &str =
    "For more information, see https://docs.aws.amazon.com/keyspaces/latest/devguide/quotas.html";

/// The same page, referred to for the DETAIL of a limit: the second voice Keyspaces points
/// a reader at it in.
const KEYSPACES_DETAILS: &str =
    "For details see https://docs.aws.amazon.com/keyspaces/latest/devguide/quotas.html";

/// The sentence CloudTrail publishes on every row of its per-API throttle class.
const CLOUDTRAIL_THROTTLE_DESCRIPTION: &str =
    "The maximum number of operation requests you can make per second without being throttled.";

/// The `ServiceCode`s whose whole catalogs the voice and identity tests walk.
const COVERED_SERVICES: &[&str] = &[
    "cassandra",
    "cloudhsm",
    "cloudtrail",
    "codeartifact",
    "codedeploy",
    "codepipeline",
];

/// One published default-quota row: the quota a code resolves and every member AWS
/// publishes for it.
struct Published {
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
    unit: &'static str,
    adjustable: bool,
    /// `(PeriodValue, PeriodUnit)` for a quota published over a window.
    period: Option<(i32, &'static str)>,
    /// The `AWS/Usage` series the quota is metered by, where AWS publishes one.
    metric: Option<Metric>,
    description: &'static str,
}

/// The rows this suite pins.
const PUBLISHED: &[Published] = &[
    // Amazon Keyspaces: the clustering-key and row sizes, which refer the reader to the
    // service's quotas page in its two voices; the import plane; the UDT-name length, which
    // is counted in CHARACTERS and so states no unit; and the change-data-capture write
    // ceiling, published outside the throughput class in a sentence of its own.
    Published {
        service_code: "cassandra",
        quota_code: "L-0659E12E",
        quota_name: "Max clustering key size",
        value: 850.0,
        unit: "Bytes",
        adjustable: false,
        period: None,
        metric: None,
        description: "The maximum combined size of all clustering columns. Up to 4 bytes of \
                      additional storage are added to the raw size of each clustering column \
                      for metadata. For more information, see \
                      https://docs.aws.amazon.com/keyspaces/latest/devguide/quotas.html",
    },
    Published {
        service_code: "cassandra",
        quota_code: "L-66AD5703",
        quota_name: "Max row size",
        value: 1.0,
        unit: "Megabytes",
        adjustable: false,
        period: None,
        metric: None,
        description: "The maximum size of a row, excluding static column data. For details \
                      see https://docs.aws.amazon.com/keyspaces/latest/devguide/quotas.html",
    },
    Published {
        service_code: "cassandra",
        quota_code: "L-66D0104D",
        quota_name: "Max S3 objects per import from Amazon S3",
        value: 50_000.0,
        unit: "None",
        adjustable: false,
        period: None,
        metric: None,
        description: "The maximum number of Amazon S3 objects per import operation.",
    },
    Published {
        service_code: "cassandra",
        quota_code: "L-964C49BD",
        quota_name: "Max UDT name length",
        value: 48.0,
        unit: "None",
        adjustable: true,
        period: None,
        metric: None,
        description: "The maximum number of characters in the UDT name.",
    },
    Published {
        service_code: "cassandra",
        quota_code: "L-6632AD49",
        quota_name: "Max write capacity for a table using change-data-capture (CDC)",
        value: 40_000.0,
        unit: "None",
        adjustable: true,
        period: None,
        metric: None,
        description: "The maximum write capacity for Amazon Keyspaces tables with CDC \
                      enabled. This default quota only applies to tables in provisioned \
                      read/write capacity mode.",
    },
    // A row no report cited, published in the throughput class's own voice.
    Published {
        service_code: "cassandra",
        quota_code: "L-17766544",
        quota_name: "Table-level read throughput quota",
        value: 40_000.0,
        unit: "None",
        adjustable: true,
        period: None,
        metric: None,
        description: "The maximum read throughput (RCUs & RRUs per second) that can be \
                      allocated to a table in the region. For more information, see \
                      https://docs.aws.amazon.com/keyspaces/latest/devguide/quotas.html",
    },
    // AWS CloudHSM: the two planes counted on the account's current Region — one of them
    // metered by its resource count — and the cluster's USER plane, whose sentence states
    // who can be created on a cluster rather than what the caller can create in one.
    Published {
        service_code: "cloudhsm",
        quota_code: "L-4B16B391",
        quota_name: "Clusters per AWS Region and AWS account",
        value: 4.0,
        unit: "None",
        adjustable: true,
        period: Some((5, "MINUTE")),
        metric: Some(resource_count("CloudHSM", "Cluster")),
        description: "The maximum number of clusters that you can create in this account in \
                      the current Region.",
    },
    Published {
        service_code: "cloudhsm",
        quota_code: "L-95BA35D1",
        quota_name: "HSMs per AWS Region and AWS account",
        value: 6.0,
        unit: "None",
        adjustable: true,
        period: None,
        metric: Some(resource_count("CloudHSM", "HSM")),
        description: "The maximum number of HSMs that you can create in this account in the \
                      current Region.",
    },
    Published {
        service_code: "cloudhsm",
        quota_code: "L-F847CBBF",
        quota_name: "Users per CloudHSM cluster",
        value: 1024.0,
        unit: "None",
        adjustable: false,
        period: None,
        metric: None,
        description: "The maximum number of users who can be created on a cluster in an \
                      account.",
    },
    // A cluster plane no report cited, which keeps the voice of what the CALLER creates.
    Published {
        service_code: "cloudhsm",
        quota_code: "L-36814031",
        quota_name: "Keys per CloudHSM cluster",
        value: 3300.0,
        unit: "None",
        adjustable: false,
        period: None,
        metric: None,
        description: "The maximum number of keys that you can create in a CloudHSM cluster.",
    },
    // AWS CloudTrail: the two per-API throttles published at ONE transaction per second,
    // each metering its own API's calls; the query-result size in megabytes; and the file
    // CloudTrail delivers to Amazon S3, whose sentence states how the events are packed.
    Published {
        service_code: "cloudtrail",
        quota_code: "L-2A4525B6",
        quota_name: "Transactions per second (TPS) for the PutEventSelectors API",
        value: 1.0,
        unit: "None",
        adjustable: false,
        period: Some((1, "SECOND")),
        metric: Some(call_count("CloudTrail", "PutEventSelectors")),
        description: CLOUDTRAIL_THROTTLE_DESCRIPTION,
    },
    Published {
        service_code: "cloudtrail",
        quota_code: "L-EA524270",
        quota_name: "Transactions per second (TPS) for the StartEventDataStoreIngestion API",
        value: 1.0,
        unit: "None",
        adjustable: false,
        period: Some((1, "SECOND")),
        metric: Some(call_count("CloudTrail", "StartEventDataStoreIngestion")),
        description: CLOUDTRAIL_THROTTLE_DESCRIPTION,
    },
    Published {
        service_code: "cloudtrail",
        quota_code: "L-3BB16389",
        quota_name: "Summarized query results size",
        value: 3.0,
        unit: "Megabytes",
        adjustable: false,
        period: None,
        metric: None,
        description: "The maximum size (in MB) of query results that can be summarized in a \
                      month",
    },
    Published {
        service_code: "cloudtrail",
        quota_code: "L-A0136C1A",
        quota_name: "CloudTrail file size sent to Amazon S3",
        value: 50.0,
        unit: "Megabytes",
        adjustable: false,
        period: None,
        metric: None,
        description: "For both management and data events, CloudTrail sends events to S3 in \
                      maximum 50 MB (compressed) ZIP files. If enabled on the trail, log \
                      delivery notifications are sent by Amazon SNS after CloudTrail sends \
                      ZIP files to S3.",
    },
    // A throttle no report cited, published at the ten per second the rest of the class
    // allows.
    Published {
        service_code: "cloudtrail",
        quota_code: "L-102075A9",
        quota_name: "Transactions per second (TPS) for the GetImport API",
        value: 10.0,
        unit: "None",
        adjustable: false,
        period: Some((1, "SECOND")),
        metric: Some(call_count("CloudTrail", "GetImport")),
        description: CLOUDTRAIL_THROTTLE_DESCRIPTION,
    },
    // AWS CodeArtifact: the rate ONE authentication token may be used at, the account's own
    // read and write rates — all published over a one-second window and metered by no
    // series — and the asset, package-version, upstream and repository planes.
    Published {
        service_code: "codeartifact",
        quota_code: "L-37894301",
        quota_name: "Requests per second using a single authentication token",
        value: 1200.0,
        unit: "None",
        adjustable: false,
        period: Some((1, "SECOND")),
        metric: None,
        description: "The maximum number of requests per second using a single \
                      authentication token.",
    },
    Published {
        service_code: "codeartifact",
        quota_code: "L-A649E766",
        quota_name: "Write requests per second from a single AWS account",
        value: 100.0,
        unit: "None",
        adjustable: true,
        period: Some((1, "SECOND")),
        metric: None,
        description: "The maximum number of write requests from one AWS account per second.",
    },
    Published {
        service_code: "codeartifact",
        quota_code: "L-F39CF68A",
        quota_name: "Read requests per second from a single AWS account",
        value: 800.0,
        unit: "None",
        adjustable: true,
        period: Some((1, "SECOND")),
        metric: None,
        description: "The maximum number of read requests from one AWS account per second.",
    },
    Published {
        service_code: "codeartifact",
        quota_code: "L-AA0DC56D",
        quota_name: "Asset file size",
        value: 5.0,
        unit: "Gigabytes",
        adjustable: true,
        period: None,
        metric: None,
        description: "The maximum file size per asset.",
    },
    Published {
        service_code: "codeartifact",
        quota_code: "L-5B2BD2E1",
        quota_name: "Assets per package version",
        value: 350.0,
        unit: "None",
        adjustable: false,
        period: None,
        metric: None,
        description: "The maximum number of assets per package version.",
    },
    Published {
        service_code: "codeartifact",
        quota_code: "L-D42B1EF2",
        quota_name: "Direct upstreams per repository",
        value: 10.0,
        unit: "None",
        adjustable: false,
        period: None,
        metric: None,
        description: "The maximum number of direct upstream repositories per repository.",
    },
    Published {
        service_code: "codeartifact",
        quota_code: "L-86608C96",
        quota_name: "Repositories per domain",
        value: 1000.0,
        unit: "None",
        adjustable: true,
        period: None,
        metric: None,
        description: "The maximum number of repositories that can be created per domain.",
    },
    // A plane no report cited, published in the same "can be created" voice.
    Published {
        service_code: "codeartifact",
        quota_code: "L-DD7208D3",
        quota_name: "Domains per AWS account",
        value: 10.0,
        unit: "None",
        adjustable: true,
        period: None,
        metric: None,
        description: "The maximum number of domains that can be created per AWS account.",
    },
    // AWS CodeDeploy: the blue/green termination wait — a span in MINUTES published as a
    // plain count — the account's instance ceiling, a deployment group's name length, the
    // instances one deployment may take in, the concurrency ceiling whose sentence states
    // what it prevents, and the traffic a Lambda deployment may shift, which is a SHARE.
    Published {
        service_code: "codedeploy",
        quota_code: "L-69184564",
        quota_name: "Minutes a blue/green deployment can wait after a successful deployment \
                     before terminating instances from the original deployment",
        value: 2800.0,
        unit: "None",
        adjustable: false,
        period: None,
        metric: None,
        description: "Maximum number of minutes a blue/green deployment can wait after a \
                      successful deployment before terminating instances from the original \
                      deployment",
    },
    Published {
        service_code: "codedeploy",
        quota_code: "L-464411D9",
        quota_name: "Number of instances used by concurrent deployments that are in progress \
                     per account",
        value: 1000.0,
        unit: "None",
        adjustable: true,
        period: None,
        metric: None,
        description: "Maximum number of instances that can be used by concurrent deployments \
                      that are in progress and associated with one account",
    },
    Published {
        service_code: "codedeploy",
        quota_code: "L-D4ED2A8C",
        quota_name: "Size of deployment group name",
        value: 100.0,
        unit: "None",
        adjustable: false,
        period: None,
        metric: None,
        description: "Maximum number of characters in a deployment group name",
    },
    Published {
        service_code: "codedeploy",
        quota_code: "L-6BCCFC85",
        quota_name: "Instances count per deployment",
        value: 2000.0,
        unit: "None",
        adjustable: true,
        period: None,
        metric: None,
        description: "Maximum number of instances in a single deployment",
    },
    Published {
        service_code: "codedeploy",
        quota_code: "L-A8B8B32B",
        quota_name: "Concurrent deployments per deployment group",
        value: 1.0,
        unit: "None",
        adjustable: false,
        period: None,
        metric: None,
        description: "Maximum number of concurrent deployments to a deployment group. This \
                      limit prevents concurrent deployments of the same application to the \
                      same deployment group.",
    },
    Published {
        service_code: "codedeploy",
        quota_code: "L-5FB5F09F",
        quota_name: "Traffic that can be shifted in one increment during an AWS Lambda \
                     deployment",
        value: 99.0,
        unit: "None",
        adjustable: false,
        period: None,
        metric: None,
        description: "Maximum percentage of traffic that can be shifted in one increment \
                      during an AWS Lambda deployment",
    },
    // A span this service publishes as a plain COUNT, its minutes named by the quota's own
    // text rather than by a measured `Unit`.
    Published {
        service_code: "codedeploy",
        quota_code: "L-86A1A2E1",
        quota_name: "Minutes a deployment lifecycle event can run",
        value: 60.0,
        unit: "None",
        adjustable: false,
        period: None,
        metric: None,
        description: "Maximum number of minutes a deployment lifecycle event can run",
    },
    // A plane no report cited, published in the service's count voice.
    Published {
        service_code: "codedeploy",
        quota_code: "L-C77AFF36",
        quota_name: "Number of listeners for a traffic route during an Amazon ECS deployment",
        value: 1.0,
        unit: "None",
        adjustable: false,
        period: None,
        metric: None,
        description: "Maximum number of listeners for a traffic route during an Amazon ECS \
                      deployment",
    },
    // AWS CodePipeline: the CodeBuild action timeout — a span in HOURS published as a plain
    // count, with the hours named in the row's own sentence — the pipeline-structure size,
    // and the stage and pipeline bounds, whose sentences carry a closing full stop on some
    // rows and not on others.
    Published {
        service_code: "codepipeline",
        quota_code: "L-F7192911",
        quota_name: "AWS CodeBuild action timeout",
        value: 36.0,
        unit: "None",
        adjustable: false,
        period: None,
        metric: None,
        description: "The length of time, in hours, before an AWS CodeBuild build action or \
                      test action times out",
    },
    Published {
        service_code: "codepipeline",
        quota_code: "L-1402209C",
        quota_name: "Total actions per pipeline",
        value: 1000.0,
        unit: "None",
        adjustable: false,
        period: None,
        metric: None,
        description: "The maximum number of actions allowed in a pipeline",
    },
    Published {
        service_code: "codepipeline",
        quota_code: "L-570F1605",
        quota_name: "Total actions per stage",
        value: 100.0,
        unit: "None",
        adjustable: false,
        period: None,
        metric: None,
        description: "The maximum number of actions allowed in a stage",
    },
    Published {
        service_code: "codepipeline",
        quota_code: "L-A0A99E23",
        quota_name: "Total stages per pipeline",
        value: 50.0,
        unit: "None",
        adjustable: false,
        period: None,
        metric: None,
        description: "The maximum number of stages allowed in a pipeline",
    },
    Published {
        service_code: "codepipeline",
        quota_code: "L-C57FFB43",
        quota_name: "Minimum actions",
        value: 1.0,
        unit: "None",
        adjustable: false,
        period: None,
        metric: None,
        description: "The minimum number of actions allowed in a stage",
    },
    Published {
        service_code: "codepipeline",
        quota_code: "L-2B3011E2",
        quota_name: "Total parallel actions per stage",
        value: 100.0,
        unit: "None",
        adjustable: false,
        period: None,
        metric: None,
        description: "The maximum number of parallel actions in a stage",
    },
    Published {
        service_code: "codepipeline",
        quota_code: "L-8DF1BAAD",
        quota_name: "Total sequential actions per stage",
        value: 100.0,
        unit: "None",
        adjustable: false,
        period: None,
        metric: None,
        description: "The maximum number of sequential actions in a stage",
    },
    Published {
        service_code: "codepipeline",
        quota_code: "L-78D200AD",
        quota_name: "Total pipelines",
        value: 1000.0,
        unit: "None",
        adjustable: true,
        period: None,
        metric: None,
        description: "The maximum number of pipelines per AWS Region in an AWS account.",
    },
    Published {
        service_code: "codepipeline",
        quota_code: "L-C5885C1C",
        quota_name: "Total pipelines with change detection set to periodically checking for \
                     source changes",
        value: 300.0,
        unit: "None",
        adjustable: false,
        period: None,
        metric: None,
        description: "The maximum number of pipelines per region with change detection set \
                      to periodically checking for source changes",
    },
    // A plane no report cited, which keeps the account-wide voice unchanged.
    Published {
        service_code: "codepipeline",
        quota_code: "L-FE939BB2",
        quota_name: "Total webhooks",
        value: 300.0,
        unit: "None",
        adjustable: true,
        period: None,
        metric: None,
        description: "The maximum number of webhooks per region in an AWS account",
    },
];

/// The published members of a row, as the wire reports them.
fn members(quota: &Value) -> Value {
    json!({
        "QuotaName": quota["QuotaName"],
        "Value": quota["Value"],
        "Unit": quota["Unit"],
        "Adjustable": quota["Adjustable"],
        "Period": quota["Period"],
        "UsageMetric": quota["UsageMetric"],
        "Description": quota["Description"],
    })
}

/// The members the table says AWS publishes for a row.
fn expected_members(row: &Published) -> Value {
    json!({
        "QuotaName": row.quota_name,
        "Value": row.value,
        "Unit": row.unit,
        "Adjustable": row.adjustable,
        "Period": row
            .period
            .map(|(value, unit)| json!({"PeriodValue": value, "PeriodUnit": unit}))
            .unwrap_or(Value::Null),
        "UsageMetric": row
            .metric
            .as_ref()
            .map(Metric::published)
            .unwrap_or(Value::Null),
        "Description": row.description,
    })
}

/// One `GetAWSDefaultServiceQuota` / `GetServiceQuota` read of a pair.
async fn read(caller: &Client, operation: &str, service_code: &str, quota_code: &str) -> Value {
    caller
        .ok(
            operation,
            json!({"ServiceCode": service_code, "QuotaCode": quota_code}),
        )
        .await["Quota"]
        .clone()
}

/// A `QuotaCode` resolves the quota AWS publishes under it, with that quota's own name,
/// ceiling, unit, adjustability, window, usage series and words — identically through the
/// listing, the single default read and the applied read — and that quota's name is
/// published under that ONE code.
#[tokio::test]
async fn a_quota_code_resolves_the_quota_aws_publishes_under_it() {
    let engine = emulator();
    let caller = client(&engine, "us-east-2");

    // One walk of each service's catalog, shared by every row of that service.
    let mut listings: BTreeMap<&str, BTreeMap<String, Value>> = BTreeMap::new();
    for row in PUBLISHED {
        if !listings.contains_key(row.service_code) {
            listings.insert(
                row.service_code,
                default_quotas_by_code(&caller, row.service_code).await,
            );
        }
        let case = format!("{}/{}", row.service_code, row.quota_code);
        let listing = &listings[row.service_code];
        let listed = listing.get(row.quota_code).unwrap_or_else(|| {
            panic!("case {case}: the service publishes a row under this code, got none")
        });
        let default_read = read(
            &caller,
            "GetAWSDefaultServiceQuota",
            row.service_code,
            row.quota_code,
        )
        .await;
        let applied = read(
            &caller,
            "GetServiceQuota",
            row.service_code,
            row.quota_code,
        )
        .await;

        let expected = expected_members(row);
        for (source, quota) in [
            ("listing", listed),
            ("default read", &default_read),
            ("applied read", &applied),
        ] {
            assert_eq!(
                members(quota),
                expected,
                "case {case}: the {source} must publish the quota AWS publishes under this \
                 code, expected {expected}, got {:?}",
                members(quota)
            );
        }

        let claimants = codes_publishing(listing, row.quota_name);
        assert_eq!(
            claimants,
            vec![row.quota_code],
            "case {case}: exactly one code publishes {:?}, got {claimants:?}",
            row.quota_name
        );
    }
}

/// The voice each of these services publishes its rows in, over EVERY row of the service
/// rather than over the codes a report named.
///
/// A `Description` is the text a console shows and a client asserts on, so the voice is a
/// published fact of the whole catalog: Keyspaces refers a throughput row to its quotas
/// page, CloudHSM states what can be created on a plane it provisions, CloudTrail publishes
/// one sentence for its whole throttle class and meters each row by its own API, CodeDeploy
/// states a limit as a count or as a percentage, and CodePipeline publishes a timeout as a
/// plain count whose own sentence names the span.
#[tokio::test]
async fn every_row_carries_its_service_published_voice() {
    let engine = emulator();
    let caller = client(&engine, "eu-west-3");

    for quota in default_quotas(&caller, "cassandra").await {
        let case = format!("cassandra/{}", quota["QuotaCode"]);
        let described = quota["Description"].as_str().unwrap_or_default();
        let name = quota["QuotaName"].as_str().unwrap_or_default();
        if !name.contains("throughput") {
            continue;
        }
        assert!(
            described.ends_with(KEYSPACES_MORE_INFORMATION)
                && (described.contains("RCUs & RRUs per second")
                    || described.contains("WCUs & WRUs per second")),
            "case {case}: a throughput row states both units per second and refers to the \
             service's quotas page, got {described:?}"
        );
    }
    // The row size is the one limit this service refers to that page for the DETAIL of.
    let keyspaces = default_quotas_by_code(&caller, "cassandra").await;
    let row_size = keyspaces["L-66AD5703"]["Description"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        row_size.ends_with(KEYSPACES_DETAILS),
        "case cassandra/L-66AD5703: expected the detail reference, got {row_size:?}"
    );

    for quota in default_quotas(&caller, "cloudhsm").await {
        let case = format!("cloudhsm/{}", quota["QuotaCode"]);
        let described = quota["Description"].as_str().unwrap_or_default();
        let name = quota["QuotaName"].as_str().unwrap_or_default();
        // The clusters, HSMs, keys and users of a plane are provisioned by the caller; a
        // password length and a client count are bounds on what is already there. A
        // provisioned plane states what can be CREATED on it, in either of the two voices
        // this service publishes that in.
        let provisioned = ["Clusters", "HSMs", "Keys", "Users"]
            .iter()
            .any(|plane| name.starts_with(plane));
        assert_eq!(
            described.contains("you can create") || described.contains("can be created"),
            provisioned,
            "case {case}: a provisioned plane states what can be created and a bound does \
             not, got {described:?}"
        );
        // The planes this service counts per Region are counted on the account's CURRENT
        // Region, whatever the name calls that plane.
        if name.ends_with("per AWS Region and AWS account") {
            assert!(
                described.ends_with("in this account in the current Region."),
                "case {case}: this plane is counted on the account's current Region, got \
                 {described:?}"
            );
        }
    }

    let mut throttles = 0_usize;
    for quota in default_quotas(&caller, "cloudtrail").await {
        let case = format!("cloudtrail/{}", quota["QuotaCode"]);
        let name = quota["QuotaName"].as_str().unwrap_or_default();
        let Some(api) = name
            .strip_prefix("Transactions per second (TPS) for the ")
            .and_then(|rest| rest.strip_suffix(" API"))
        else {
            continue;
        };
        throttles += 1;
        assert_eq!(
            (
                quota["UsageMetric"].clone(),
                quota["Period"].clone(),
                quota["Description"].clone(),
            ),
            (
                json!({
                    "MetricNamespace": "AWS/Usage",
                    "MetricName": "CallCount",
                    "MetricStatisticRecommendation": "Sum",
                    "MetricDimensions": {
                        "Service": "CloudTrail",
                        "Class": "None",
                        "Resource": api,
                        "Type": "API",
                    },
                }),
                json!({"PeriodValue": 1, "PeriodUnit": "SECOND"}),
                json!(CLOUDTRAIL_THROTTLE_DESCRIPTION),
            ),
            "case {case}: a throttle of {api} meters that API's calls over one second and \
             carries the class's one sentence, got {quota}"
        );
    }
    assert!(
        throttles > 50,
        "CloudTrail's catalog is dominated by per-API throttles, got {throttles}"
    );

    for quota in default_quotas(&caller, "codeartifact").await {
        let case = format!("codeartifact/{}", quota["QuotaCode"]);
        let name = quota["QuotaName"].as_str().unwrap_or_default();
        // The authorization-token rate is published with the sentence that counts the
        // tokens RETRIEVED rather than the calls made, which is the one the recorded
        // listing states for its code, so the class's voice is not asserted over it.
        if quota["QuotaCode"] == json!("L-0B362111") {
            continue;
        }
        let Some(api) = name.strip_suffix(" requests per second") else {
            continue;
        };
        assert_eq!(
            quota["Description"],
            json!(format!(
                "The maximum number of calls that can be made to {api} per second."
            )),
            "case {case}: a per-operation rate row states the calls that can be made to \
             {api}, got {quota}"
        );
    }

    for quota in default_quotas(&caller, "codedeploy").await {
        let case = format!("codedeploy/{}", quota["QuotaCode"]);
        let described = quota["Description"].as_str().unwrap_or_default();
        let name = quota["QuotaName"].as_str().unwrap_or_default();
        assert!(
            described.starts_with("Maximum number of ")
                || described.starts_with("Maximum percentage of "),
            "case {case}: this service states every limit as a count or as a percentage, got \
             {described:?}"
        );
        // A span is published as a count too: the minutes or hours it allows are named by
        // the quota's own text, so no row of that class states a measured unit. The one
        // span this service MEASURES is the lifecycle-event completion timeout, which the
        // recorded listing publishes in SECONDS.
        if name.starts_with("Minutes ") || name.starts_with("Hours ") {
            assert_eq!(
                quota["Unit"],
                json!("None"),
                "case {case}: a span names its unit in its own text and publishes none of \
                 its own, got {quota}"
            );
        }
        if name.starts_with("Seconds ") {
            assert_eq!(
                quota["Unit"],
                json!("Seconds"),
                "case {case}: the span this service measures publishes the unit it is \
                 measured in, got {quota}"
            );
        }
    }

    for quota in default_quotas(&caller, "codepipeline").await {
        let case = format!("codepipeline/{}", quota["QuotaCode"]);
        let described = quota["Description"].as_str().unwrap_or_default();
        let name = quota["QuotaName"].as_str().unwrap_or_default();
        // A timeout is published as a plain count: the span it allows is named in the row's
        // own sentence — in whichever unit that action's timeout is counted in — so no row
        // of the class states a measured unit.
        if name.contains("timeout") {
            let names_its_span = ["hours", "minutes", "days"]
                .iter()
                .any(|span| described.contains(span));
            assert_eq!(
                (quota["Unit"].clone(), names_its_span),
                (json!("None"), true),
                "case {case}: a timeout names its span in its own sentence and publishes no \
                 measured unit, got {quota}"
            );
        }
        if !described.contains(" allowed in a ") {
            continue;
        }
        // Whether the sentence closes with a full stop is a published fact of the row, so
        // the plane is read off the end of it either way.
        let sentence = described.trim_end_matches('.');
        assert!(
            ["stage", "pipeline", "condition"]
                .iter()
                .any(|plane| sentence.ends_with(plane)),
            "case {case}: a row of this class names the plane it is allowed in, got \
             {described:?}"
        );
    }
}

/// Over the WHOLE catalog of each covered service: every row is published under a code AWS
/// minted, a code resolves exactly one row, no two rows of one service share a name, every
/// row carries a sentence, and the row the listing reports is the row the single read
/// returns.
#[tokio::test]
async fn every_row_of_a_covered_catalog_is_one_aws_minted_code() {
    let engine = emulator();
    let caller = client(&engine, "ap-south-1");

    let mut rows = 0_usize;
    for service_code in COVERED_SERVICES {
        let listing = default_quotas_by_code(&caller, service_code).await;
        for (code, quota) in &listing {
            let case = format!("{service_code}/{code}");
            assert!(
                code.strip_prefix("L-").is_some_and(|digits| digits.len() == 8
                    && digits.chars().all(|digit| digit.is_ascii_hexdigit())),
                "case {case}: a row is published under a code AWS minted, got {quota}"
            );
            let name = quota["QuotaName"].as_str().unwrap_or_default();
            let claimants = codes_publishing(&listing, name);
            assert_eq!(
                claimants.len(),
                1,
                "case {case}: a quota name identifies one quota of a service, got \
                 {claimants:?} for {name:?}"
            );
            assert!(
                quota["Description"].as_str().is_some_and(|text| !text.is_empty()),
                "case {case}: every published row carries the quota's sentence, got {quota}"
            );
            let read = read(&caller, "GetAWSDefaultServiceQuota", service_code, code).await;
            assert_eq!(
                &read, quota,
                "case {case}: the single read must return the row the listing reported, got \
                 {read}"
            );
            rows += 1;
        }
    }

    assert!(
        rows > PUBLISHED.len(),
        "case catalog: the rules must be asserted over the whole catalog of each covered \
         service, got {rows} rows"
    );
}
