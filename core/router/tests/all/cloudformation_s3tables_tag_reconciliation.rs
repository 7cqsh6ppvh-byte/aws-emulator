// SPDX-License-Identifier: CC0-1.0

//! The tags an Amazon S3 Tables resource a CloudFormation stack MANAGES carries after a
//! deployment that is not the one that created it: an update that states another tag set, and
//! an IMPORT that adopts a table bucket which already existed.
//!
//! RULE under test: **the tag set CloudFormation is the source of for a resource it manages —
//! the stack-level `Tags` in force, the resource declaration's own, and the three records that
//! name the stack and the resource's place in it (`aws:cloudformation:stack-name`,
//! `aws:cloudformation:stack-id`, `aws:cloudformation:logical-id`) — is the set the OWNING
//! service holds for that resource after EVERY deployment, not only after the create.** A
//! create's `tags` map applies to the resource that call creates and to no resource that
//! already exists, so on a resource the stack carries forward — or first brings under its
//! management — the set is reconciled through the owning service's own tagging calls, which for
//! Amazon S3 Tables are `TagResource` and `UntagResource` over the ARN the resource is
//! addressed by. Only a key CLOUDFORMATION itself gave the resource is taken away again: a key
//! put on it through that service's own tagging call is nobody's to remove.
//!
//! Why it matters: those three records ARE the resource-to-stack reverse lookup. A client
//! holding only a table bucket ARN reads them to find the stack that owns it, and tag-based
//! cost allocation, tag-condition access control and cleanup-by-tag key off the same namespace.
//! A bucket a stack adopted without them is classified as unmanaged by every one of those,
//! and a stack-scoped report keyed on a tag the stack has since re-valued finds the resource
//! under the value nobody states any more.
//!
//! The rows differ along what the rule generalises over: what the deployment changed about the
//! set (a value re-stated, a key dropped, a key added, the resource's own declared tags
//! re-stated), which resource of that service carries it (the table bucket, and the table
//! inside it), and — for the adoption — what the adopted bucket already carried and what the
//! adopting stack states.
//!
//! Two crates have to agree for any of it to hold (CloudFormation makes the calls, S3 Tables
//! serves them), so the suite lives here rather than in either one. The create half of the same
//! rule is [`super::cloudformation_s3tables_policies_tags_and_compaction_bounds`]'s; this suite
//! adds the deployments that follow it.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::cloudformation_provisions_s3tables_table_buckets::{
    build_router, cloudformation, label, s3tables, table_bucket_arn,
};
use super::query_wire::opt_element;

/// How long a poll waits for a stack or a change set to reach a terminal status. The spans a
/// deployment owes fall due a transition delay after the call that opened them; the bound is
/// generous enough that a loaded machine never reads a state that is merely not due yet.
const TERMINAL_WAIT: Duration = Duration::from_secs(30);

/// How often those polls ask, which is how a client watches a stack.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The statuses a deployment can settle at, as `StackStatus` spells them: the create's, the
/// update's and the import's, so one waiter serves every call this suite makes.
const TERMINAL_STATUSES: &[&str] = &[
    "CREATE_COMPLETE",
    "CREATE_FAILED",
    "ROLLBACK_COMPLETE",
    "ROLLBACK_FAILED",
    "UPDATE_COMPLETE",
    "UPDATE_FAILED",
    "UPDATE_ROLLBACK_COMPLETE",
    "UPDATE_ROLLBACK_FAILED",
    "IMPORT_COMPLETE",
    "IMPORT_ROLLBACK_COMPLETE",
    "IMPORT_ROLLBACK_FAILED",
];

/// The logical ids every template here declares its resources under.
const BUCKET: &str = "TableBucket";
const NAMESPACE: &str = "Namespace";
const TABLE: &str = "Table";

/// The namespace and the table name every template here declares.
const NAMESPACE_NAME: &str = "analytics";
const TABLE_NAME: &str = "orders";

/// The one open table format `AWS::S3Tables::Table` and `CreateTable$format` admit
/// (`OpenTableFormat`, whose only value is `ICEBERG`).
const TABLE_FORMAT: &str = "ICEBERG";

/// The three tags CloudFormation records on a resource it manages: the stack's name, the
/// stack's id and the resource's logical id in that stack.
const STACK_NAME_TAG: &str = "aws:cloudformation:stack-name";
const STACK_ID_TAG: &str = "aws:cloudformation:stack-id";
const LOGICAL_ID_TAG: &str = "aws:cloudformation:logical-id";

/// A tag put on a resource through Amazon S3 Tables' OWN `TagResource`, outside every
/// deployment: no deployment gave the resource this key, so none takes it away.
const OUT_OF_BAND: (&str, &str) = ("by-hand", "kept");

/// One row of the update table: the stack-level tags the create carries, the ones the update
/// states instead, and the tags the table bucket's own declaration asks for on each side.
struct UpdateRow {
    case: &'static str,
    region: &'static str,
    stack: &'static str,
    bucket: &'static str,
    created_tags: &'static [(&'static str, &'static str)],
    updated_tags: &'static [(&'static str, &'static str)],
    declared_before: &'static [(&'static str, &'static str)],
    declared_after: &'static [(&'static str, &'static str)],
}

fn update_rows() -> Vec<UpdateRow> {
    vec![
        UpdateRow {
            case: "a stack tag whose value the update states differently",
            region: "us-east-1",
            stack: "s3tables-retag-revalued",
            bucket: "s3tables-retag-revalued",
            created_tags: &[("sim2real", "one")],
            updated_tags: &[("sim2real", "two")],
            declared_before: &[],
            declared_after: &[],
        },
        UpdateRow {
            case: "a stack tag the update no longer states at all",
            region: "eu-west-1",
            stack: "s3tables-retag-dropped",
            bucket: "s3tables-retag-dropped",
            created_tags: &[("sim2real", "one"), ("retired", "yes")],
            updated_tags: &[("sim2real", "one")],
            declared_before: &[],
            declared_after: &[],
        },
        UpdateRow {
            case: "a stack tag the update adds beside the one in force",
            region: "us-west-2",
            stack: "s3tables-retag-added",
            bucket: "s3tables-retag-added",
            created_tags: &[("sim2real", "one")],
            updated_tags: &[("sim2real", "one"), ("layer", "gold")],
            declared_before: &[],
            declared_after: &[],
        },
        UpdateRow {
            case: "the table bucket's own declared tags, re-stated by the update",
            region: "ap-south-1",
            stack: "s3tables-retag-declared",
            bucket: "s3tables-retag-declared",
            created_tags: &[("sim2real", "one")],
            updated_tags: &[("sim2real", "one")],
            declared_before: &[("purpose", "lake")],
            declared_after: &[("purpose", "warehouse")],
        },
    ]
}

/// The template an update row deploys: the bucket with the declared tags of this side of the
/// row, the namespace in it and the table in that namespace.
fn estate_template(bucket: &str, declared: &[(&str, &str)]) -> String {
    let mut properties = serde_json::Map::new();
    properties.insert(
        "TableBucketName".to_string(),
        Value::String(bucket.to_string()),
    );
    if !declared.is_empty() {
        properties.insert(
            "Tags".to_string(),
            Value::Array(
                declared
                    .iter()
                    .map(|(key, value)| json!({ "Key": key, "Value": value }))
                    .collect(),
            ),
        );
    }
    json!({
        "Resources": {
            BUCKET: {
                "Type": "AWS::S3Tables::TableBucket",
                "Properties": Value::Object(properties),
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
    })
    .to_string()
}

#[tokio::test]
async fn an_update_brings_the_tags_of_a_carried_forward_s3tables_resource_into_step() {
    for row in update_rows() {
        let case = row.case;
        // A router of its own per row: what each case is about is its own stack.
        let router = build_router();
        let created = estate_template(row.bucket, row.declared_before);
        deploy(&router, case, row.region, "CreateStack", row.stack, &created, row.created_tags)
            .await;
        let (status, _) = settled_stack(&router, case, row.region, row.stack).await;
        assert_eq!(
            status, "CREATE_COMPLETE",
            "case {case:?}: the create must complete, got {status:?}"
        );

        let bucket_arn = table_bucket_arn(row.region, row.bucket);
        let table_arn = table_arn_of(&router, case, row.region, &bucket_arn).await;

        // A tag nobody's deployment gave either resource, put on through that service's own
        // tagging call: the key whose survival says what a reconciliation may NOT remove.
        for arn in [bucket_arn.as_str(), table_arn.as_str()] {
            tag_out_of_band(&router, case, row.region, arn).await;
        }

        let updated = estate_template(row.bucket, row.declared_after);
        deploy(&router, case, row.region, "UpdateStack", row.stack, &updated, row.updated_tags)
            .await;
        let (status, described) = settled_stack(&router, case, row.region, row.stack).await;
        assert_eq!(
            status, "UPDATE_COMPLETE",
            "case {case:?}: the update must complete, got {status:?} ({described})"
        );
        let stack_id = opt_element(&described, "StackId").unwrap_or_else(|| {
            panic!("case {case:?}: expected the stack's own id, got {described}")
        });

        // What each resource must now carry: the tag set the deployment in force states — the
        // stack's own tags, and for the bucket its declaration's — beside the key no deployment
        // gave it and the three records, whose values name this stack and that resource's place
        // in it.
        for (resource, arn, logical_id, declared) in [
            ("the table bucket", bucket_arn.as_str(), BUCKET, row.declared_after),
            ("the table", table_arn.as_str(), TABLE, &[][..]),
        ] {
            let mut expected: BTreeMap<String, String> = row
                .updated_tags
                .iter()
                .chain(declared.iter())
                .chain(std::iter::once(&OUT_OF_BAND))
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect();
            expected.insert(STACK_NAME_TAG.to_string(), row.stack.to_string());
            expected.insert(STACK_ID_TAG.to_string(), stack_id.clone());
            expected.insert(LOGICAL_ID_TAG.to_string(), logical_id.to_string());
            let held = listed_tags(&router, case, row.region, resource, arn).await;
            assert_eq!(
                held, expected,
                "case {case:?}: expected {resource} to carry {expected:?} after the update, got \
                 {held:?}"
            );
        }
    }
}

/// One row of the import table: the tags the bucket that already exists carries, and the
/// stack-level tags of the stack that adopts it.
struct ImportRow {
    case: &'static str,
    region: &'static str,
    stack: &'static str,
    bucket: &'static str,
    live_tags: &'static [(&'static str, &'static str)],
    stack_tags: &'static [(&'static str, &'static str)],
}

fn import_rows() -> Vec<ImportRow> {
    vec![
        ImportRow {
            case: "an untagged bucket adopted by a stack that states no tags either",
            region: "us-east-1",
            stack: "s3tables-import-bare",
            bucket: "s3tables-import-bare",
            live_tags: &[],
            stack_tags: &[],
        },
        ImportRow {
            case: "a bucket carrying a tag of its own, adopted by a tagged stack",
            region: "eu-west-1",
            stack: "s3tables-import-tagged",
            bucket: "s3tables-import-tagged",
            live_tags: &[("by-hand", "kept"), ("owner", "analytics")],
            stack_tags: &[("sim2real", "adopted")],
        },
    ]
}

/// The template an import row adopts the bucket with: the bucket under the name it already has,
/// carrying the `DeletionPolicy` CloudFormation requires of every imported resource.
fn import_template(bucket: &str) -> String {
    json!({
        "Resources": {
            BUCKET: {
                "Type": "AWS::S3Tables::TableBucket",
                "DeletionPolicy": "Retain",
                "Properties": { "TableBucketName": bucket },
            },
        },
    })
    .to_string()
}

#[tokio::test]
async fn an_adopted_table_bucket_is_stamped_with_the_records_of_the_stack_that_took_it_on() {
    for row in import_rows() {
        let case = row.case;
        let router = build_router();

        // The bucket that already exists, made through Amazon S3 Tables' own create — the
        // resource an import adopts is one no deployment created.
        let mut request = json!({ "name": row.bucket });
        if !row.live_tags.is_empty() {
            request["tags"] = Value::Object(
                row.live_tags
                    .iter()
                    .map(|(key, value)| ((*key).to_string(), Value::String((*value).to_string())))
                    .collect(),
            );
        }
        let (code, created) =
            s3tables(&router, row.region, "PUT", "/buckets", Some(&request)).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateTableBucket must answer 200, got {code} with {created}"
        );
        let bucket_arn = table_bucket_arn(row.region, row.bucket);

        // The IMPORT change set that brings it under a stack's management, identified by the
        // key its type is identified by (`TableBucketARN`).
        let template = import_template(row.bucket);
        let mut members: Vec<(String, String)> = vec![
            ("StackName".to_string(), row.stack.to_string()),
            ("ChangeSetName".to_string(), "adopt".to_string()),
            ("ChangeSetType".to_string(), "IMPORT".to_string()),
            ("TemplateBody".to_string(), template),
            (
                "ResourcesToImport.member.1.ResourceType".to_string(),
                "AWS::S3Tables::TableBucket".to_string(),
            ),
            (
                "ResourcesToImport.member.1.LogicalResourceId".to_string(),
                BUCKET.to_string(),
            ),
            (
                "ResourcesToImport.member.1.ResourceIdentifier.entry.1.key".to_string(),
                "TableBucketARN".to_string(),
            ),
            (
                "ResourcesToImport.member.1.ResourceIdentifier.entry.1.value".to_string(),
                bucket_arn.clone(),
            ),
        ];
        members.extend(tag_members(row.stack_tags));
        let borrowed: Vec<(&str, &str)> = members
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        let (code, planned) =
            cloudformation(&router, row.region, "CreateChangeSet", &borrowed).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the import must be planned, got {code} with {planned}"
        );
        let status = settled_change_set(&router, case, row.region, row.stack).await;
        assert_eq!(
            status, "CREATE_COMPLETE",
            "case {case:?}: the change set must be planned completely, got {status:?}"
        );
        let (code, executed) = cloudformation(
            &router,
            row.region,
            "ExecuteChangeSet",
            &[("ChangeSetName", "adopt"), ("StackName", row.stack)],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: the import must be executable, got {code} with {executed}"
        );
        let (status, described) = settled_stack(&router, case, row.region, row.stack).await;
        assert_eq!(
            status, "IMPORT_COMPLETE",
            "case {case:?}: the import must complete, got {status:?} ({described})"
        );
        let stack_id = opt_element(&described, "StackId").unwrap_or_else(|| {
            panic!("case {case:?}: expected the stack's own id, got {described}")
        });

        // The adopted bucket carries the records of the stack that now manages it, the stack's
        // own tags — and everything it already carried, which the adoption is no licence to
        // take away.
        let mut expected: BTreeMap<String, String> = row
            .live_tags
            .iter()
            .chain(row.stack_tags.iter())
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();
        expected.insert(STACK_NAME_TAG.to_string(), row.stack.to_string());
        expected.insert(STACK_ID_TAG.to_string(), stack_id.clone());
        expected.insert(LOGICAL_ID_TAG.to_string(), BUCKET.to_string());
        let held = listed_tags(&router, case, row.region, "the adopted bucket", &bucket_arn).await;
        assert_eq!(
            held, expected,
            "case {case:?}: expected the adopted bucket to carry {expected:?}, got {held:?}"
        );

        // ...and that is a reverse lookup: the stack-id record alone finds the stack that owns
        // the bucket, which is what a client holding only the ARN does with it.
        let recorded = held
            .get(STACK_ID_TAG)
            .unwrap_or_else(|| panic!("case {case:?}: the record just asserted is there"));
        let (code, looked_up) =
            cloudformation(&router, row.region, "DescribeStacks", &[("StackName", recorded)]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the recorded stack id must address a stack, got {code} with \
             {looked_up}"
        );
        assert_eq!(
            opt_element(&looked_up, "StackName").as_deref(),
            Some(row.stack),
            "case {case:?}: expected the recorded stack id to name {:?}, got {looked_up}",
            row.stack
        );
    }
}

/// The `Tags.member.N.Key`/`Value` request members a stack-level tag list is.
fn tag_members(tags: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut members = Vec::new();
    for (index, (key, value)) in tags.iter().enumerate() {
        let position = index + 1;
        members.push((
            format!("Tags.member.{position}.Key"),
            (*key).to_string(),
        ));
        members.push((
            format!("Tags.member.{position}.Value"),
            (*value).to_string(),
        ));
    }
    members
}

/// `CreateStack` or `UpdateStack` with the row's template and stack-level tags, which must be
/// accepted: one caller for both, because the two calls take the same members and this suite
/// asserts what each deployment LEAVES rather than how it was asked for.
async fn deploy(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    action: &str,
    stack: &str,
    template: &str,
    tags: &[(&str, &str)],
) {
    let mut members: Vec<(String, String)> = vec![
        ("StackName".to_string(), stack.to_string()),
        ("TemplateBody".to_string(), template.to_string()),
    ];
    members.extend(tag_members(tags));
    let borrowed: Vec<(&str, &str)> = members
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let (code, answered) = cloudformation(router, region, action, &borrowed).await;
    assert_eq!(
        code, 200,
        "case {case:?}: {action} must answer 200, got {code} with body {answered}"
    );
}

/// Poll `DescribeStacks` until the stack SETTLES, and answer the terminal status it settled at
/// beside the answer it was read from — which is how a client waits for a deployment.
async fn settled_stack(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    stack: &str,
) -> (String, String) {
    let deadline = Instant::now() + TERMINAL_WAIT;
    loop {
        let (code, described) =
            cloudformation(router, region, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks on {stack:?}, got {code} with \
             body {described}"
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

/// Poll `DescribeChangeSet` until the change set's own creation settles, and answer the status
/// it settled at: a change set is executable only once it has been planned completely.
async fn settled_change_set(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    stack: &str,
) -> String {
    let deadline = Instant::now() + TERMINAL_WAIT;
    loop {
        let (code, described) = cloudformation(
            router,
            region,
            "DescribeChangeSet",
            &[("ChangeSetName", "adopt"), ("StackName", stack)],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected HTTP 200 from DescribeChangeSet, got {code} with body \
             {described}"
        );
        let reached = opt_element(&described, "Status").unwrap_or_default();
        if reached != "CREATE_IN_PROGRESS" && reached != "CREATE_PENDING" {
            return reached;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the change set to settle within {TERMINAL_WAIT:?}, it is \
             still {reached:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// `s3tables TagResource` on `arn` with [`OUT_OF_BAND`]: a client's own tagging call, which is
/// the path no deployment made.
async fn tag_out_of_band(router: &MultiServiceRouter, case: &str, region: &str, arn: &str) {
    let (code, answered) = s3tables(
        router,
        region,
        "POST",
        &format!("/tag/{}", label(arn)),
        Some(&json!({ "tags": { OUT_OF_BAND.0: OUT_OF_BAND.1 } })),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: TagResource({arn}) must answer 200, got {code} with {answered}"
    );
}

/// `s3tables ListTagsForResource` on `arn`, as the tag map it answers with.
async fn listed_tags(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    resource: &str,
    arn: &str,
) -> BTreeMap<String, String> {
    let (code, listed) = s3tables(
        router,
        region,
        "GET",
        &format!("/tag/{}", label(arn)),
        None,
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: ListTagsForResource on {resource} must answer 200, got {code} with \
         {listed}"
    );
    listed
        .get("tags")
        .and_then(Value::as_object)
        .map(|tags| {
            tags.iter()
                .map(|(key, value)| (key.clone(), value.as_str().unwrap_or_default().to_string()))
                .collect()
        })
        .unwrap_or_default()
}

/// The ARN Amazon S3 Tables minted for the one table of `bucket_arn`, read off that service's
/// OWN record of it rather than out of an answer under test.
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
            NAMESPACE_NAME,
            TABLE_NAME
        ),
        None,
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: GetTable must answer 200 for the table the stack created, got {code} \
         with {read}"
    );
    read.get("tableARN")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a tableARN, got {read}"))
        .to_string()
}
