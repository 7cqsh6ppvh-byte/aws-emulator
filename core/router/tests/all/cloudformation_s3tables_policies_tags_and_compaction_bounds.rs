// SPDX-License-Identifier: CC0-1.0

//! What a CloudFormation stack that declares the Amazon S3 Tables resource types really
//! leaves behind in that service, and what it publishes back about it: the two RESOURCE
//! POLICY types, the tags the stack propagates to the resources it creates, and the numeric
//! bound the table type's schema states for its compaction target file size.
//!
//! The rules under test, each asserted over a table of inputs:
//!
//! 1. **A resource type whose resource is the POLICY of another resource is identified by
//!    that resource, so its physical resource id — what `Ref` resolves to — is the parent's
//!    own handle, and the policy the declaration carries is really attached in the owning
//!    service.** `AWS::S3Tables::TableBucketPolicy` is the document on the table bucket its
//!    `TableBucketARN` names and `AWS::S3Tables::TablePolicy` the document on the table its
//!    `TableARN` names, so each `Ref` is that ARN and each document is what
//!    `GetTableBucketPolicy`/`GetTablePolicy` then answer — and a stack's own deletion takes
//!    the policy away again.
//! 2. **CloudFormation propagates a stack operation's `Tags` to every resource it creates
//!    whose owning create takes a tag set, and records the three tags that name the stack and
//!    the resource's place in it on every such resource whose owning service takes a key in
//!    AWS's reserved namespace on the in-process provisioning path — Amazon S3 Tables does.**
//!    So `ListTagsForResource` on the table bucket and on the table a stack created answers
//!    with the stack's tags, the declaration's own, and `aws:cloudformation:stack-name`,
//!    `aws:cloudformation:stack-id` and `aws:cloudformation:logical-id`, and with no other key
//!    of that namespace.
//! 3. **A number outside the closed range a resource type's registry schema states for a
//!    property is refused by the pre-deployment validation, which deploys nothing and records
//!    the schema validator's own sentence at that property's path.** The
//!    `AWS::S3Tables::Table` schema bounds a `Compaction`'s `TargetFileSizeMB` in the window
//!    Amazon S3 Tables publishes for a compaction target file size (64 to 512 MB), while that
//!    service's own API types the member as any positive integer — so a declaration outside
//!    the window never reaches a create at all.
//!
//! Two crates have to agree for any of it to hold (CloudFormation makes the calls, S3 Tables
//! serves them), so the suite lives here rather than in either one.
//!
//! Every expected value is computed here from what the row declares or read back out of the
//! OWNING service's own record, never out of the answer being checked.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The XML element readers this crate writes ONCE (`tests/all/query_wire.rs`).
use super::query_wire::{block_of, blocks_of, elements, opt_element, outputs_of};
// The router, the two wire callers and the table bucket ARN form the sibling S3 Tables
// provisioning suites already write: every suite here drives the SAME emulator through the
// same calls and computes a handle the same way.
use super::cloudformation_provisions_s3tables_table_buckets::{
    build_router, cloudformation, label, s3tables, table_bucket_arn,
};

/// How long a poll waits for a stack to reach a terminal status, and for the resources a
/// deleted stack held to be gone from their owning service. The create's clock-owed span
/// falls due one transition delay after the call that opened it; the bound is generous enough
/// that a loaded machine never reads a state that is merely not due yet.
const TERMINAL_WAIT: Duration = Duration::from_secs(20);

/// How often those polls ask, which is how a client watches a stack.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The statuses a `CreateStack` can settle at, as `StackStatus` spells them.
const TERMINAL_STATUSES: &[&str] = &[
    "CREATE_COMPLETE",
    "CREATE_FAILED",
    "ROLLBACK_COMPLETE",
    "ROLLBACK_FAILED",
];

/// The logical ids every template here gives the five resources it may declare.
const BUCKET: &str = "TableBucket";
const BUCKET_POLICY: &str = "TableBucketPolicy";
const NAMESPACE: &str = "Namespace";
const TABLE: &str = "Table";
const TABLE_POLICY: &str = "TablePolicy";

/// The namespace and the table name every template here declares.
const NAMESPACE_NAME: &str = "analytics";
const TABLE_NAME: &str = "orders";

/// The one open table format `AWS::S3Tables::Table` and `CreateTable$format` admit
/// (`OpenTableFormat`, whose only value is `ICEBERG`).
const TABLE_FORMAT: &str = "ICEBERG";

/// The window Amazon S3 Tables publishes for a compaction target file size ("minimum value:
/// 64 MB, maximum value: 512 MB"), which is the closed range the `AWS::S3Tables::Table`
/// schema states for its `Compaction`'s `TargetFileSizeMB`. Written here so the rows below and
/// the expected sentences cannot disagree about it.
const TARGET_FILE_SIZE_MIN_MB: i64 = 64;
const TARGET_FILE_SIZE_MAX_MB: i64 = 512;

/// AWS's reserved tag-key namespace, which is the prefix of the three records CloudFormation
/// keeps about a resource it provisioned.
const RESERVED_TAG_PREFIX: &str = "aws:";

/// The three tags CloudFormation records on a resource it provisioned: the stack's name, the
/// stack's id and the resource's logical id in that stack.
const STACK_NAME_TAG: &str = "aws:cloudformation:stack-name";
const STACK_ID_TAG: &str = "aws:cloudformation:stack-id";
const LOGICAL_ID_TAG: &str = "aws:cloudformation:logical-id";

/// The members a validation result is recorded on a stack operation's events as
/// (`DescribeEvents`: `ValidationName`, `ValidationStatus`, `ValidationFailureMode`,
/// `ValidationStatusReason`, `ValidationPath`), and the values a property validation that
/// FAILED the operation carries for the first three.
const PROPERTY_VALIDATION: &str = "PROPERTY_VALIDATION";
const VALIDATION_FAILED: &str = "FAILED";
const VALIDATION_HANDLED_BY_FAILING: &str = "FAIL";

/// A policy document, as a template may state one: either the document itself or its text.
/// Both are what reaches Amazon S3 Tables as the `resourcePolicy` its puts take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layout {
    /// Declared as a JSON object in the template.
    Document,
    /// Declared as the TEXT of one.
    Text,
}

/// One policy document a row attaches, written with no one-value list: the layout an attached
/// document is reported in collapses such a list to its string form, so a document that states
/// none reads back as the same JSON it was declared as.
fn allow_document(action: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "AWS": "arn:aws:iam::000000000000:role/analytics" },
            "Action": action,
            "Resource": "*",
        }],
    })
}

/// The same with two statements, one of them a `Deny`.
fn mixed_document() -> Value {
    json!({
        "Version": "2012-10-17",
        "Id": "s3tables-stack-policy",
        "Statement": [
            {
                "Effect": "Allow",
                "Principal": "*",
                "Action": ["s3tables:GetTable", "s3tables:GetTableData"],
                "Resource": "*",
            },
            {
                "Effect": "Deny",
                "Principal": "*",
                "Action": "s3tables:DeleteTable",
                "Resource": "*",
            },
        ],
    })
}

/// A declared `ResourcePolicy` as the row's layout states it.
fn declared_policy(document: &Value, layout: Layout) -> Value {
    match layout {
        Layout::Document => document.clone(),
        Layout::Text => Value::String(document.to_string()),
    }
}

/// One row of the policy table: which policy types the template declares, the document each
/// carries and the layout it is declared in.
struct PolicyRow {
    case: &'static str,
    /// The Region the row deploys in, which the bucket and the table ARNs carry.
    region: &'static str,
    /// The stack's name, and the table bucket's.
    stack: &'static str,
    bucket: &'static str,
    /// The document the table BUCKET's policy carries, and the layout it is declared in;
    /// `None` for a row that declares no bucket policy.
    bucket_policy: Option<(Value, Layout)>,
    /// The same for the TABLE's own policy.
    table_policy: Option<(Value, Layout)>,
}

fn policy_rows() -> Vec<PolicyRow> {
    vec![
        PolicyRow {
            case: "both policy types, each declared as a document",
            region: "us-east-1",
            stack: "s3tables-policies-both",
            bucket: "s3tables-policies-both",
            bucket_policy: Some((allow_document("s3tables:GetTableBucket"), Layout::Document)),
            table_policy: Some((allow_document("s3tables:GetTable"), Layout::Document)),
        },
        PolicyRow {
            case: "both policy types, each declared as the TEXT of one",
            region: "eu-west-1",
            stack: "s3tables-policies-text",
            bucket: "s3tables-policies-text",
            bucket_policy: Some((mixed_document(), Layout::Text)),
            table_policy: Some((mixed_document(), Layout::Text)),
        },
        PolicyRow {
            case: "only the table bucket's policy",
            region: "us-west-2",
            stack: "s3tables-policies-bucket",
            bucket: "s3tables-policies-bucket",
            bucket_policy: Some((mixed_document(), Layout::Document)),
            table_policy: None,
        },
        PolicyRow {
            case: "only the table's own policy",
            region: "ap-south-1",
            stack: "s3tables-policies-table",
            bucket: "s3tables-policies-table",
            bucket_policy: None,
            table_policy: Some((allow_document("s3tables:GetTableData"), Layout::Text)),
        },
    ]
}

/// The template one policy row deploys: the bucket, the namespace in it, the table in that,
/// the policies the row declares, and an output per handle the stack publishes.
fn policy_template(row: &PolicyRow) -> String {
    let mut resources = serde_json::Map::new();
    resources.insert(
        BUCKET.to_string(),
        json!({
            "Type": "AWS::S3Tables::TableBucket",
            "Properties": { "TableBucketName": row.bucket },
        }),
    );
    resources.insert(
        NAMESPACE.to_string(),
        json!({
            "Type": "AWS::S3Tables::Namespace",
            "Properties": {
                "TableBucketARN": { "Fn::GetAtt": [BUCKET, "TableBucketARN"] },
                "Namespace": NAMESPACE_NAME,
            },
        }),
    );
    resources.insert(
        TABLE.to_string(),
        json!({
            "Type": "AWS::S3Tables::Table",
            "DependsOn": NAMESPACE,
            "Properties": {
                "TableBucketARN": { "Fn::GetAtt": [BUCKET, "TableBucketARN"] },
                "Namespace": NAMESPACE_NAME,
                "TableName": TABLE_NAME,
                "OpenTableFormat": TABLE_FORMAT,
                "WithoutMetadata": "Yes",
            },
        }),
    );
    let mut outputs = serde_json::Map::new();
    outputs.insert(
        "BucketRef".to_string(),
        json!({ "Value": { "Ref": BUCKET } }),
    );
    outputs.insert(
        "BucketArn".to_string(),
        json!({ "Value": { "Fn::GetAtt": [BUCKET, "TableBucketARN"] } }),
    );
    outputs.insert(
        "NamespaceRef".to_string(),
        json!({ "Value": { "Ref": NAMESPACE } }),
    );
    outputs.insert("TableRef".to_string(), json!({ "Value": { "Ref": TABLE } }));
    outputs.insert(
        "TableArn".to_string(),
        json!({ "Value": { "Fn::GetAtt": [TABLE, "TableARN"] } }),
    );
    if let Some((document, layout)) = &row.bucket_policy {
        resources.insert(
            BUCKET_POLICY.to_string(),
            json!({
                "Type": "AWS::S3Tables::TableBucketPolicy",
                "Properties": {
                    "TableBucketARN": { "Fn::GetAtt": [BUCKET, "TableBucketARN"] },
                    "ResourcePolicy": declared_policy(document, *layout),
                },
            }),
        );
        outputs.insert(
            "BucketPolicyRef".to_string(),
            json!({ "Value": { "Ref": BUCKET_POLICY } }),
        );
    }
    if let Some((document, layout)) = &row.table_policy {
        resources.insert(
            TABLE_POLICY.to_string(),
            json!({
                "Type": "AWS::S3Tables::TablePolicy",
                "Properties": {
                    "TableARN": { "Fn::GetAtt": [TABLE, "TableARN"] },
                    "ResourcePolicy": declared_policy(document, *layout),
                },
            }),
        );
        outputs.insert(
            "TablePolicyRef".to_string(),
            json!({ "Value": { "Ref": TABLE_POLICY } }),
        );
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "an S3 Tables estate with the resource policies on it",
        "Resources": Value::Object(resources),
        "Outputs": Value::Object(outputs),
    })
    .to_string()
}

#[tokio::test]
async fn a_stack_attaches_each_s3tables_resource_policy_and_publishes_its_parent_handle() {
    for row in policy_rows() {
        let case = row.case;
        // A router of its own per row: what each case is about is its own stack.
        let router = build_router();
        let template = policy_template(&row);
        created(&router, case, row.region, row.stack, &template, &[]).await;
        let (status, described) = settled_stack(&router, case, row.region, row.stack).await;
        assert_eq!(
            status, "CREATE_COMPLETE",
            "case {case:?}: the stack must complete, got {status:?} ({described})"
        );

        // Every declared output carries a value, and each is the handle the rule says it is:
        // the parent's own ARN for either policy resource.
        let bucket_arn = table_bucket_arn(row.region, row.bucket);
        let table_arn = table_arn_of(&router, case, row.region, &bucket_arn).await;
        let mut expected: BTreeMap<String, String> = BTreeMap::new();
        expected.insert("BucketRef".to_string(), bucket_arn.clone());
        expected.insert("BucketArn".to_string(), bucket_arn.clone());
        expected.insert(
            "NamespaceRef".to_string(),
            format!("{bucket_arn}|{NAMESPACE_NAME}"),
        );
        expected.insert("TableRef".to_string(), table_arn.clone());
        expected.insert("TableArn".to_string(), table_arn.clone());
        if row.bucket_policy.is_some() {
            expected.insert("BucketPolicyRef".to_string(), bucket_arn.clone());
        }
        if row.table_policy.is_some() {
            expected.insert("TablePolicyRef".to_string(), table_arn.clone());
        }
        let published = outputs_of(&described);
        assert_eq!(
            published, expected,
            "case {case:?}: expected the outputs {expected:?}, got {published:?} ({described})"
        );
        // A row whose value could not be resolved would be reported with its key alone, which
        // the map above cannot tell from an output the stack does not have.
        let keys = elements(&described, "OutputKey").len();
        assert_eq!(
            keys,
            expected.len(),
            "case {case:?}: expected {} output rows each carrying a value, got {keys} keys and \
             {} values",
            expected.len(),
            published.len()
        );

        // The documents really landed in Amazon S3 Tables, each on the resource its
        // declaration named — and a resource the stack declared no policy for carries none.
        let read_bucket = get_bucket_policy(&router, row.region, &bucket_arn).await;
        match &row.bucket_policy {
            Some((document, _)) => assert_attached(case, "the table bucket", &read_bucket, document),
            None => assert_eq!(
                read_bucket.0, 404,
                "case {case:?}: a bucket the stack gave no policy must carry none, got {:?}",
                read_bucket.1
            ),
        }
        let read_table =
            get_table_policy(&router, row.region, &bucket_arn, NAMESPACE_NAME, TABLE_NAME).await;
        match &row.table_policy {
            Some((document, _)) => assert_attached(case, "the table", &read_table, document),
            None => assert_eq!(
                read_table.0, 404,
                "case {case:?}: a table the stack gave no policy must carry none, got {:?}",
                read_table.1
            ),
        }

        // The stack's own deletion takes each policy away with the resource it was on.
        let (code, deleted) = cloudformation(
            &router,
            row.region,
            "DeleteStack",
            &[("StackName", row.stack)],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: DeleteStack must answer 200, got {code} with body {deleted}"
        );
        let deadline = Instant::now() + TERMINAL_WAIT;
        loop {
            let (status, _) = get_bucket_policy(&router, row.region, &bucket_arn).await;
            let (table_status, _) =
                get_table_policy(&router, row.region, &bucket_arn, NAMESPACE_NAME, TABLE_NAME)
                    .await;
            if status == 404 && table_status == 404 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected both policies to be gone within {TERMINAL_WAIT:?}, the \
                 bucket's read answers {status} and the table's {table_status}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}

/// One row of the tag table: the tags the stack operation carries and the ones the table
/// bucket's own declaration asks for.
struct TagRow {
    case: &'static str,
    region: &'static str,
    stack: &'static str,
    bucket: &'static str,
    /// The stack-level `Tags` of the `CreateStack` call.
    stack_tags: &'static [(&'static str, &'static str)],
    /// The `Tags` the table bucket's declaration states, which that type publishes.
    declared: &'static [(&'static str, &'static str)],
}

fn tag_rows() -> Vec<TagRow> {
    vec![
        TagRow {
            case: "a stack with no tags of its own",
            region: "us-east-1",
            stack: "s3tables-tags-none",
            bucket: "s3tables-tags-none",
            stack_tags: &[],
            declared: &[],
        },
        TagRow {
            case: "one stack tag, propagated to every taggable resource",
            region: "us-east-1",
            stack: "s3tables-tags-one",
            bucket: "s3tables-tags-one",
            stack_tags: &[("owner", "analytics")],
            declared: &[],
        },
        TagRow {
            case: "several stack tags beside the bucket's own declared ones",
            region: "eu-west-1",
            stack: "s3tables-tags-many",
            bucket: "s3tables-tags-many",
            stack_tags: &[("owner", "analytics"), ("tier", "prod"), ("cost-center", "17")],
            declared: &[("purpose", "lake")],
        },
    ]
}

/// The template one tag row deploys: the bucket with the row's declared tags, the namespace
/// and the table.
fn tag_template(row: &TagRow) -> String {
    let declared: Vec<Value> = row
        .declared
        .iter()
        .map(|(key, value)| json!({ "Key": key, "Value": value }))
        .collect();
    let mut bucket_properties = serde_json::Map::new();
    bucket_properties.insert(
        "TableBucketName".to_string(),
        Value::String(row.bucket.to_string()),
    );
    if !declared.is_empty() {
        bucket_properties.insert("Tags".to_string(), Value::Array(declared));
    }
    json!({
        "Resources": {
            BUCKET: {
                "Type": "AWS::S3Tables::TableBucket",
                "Properties": Value::Object(bucket_properties),
            },
            NAMESPACE: {
                "Type": "AWS::S3Tables::Namespace",
                "Properties": {
                    "TableBucketARN": { "Fn::GetAtt": [BUCKET, "TableBucketARN"] },
                    "Namespace": NAMESPACE_NAME,
                },
            },
            TABLE: {
                "Type": "AWS::S3Tables::Table",
                "DependsOn": NAMESPACE,
                "Properties": {
                    "TableBucketARN": { "Fn::GetAtt": [BUCKET, "TableBucketARN"] },
                    "Namespace": NAMESPACE_NAME,
                    "TableName": TABLE_NAME,
                    "OpenTableFormat": TABLE_FORMAT,
                    "WithoutMetadata": "Yes",
                },
            },
        },
        "Outputs": {
            "BucketArn": { "Value": { "Fn::GetAtt": [BUCKET, "TableBucketARN"] } },
            "TableArn": { "Value": { "Fn::GetAtt": [TABLE, "TableARN"] } },
        },
    })
    .to_string()
}

#[tokio::test]
async fn a_stack_propagates_its_own_tags_to_the_table_bucket_and_the_table() {
    for row in tag_rows() {
        let case = row.case;
        let router = build_router();
        let template = tag_template(&row);
        let tags: Vec<(String, String)> = row
            .stack_tags
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();
        created(&router, case, row.region, row.stack, &template, &tags).await;
        let (status, described) = settled_stack(&router, case, row.region, row.stack).await;
        assert_eq!(
            status, "CREATE_COMPLETE",
            "case {case:?}: the stack must complete, got {status:?} ({described})"
        );

        let bucket_arn = table_bucket_arn(row.region, row.bucket);
        let table_arn = table_arn_of(&router, case, row.region, &bucket_arn).await;
        let stack_id = opt_element(&described, "StackId").unwrap_or_else(|| {
            panic!("case {case:?}: expected the stack's own id, got {described}")
        });

        // The bucket carries the tags its declaration asked for and the ones the stack
        // propagated; the table, which declares none, carries the propagated ones. Both carry
        // the three records CloudFormation keeps about a resource it provisioned, which is
        // what a client that found the resource from the SERVICE side reads the owning stack
        // out of.
        let mut on_the_bucket: BTreeMap<String, String> = row
            .declared
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();
        let propagated: BTreeMap<String, String> = tags.iter().cloned().collect();
        on_the_bucket.extend(propagated.clone());
        for (resource, arn, logical_id, mut expected) in [
            ("the table bucket", bucket_arn.as_str(), BUCKET, on_the_bucket),
            ("the table", table_arn.as_str(), TABLE, propagated),
        ] {
            expected.insert(STACK_NAME_TAG.to_string(), row.stack.to_string());
            expected.insert(STACK_ID_TAG.to_string(), stack_id.clone());
            expected.insert(LOGICAL_ID_TAG.to_string(), logical_id.to_string());
            let (code, listed) = s3tables(
                &router,
                row.region,
                "GET",
                &format!("/tag/{}", label(arn)),
                None,
            )
            .await;
            assert_eq!(
                code, 200,
                "case {case:?}: ListTagsForResource on {resource} must answer 200, got {code} \
                 with {listed}"
            );
            let held: BTreeMap<String, String> = listed
                .get("tags")
                .and_then(Value::as_object)
                .map(|tags| {
                    tags.iter()
                        .map(|(key, value)| {
                            (key.clone(), value.as_str().unwrap_or_default().to_string())
                        })
                        .collect()
                })
                .unwrap_or_default();
            assert_eq!(
                held, expected,
                "case {case:?}: expected {resource} to carry {expected:?}, got {held:?}"
            );
            // The only keys of the reserved namespace are the three records: the namespace is
            // CloudFormation's and the owning service's, not a place a propagated tag set
            // reaches.
            let reserved: Vec<&str> = held
                .keys()
                .map(String::as_str)
                .filter(|key| key.starts_with(RESERVED_TAG_PREFIX))
                .collect();
            assert_eq!(
                reserved,
                vec![LOGICAL_ID_TAG, STACK_ID_TAG, STACK_NAME_TAG],
                "case {case:?}: expected {resource} to carry the three records of the reserved \
                 namespace and nothing else from it, got {held:?}"
            );
        }
    }
}

/// One row of the compaction table: the `TargetFileSizeMB` the table declares, and the bound
/// it breaks where it is outside the published window.
struct CompactionRow {
    case: &'static str,
    stack: &'static str,
    bucket: &'static str,
    /// The declared size, as the template states it: a number, or the TEXT of one — which is
    /// how a value that travelled through a template parameter reaches the property.
    declared: Value,
    /// The bound the declaration breaks, or `None` for a size the window admits.
    broken: Option<Bound>,
}

/// Which end of the closed range a declaration broke.
#[derive(Clone, Copy, Debug)]
enum Bound {
    Minimum,
    Maximum,
}

fn compaction_rows() -> Vec<CompactionRow> {
    vec![
        CompactionRow {
            case: "the smallest size the window admits",
            stack: "s3tables-compaction-floor",
            bucket: "s3tables-compaction-floor",
            declared: json!(TARGET_FILE_SIZE_MIN_MB),
            broken: None,
        },
        CompactionRow {
            case: "the largest size the window admits",
            stack: "s3tables-compaction-ceiling",
            bucket: "s3tables-compaction-ceiling",
            declared: json!(TARGET_FILE_SIZE_MAX_MB),
            broken: None,
        },
        CompactionRow {
            case: "a size inside the window, stated as text",
            stack: "s3tables-compaction-inside",
            bucket: "s3tables-compaction-inside",
            declared: json!("128"),
            broken: None,
        },
        CompactionRow {
            case: "one below the floor",
            stack: "s3tables-compaction-below",
            bucket: "s3tables-compaction-below",
            declared: json!(TARGET_FILE_SIZE_MIN_MB - 1),
            broken: Some(Bound::Minimum),
        },
        CompactionRow {
            case: "far below the floor",
            stack: "s3tables-compaction-far-below",
            bucket: "s3tables-compaction-far-below",
            declared: json!(1),
            broken: Some(Bound::Minimum),
        },
        CompactionRow {
            case: "one above the ceiling",
            stack: "s3tables-compaction-above",
            bucket: "s3tables-compaction-above",
            declared: json!(TARGET_FILE_SIZE_MAX_MB + 1),
            broken: Some(Bound::Maximum),
        },
        CompactionRow {
            case: "above the ceiling, stated as text",
            stack: "s3tables-compaction-above-text",
            bucket: "s3tables-compaction-above-text",
            declared: json!("4096"),
            broken: Some(Bound::Maximum),
        },
    ]
}

/// The template one compaction row deploys: the estate, with the row's `Compaction` on the
/// table.
fn compaction_template(row: &CompactionRow) -> String {
    json!({
        "Resources": {
            BUCKET: {
                "Type": "AWS::S3Tables::TableBucket",
                "Properties": { "TableBucketName": row.bucket },
            },
            NAMESPACE: {
                "Type": "AWS::S3Tables::Namespace",
                "Properties": {
                    "TableBucketARN": { "Fn::GetAtt": [BUCKET, "TableBucketARN"] },
                    "Namespace": NAMESPACE_NAME,
                },
            },
            TABLE: {
                "Type": "AWS::S3Tables::Table",
                "DependsOn": NAMESPACE,
                "Properties": {
                    "TableBucketARN": { "Fn::GetAtt": [BUCKET, "TableBucketARN"] },
                    "Namespace": NAMESPACE_NAME,
                    "TableName": TABLE_NAME,
                    "OpenTableFormat": TABLE_FORMAT,
                    "WithoutMetadata": "Yes",
                    "Compaction": {
                        "Status": "Enabled",
                        "TargetFileSizeMB": row.declared.clone(),
                    },
                },
            },
        },
        "Outputs": {
            "TableArn": { "Value": { "Fn::GetAtt": [TABLE, "TableARN"] } },
        },
    })
    .to_string()
}

/// The sentence the schema validator states for a number outside the bound its property's
/// schema states, at that member's own pointer into the resource's property document.
fn broken_bound_reason(declared: &Value, broken: Bound) -> String {
    let value = match declared {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    match broken {
        Bound::Minimum => format!(
            "#/Compaction/TargetFileSizeMB: {value} is not greater or equal to \
             {TARGET_FILE_SIZE_MIN_MB}"
        ),
        Bound::Maximum => format!(
            "#/Compaction/TargetFileSizeMB: {value} is not less or equal to \
             {TARGET_FILE_SIZE_MAX_MB}"
        ),
    }
}

#[tokio::test]
async fn a_compaction_target_file_size_outside_the_published_window_deploys_nothing() {
    const REGION: &str = "us-east-1";
    for row in compaction_rows() {
        let case = row.case;
        let router = build_router();
        let template = compaction_template(&row);
        created(&router, case, REGION, row.stack, &template, &[]).await;
        let (status, described) = settled_stack(&router, case, REGION, row.stack).await;
        let expected_status = match row.broken {
            Some(_) => "ROLLBACK_COMPLETE",
            None => "CREATE_COMPLETE",
        };
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected the stack to settle {expected_status}, got {status:?} \
             ({described})"
        );

        // The DETAIL of a refusal: the validation result on the operation's own events, with
        // the schema validator's sentence at the judged member's path.
        let results = validation_results(&router, case, REGION, row.stack).await;
        let expected_results: Vec<(String, String, String, String, String, String)> = row
            .broken
            .map(|broken| {
                vec![(
                    TABLE.to_string(),
                    PROPERTY_VALIDATION.to_string(),
                    VALIDATION_FAILED.to_string(),
                    VALIDATION_HANDLED_BY_FAILING.to_string(),
                    broken_bound_reason(&row.declared, broken),
                    format!("/Resources/{TABLE}/Properties/Compaction/TargetFileSizeMB"),
                )]
            })
            .unwrap_or_default();
        assert_eq!(
            results, expected_results,
            "case {case:?}: expected the validation results {expected_results:?}, got {results:?}"
        );

        // What the owning service holds is the proof: a refused declaration left no table
        // bucket in Amazon S3 Tables at all, and an admitted one runs the compaction it asked
        // for.
        let bucket_arn = table_bucket_arn(REGION, row.bucket);
        let (code, read) = s3tables(
            &router,
            REGION,
            "GET",
            &format!("/buckets/{}", label(&bucket_arn)),
            None,
        )
        .await;
        if row.broken.is_some() {
            assert_eq!(
                code, 404,
                "case {case:?}: a refused declaration must leave no table bucket behind, got \
                 {code} with {read}"
            );
            continue;
        }
        assert_eq!(
            code, 200,
            "case {case:?}: the declared table bucket must exist, got {code} with {read}"
        );
        let (code, configured) = s3tables(
            &router,
            REGION,
            "GET",
            &format!(
                "/tables/{}/{}/{}/maintenance",
                label(&bucket_arn),
                label(NAMESPACE_NAME),
                label(TABLE_NAME)
            ),
            None,
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: the table's maintenance configuration must be readable, got {code} \
             with {configured}"
        );
        let declared_size = match &row.declared {
            Value::String(text) => text.parse::<i64>().expect("the row states a number"),
            other => other.as_i64().expect("the row states a number"),
        };
        let reported = configured
            .get("configuration")
            .and_then(|configuration| configuration.get("icebergCompaction"))
            .and_then(|task| task.get("settings"))
            .and_then(|settings| settings.get("icebergCompaction"))
            .and_then(|settings| settings.get("targetFileSizeMB"))
            .and_then(Value::as_i64);
        assert_eq!(
            reported,
            Some(declared_size),
            "case {case:?}: expected the table to compact towards {declared_size} MB, got \
             {reported:?} ({configured})"
        );
    }
}

/// `CreateStack` with the row's template and stack-level tags, which must be accepted.
async fn created(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    stack: &str,
    template: &str,
    tags: &[(String, String)],
) {
    let mut members: Vec<(String, String)> = vec![
        ("StackName".to_string(), stack.to_string()),
        ("TemplateBody".to_string(), template.to_string()),
    ];
    for (index, (key, value)) in tags.iter().enumerate() {
        let position = index + 1;
        members.push((format!("Tags.member.{position}.Key"), key.clone()));
        members.push((format!("Tags.member.{position}.Value"), value.clone()));
    }
    let borrowed: Vec<(&str, &str)> = members
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let (code, created) = cloudformation(router, region, "CreateStack", &borrowed).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must answer 200 — every declared type is one a template may \
         declare — got {code} with body {created}"
    );
}

/// Poll `DescribeStacks` until the stack SETTLES, and answer the terminal status it settled at
/// beside the answer it was read from — which is how a client waits for a stack.
async fn settled_stack(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    stack: &str,
) -> (String, String) {
    let deadline = Instant::now() + TERMINAL_WAIT;
    loop {
        let (status, described) =
            cloudformation(router, region, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks on {stack:?}, got {status} \
             with body {described}"
        );
        let reached = opt_element(&described, "StackStatus").unwrap_or_default();
        if TERMINAL_STATUSES.contains(&reached.as_str()) {
            return (reached, described);
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {stack:?} to settle at a terminal status within \
             {TERMINAL_WAIT:?}, it is still {reached:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The validation RESULTS the stack operation's events carry: one tuple per event recording
/// one, as a client reads them off `DescribeEvents`.
async fn validation_results(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    stack: &str,
) -> Vec<(String, String, String, String, String, String)> {
    let (code, body) =
        cloudformation(router, region, "DescribeEvents", &[("StackName", stack)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: the operation's events must be readable, got {code} {body}"
    );
    blocks_of(&body, "member")
        .iter()
        .filter(|event| block_of(event, "ValidationName").is_some())
        .map(|event| {
            let read = |member: &str| {
                block_of(event, member)
                    .map(ToString::to_string)
                    .unwrap_or_default()
            };
            (
                read("LogicalResourceId"),
                read("ValidationName"),
                read("ValidationStatus"),
                read("ValidationFailureMode"),
                read("ValidationStatusReason"),
                read("ValidationPath"),
            )
        })
        .collect()
}

/// The ARN Amazon S3 Tables minted for the one table of `bucket_arn`, read off that service's
/// OWN record of it rather than out of the answer under test.
async fn table_arn_of(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    bucket_arn: &str,
) -> String {
    let (code, read) = s3tables(
        router,
        region,
        "GET",
        &format!(
            "/get-table?tableBucketARN={}&namespace={}&name={}",
            label(bucket_arn),
            label(NAMESPACE_NAME),
            label(TABLE_NAME)
        ),
        None,
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: GetTable on the declared table must answer 200, got {code} with {read}"
    );
    read.get("tableARN")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// `GetTableBucketPolicy` on the ARN the stack published.
async fn get_bucket_policy(
    router: &MultiServiceRouter,
    region: &str,
    bucket_arn: &str,
) -> (u16, Value) {
    s3tables(
        router,
        region,
        "GET",
        &format!("/buckets/{}/policy", label(bucket_arn)),
        None,
    )
    .await
}

/// `GetTablePolicy` on the place that addresses one table.
async fn get_table_policy(
    router: &MultiServiceRouter,
    region: &str,
    bucket_arn: &str,
    namespace: &str,
    name: &str,
) -> (u16, Value) {
    s3tables(
        router,
        region,
        "GET",
        &format!(
            "/tables/{}/{}/{}/policy",
            label(bucket_arn),
            label(namespace),
            label(name)
        ),
        None,
    )
    .await
}

/// Assert a policy read answers the document the declaration carried.
///
/// Compared as the DOCUMENT rather than as its text: the owning service renders an attached
/// policy in one layout whatever layout it was submitted in, and what the rule is about is the
/// document that reached it.
fn assert_attached(case: &str, resource: &str, read: &(u16, Value), declared: &Value) {
    let (code, answered) = read;
    assert_eq!(
        *code, 200,
        "case {case:?}: the policy on {resource} must be readable, got {code} with {answered}"
    );
    let reported = answered
        .get("resourcePolicy")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let parsed: Value = serde_json::from_str(reported).unwrap_or(Value::Null);
    assert_eq!(
        &parsed, declared,
        "case {case:?}: expected {resource} to carry the declared document, got {reported}"
    );
}
