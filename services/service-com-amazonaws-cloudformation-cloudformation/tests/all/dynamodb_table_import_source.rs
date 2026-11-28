// SPDX-License-Identifier: CC0-1.0

//! `AWS::DynamoDB::Table`'s `ImportSourceSpecification` end to end: the table a stack declares
//! with a source is created by the import that FILLS it, and holds the items that source
//! carried.
//!
//! **The rule under test.** A declared property the owning service puts into force through a
//! call of its own is applied by making THAT call — and `ImportSourceSpecification` names a
//! call that CREATES the table (`ImportTable`, whose `TableCreationParameters` declare the
//! table the import fills), so a declaration carrying it is created by that call rather than by
//! `CreateTable`, with every other declared property put into force on the table the import
//! made. Three things follow from the property being a member of a create and of no other call,
//! and each is one test below:
//!
//! * the stack completes and the table holds the items of the source the declaration names —
//!   and only those, since the prefix is what selects them;
//! * the property is WRITE-ONLY: no read of that service reports the source a table was filled
//!   from, so a drift check reports nothing about it and the resource is `IN_SYNC`;
//! * and it is CREATE-ONLY: a declaration naming another source asks for a different table, so
//!   an update that changes it REPLACES an unnamed table — the new table holding the new
//!   prefix's items — while for a custom-named table CloudFormation refuses the replacement and
//!   the table keeps the items it has.
//!
//! The rows of the first test differ along what the rule generalises over: the source format
//! (the DynamoDB JSON a table export writes, in both of the forms a record can take, and CSV
//! with its own header line), whether the source names a key prefix or the whole bucket,
//! whether the compression is stated, whether the template names the table or leaves
//! CloudFormation to name it, the capacity mode, and which of the properties the import's own
//! parameters do NOT carry the declaration also asks for (a table class, a Time to Live
//! setting, a tag set, a stream).
//!
//! Everything goes through the one router `harness.rs` builds: CloudFormation over awsQuery,
//! Amazon S3 and Amazon DynamoDB as a client's own SDK calls them.

use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::dynamodb_table_resources::{describe_table, dynamodb, failure_reasons, table_tags};
use crate::ec2_network_stack_drift::{drift_report, record_of, settled_detection};
use crate::stack_lifecycle::{
    call, create_stack, member, output_value, resource_event_reason, router, settled_stack,
    xml_text, ACCOUNT_ID, REGION,
};
use crate::stack_resource_provisioning::s3;
use service_com_amazonaws_cloudformation_cloudformation::state::{
    drift_detection_status, resource_drift_status, status,
};

/// How often a wait looks again at a condition another service's clock owes, and how many
/// times. The budget covers the spans those services hold a table's creation and removal open
/// for many times over, so a loaded machine is slower than the spans without the rule being any
/// different; what is waited for is the CONDITION, never a fixed stretch of clock.
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const POLLS: usize = 1_200;

/// One source object, as the bytes a client's own `PutObject` staged.
type Object = (&'static str, String);

/// One row: a table declared with a source, the objects that source is staged with, and what
/// the deployed table must hold.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The bucket the source objects live in.
    bucket: &'static str,
    /// The objects staged in it, the ones outside the declared prefix included — those are what
    /// make the prefix observable.
    objects: Vec<Object>,
    /// The `ImportSourceSpecification` the declaration carries, minus the bucket, which is
    /// filled in from [`Row::bucket`].
    source: Value,
    /// The table name the template states, or `None` where CloudFormation names it.
    declared_name: Option<&'static str>,
    /// The properties the declaration carries beside the key schema, the source and the name.
    declared: Value,
    /// The partition keys the table must hold once the stack completes.
    expected_keys: &'static [&'static str],
    /// The table class the declaration asks for, which `TableCreationParameters` has no member
    /// for, or `None` where the row declares none.
    table_class: Option<&'static str>,
    /// The attribute a declared Time to Live setting expires items by, or `None`.
    ttl_attribute: Option<&'static str>,
    /// What a declared stream captures, or `None` where the row declares no stream.
    stream_view_type: Option<&'static str>,
    /// The tags the table must carry, which `TableCreationParameters` has no member for
    /// either.
    tags: &'static [(&'static str, &'static str)],
}

/// The items of one source object in the DynamoDB JSON form a table export writes: one item per
/// line, under the `Item` member.
fn exported_json(items: &[(&str, &str)]) -> String {
    items
        .iter()
        .map(|(key, note)| json!({"Item": {"pk": {"S": key}, "note": {"S": note}}}).to_string())
        .collect::<Vec<String>>()
        .join("\n")
}

/// The same items as the ATTRIBUTE MAP itself, which is the other form a DynamoDB JSON record
/// takes.
fn attribute_map_json(items: &[(&str, &str)]) -> String {
    items
        .iter()
        .map(|(key, note)| json!({"pk": {"S": key}, "note": {"S": note}}).to_string())
        .collect::<Vec<String>>()
        .join("\n")
}

/// The same items as CSV with its own header line, which is what a source that states no
/// `HeaderList` carries ("If this field is not specified the the first line of each CSV file is
/// treated as the header" — `CsvOptions$HeaderList`).
fn csv(items: &[(&str, &str)]) -> String {
    let mut text = String::from("pk,note\n");
    for (key, note) in items {
        text.push_str(&format!("{key},{note}\n"));
    }
    text
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "DynamoDB JSON under a key prefix, the table named by CloudFormation",
            stack: "ddb-import-json",
            bucket: "import-source-json",
            objects: vec![
                (
                    "items/first.json",
                    exported_json(&[("a1", "alpha"), ("a2", "beta")]),
                ),
                ("items/second.json", attribute_map_json(&[("a3", "gamma")])),
                // Outside the prefix: the source selects "every object of that bucket under
                // the key prefix it names", so this one is no part of the import.
                (
                    "other/elsewhere.json",
                    exported_json(&[("not-imported", "delta")]),
                ),
            ],
            source: json!({"S3KeyPrefix": "items/", "InputFormat": "DYNAMODB_JSON"}),
            declared_name: None,
            declared: json!({
                "BillingMode": "PAY_PER_REQUEST",
                "TableClass": "STANDARD_INFREQUENT_ACCESS",
                "TimeToLiveSpecification": {"AttributeName": "expiresAt", "Enabled": true},
                "Tags": [{"Key": "Tier", "Value": "gold"}],
            }),
            expected_keys: &["a1", "a2", "a3"],
            table_class: Some("STANDARD_INFREQUENT_ACCESS"),
            ttl_attribute: Some("expiresAt"),
            stream_view_type: None,
            tags: &[("Tier", "gold")],
        },
        Row {
            case: "CSV with its own header line, under the name the template states",
            stack: "ddb-import-csv",
            bucket: "import-source-csv",
            objects: vec![
                ("rows/items.csv", csv(&[("b1", "one"), ("b2", "two")])),
                ("notes/elsewhere.csv", csv(&[("not-imported", "three")])),
            ],
            source: json!({
                "S3KeyPrefix": "rows/",
                "InputFormat": "CSV",
                "InputCompressionType": "NONE",
            }),
            declared_name: Some("imported-csv-table"),
            declared: json!({
                "ProvisionedThroughput": {"ReadCapacityUnits": 5, "WriteCapacityUnits": 5},
            }),
            expected_keys: &["b1", "b2"],
            table_class: None,
            ttl_attribute: None,
            stream_view_type: None,
            tags: &[],
        },
        Row {
            case: "a source that names no prefix at all: the whole bucket, with a stream",
            stack: "ddb-import-whole-bucket",
            bucket: "import-source-whole",
            objects: vec![
                ("one.json", exported_json(&[("c1", "first")])),
                ("two.json", attribute_map_json(&[("c2", "second")])),
            ],
            source: json!({"InputFormat": "DYNAMODB_JSON"}),
            declared_name: Some("imported-whole-bucket-table"),
            declared: json!({
                "BillingMode": "PAY_PER_REQUEST",
                "StreamSpecification": {"StreamViewType": "NEW_IMAGE"},
            }),
            expected_keys: &["c1", "c2"],
            table_class: None,
            ttl_attribute: None,
            stream_view_type: Some("NEW_IMAGE"),
            tags: &[],
        },
    ]
}

/// One row's declared properties: the key schema every table needs, the row's own properties,
/// the name where the row states one, and the source with its bucket filled in.
fn properties(row: &Row) -> Value {
    let mut declared = json!({
        "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}],
        "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
    });
    let members = declared
        .as_object_mut()
        .expect("the declaration is an object");
    for (property, value) in row
        .declared
        .as_object()
        .expect("the row's properties are an object")
    {
        members.insert(property.clone(), value.clone());
    }
    if let Some(name) = row.declared_name {
        members.insert("TableName".to_string(), json!(name));
    }
    members.insert(
        "ImportSourceSpecification".to_string(),
        specification(row.bucket, &row.source),
    );
    declared
}

/// One row's `ImportSourceSpecification`: the members it states, with the bucket the source is
/// read from.
fn specification(bucket: &str, source: &Value) -> Value {
    let mut specification = json!({"S3BucketSource": {"S3Bucket": bucket}});
    let members = specification
        .as_object_mut()
        .expect("the specification is an object");
    for (member, value) in source
        .as_object()
        .expect("the row's source is an object")
    {
        if member == "S3KeyPrefix" {
            members["S3BucketSource"]["S3KeyPrefix"] = value.clone();
            continue;
        }
        members.insert(member.clone(), value.clone());
    }
    specification
}

/// The template one declaration deploys, with the outputs a client reads the table through.
fn template(declared: Value) -> String {
    json!({
        "Resources": {"Table": {"Type": "AWS::DynamoDB::Table", "Properties": declared}},
        "Outputs": {
            "TableName": {"Value": {"Ref": "Table"}},
            "TableArn": {"Value": {"Fn::GetAtt": ["Table", "Arn"]}},
        },
    })
    .to_string()
}

/// Stage one row's source objects, as a client's own `CreateBucket` and `PutObject` store them.
async fn stage(router: &MultiServiceRouter, case: &str, bucket: &str, objects: &[Object]) {
    let created = s3(router, "PUT", &format!("/{bucket}"), b"").await;
    assert!(
        (200..300).contains(&created.status),
        "case {case:?}: the bucket {bucket} must be created first, got {} {}",
        created.status,
        created.body
    );
    for (key, body) in objects {
        let staged = s3(router, "PUT", &format!("/{bucket}/{key}"), body.as_bytes()).await;
        assert!(
            (200..300).contains(&staged.status),
            "case {case:?}: the object {key} must be staged first, got {} {}",
            staged.status,
            staged.body
        );
    }
}

/// The partition keys the table holds, as a client's own `Scan` reports them, in ascending
/// order.
async fn item_keys(router: &MultiServiceRouter, table: &str) -> Vec<String> {
    let (status, answered) = dynamodb(router, "Scan", &json!({"TableName": table})).await;
    assert_eq!(
        status, 200,
        "Scan({table}) must answer 200, got {status} {answered}"
    );
    let mut keys: Vec<String> = answered
        .get("Items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    item.pointer("/pk/S")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    keys.sort();
    keys
}

/// Deploy one template and answer the settled `DescribeStacks` body, asserting the create
/// completed.
async fn deployed(router: &MultiServiceRouter, case: &str, stack: &str, body: &str) -> String {
    let (http_status, answered) = create_stack(router, stack, body, &[]).await;
    assert_eq!(
        http_status, 200,
        "case {case:?}: expected CreateStack to be accepted, got {http_status} {answered}"
    );
    let described = settled_stack(router, case, stack).await;
    assert_eq!(
        xml_text(&described, "StackStatus").as_deref(),
        Some(status::CREATE_COMPLETE),
        "case {case:?}: expected the create to complete, got {described} because {:?}",
        failure_reasons(router, stack).await
    );
    described
}

/// `UpdateStack` with a template body, asserted to be ACCEPTED: the verdict is reached on the
/// stack's own timeline, so a refused update is answered 200 all the same.
async fn update_stack(router: &MultiServiceRouter, case: &str, stack: &str, body: &str) {
    let (http_status, answered) = call(
        router,
        "UpdateStack",
        &[member("StackName", stack), member("TemplateBody", body)],
    )
    .await;
    assert_eq!(
        http_status, 200,
        "case {case:?}: expected UpdateStack to be accepted, got {http_status} {answered}"
    );
}

/// RULE: a table declared with an `ImportSourceSpecification` is created by the import that
/// fills it, so the stack completes and the table holds the items of the source the declaration
/// names — and the declared properties the import's own parameters do not carry are put into
/// force on the table it created.
#[tokio::test]
async fn a_declared_import_source_fills_the_table_from_its_s3_source() {
    // One router for every row: each row names its own bucket, stack and table, so the rows
    // are independent, and one emulator carries them all.
    let router = router();
    for row in rows() {
        let case = row.case;
        stage(&router, case, row.bucket, &row.objects).await;
        let described = deployed(&router, case, row.stack, &template(properties(&row))).await;

        // The table the stack published is the one DynamoDB holds, under the name the
        // declaration asked for where it named one.
        let name = output_value(&described, "TableName").unwrap_or_default();
        if let Some(declared) = row.declared_name {
            assert_eq!(
                name, declared,
                "case {case:?}: expected Ref to answer the declared table name, got {name:?}"
            );
        }
        let Some(table) = describe_table(&router, &name).await else {
            panic!(
                "case {case:?}: expected DynamoDB to hold the table {name:?} the stack reports \
                 created, got no table at all"
            );
        };
        assert_eq!(
            output_value(&described, "TableArn").as_deref(),
            table.get("TableArn").and_then(Value::as_str),
            "case {case:?}: expected the stack's Arn output to be the ARN DynamoDB reports, got \
             {:?}",
            output_value(&described, "TableArn")
        );
        assert_eq!(
            table.get("KeySchema"),
            Some(&json!([{"AttributeName": "pk", "KeyType": "HASH"}])),
            "case {case:?}: expected the declared key schema, got {:?}",
            table.get("KeySchema")
        );

        // ...and it holds the items that source carried, and only those: an object outside the
        // declared prefix is no part of the import.
        let held = item_keys(&router, &name).await;
        let expected: Vec<String> = row
            .expected_keys
            .iter()
            .map(|key| (*key).to_string())
            .collect();
        assert_eq!(
            held, expected,
            "case {case:?}: expected the table to hold the items of the declared source \
             {expected:?}, got {held:?}"
        );

        // The properties `TableCreationParameters` has no member for are in force on the table
        // the import created, each read back through the call that owns it.
        if let Some(table_class) = row.table_class {
            let reported = table
                .pointer("/TableClassSummary/TableClass")
                .and_then(Value::as_str);
            assert_eq!(
                reported,
                Some(table_class),
                "case {case:?}: expected the declared table class, got {reported:?} in {table}"
            );
        }
        if let Some(attribute) = row.ttl_attribute {
            let (_, answered) =
                dynamodb(&router, "DescribeTimeToLive", &json!({"TableName": name})).await;
            assert_eq!(
                answered
                    .pointer("/TimeToLiveDescription/AttributeName")
                    .and_then(Value::as_str),
                Some(attribute),
                "case {case:?}: expected the declared Time to Live attribute, got {answered}"
            );
        }
        if let Some(view_type) = row.stream_view_type {
            assert_eq!(
                table
                    .pointer("/StreamSpecification/StreamViewType")
                    .and_then(Value::as_str),
                Some(view_type),
                "case {case:?}: expected the table to capture in {view_type:?}, got {:?}",
                table.get("StreamSpecification")
            );
        }
        if !row.tags.is_empty() {
            let held = table_tags(&router, &name, row.tags).await;
            let wanted: Vec<(String, String)> = row
                .tags
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect();
            assert_eq!(
                held, wanted,
                "case {case:?}: expected the declared tags {wanted:?}, got {held:?}"
            );
        }
    }
}

/// RULE: the source is WRITE-ONLY — no read of the owning service reports what a table was
/// filled from — so a drift check over an imported table compares only the properties that
/// service answers for: the resource is `IN_SYNC`, and the actual properties carry no
/// `ImportSourceSpecification` while the declaration does.
#[tokio::test]
async fn the_import_source_is_absent_from_the_tables_read_model() {
    let case = "an imported table nothing touched";
    let stack = "ddb-import-write-only";
    let router = router();
    // The declaration lists its attribute definitions in an order of its own — the list is a
    // set keyed by attribute name — and the sort key is one of them, so what the read model
    // reports is the configuration the service answers for, aligned to the declaration.
    let definitions = json!([
        {"AttributeName": "sk", "AttributeType": "N"},
        {"AttributeName": "pk", "AttributeType": "S"},
    ]);
    let row = Row {
        case,
        stack,
        bucket: "import-source-write-only",
        objects: vec![(
            "items/first.json",
            json!({"Item": {"pk": {"S": "w1"}, "sk": {"N": "7"}, "note": {"S": "alpha"}}})
                .to_string(),
        )],
        source: json!({"S3KeyPrefix": "items/", "InputFormat": "DYNAMODB_JSON"}),
        declared_name: Some("imported-write-only-table"),
        declared: json!({
            "BillingMode": "PAY_PER_REQUEST",
            "AttributeDefinitions": definitions,
            "KeySchema": [
                {"AttributeName": "pk", "KeyType": "HASH"},
                {"AttributeName": "sk", "KeyType": "RANGE"},
            ],
            "Tags": [{"Key": "Tier", "Value": "gold"}],
        }),
        expected_keys: &["w1"],
        table_class: None,
        ttl_attribute: None,
        stream_view_type: None,
        tags: &[("Tier", "gold")],
    };
    stage(&router, case, row.bucket, &row.objects).await;
    deployed(&router, case, stack, &template(properties(&row))).await;

    // The check is run again until it reports the resource in sync or a generous deadline
    // passes: a tag write of the owning service is eventually consistent, so a check carried
    // out inside that propagation span reports the set its reader can see.
    let mut last = Vec::new();
    let mut in_sync = false;
    for _ in 0..POLLS {
        let (detection_status, stack_drift, _) = settled_detection(case, &router, stack).await;
        assert_eq!(
            detection_status,
            drift_detection_status::DETECTION_COMPLETE,
            "case {case:?}: expected the detection to complete, got {detection_status:?}"
        );
        let report = drift_report(case, &router, stack).await;
        let record = record_of(case, &report, "Table");
        last = record.differences.clone();
        in_sync = record.status == resource_drift_status::IN_SYNC && stack_drift == "IN_SYNC";
        if in_sync {
            break;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    assert!(
        in_sync,
        "case {case:?}: expected a table nothing touched to be reported in sync, got the \
         differences {last:?}"
    );

    let (status_code, body) = call(
        &router,
        "DescribeStackResourceDrifts",
        &[member("StackName", stack)],
    )
    .await;
    assert_eq!(
        status_code, 200,
        "case {case:?}: DescribeStackResourceDrifts answered {status_code} with {body}"
    );
    let expected_properties = xml_text(&body, "ExpectedProperties").unwrap_or_default();
    let actual_properties = xml_text(&body, "ActualProperties").unwrap_or_default();
    assert!(
        expected_properties.contains("ImportSourceSpecification"),
        "case {case:?}: expected the declaration to be reported in full, got \
         {expected_properties}"
    );
    assert!(
        !actual_properties.contains("ImportSourceSpecification"),
        "case {case:?}: expected the write-only property to be absent from what the service \
         reports, got {actual_properties}"
    );
    // ...while a property that service's own read DOES answer for is there: the read model is
    // what the reads report, which the table's own name is part of.
    let reported: Value = serde_json::from_str(&actual_properties).unwrap_or_else(|error| {
        panic!("case {case:?}: {actual_properties:?} is not a document: {error}")
    });
    assert_eq!(
        reported.get("TableName").and_then(Value::as_str),
        row.declared_name,
        "case {case:?}: expected the read model to name the table, got {reported}"
    );
    assert_eq!(
        reported.get("AttributeDefinitions"),
        Some(&definitions),
        "case {case:?}: expected the read model to carry the declared attribute definitions, \
         got {reported}"
    );
    // ...and the tag set, which that service reports through a read of its own rather than as
    // a member of the table's description.
    assert_eq!(
        reported.get("Tags"),
        Some(&json!([{"Key": "Tier", "Value": "gold"}])),
        "case {case:?}: expected the read model to carry the declared tags, got {reported}"
    );
}

/// The two prefixes the update tests move a table's source between, and the items staged under
/// each: the FIRST deployment reads one, the update the other, so what the table holds says
/// which source the deployment acted on.
const FIRST_PREFIX: &str = "first/";
const SECOND_PREFIX: &str = "second/";

/// The bucket both prefixes live in, staged once per test.
async fn stage_both_prefixes(router: &MultiServiceRouter, case: &str, bucket: &str) {
    stage(
        router,
        case,
        bucket,
        &[
            (
                "first/items.json",
                exported_json(&[("one", "from the first prefix")]),
            ),
            (
                "second/items.json",
                exported_json(&[("two", "from the second prefix")]),
            ),
        ],
    )
    .await;
}

/// The physical id the stack reports for its table.
async fn physical_id(router: &MultiServiceRouter, case: &str, stack: &str) -> String {
    let (status_code, body) = call(
        router,
        "DescribeStackResource",
        &[
            member("StackName", stack),
            member("LogicalResourceId", "Table"),
        ],
    )
    .await;
    assert_eq!(
        status_code, 200,
        "case {case:?}: DescribeStackResource answered {status_code} with {body}"
    );
    xml_text(&body, "PhysicalResourceId").unwrap_or_default()
}

/// RULE: the source is CREATE-ONLY — DynamoDB publishes no call that imports into a table that
/// exists — so an update that names another source REPLACES the table: the stack publishes a
/// new table, filled from the new prefix, and the one it replaced is gone.
#[tokio::test]
async fn changing_the_source_replaces_an_unnamed_table_with_the_new_prefixs_items() {
    let case = "an unnamed table whose source the update moves";
    let stack = "ddb-import-replaced";
    let bucket = "import-source-replaced";
    let router = router();
    stage_both_prefixes(&router, case, bucket).await;
    let declaration = |prefix: &str| {
        template(properties(&Row {
            case,
            stack,
            bucket,
            objects: Vec::new(),
            source: json!({"S3KeyPrefix": prefix, "InputFormat": "DYNAMODB_JSON"}),
            declared_name: None,
            declared: json!({"BillingMode": "PAY_PER_REQUEST"}),
            expected_keys: &[],
            table_class: None,
            ttl_attribute: None,
            stream_view_type: None,
            tags: &[],
        }))
    };

    deployed(&router, case, stack, &declaration(FIRST_PREFIX)).await;
    let before = physical_id(&router, case, stack).await;
    let held = item_keys(&router, &before).await;
    assert_eq!(
        held,
        vec!["one".to_string()],
        "case {case:?}: expected the first deployment to read the first prefix, got {held:?}"
    );

    update_stack(&router, case, stack, &declaration(SECOND_PREFIX)).await;
    let settled = settled_stack(&router, case, stack).await;
    let reported = xml_text(&settled, "StackStatus").unwrap_or_default();
    assert_eq!(
        reported,
        status::UPDATE_COMPLETE,
        "case {case:?}: expected the replacement to be carried out, got {reported:?} because \
         {:?}",
        failure_reasons(&router, stack).await
    );
    let after = physical_id(&router, case, stack).await;
    assert_ne!(
        after, before,
        "case {case:?}: expected the replacement to be a different table, got {after:?}"
    );
    let held = item_keys(&router, &after).await;
    assert_eq!(
        held,
        vec!["two".to_string()],
        "case {case:?}: expected the replacement to hold the new prefix's items, got {held:?}"
    );
    // The table the replacement superseded is taken down afterwards, which that service's own
    // read is what reports: looked at again until it is gone.
    let mut still_held = true;
    for _ in 0..POLLS {
        still_held = describe_table(&router, &before).await.is_some();
        if !still_held {
            break;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    assert!(
        !still_held,
        "case {case:?}: expected the replaced table {before:?} to be taken down, DynamoDB still \
         holds it"
    );
}

/// RULE, the other half: a replacement cannot be created under the identity the resource it
/// replaces still holds, so an update that names another source for a CUSTOM-NAMED table is
/// refused — nothing is asked of DynamoDB, and the table keeps the items it was filled with.
#[tokio::test]
async fn changing_the_source_of_a_named_table_is_refused_and_the_items_are_kept() {
    let case = "a custom-named table whose source the update moves";
    let stack = "ddb-import-refused";
    let bucket = "import-source-refused";
    let table = "imported-named-table";
    let router = router();
    stage_both_prefixes(&router, case, bucket).await;
    let declaration = |prefix: &str| {
        template(properties(&Row {
            case,
            stack,
            bucket,
            objects: Vec::new(),
            source: json!({"S3KeyPrefix": prefix, "InputFormat": "DYNAMODB_JSON"}),
            declared_name: Some(table),
            declared: json!({"BillingMode": "PAY_PER_REQUEST"}),
            expected_keys: &[],
            table_class: None,
            ttl_attribute: None,
            stream_view_type: None,
            tags: &[],
        }))
    };

    deployed(&router, case, stack, &declaration(FIRST_PREFIX)).await;
    let created = describe_table(&router, table)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: expected DynamoDB to hold {table}"));

    update_stack(&router, case, stack, &declaration(SECOND_PREFIX)).await;
    let settled = settled_stack(&router, case, stack).await;
    let reported = xml_text(&settled, "StackStatus").unwrap_or_default();
    assert_eq!(
        reported,
        status::UPDATE_ROLLBACK_COMPLETE,
        "case {case:?}: expected the refused replacement to roll the stack back, got \
         {reported:?}"
    );
    let reason = resource_event_reason(&router, stack, "Table", "UPDATE_FAILED").await;
    assert!(
        reason.contains(table) && reason.contains("custom-named resource requires replacing"),
        "case {case:?}: expected the refusal to name the table to rename, got {reason:?}"
    );

    // Nothing was asked of the owning service: the table is the one the create made, with the
    // items the first prefix carried.
    let held_now = describe_table(&router, table)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: expected DynamoDB to still hold {table}"));
    assert_eq!(
        held_now.get("TableId"),
        created.get("TableId"),
        "case {case:?}: expected the very table the create made, got {:?} against {:?}",
        held_now.get("TableId"),
        created.get("TableId")
    );
    assert_eq!(
        held_now.get("TableArn").and_then(Value::as_str),
        Some(format!("arn:aws:dynamodb:{REGION}:{ACCOUNT_ID}:table/{table}").as_str()),
        "case {case:?}: expected the documented table ARN, got {:?}",
        held_now.get("TableArn")
    );
    let held = item_keys(&router, table).await;
    assert_eq!(
        held,
        vec!["one".to_string()],
        "case {case:?}: expected the refused update to leave the items it had, got {held:?}"
    );
}
