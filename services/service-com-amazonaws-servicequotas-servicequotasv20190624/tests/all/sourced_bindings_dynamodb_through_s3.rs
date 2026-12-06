// SPDX-License-Identifier: CC0-1.0

//! A `QuotaCode` is the identity a client resolves a limit by, so the row a default-quota
//! catalog publishes under one carries the `QuotaName`, `Description`, `Value`, `Unit`,
//! `Adjustable`, `Period` and `UsageMetric` of the quota AWS publishes UNDER THAT CODE —
//! never a neighbouring quota's — and every code AWS publishes answers a row rather than
//! nothing.
//!
//! The rule is asserted here over the ten catalogs whose bindings this suite covers
//! (`dynamodb`, `ebs`, `ecr`, `elasticache`, `elasticfilesystem`, `elasticloadbalancing`,
//! `rds`, `redshift`, `route53resolver` and `s3`):
//!
//! * BINDING: each pinned code appears exactly once in its service's published catalog and
//!   reports its own quota's facts, through the listing and through the single default read
//!   alike.
//! * IDENTITY: across each of the ten catalogs, one code carries one quota and one quota is
//!   published under one code — so a plane whose code a sourced binding took answers that
//!   code no longer, and is published under the code AWS publishes it under or, where no
//!   source states which code that is, under no row at all.
//!
//! A row whose quota the recorded listing names but whose published SENTENCE no source
//! available here states is pinned on its published members alone
//! ([`WORDING_NOT_SOURCED`]): the catalog words such a row in its service's own voice, and a
//! test that re-read that choice back would assert nothing about AWS.
//!
//! The table spans the class rather than one recording's row: ten services; counted planes
//! beside per-API request rates, throughput rates and size planes; `None` beside `Bytes`,
//! `Kilobytes`, `Megabytes` and `Gigabytes` units; adjustable beside fixed rows; values from
//! 0 to 500 000; the one-second window beside the five-minute window a resource count is
//! published over, the one-hour window Amazon RDS publishes its counts over and rows with no
//! window at all; and rows with each `AWS/Usage` metric shape beside rows with none.
//!
//! SOURCE: AWS's published Service Quotas data for each of the ten service codes (what
//! `aws service-quotas list-aws-default-service-quotas --service-code <code>` reports) and
//! the recorded default-quota listing of each code for which `QuotaCode` names which quota,
//! as `src/state/quota_rows/<code>.rs` carries them.
//!
//! The harness (`client`, `emulator`, `default_quotas`, `resource_count`, `call_count`) is
//! the one `quota_workflow.rs` owns.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::quota_workflow::{
    call_count, client, default_quotas as defaults, emulator, resource_count, Metric,
};

/// The ten catalogs this suite covers.
const SERVICE_CODES: &[&str] = &[
    "dynamodb",
    "ebs",
    "ecr",
    "elasticache",
    "elasticfilesystem",
    "elasticloadbalancing",
    "rds",
    "redshift",
    "route53resolver",
    "s3",
];

/// One published row: the code, and every fact the service publishes under it.
struct Row {
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
    unit: &'static str,
    adjustable: bool,
    description: &'static str,
    /// `(PeriodValue, PeriodUnit)`, for a row published over a window.
    period: Option<(i32, &'static str)>,
    /// The `AWS/Usage` series the row is metered by, where it publishes one.
    metric: Option<Metric>,
}

/// The codes whose quota the recorded listing names — so the name, the limit, the unit, the
/// adjustability, the window and the metric below are published facts — but whose published
/// SENTENCE no source available here states: the catalog words those rows in their service's
/// own voice, which is a choice and not a published fact, so this suite pins the published
/// members of such a row and asserts nothing about its wording.
const WORDING_NOT_SOURCED: &[(&str, &str)] = &[("s3", "L-CD1053C4")];

/// Whether this row's `Description` is a published fact this suite may pin.
fn wording_is_sourced(row: &Row) -> bool {
    !WORDING_NOT_SOURCED.contains(&(row.service_code, row.quota_code))
}

/// The page of the Amazon DynamoDB Developer Guide a row of that service closes on.
macro_rules! dynamodb_guide {
    ($page:literal) => {
        concat!(
            "https://docs.aws.amazon.com/amazondynamodb/latest/developerguide/",
            $page
        )
    };
}

/// The rows this suite pins, service by service.
const ROWS: &[Row] = &[
    // dynamodb — the PROVISIONED table-level read plane under its own code, the incremental
    // export window published as a maximum and a minimum, the table plane of the Region
    // with its resource count, and the on-demand plane that took a vacated code.
    Row {
        service_code: "dynamodb",
        quota_code: "L-CF0CBE56",
        quota_name: "Table-level read throughput limit",
        value: 40_000.0,
        unit: "None",
        adjustable: true,
        description: concat!(
            "The maximum number of read throughput allocated for a table or global \
             secondary index. For more information, see ",
            dynamodb_guide!("Limits.html#default-limits-throughput-capacity-modes")
        ),
        period: None,
        metric: None,
    },
    Row {
        service_code: "dynamodb",
        quota_code: "L-6F30DCE1",
        quota_name: "Maximum Incremental Export period window",
        value: 24.0,
        unit: "None",
        adjustable: false,
        description: concat!(
            "The limit on the maximum export period (in hours) for an incremental export \
             request. For more information, see ",
            dynamodb_guide!("ServiceQuotas.html#limits-table-export")
        ),
        period: None,
        metric: None,
    },
    Row {
        service_code: "dynamodb",
        quota_code: "L-C2098644",
        quota_name: "Minimum Incremental Export period window",
        value: 15.0,
        unit: "None",
        adjustable: false,
        description: concat!(
            "The limit on the minimum export period (in minutes) for an incremental export \
             request. For more information, see ",
            dynamodb_guide!("ServiceQuotas.html#limits-table-export")
        ),
        period: None,
        metric: None,
    },
    Row {
        service_code: "dynamodb",
        quota_code: "L-F98FE922",
        quota_name: "Maximum number of tables",
        value: 2500.0,
        unit: "None",
        adjustable: true,
        description: concat!(
            "The maximum number of tables that can be created per region. For more \
             information, see ",
            dynamodb_guide!("ServiceQuotas.html#limits-tables")
        ),
        period: Some((5, "MINUTE")),
        metric: Some(resource_count("DynamoDB", "TableCount")),
    },
    // ebs — the aggregated volume-initialization RATE of the Region counted in the MiB/s its
    // own sentence names, the archive-restore and pending-snapshot planes, and the
    // storage-modification plane of one volume type.
    Row {
        service_code: "ebs",
        quota_code: "L-A37D9CF3",
        quota_name: "Provisioned Rate for Volume Initialization across concurrent volume \
                     creation requests per Region",
        value: 5000.0,
        unit: "None",
        adjustable: true,
        description: "The maximum aggregated Provisioned Rate for Volume Initialization, in \
                      MiB/s, that can be requested across concurrent volume creation \
                      requests in this Region.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "ebs",
        quota_code: "L-07399329",
        quota_name: "In-progress snapshot restores from archive per account",
        value: 5.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of in-progress snapshot restores from archive per \
                      account.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "ebs",
        quota_code: "L-94D7AB7D",
        quota_name: "StartSnapshot pending snapshots per account",
        value: 100.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of pending snapshots per account that can be created \
                      using the StartSnapshot API.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "ebs",
        quota_code: "L-5F80CA91",
        quota_name: "Storage modifications for Provisioned IOPS SSD (io1) volumes, in TiB",
        value: 500.0,
        unit: "None",
        adjustable: true,
        description: "The maximum aggregated amount of storage, in TiB, that can be requested \
                      in volume modifications across Provisioned IOPS SSD (io1) volumes in \
                      this Region.",
        period: None,
        metric: None,
    },
    // ecr — the two PULL-path rates under their own codes, each over the one-second window
    // and metered by its API's call count, the push-path layer check, and the
    // lifecycle-policy filter plane that took a vacated code.
    Row {
        service_code: "ecr",
        quota_code: "L-16E70933",
        quota_name: "Rate of BatchGetImage requests",
        value: 2000.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of BatchGetImage requests that you can make per \
                      second in the current Region. When an image is pulled, the \
                      BatchGetImage API is called once to retrieve the image manifest. If \
                      you request a quota increase for this API, review your \
                      GetDownloadUrlForLayer usage as well.",
        period: Some((1, "SECOND")),
        metric: Some(call_count("ECR", "BatchGetImage")),
    },
    Row {
        service_code: "ecr",
        quota_code: "L-A60A366D",
        quota_name: "Rate of GetDownloadUrlForLayer requests",
        value: 3000.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of GetDownloadUrlForLayer requests that you can make \
                      per second in the current Region. When an image is pulled, the \
                      GetDownloadUrlForLayer API is called once per image layer that is not \
                      already cached. If you request a quota increase for this API, review \
                      your BatchGetImage usage as well.",
        period: Some((1, "SECOND")),
        metric: Some(call_count("ECR", "GetDownloadUrlForLayer")),
    },
    Row {
        service_code: "ecr",
        quota_code: "L-B9173138",
        quota_name: "Rate of BatchCheckLayerAvailability requests",
        value: 1000.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of BatchCheckLayerAvailability requests that you can \
                      make per second in the current Region. When an image is pushed to a \
                      repository, each image layer is checked to verify if it has been \
                      uploaded before. If it has been uploaded, then the image layer is \
                      skipped.",
        period: Some((1, "SECOND")),
        metric: Some(call_count("ECR", "BatchCheckLayerAvailability")),
    },
    // elasticache — the node plane of one SHARD with no count of its own, the Memcached
    // per-cluster plane under the engine's own series, the serverless caches of the Region
    // under the cache series, and two rows AWS words its own way.
    Row {
        service_code: "elasticache",
        quota_code: "L-7D6587E6",
        quota_name: "Nodes per shard",
        value: 6.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of nodes in an individual shard (node group). One \
                      node is the read/write Primary. All other nodes are read-only Replicas.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "elasticache",
        quota_code: "L-8C334AD1",
        quota_name: "Nodes per cluster (Memcached)",
        value: 60.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of nodes in an individual Memcached cluster.",
        period: Some((5, "MINUTE")),
        metric: Some(resource_count("ElastiCache", "MemcachedNodesPerCluster")),
    },
    Row {
        service_code: "elasticache",
        quota_code: "L-BBCDAECC",
        quota_name: "Serverless Caches per Region",
        value: 40.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of serverless caches in a Region.",
        period: Some((5, "MINUTE")),
        metric: Some(resource_count("ElastiCache", "CachesPerRegion")),
    },
    Row {
        service_code: "elasticache",
        quota_code: "L-3F15A733",
        quota_name: "Parameter groups per Region",
        value: 300.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of parameters groups you can create in a Region.",
        period: Some((5, "MINUTE")),
        metric: Some(resource_count("ElastiCache", "ParameterGroup")),
    },
    Row {
        service_code: "elasticache",
        quota_code: "L-A87EE522",
        quota_name: "Subnets per subnet group",
        value: 20.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of subnets you can define for a subnet group.",
        period: Some((5, "MINUTE")),
        metric: Some(resource_count("ElastiCache", "SubnetsPerSubnetGroup")),
    },
    // elasticfilesystem — the NAME length measured in bytes, the mount targets of one VPC,
    // and the three planes whose sentence AWS words its own way.
    Row {
        service_code: "elasticfilesystem",
        quota_code: "L-207AE8E0",
        quota_name: "File system name length",
        value: 255.0,
        unit: "Bytes",
        adjustable: false,
        description: "The maximum length of a file system name",
        period: None,
        metric: None,
    },
    Row {
        service_code: "elasticfilesystem",
        quota_code: "L-7391004C",
        quota_name: "Mount targets per VPC",
        value: 1400.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of EFS mount targets allowed for each VPC",
        period: None,
        metric: None,
    },
    Row {
        service_code: "elasticfilesystem",
        quota_code: "L-336A920F",
        quota_name: "Rate of file system operations",
        value: 250_000.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of file system operations per second for all \
                      connected clients for a file system using General Purpose performance \
                      mode. Data or metadata read operations consume one file operation, and \
                      data or metadata write operations consume five file operations.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "elasticfilesystem",
        quota_code: "L-06519EB8",
        quota_name: "Throughput per NFS client",
        value: 1500.0,
        unit: "Megabytes",
        adjustable: false,
        description: "The maximum throughput that you can drive for each NFS client connected \
                      to an EFS file system",
        period: Some((1, "SECOND")),
        metric: None,
    },
    Row {
        service_code: "elasticfilesystem",
        quota_code: "L-FA0AAA42",
        quota_name: "Active users per NFS client",
        value: 65_536.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of active users that can have files open at the same \
                      time for each NFS client",
        period: None,
        metric: None,
    },
    // elasticloadbalancing — the Region's RESERVED Network Load Balancer capacity published
    // with nothing reserved, the Classic plane of the Region, the trust store's CA
    // certificates, and the per-Availability Zone target plane AWS words in lower case.
    Row {
        service_code: "elasticloadbalancing",
        quota_code: "L-723DCCB6",
        quota_name: "Reserved Network Load Balancer Capacity Units (LCU) per Region",
        value: 0.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of Reserved Network Load Balancer Capacity Units \
                      (LCU) per Region",
        period: None,
        metric: Some(resource_count(
            "Elastic Load Balancing",
            "ReservedNetworkLoadBalancerCapacityUnitsPerRegion",
        )),
    },
    Row {
        service_code: "elasticloadbalancing",
        quota_code: "L-E9E9831D",
        quota_name: "Classic Load Balancers per Region",
        value: 20.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of Classic Load Balancers per Region",
        period: Some((5, "MINUTE")),
        metric: Some(resource_count(
            "Elastic Load Balancing",
            "ClassicLoadBalancersPerRegion",
        )),
    },
    Row {
        service_code: "elasticloadbalancing",
        quota_code: "L-43FE5A42",
        quota_name: "CA certificates per trust store",
        value: 25.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of CA certificates per trust store",
        period: None,
        metric: None,
    },
    Row {
        service_code: "elasticloadbalancing",
        quota_code: "L-B211E961",
        quota_name: "Targets per Availability Zone per Network Load Balancer",
        value: 500.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of targets per availability zone per Network Load \
                      Balancer",
        period: None,
        metric: Some(resource_count(
            "Elastic Load Balancing",
            "TargetsPerAvailabilityZonePerNetworkLoadBalancer",
        )),
    },
    // rds — the PROXY plane of the account over this service's one-hour window, the reserved
    // instances under the series AWS publishes them as, and the three Data API planes.
    Row {
        service_code: "rds",
        quota_code: "L-D94C7EA3",
        quota_name: "Proxies",
        value: 20.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of proxies allowed in this account in the current \
                      AWS Region",
        period: Some((1, "HOUR")),
        metric: Some(resource_count("RDS", "Proxies")),
    },
    Row {
        service_code: "rds",
        quota_code: "L-78E853F4",
        quota_name: "Reserved DB instances",
        value: 40.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of reserved DB instances allowed in this account in \
                      the current AWS Region",
        period: Some((1, "HOUR")),
        metric: Some(resource_count("RDS", "ReservedDbInstances")),
    },
    Row {
        service_code: "rds",
        quota_code: "L-D87A28C7",
        quota_name: "Data API HTTP request body size",
        value: 4.0,
        unit: "Megabytes",
        adjustable: false,
        description: "The maximum size allowed for the HTTP request body.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "rds",
        quota_code: "L-E79969BF",
        quota_name: "Data API maximum concurrent requests",
        value: 500.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of Data API requests to an Aurora Serverless v1 DB \
                      cluster that use the same secret and can be processed at the same \
                      time. Additional requests are queued and processed as in-process \
                      requests complete.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "rds",
        quota_code: "L-BDB2F348",
        quota_name: "Data API maximum result set size",
        value: 1.0,
        unit: "Megabytes",
        adjustable: false,
        description: "The maximum size of the database result set that can be returned by \
                      the Data API.",
        period: None,
        metric: None,
    },
    // redshift — the RA3 node plane of a cluster, the WLM query slots the account's manual
    // queues share, the subnet groups of the account, and the string-value size measured in
    // kilobytes.
    Row {
        service_code: "redshift",
        quota_code: "L-93AC8AE6",
        quota_name: "RA3 nodes in a cluster",
        value: 128.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of RA3 nodes that you can allocate to a cluster.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "redshift",
        quota_code: "L-24D7B305",
        quota_name: "Concurrency level (query slots) for all user-defined manual WLM queues",
        value: 50.0,
        unit: "None",
        adjustable: false,
        description: "The maximum query slots for all user-defined queues defined by manual \
                      workload management.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "redshift",
        quota_code: "L-BE12F428",
        quota_name: "Subnet groups",
        value: 50.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of subnet groups for this account in the current AWS \
                      Region.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "redshift",
        quota_code: "L-D236BDB3",
        quota_name: "Allowed string value size per ION or JSON file when using AWS Glue Data \
                     Catalog",
        value: 16.0,
        unit: "Kilobytes",
        adjustable: true,
        description: "The maximum allowed size of a string value in an ION or JSON file when \
                      using an AWS Glue Data Catalog.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "redshift",
        quota_code: "L-21B48DE6",
        quota_name: "Stored procedures in a database",
        value: 10_000.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of stored procedures.",
        period: None,
        metric: None,
    },
    // route53resolver — the domain LISTS of the account beside the domains counted across
    // them, the rules of one DNS Firewall rule group, and the two rows whose sentence AWS
    // words its own way.
    Row {
        service_code: "route53resolver",
        quota_code: "L-9FA3C0A4",
        quota_name: "Domain lists per account",
        value: 1000.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of domain lists for an account.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "route53resolver",
        quota_code: "L-F763F4D9",
        quota_name: "Rules in a DNS Firewall rule group",
        value: 100.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of rules in a DNS Firewall rule group.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "route53resolver",
        quota_code: "L-740A4B31",
        quota_name: "Domains per account",
        value: 100_000.0,
        unit: "None",
        adjustable: true,
        description: "The maximum number of domains that you can specify across all of the \
                      domain lists for an account.",
        period: None,
        metric: None,
    },
    Row {
        service_code: "route53resolver",
        quota_code: "L-4A669CC0",
        quota_name: "Maximum number of resolver endpoints per AWS Region",
        value: 4.0,
        unit: "None",
        adjustable: true,
        description: "Resolver endpoints per AWS Region",
        period: None,
        metric: None,
    },
    Row {
        service_code: "route53resolver",
        quota_code: "L-F8A07EF1",
        quota_name: "DNS Firewall rule groups associations to a Route 53 Profile.",
        value: 5.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of DNS Firewall rule groups that can be associated \
                      to a Route 53 Profile.",
        period: None,
        metric: None,
    },
    // s3 — the PART plane of one multipart upload beside the minimum size of a part, the tag
    // plane of a resource, and the three planes whose sentence names the unit or the account
    // the plane is counted in.
    Row {
        service_code: "s3",
        quota_code: "L-DEBF781C",
        quota_name: "Parts",
        value: 10_000.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of Amazon S3 object parts per Multipart upload",
        period: None,
        metric: None,
    },
    Row {
        service_code: "s3",
        quota_code: "L-CD1053C4",
        quota_name: "Minimum part size",
        value: 5.0,
        unit: "Megabytes",
        adjustable: false,
        description: "The minimum size (in MB) of an Amazon S3 object part in a Multipart \
                      upload using the API. The last part uploaded can be less than the \
                      stated minimum",
        period: None,
        metric: None,
    },
    Row {
        service_code: "s3",
        quota_code: "L-6AF88990",
        quota_name: "Object tags",
        value: 10.0,
        unit: "None",
        adjustable: false,
        description: "The maximum number of tags you can assign to an Amazon S3 object",
        period: None,
        metric: None,
    },
    Row {
        service_code: "s3",
        quota_code: "L-9CD4D118",
        quota_name: "Object size (Console upload)",
        value: 160.0,
        unit: "Gigabytes",
        adjustable: false,
        description: "The maximum size (in GB) of an Amazon S3 object that you can upload \
                      using the console",
        period: None,
        metric: None,
    },
    Row {
        service_code: "s3",
        quota_code: "L-748707F3",
        quota_name: "Bucket policy",
        value: 20.0,
        unit: "Kilobytes",
        adjustable: false,
        description: "The maximum size (in KB) of a bucket policy for an Amazon S3 bucket",
        period: None,
        metric: None,
    },
    Row {
        service_code: "s3",
        quota_code: "L-775A314D",
        quota_name: "Directory buckets",
        value: 100.0,
        unit: "None",
        adjustable: true,
        description: "The number of Amazon S3 directory buckets that you can create in an \
                      account",
        period: None,
        metric: None,
    },
    Row {
        service_code: "s3",
        quota_code: "L-FAABEEBA",
        quota_name: "Access Points",
        value: 10_000.0,
        unit: "None",
        adjustable: true,
        description: "The number of Amazon S3 Access Points that you can create per region in \
                      an account",
        period: None,
        metric: None,
    },
];

/// The facts `record` reports, as one comparable value. `with_description` is false for a
/// row whose published sentence no source states, so the comparison covers the members that
/// ARE published rather than the wording this catalog chose.
fn facts(record: &Value, with_description: bool) -> Value {
    let mut facts = json!({
        "QuotaName": record["QuotaName"],
        "Value": record["Value"],
        "Unit": record["Unit"],
        "Adjustable": record["Adjustable"],
        "Period": record.get("Period").cloned().unwrap_or(Value::Null),
        "UsageMetric": record.get("UsageMetric").cloned().unwrap_or(Value::Null),
    });
    if with_description {
        facts["Description"] = record["Description"].clone();
    }
    facts
}

/// The facts a pinned row expects, in the same shape.
fn expected_facts(row: &Row) -> Value {
    let mut facts = json!({
        "QuotaName": row.quota_name,
        "Value": row.value,
        "Unit": row.unit,
        "Adjustable": row.adjustable,
        "Period": row.period.map_or(Value::Null, |(value, unit)| json!({
            "PeriodValue": value,
            "PeriodUnit": unit,
        })),
        "UsageMetric": row
            .metric
            .as_ref()
            .map_or(Value::Null, |metric| metric.published()),
    });
    if wording_is_sourced(row) {
        facts["Description"] = json!(row.description);
    }
    facts
}

/// Every row of one service's default catalog, indexed by its `QuotaCode`.
async fn catalog(
    caller: &crate::quota_workflow::Client,
    service_code: &str,
) -> BTreeMap<String, Value> {
    defaults(caller, service_code)
        .await
        .into_iter()
        .filter_map(|quota| Some((quota["QuotaCode"].as_str()?.to_string(), quota)))
        .collect()
}

/// A row published under a `QuotaCode` reports the facts of THAT code's quota, through the
/// listing and through the single default read alike.
#[tokio::test]
async fn a_sourced_code_reports_its_own_quotas_facts() {
    let engine = emulator();
    let caller = client(&engine, "us-west-2");

    let mut listings: BTreeMap<&str, BTreeMap<String, Value>> = BTreeMap::new();
    for service_code in SERVICE_CODES {
        listings.insert(service_code, catalog(&caller, service_code).await);
    }

    for row in ROWS {
        let case = format!("{}/{}", row.service_code, row.quota_code);
        let wanted = expected_facts(row);

        let listed = listings[row.service_code]
            .get(row.quota_code)
            .unwrap_or_else(|| panic!("case {case}: the published catalog must carry this code"));
        assert_eq!(
            facts(listed, wording_is_sourced(row)),
            wanted,
            "case {case} in ListAWSDefaultServiceQuotas: expected {wanted}, got {listed}"
        );

        let single = caller
            .ok(
                "GetAWSDefaultServiceQuota",
                json!({"ServiceCode": row.service_code, "QuotaCode": row.quota_code}),
            )
            .await["Quota"]
            .clone();
        assert_eq!(
            facts(&single, wording_is_sourced(row)),
            wanted,
            "case {case} in GetAWSDefaultServiceQuota: expected {wanted}, got {single}"
        );
    }
}

/// The table spans the class it asserts: ten services, several units, both adjustabilities,
/// every window shape and both metered and unmetered rows — so the rule cannot pass by
/// matching one recording's row shape.
#[test]
fn the_pinned_table_spans_the_class() {
    let services: BTreeSet<&str> = ROWS.iter().map(|row| row.service_code).collect();
    assert_eq!(
        services.len(),
        SERVICE_CODES.len(),
        "case services: expected a row from each covered catalog, got {services:?}"
    );

    let units: BTreeSet<&str> = ROWS.iter().map(|row| row.unit).collect();
    assert!(
        units.len() >= 5,
        "case units: expected rows measured in several units, got {units:?}"
    );

    let windows: BTreeSet<Option<&str>> = ROWS
        .iter()
        .map(|row| row.period.map(|(_, unit)| unit))
        .collect();
    assert!(
        windows.len() >= 4,
        "case windows: expected rows published over several windows and rows over none, got \
         {windows:?}"
    );

    let fixed = ROWS.iter().filter(|row| !row.adjustable).count();
    let metered = ROWS.iter().filter(|row| row.metric.is_some()).count();
    assert!(
        fixed >= 5 && fixed < ROWS.len(),
        "case adjustability: expected both adjustable and fixed rows, got {fixed} fixed of {}",
        ROWS.len()
    );
    assert!(
        metered >= 5 && metered < ROWS.len(),
        "case metering: expected both metered and unmetered rows, got {metered} metered of {}",
        ROWS.len()
    );
}

/// Across each covered catalog, one `QuotaCode` carries one quota and one quota is published
/// under one `QuotaCode` — so a plane whose code a sourced binding took answers that code no
/// longer, and no code resolves to nothing.
#[tokio::test]
async fn every_code_of_the_ten_catalogs_carries_exactly_one_quota() {
    let engine = emulator();
    let caller = client(&engine, "ap-south-1");

    for service_code in SERVICE_CODES {
        let rows = catalog(&caller, service_code).await;
        assert!(
            !rows.is_empty(),
            "case {service_code}: expected a published catalog, got none"
        );

        let mut by_name: BTreeMap<&str, &String> = BTreeMap::new();
        for (code, quota) in &rows {
            let name = quota["QuotaName"].as_str().unwrap_or_default();
            let case = format!("{service_code}/{code}");
            // A code AWS mints is `L-` and eight hex characters; a stand-in built from a
            // quota's own name is not one a client can have read out of AWS's catalog.
            assert!(
                code.len() == 10
                    && code.starts_with("L-")
                    && code[2..].chars().all(|char| char.is_ascii_hexdigit()),
                "case {case}: expected a code AWS mints, got {code:?}"
            );
            assert!(
                !name.is_empty(),
                "case {case}: expected the quota's own name, got {quota}"
            );
            if let Some(held) = by_name.insert(name, code) {
                panic!(
                    "case {service_code} {name:?}: one quota is published under one code, got \
                     both {held} and {code}"
                );
            }
        }
    }
}

/// A plane whose code a sourced binding took is published under THE CODE AWS PUBLISHES IT
/// UNDER, or — where no source states which code that is — under no row at all: it never
/// goes on answering the code it moved off, and it is never rebound to a vacated code,
/// because a code names one quota.
#[tokio::test]
async fn a_plane_a_sourced_binding_displaced_leaves_the_code_it_moved_off() {
    let engine = emulator();
    let caller = client(&engine, "eu-central-1");

    // `(ServiceCode, QuotaName, the code the plane moved OFF, the code AWS publishes it
    // under)`: the plane answers its own sourced code and nothing else.
    const DISPLACED: &[(&str, &str, &str, &str)] = &[
        (
            "ecr",
            "Rate of GetDownloadUrlForLayer requests",
            "L-CFEB8E8D",
            "L-A60A366D",
        ),
        (
            "elasticache",
            "Nodes per cluster (Memcached)",
            "L-3F15A733",
            "L-8C334AD1",
        ),
    ];
    // The planes no source here can cite a code for: published under NO row, rather than
    // under a neighbouring quota's code or under a code a sourced binding vacated.
    const UNCITED: &[(&str, &str)] = &[
        ("dynamodb", "Concurrent export jobs"),
        ("dynamodb", "Table-level read throughput limit (On-demand mode)"),
        ("ebs", "Rate of ModifyVolume requests"),
        ("ebs", "Rate of CompleteSnapshot requests"),
        ("ebs", "Rate of DescribeVolumes requests"),
        ("ebs", "Rate of LockSnapshot requests"),
        ("ecr", "Filters per lifecycle policy rule"),
        ("ecr", "Rate of DescribeImages requests"),
        ("elasticache", "Shards per cluster (cluster mode enabled)"),
        ("elasticfilesystem", "Security groups per mount target"),
        ("elasticfilesystem", "Rate of CreateMountTarget requests"),
        ("elasticloadbalancing", "Listeners per Network Load Balancer"),
        (
            "elasticloadbalancing",
            "Targets per Availability Zone per Gateway Load Balancer",
        ),
    ];

    let mut catalogs: BTreeMap<&str, BTreeMap<String, Value>> = BTreeMap::new();
    for service_code in SERVICE_CODES {
        catalogs.insert(service_code, catalog(&caller, service_code).await);
    }

    for (service_code, quota_name, vacated, published_under) in DISPLACED {
        let holders: Vec<&String> = catalogs[service_code]
            .iter()
            .filter(|(_, quota)| quota["QuotaName"].as_str() == Some(*quota_name))
            .map(|(code, _)| code)
            .collect();
        assert_eq!(
            holders.len(),
            1,
            "case {service_code} {quota_name:?}: expected the plane under exactly one code, got \
             {holders:?}"
        );
        assert_eq!(
            holders[0], published_under,
            "case {service_code} {quota_name:?}: expected the plane under {published_under}, the \
             code AWS publishes it under, got {:?}",
            holders[0]
        );
        assert!(
            holders[0] != vacated,
            "case {service_code} {quota_name:?}: the plane must not answer {vacated}, which now \
             names another quota"
        );
    }

    for (service_code, quota_name) in UNCITED {
        let holders: Vec<&String> = catalogs[service_code]
            .iter()
            .filter(|(_, quota)| quota["QuotaName"].as_str() == Some(*quota_name))
            .map(|(code, _)| code)
            .collect();
        assert!(
            holders.is_empty(),
            "case {service_code} {quota_name:?}: a plane with no code of its own is published \
             under no row, got {holders:?}"
        );
    }
}
