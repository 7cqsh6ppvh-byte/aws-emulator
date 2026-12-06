// SPDX-License-Identifier: CC0-1.0

//! The Amazon AppFlow FLOW a stack declares, end to end — beside the two Amazon S3 buckets it
//! transfers between and the bucket policies that let it.
//!
//! RULE: a resource type Amazon Web Services publishes is one a template may DECLARE, and a
//! declaration of it is deployed by calling the service that OWNS the type — so the handle the
//! stack publishes (`Ref`) resolves in that service, the value the type publishes
//! (`Fn::GetAtt FlowArn`) is the one that service reported, the declaration reaches it in the
//! spelling its own API uses, deleting the stack takes the resource away there, and what that
//! service REFUSES is a failed resource rolled back rather than a template-format error.
//! `Template format error: Unrecognized resource types: [<types>]` is reserved for a type
//! CloudFormation does not know, and no assertion here may ever see it for `AWS::AppFlow::Flow`.
//!
//! The rows of the deploy table differ along what the rule generalises over: the trigger the
//! flow runs on (and so the status Amazon AppFlow stores it in), whether the destination
//! declares an output format and a prefix at all, the output file type, the shape of the task
//! list (a whole-record map against a projection plus a per-field map, which is also what
//! exercises `TaskProperties` — a list of pairs in the template, a MAP on the wire), whether the
//! declaration states a description and tags, and whether it names a `FlowStatus` of its own.
//!
//! The rollback leg differs in the one thing that decides it: whether the DESTINATION bucket
//! carries a policy granting the AppFlow service principal the write a run takes. What it
//! asserts about the failed resource is the WORDING the owning service's refusal is reported
//! with — AppFlow's own missing-permitted-actions sentence, naming the bucket, the action and
//! the principal — never a template-format error and never a success.
//!
//! Everything goes over the wire each service speaks through the one router `harness.rs` builds —
//! the CloudFormation calls over its awsQuery wire, the AppFlow calls over its `restJson1` wire,
//! the Amazon S3 calls over its REST wire — so what is asserted is what a client that deploys
//! the template and then calls those services observes.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, create_stack, failed_resource_reason, member, router, settled_stack,
    settled_stack_status, stack_event_reasons, xml_text, REGION,
};
use crate::stack_lifecycle::output_value;

/// The resource type under test, and the two types the flow transfers between.
const FLOW: &str = "AWS::AppFlow::Flow";
const BUCKET: &str = "AWS::S3::Bucket";
const BUCKET_POLICY: &str = "AWS::S3::BucketPolicy";

/// The fixed text CloudFormation refuses a template declaring a type it does NOT know with,
/// which no assertion here may ever see.
const UNRECOGNIZED_TYPES: &str = "Unrecognized resource types";

/// The account this emulator serves, which every ARN it mints carries.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The terminal `StackStatus` values this suite waits for.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";

/// The resource status a resource whose create failed is recorded in.
const CREATE_FAILED: &str = "CREATE_FAILED";

/// The service principal Amazon AppFlow reads a source bucket and writes a destination bucket
/// AS, and so the principal a bucket policy has to grant those actions to.
const APPFLOW_PRINCIPAL: &str = "appflow.amazonaws.com";

/// The actions AppFlow's published SOURCE and DESTINATION bucket policies grant: a run lists the
/// source bucket and reads each object under the flow's prefix, and writes an object at the
/// destination.
const SOURCE_ACTIONS: [&str; 2] = ["s3:ListBucket", "s3:GetObject"];
const DESTINATION_ACTIONS: [&str; 1] = ["s3:PutObject"];

/// The logical ids every template declares, and the output keys it publishes the flow's two
/// handles under.
const SOURCE_BUCKET_ID: &str = "RecordsIn";
const DESTINATION_BUCKET_ID: &str = "RecordsOut";
const SOURCE_POLICY_ID: &str = "RecordsInPolicy";
const DESTINATION_POLICY_ID: &str = "RecordsOutPolicy";
const FLOW_ID: &str = "Transfer";
const FLOW_REF_OUTPUT: &str = "FlowRef";
const FLOW_ARN_OUTPUT: &str = "FlowArn";

/// Call one Amazon AppFlow operation over the `restJson1` wire its model declares.
async fn appflow(router: &MultiServiceRouter, uri: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://appflow.{REGION}.amazonaws.com{uri}"))
        .header("host", format!("appflow.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/appflow/\
                 aws4_request, SignedHeaders=host, Signature=0123456789abcdef"
            ),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The flow Amazon AppFlow holds under `name`, or `None` when it holds none — that service's own
/// read, which is what says whether the deployment really created anything.
async fn held_flow(router: &MultiServiceRouter, name: &str) -> Option<Value> {
    let (status, body) = appflow(router, "/describe-flow", &json!({ "flowName": name })).await;
    if status == 200 {
        Some(body)
    } else {
        None
    }
}

/// The bucket policy AppFlow asks a caller to place on a bucket it reads or writes: an `Allow` of
/// `actions`, to the AppFlow service principal, on the bucket and on every object in it, confined
/// to this account's flows.
fn appflow_bucket_policy(bucket_id: &str, actions: &[&str]) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowAppFlow",
            "Effect": "Allow",
            "Principal": { "Service": APPFLOW_PRINCIPAL },
            "Action": actions,
            "Resource": [
                { "Fn::GetAtt": [bucket_id, "Arn"] },
                { "Fn::Join": ["", [{ "Fn::GetAtt": [bucket_id, "Arn"] }, "/*"]] },
            ],
            "Condition": { "StringEquals": { "aws:SourceAccount": ACCOUNT } },
        }],
    })
}

/// One row of [`a_declared_flow_is_created_in_appflow`]: how the flow is triggered, what it
/// writes and what it declares about itself.
struct DeployRow {
    case: &'static str,
    stack: &'static str,
    source_bucket: &'static str,
    destination_bucket: &'static str,
    flow: &'static str,
    /// The trigger the flow runs on (`OnDemand` or `Scheduled`), and the status AppFlow stores a
    /// flow with that trigger in.
    trigger: &'static str,
    expected_status: &'static str,
    /// The `FlowStatus` the declaration states, where it states one at all.
    declared_status: Option<&'static str>,
    /// The output file type the destination declares, or `None` for a destination that declares
    /// no output format at all.
    file_type: Option<&'static str>,
    /// The prefix the destination writes under, where it declares one.
    destination_prefix: Option<&'static str>,
    /// Whether the task list is a whole-record map (`Map_all`, carrying `TaskProperties`) or a
    /// projection plus a per-field map.
    maps_every_field: bool,
    description: Option<&'static str>,
    tags: &'static [(&'static str, &'static str)],
}

/// The tasks a row declares: either one `Map_all` whose `TaskProperties` list names the fields it
/// excludes, or a `Filter` projecting two fields with a `Map` renaming one of them.
fn tasks(maps_every_field: bool) -> Value {
    if maps_every_field {
        json!([{
            "TaskType": "Map_all",
            "SourceFields": [],
            "ConnectorOperator": { "S3": "NO_OP" },
            "TaskProperties": [
                { "Key": "EXCLUDE_SOURCE_FIELDS_LIST", "Value": "[]" },
            ],
        }])
    } else {
        json!([
            {
                "TaskType": "Filter",
                "SourceFields": ["id", "amount"],
                "ConnectorOperator": { "S3": "PROJECTION" },
            },
            {
                "TaskType": "Map",
                "SourceFields": ["amount"],
                "DestinationField": "total",
                "ConnectorOperator": { "S3": "NO_OP" },
            },
        ])
    }
}

/// The trigger a row declares: a bare `OnDemand` trigger, or a `Scheduled` one whose properties
/// the type states as the scheduled settings themselves.
fn trigger_config(trigger: &str) -> Value {
    if trigger == "Scheduled" {
        json!({
            "TriggerType": "Scheduled",
            "TriggerProperties": {
                "ScheduleExpression": "rate(1hours)",
                "DataPullMode": "Incremental",
                "TimeZone": "America/New_York",
            },
        })
    } else {
        json!({ "TriggerType": trigger })
    }
}

/// The destination the row declares: the bucket the stack created, with the output format and the
/// prefix the row states, where it states them.
fn destination(row: &DeployRow) -> Value {
    let mut properties = json!({ "BucketName": { "Ref": DESTINATION_BUCKET_ID } });
    let members = properties
        .as_object_mut()
        .expect("the destination's properties are an object");
    if let Some(prefix) = row.destination_prefix {
        members.insert("BucketPrefix".to_string(), json!(prefix));
    }
    if let Some(file_type) = row.file_type {
        members.insert(
            "S3OutputFormatConfig".to_string(),
            json!({
                "FileType": file_type,
                "AggregationConfig": { "AggregationType": "None" },
                "PrefixConfig": { "PrefixType": "PATH" },
            }),
        );
    }
    json!({
        "ConnectorType": "S3",
        "DestinationConnectorProperties": { "S3": properties },
    })
}

/// The whole template a row deploys: the two buckets, the policies that let AppFlow use them and
/// the flow between them, with the flow's two published handles as outputs.
///
/// `destination_is_granted` is what the rollback leg turns off: a destination bucket with no
/// policy at all is one AppFlow may not write, which is that service's refusal.
fn template(row: &DeployRow, destination_is_granted: bool) -> String {
    let mut flow_properties = json!({
        "FlowName": row.flow,
        "TriggerConfig": trigger_config(row.trigger),
        "SourceFlowConfig": {
            "ConnectorType": "S3",
            "SourceConnectorProperties": {
                "S3": {
                    "BucketName": { "Ref": SOURCE_BUCKET_ID },
                    "BucketPrefix": "orders",
                    "S3InputFormatConfig": { "S3InputFileType": "JSON" },
                },
            },
        },
        "DestinationFlowConfigList": [destination(row)],
        "Tasks": tasks(row.maps_every_field),
    });
    let members = flow_properties
        .as_object_mut()
        .expect("the flow's properties are an object");
    if let Some(description) = row.description {
        members.insert("Description".to_string(), json!(description));
    }
    if let Some(status) = row.declared_status {
        members.insert("FlowStatus".to_string(), json!(status));
    }
    if !row.tags.is_empty() {
        members.insert(
            "Tags".to_string(),
            Value::Array(
                row.tags
                    .iter()
                    .map(|(key, value)| json!({ "Key": key, "Value": value }))
                    .collect(),
            ),
        );
    }

    let mut resources = json!({
        SOURCE_BUCKET_ID: {
            "Type": BUCKET,
            "Properties": { "BucketName": row.source_bucket },
        },
        DESTINATION_BUCKET_ID: {
            "Type": BUCKET,
            "Properties": { "BucketName": row.destination_bucket },
        },
        SOURCE_POLICY_ID: {
            "Type": BUCKET_POLICY,
            "Properties": {
                "Bucket": { "Ref": SOURCE_BUCKET_ID },
                "PolicyDocument": appflow_bucket_policy(SOURCE_BUCKET_ID, &SOURCE_ACTIONS),
            },
        },
    });
    let declared = resources
        .as_object_mut()
        .expect("the resources are an object");
    // The flow is created after the grants it needs are in force, which is what `DependsOn`
    // states: a `Ref` to a bucket orders the flow after the BUCKET, not after its policy.
    let mut depends_on = vec![Value::String(SOURCE_POLICY_ID.to_string())];
    if destination_is_granted {
        declared.insert(
            DESTINATION_POLICY_ID.to_string(),
            json!({
                "Type": BUCKET_POLICY,
                "Properties": {
                    "Bucket": { "Ref": DESTINATION_BUCKET_ID },
                    "PolicyDocument": appflow_bucket_policy(
                        DESTINATION_BUCKET_ID,
                        &DESTINATION_ACTIONS,
                    ),
                },
            }),
        );
        depends_on.push(Value::String(DESTINATION_POLICY_ID.to_string()));
    }
    declared.insert(
        FLOW_ID.to_string(),
        json!({
            "Type": FLOW,
            "DependsOn": Value::Array(depends_on),
            "Properties": flow_properties,
        }),
    );

    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": resources,
        "Outputs": {
            FLOW_REF_OUTPUT: { "Value": { "Ref": FLOW_ID } },
            FLOW_ARN_OUTPUT: { "Value": { "Fn::GetAtt": [FLOW_ID, "FlowArn"] } },
        },
    })
    .to_string()
}

/// A declared `AWS::AppFlow::Flow` is CREATED in Amazon AppFlow itself, under the name the stack
/// published, carrying the definition the template declared in that service's own spelling — and
/// deleting the stack takes it away there.
#[tokio::test]
async fn a_declared_flow_is_created_in_appflow() {
    let rows = [
        DeployRow {
            case: "an on-demand CSV transfer with a whole-record map",
            stack: "appflow-flow-on-demand",
            source_bucket: "appflow-flow-on-demand-in",
            destination_bucket: "appflow-flow-on-demand-out",
            flow: "appflow-flow-on-demand",
            trigger: "OnDemand",
            expected_status: "Active",
            declared_status: None,
            file_type: Some("CSV"),
            destination_prefix: Some("archive"),
            maps_every_field: true,
            description: Some("Moves the day of orders to the archive bucket"),
            tags: &[("Team", "data-platform"), ("Tier", "bronze")],
        },
        DeployRow {
            case: "an on-demand transfer declaring no output format and no prefix",
            stack: "appflow-flow-sparse",
            source_bucket: "appflow-flow-sparse-in",
            destination_bucket: "appflow-flow-sparse-out",
            flow: "appflow-flow-sparse",
            trigger: "OnDemand",
            expected_status: "Active",
            declared_status: None,
            file_type: None,
            destination_prefix: None,
            maps_every_field: false,
            description: None,
            tags: &[],
        },
        DeployRow {
            case: "a scheduled JSON transfer left in the status AppFlow stores it in",
            stack: "appflow-flow-scheduled",
            source_bucket: "appflow-flow-scheduled-in",
            destination_bucket: "appflow-flow-scheduled-out",
            flow: "appflow-flow-scheduled",
            trigger: "Scheduled",
            expected_status: "Draft",
            declared_status: None,
            file_type: Some("JSON"),
            destination_prefix: None,
            maps_every_field: false,
            description: None,
            tags: &[("Team", "analytics")],
        },
        DeployRow {
            case: "a scheduled transfer the declaration activates",
            stack: "appflow-flow-activated",
            source_bucket: "appflow-flow-activated-in",
            destination_bucket: "appflow-flow-activated-out",
            flow: "appflow-flow-activated",
            trigger: "Scheduled",
            expected_status: "Active",
            declared_status: Some("Active"),
            file_type: Some("PARQUET"),
            destination_prefix: Some("partitioned"),
            maps_every_field: true,
            description: Some("Hourly incremental pull"),
            tags: &[],
        },
    ];

    // ONE emulator for every row: assembling the service set is the costly part of a deployment
    // test, and the rows are kept apart by naming every resource they declare distinctly.
    let router = router();
    for row in &rows {
        // BOXED: the per-row deployment's own future is large (a whole stack lifecycle over the
        // assembled emulator), so it is built on the heap rather than inside this test's future.
        Box::pin(deployed_and_torn_down(&router, row)).await;
    }
}

/// Deploy `row`'s stack on `router`, assert everything the rule says about it, and tear it down
/// again — one row of [`a_declared_flow_is_created_in_appflow`]'s table.
async fn deployed_and_torn_down(router: &MultiServiceRouter, row: &DeployRow) {
    let case = row.case;
    let (status, created) = create_stack(router, row.stack, &template(row, true), &[]).await;
    assert!(
        !created.contains(UNRECOGNIZED_TYPES),
        "case {case:?}: {FLOW} is a type CloudFormation publishes, so the template-format \
         refusal is never the answer; got {created}"
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with {created}"
    );

    let described = settled_stack(case, router, REGION, row.stack).await;
    assert_eq!(
        xml_text(&described, "StackStatus").unwrap_or_default(),
        CREATE_COMPLETE,
        "case {case:?}: expected the stack to reach {CREATE_COMPLETE}, got {described}; the \
         events: {:?}",
        stack_event_reasons(router, REGION, row.stack).await
    );
    // The id the create published, which is what still addresses the stack once a completed
    // DELETE has taken its NAME out of the account's live stacks.
    let stack_id = xml_text(&created, "StackId").unwrap_or_default();

    // The two handles the type publishes, read where a client reads them.
    assert_eq!(
        output_value(&described, FLOW_REF_OUTPUT).as_deref(),
        Some(row.flow),
        "case {case:?}: expected Ref to publish the flow's name, got {described}"
    );
    assert_eq!(
        output_value(&described, FLOW_ARN_OUTPUT).as_deref(),
        Some(format!("arn:aws:appflow:{REGION}:{ACCOUNT}:flow/{}", row.flow).as_str()),
        "case {case:?}: expected the ARN AppFlow minted for the flow, got {described}"
    );

    // The flow EXISTS in the service that owns it, carrying what the declaration said — in that
    // service's own spelling of every member.
    let flow = held_flow(router, row.flow)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: AppFlow holds no flow {:?}", row.flow));
    assert_eq!(
        (
            flow.get("flowName").and_then(Value::as_str),
            flow.get("flowStatus").and_then(Value::as_str),
            flow.get("description").and_then(Value::as_str),
            flow.pointer("/triggerConfig/triggerType")
                .and_then(Value::as_str),
            flow.pointer("/sourceFlowConfig/sourceConnectorProperties/S3/bucketName")
                .and_then(Value::as_str),
            flow.pointer("/destinationFlowConfigList/0/destinationConnectorProperties/S3/bucketName")
                .and_then(Value::as_str),
        ),
        (
            Some(row.flow),
            Some(row.expected_status),
            row.description,
            Some(row.trigger),
            Some(row.source_bucket),
            Some(row.destination_bucket),
        ),
        "case {case:?}: expected the declared definition in AppFlow, got {flow}"
    );
    assert_eq!(
        flow.pointer("/destinationFlowConfigList/0/destinationConnectorProperties/S3/s3OutputFormatConfig/fileType")
            .and_then(Value::as_str),
        row.file_type,
        "case {case:?}: expected the declared output file type in AppFlow, got {flow}"
    );
    assert_eq!(
        flow.pointer("/destinationFlowConfigList/0/destinationConnectorProperties/S3/bucketPrefix")
            .and_then(Value::as_str),
        row.destination_prefix,
        "case {case:?}: expected the declared destination prefix in AppFlow, got {flow}"
    );
    // A `Scheduled` trigger's settings reach that service under the member its own
    // `TriggerProperties` nests them in, which is not where the type states them.
    if row.trigger == "Scheduled" {
        assert_eq!(
            flow.pointer("/triggerConfig/triggerProperties/Scheduled/scheduleExpression")
                .and_then(Value::as_str),
            Some("rate(1hours)"),
            "case {case:?}: expected the declared schedule under the Scheduled member, got {flow}"
        );
    }
    // A `Map_all` task's `TaskProperties` — a list of pairs in the template — reach that service
    // as the MAP its own member is.
    if row.maps_every_field {
        assert_eq!(
            flow.pointer("/tasks/0/taskProperties/EXCLUDE_SOURCE_FIELDS_LIST")
                .and_then(Value::as_str),
            Some("[]"),
            "case {case:?}: expected the declared task properties as a map, got {flow}"
        );
    } else {
        assert_eq!(
            (
                flow.pointer("/tasks/0/taskType").and_then(Value::as_str),
                flow.pointer("/tasks/1/destinationField")
                    .and_then(Value::as_str),
                flow.pointer("/tasks/1/connectorOperator/S3")
                    .and_then(Value::as_str),
            ),
            (Some("Filter"), Some("total"), Some("NO_OP")),
            "case {case:?}: expected the declared tasks in AppFlow, got {flow}"
        );
    }
    // The tags the declaration states reach the flow in the service that holds them, beside the
    // three CloudFormation records on every resource it provisions.
    for (key, value) in row.tags {
        assert_eq!(
            flow.pointer(&format!("/tags/{key}")).and_then(Value::as_str),
            Some(*value),
            "case {case:?}: expected the declared tag {key:?} on the flow, got {flow}"
        );
    }
    assert_eq!(
        flow.pointer("/tags/aws:cloudformation:logical-id")
            .and_then(Value::as_str),
        Some(FLOW_ID),
        "case {case:?}: expected CloudFormation's own tags on the flow, got {flow}"
    );

    // Deleting the stack takes the flow away in the service that holds it.
    let (deleted, body) = call(router, "DeleteStack", &[member("StackName", row.stack)]).await;
    assert_eq!(
        deleted, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {deleted} with {body}"
    );
    assert_eq!(
        settled_stack_status(case, router, REGION, &stack_id).await,
        DELETE_COMPLETE,
        "case {case:?}: expected the stack to reach {DELETE_COMPLETE}; the events: {:?}",
        stack_event_reasons(router, REGION, &stack_id).await
    );
    assert_eq!(
        held_flow(router, row.flow).await,
        None,
        "case {case:?}: expected AppFlow to hold no flow once the stack is gone"
    );
}

/// A flow whose DESTINATION bucket carries no policy permitting Amazon AppFlow to write it is
/// that service's own refusal, reported on the resource that failed and rolled back — never a
/// template-format error, and never a success.
#[tokio::test]
async fn a_flow_onto_an_ungranted_destination_rolls_the_stack_back() {
    let row = DeployRow {
        case: "the destination bucket carries no policy",
        stack: "appflow-flow-ungranted",
        source_bucket: "appflow-flow-ungranted-in",
        destination_bucket: "appflow-flow-ungranted-out",
        flow: "appflow-flow-ungranted",
        trigger: "OnDemand",
        expected_status: "Active",
        declared_status: None,
        file_type: Some("JSON"),
        destination_prefix: None,
        maps_every_field: true,
        description: None,
        tags: &[],
    };
    let router = router();
    // BOXED for the reason the deploy table's row is: the leg's own future is large, so it is
    // built on the heap rather than inside this test's future.
    Box::pin(rolled_back(&router, &row)).await;
}

/// The rollback leg itself: deploy the flow over a destination bucket nothing granted, and assert
/// what the deployment reports.
async fn rolled_back(router: &MultiServiceRouter, row: &DeployRow) {
    let case = row.case;
    let (status, created) = create_stack(router, row.stack, &template(row, false), &[]).await;
    assert!(
        !created.contains(UNRECOGNIZED_TYPES),
        "case {case:?}: {FLOW} is a type CloudFormation publishes, so the template-format \
         refusal is never the answer; got {created}"
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with {created}"
    );

    let settled = settled_stack_status(case, router, REGION, row.stack).await;
    let reasons = stack_event_reasons(router, REGION, row.stack).await;
    assert_eq!(
        settled, ROLLBACK_COMPLETE,
        "case {case:?}: expected the stack to reach {ROLLBACK_COMPLETE}; the events: {reasons:?}"
    );

    let reason =
        failed_resource_reason(case, router, REGION, row.stack, FLOW_ID, CREATE_FAILED).await;
    // The owning service's own sentence: the bucket it may not write, the action its policy does
    // not grant and the principal that grant has to name.
    for expected in [
        row.destination_bucket,
        "s3:putobject",
        APPFLOW_PRINCIPAL,
        "is missing the following permitted actions",
    ] {
        assert!(
            reason.contains(expected),
            "case {case:?}: expected the owning service's bucket-policy refusal to name \
             {expected:?}, got {reason:?}"
        );
    }
    assert!(
        !reasons
            .iter()
            .any(|reason| reason.contains(UNRECOGNIZED_TYPES)),
        "case {case:?}: the template-format refusal is never a resource's failure reason, got \
         {reasons:?}"
    );

    // And nothing was left behind in the service that would have owned it.
    assert_eq!(
        held_flow(router, row.flow).await,
        None,
        "case {case:?}: expected AppFlow to hold no flow for a resource that failed"
    );
}
