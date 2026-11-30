// SPDX-License-Identifier: CC0-1.0

//! An Amazon Personalize estate a CloudFormation stack declares EXISTS in Amazon Personalize:
//! the dataset group, the schema, the dataset and the event tracker a template states are
//! resources that service really holds, under the identifiers the stack publishes for them.
//!
//! The rule under test: **a stack reports a resource created only where the service that OWNS
//! the type really holds it, and the identifiers it publishes for the resource are the ones
//! that service answered** — so a stack that reached `CREATE_COMPLETE` with these types
//! declared is one whose client finds each resource in Amazon Personalize's own `List…`,
//! resolves it through that service's own `Describe…` by the identifier the stack published,
//! and is refused by THAT service when the declaration asks for something it will not take; a
//! stack that was deleted is one whose resources that service no longer holds.
//!
//! Two crates have to agree for the rule to hold (CloudFormation submits the template, computes
//! each resource's identity and makes the calls; Amazon Personalize serves them and holds the
//! estate), so the suite lives here: a crate-local test can only ever see one side of it.
//!
//! The rows differ along what the rule generalises over: the Region deployed in, which dataset
//! TYPE the dataset is (and so which required fields its schema declares and which ARN segment
//! Amazon Personalize keys it by), whether the declaration carries a `Domain` and a `RoleArn`,
//! whether an event tracker stands beside the dataset, the logical ids, which intrinsic each
//! resource names its dependency through (`Ref` and `Fn::GetAtt`), and the template spelling
//! (JSON with long-form intrinsics, YAML with the short-form tags).
//!
//! Nothing here is asserted about elapsed time: what is waited for is the stack reaching a
//! TERMINAL status, looked at again until it does ([`settled_stack`]).
//!
//! The awsQuery form encoder and the XML readers are the test crate's own
//! ([`crate::query_wire`]), not another copy.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{elements, form_encode, opt_element, outputs_of};

/// How long a wait for a stack to reach a TERMINAL status may run before the suite calls it a
/// failure. What is waited for is the CONDITION — the stack out of its `_IN_PROGRESS` statuses
/// — and the deadline is only a safety net so a wait that will never be satisfied still ends.
/// It is far above every clock-owed span involved, so a loaded host cannot decide the outcome.
const TERMINAL_DEADLINE: Duration = Duration::from_secs(120);

/// How long to wait between two looks at a condition that is not satisfied yet.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Amazon Personalize's signing name, which is also its ARN namespace (that model's own
/// `sigv4Name` and `awsService.arnNamespace`), and the `X-Amz-Target` prefix of its awsJson1_1
/// operations, which is its service shape's name.
const PERSONALIZE: &str = "personalize";
const PERSONALIZE_TARGET_PREFIX: &str = "AmazonPersonalize";

/// The account id every ARN this emulator mints carries.
const ACCOUNT: &str = "000000000000";

/// The key a row declares a dataset group's `KmsKeyArn` around. Amazon Personalize documents
/// the two key members as a PAIR — "supplying an IAM role is only valid when also specifying a
/// KMS key", and "if you specify a KMS key, you must also include an Identity and Access
/// Management (IAM) role that has permission to access the key" — so the row that declares one
/// declares both.
const KMS_KEY_ID: &str = "00000000-0000-0000-0000-000000000000";

/// The status a dataset group, a dataset and an event tracker Amazon Personalize has finished
/// creating report ("CREATE PENDING > CREATE IN_PROGRESS > ACTIVE").
const ACTIVE: &str = "ACTIVE";

/// The emulator with the services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them. Request authentication is off, as in every other suite
/// here; the in-process callbacks CloudFormation makes sign their requests either way (the
/// credential scope is what routes them).
///
/// Amazon Personalize EVENTS is mounted beside the control plane because the creates this
/// suite drives write to it: `CreateDataset` and `CreateEventTracker` record the targets they
/// mint in the ingestion registry that service reads, and a registration they cannot make is
/// their own refusal — so the estate is provisioned here against the same pair of services a
/// client's own calls reach, rather than against a control plane with nothing behind it.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_personalize_amazonpersonalize::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_personalizeevents_amazonpersonalizeevents::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in `region`, which is
/// what routes the request and what each handler reads its Region from.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire, signed for `region`.
async fn cloudformation(
    router: &MultiServiceRouter,
    region: &str,
    action: &str,
    members: &[(String, String)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{region}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation", region))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Submit one template for deployment under `stack_name`.
async fn create_stack(
    router: &MultiServiceRouter,
    region: &str,
    stack_name: &str,
    template: &str,
) -> (u16, String) {
    cloudformation(
        router,
        region,
        "CreateStack",
        &[
            ("StackName".to_string(), stack_name.to_string()),
            ("TemplateBody".to_string(), template.to_string()),
        ],
    )
    .await
}

/// [`cloudformation`] for a call whose only member is the stack it addresses.
async fn on_stack(
    router: &MultiServiceRouter,
    region: &str,
    action: &str,
    stack_name: &str,
) -> (u16, String) {
    cloudformation(
        router,
        region,
        action,
        &[("StackName".to_string(), stack_name.to_string())],
    )
    .await
}

/// Call one Amazon Personalize operation over the awsJson1_1 wire that service publishes,
/// signed for `region`.
async fn personalize(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{PERSONALIZE}.{region}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("{PERSONALIZE_TARGET_PREFIX}.{operation}"),
        )
        .header("authorization", authorization(PERSONALIZE, region))
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// One `List…` answer as the name-to-identifier map a client reads it as: every entry of
/// `items`, each paired from the `name` and the `arn_member` that ONE entry carries, so an
/// entry missing either half contributes nothing rather than misaligning the rest.
async fn listed(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    request: &Value,
    items: &str,
    arn_member: &str,
) -> BTreeMap<String, String> {
    let (status, answered) = personalize(router, region, operation, request).await;
    assert_eq!(
        status, 200,
        "{operation} in {region} must answer 200, got {status} with {answered}"
    );
    answered
        .get(items)
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| {
                    let name = entry.get("name").and_then(Value::as_str)?;
                    let arn = entry.get(arn_member).and_then(Value::as_str)?;
                    Some((name.to_string(), arn.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The dataset groups Amazon Personalize holds in `region`, by name.
async fn listed_dataset_groups(
    router: &MultiServiceRouter,
    region: &str,
) -> BTreeMap<String, String> {
    listed(
        router,
        region,
        "ListDatasetGroups",
        &json!({ "maxResults": 100 }),
        "datasetGroups",
        "datasetGroupArn",
    )
    .await
}

/// The schemas Amazon Personalize holds in `region`, by name.
async fn listed_schemas(router: &MultiServiceRouter, region: &str) -> BTreeMap<String, String> {
    listed(
        router,
        region,
        "ListSchemas",
        &json!({ "maxResults": 100 }),
        "schemas",
        "schemaArn",
    )
    .await
}

/// The datasets Amazon Personalize holds in the group `group_arn`, by name.
async fn listed_datasets(
    router: &MultiServiceRouter,
    region: &str,
    group_arn: &str,
) -> BTreeMap<String, String> {
    listed(
        router,
        region,
        "ListDatasets",
        &json!({ "datasetGroupArn": group_arn, "maxResults": 100 }),
        "datasets",
        "datasetArn",
    )
    .await
}

/// The event trackers Amazon Personalize holds in the group `group_arn`, by name.
async fn listed_event_trackers(
    router: &MultiServiceRouter,
    region: &str,
    group_arn: &str,
) -> BTreeMap<String, String> {
    listed(
        router,
        region,
        "ListEventTrackers",
        &json!({ "datasetGroupArn": group_arn, "maxResults": 100 }),
        "eventTrackers",
        "eventTrackerArn",
    )
    .await
}

/// What Amazon Personalize's own read reports for one resource, addressed by the ARN the stack
/// published: the entity under `reported`, or `None` for a resource that service does not hold.
async fn described(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    arn_member: &str,
    arn: &str,
    reported: &str,
) -> Option<Value> {
    let (status, answered) =
        personalize(router, region, operation, &json!({ arn_member: arn })).await;
    if status != 200 {
        return None;
    }
    answered.get(reported).cloned()
}

/// The stack's status once it is no longer `*_IN_PROGRESS`, with the `DescribeStacks` answer it
/// was read from: looked at again until it settles or [`TERMINAL_DEADLINE`] passes, so what the
/// suite waits for is the CONDITION rather than a span of the host's clock.
async fn settled_stack(
    router: &MultiServiceRouter,
    region: &str,
    stack_name: &str,
) -> (String, String) {
    let deadline = Instant::now() + TERMINAL_DEADLINE;
    loop {
        let (status, body) = on_stack(router, region, "DescribeStacks", stack_name).await;
        assert_eq!(
            status, 200,
            "DescribeStacks({stack_name}) must answer 200, got {status} with body {body}"
        );
        let reached = opt_element(&body, "StackStatus").unwrap_or_default();
        if !reached.ends_with("_IN_PROGRESS") || Instant::now() >= deadline {
            return (reached, body);
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The same wait for a stack being DELETED, which ends with the stack gone: a `DescribeStacks`
/// naming a stack by NAME stops resolving one that was deleted, which is the condition this
/// waits for — or a terminal status that is not a deletion in progress, which the caller then
/// judges. The deadline is the same safety net.
async fn deleted_stack(router: &MultiServiceRouter, region: &str, stack_name: &str) -> String {
    let deadline = Instant::now() + TERMINAL_DEADLINE;
    loop {
        let (status, body) = on_stack(router, region, "DescribeStacks", stack_name).await;
        if status != 200 {
            return body;
        }
        let reached = opt_element(&body, "StackStatus").unwrap_or_default();
        if !reached.ends_with("_IN_PROGRESS") || Instant::now() >= deadline {
            return body;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One Avro dataset schema, as the JSON TEXT a `Schema` property carries: the record named for
/// the dataset type, declaring every field that type requires.
///
/// Source: Amazon Personalize's own per-dataset-type required fields, as that service reports
/// them when a document leaves one out — an interactions record is keyed by user, item and
/// time; a users record by the user; an items record by the item.
fn avro_schema(record: &str, fields: &[&str]) -> String {
    json!({
        "type": "record",
        "name": record,
        "namespace": "com.amazonaws.personalize.schema",
        "fields": fields
            .iter()
            .map(|field| json!({
                "name": field,
                "type": if *field == "timestamp" { "long" } else { "string" },
            }))
            .collect::<Vec<Value>>(),
        "version": "1.0",
    })
    .to_string()
}

/// The ARN Amazon Personalize keys a resource of `path` by in `region`, which is what the stack
/// must publish for it.
fn personalize_arn(region: &str, path: &str) -> String {
    format!("arn:aws:{PERSONALIZE}:{region}:{ACCOUNT}:{path}")
}

/// The values the registry schema of `AWS::Personalize::Dataset` states for its `DatasetType`,
/// in the order that schema states them — which is the order a refusal lists them back in.
const DATASET_TYPE_VALUES: &[&str] = &["Interactions", "Items", "Users"];

/// How CloudFormation's own schema validation reports a `DatasetType` outside the set the
/// type's schema states: the rejected value beside the values the property admits.
fn enum_refusal(rejected: &str) -> String {
    format!(
        "{rejected} is not a valid enum value. Supported values: [{}]",
        DATASET_TYPE_VALUES.join(", ")
    )
}

/// Where that validation is reported: the JSON pointer of the judged value inside the template,
/// which is the rejected dataset's own `DatasetType`.
const REJECTED_DATASET_TYPE_PATH: &str = "/Resources/Rejected/Properties/DatasetType";

/// Every reason the stack's own events carry: the resource events' own
/// `ResourceStatusReason`, and the `ValidationStatusReason` of the validation rows its
/// operation events carry — the two places a refusal that failed a resource is reported.
async fn failure_reasons(
    router: &MultiServiceRouter,
    region: &str,
    stack_name: &str,
) -> Vec<String> {
    let (status, body) = on_stack(router, region, "DescribeStackEvents", stack_name).await;
    assert_eq!(
        status, 200,
        "DescribeStackEvents({stack_name}) must answer 200, got {status} with body {body}"
    );
    let mut reasons = elements(&body, "ResourceStatusReason");
    let (status, body) = on_stack(router, region, "DescribeEvents", stack_name).await;
    assert_eq!(
        status, 200,
        "DescribeEvents({stack_name}) must answer 200, got {status} with body {body}"
    );
    reasons.extend(elements(&body, "ValidationStatusReason"));
    reasons
}

/// The places the stack's operation events report a validation failure AT, each the JSON
/// pointer of the judged value inside the template.
async fn validation_paths(
    router: &MultiServiceRouter,
    region: &str,
    stack_name: &str,
) -> Vec<String> {
    let (status, body) = on_stack(router, region, "DescribeEvents", stack_name).await;
    assert_eq!(
        status, 200,
        "DescribeEvents({stack_name}) must answer 200, got {status} with body {body}"
    );
    elements(&body, "ValidationPath")
}

/// One row: a template declaring a Personalize estate, and what the row says each resource must
/// be read back as.
struct Row {
    case: &'static str,
    /// The Region the row deploys in, which is the Region every ARN carries.
    region: &'static str,
    stack_name: &'static str,
    /// The names the declaration states for the group, the schema, the dataset and — where the
    /// row declares one — the event tracker.
    group_name: &'static str,
    schema_name: &'static str,
    dataset_name: &'static str,
    tracker_name: Option<&'static str>,
    /// The dataset type the declaration states, as written, and the UPPER-CASE spelling Amazon
    /// Personalize identifies the type by, which its ARN's last segment carries.
    declared_dataset_type: &'static str,
    canonical_dataset_type: &'static str,
    /// The Avro record the row's schema declares.
    schema_record: &'static str,
    schema_fields: &'static [&'static str],
    /// The template body, built from the row.
    template: fn(&Row) -> String,
}

/// The JSON spelling of a row's template, with each resource naming its dependency through a
/// long-form intrinsic and every published identifier read back through an output.
fn json_template(row: &Row) -> String {
    let mut resources = json!({
        "TheGroup": {
            "Type": "AWS::Personalize::DatasetGroup",
            "Properties": { "Name": row.group_name },
        },
        "TheSchema": {
            "Type": "AWS::Personalize::Schema",
            "Properties": {
                "Name": row.schema_name,
                "Schema": avro_schema(row.schema_record, row.schema_fields),
            },
        },
        "TheDataset": {
            "Type": "AWS::Personalize::Dataset",
            "Properties": {
                "Name": row.dataset_name,
                "DatasetType": row.declared_dataset_type,
                "DatasetGroupArn": { "Ref": "TheGroup" },
                "SchemaArn": { "Fn::GetAtt": ["TheSchema", "SchemaArn"] },
            },
        },
    });
    let mut outputs = json!({
        "GroupRef": { "Value": { "Ref": "TheGroup" } },
        "GroupArn": { "Value": { "Fn::GetAtt": ["TheGroup", "DatasetGroupArn"] } },
        "SchemaRef": { "Value": { "Ref": "TheSchema" } },
        "DatasetRef": { "Value": { "Ref": "TheDataset" } },
        "DatasetArn": { "Value": { "Fn::GetAtt": ["TheDataset", "DatasetArn"] } },
    });
    if let Some(tracker_name) = row.tracker_name {
        resources["TheTracker"] = json!({
            "Type": "AWS::Personalize::EventTracker",
            "Properties": {
                "Name": tracker_name,
                "DatasetGroupArn": { "Fn::GetAtt": ["TheGroup", "DatasetGroupArn"] },
            },
        });
        outputs["TrackerRef"] = json!({ "Value": { "Ref": "TheTracker" } });
        outputs["TrackerTrackingId"] =
            json!({ "Value": { "Fn::GetAtt": ["TheTracker", "TrackingId"] } });
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": resources,
        "Outputs": outputs,
    })
    .to_string()
}

/// The YAML spelling of a row's template, with the short-form intrinsic tags and the group's
/// own `Domain` and `RoleArn` declared beside its name.
///
/// The Avro document is a SINGLE-QUOTED YAML scalar, which is what keeps it one scalar: a JSON
/// document carries double quotes and no single ones, so nothing in it needs escaping in that
/// style.
fn yaml_template(row: &Row) -> String {
    let schema = avro_schema(row.schema_record, row.schema_fields);
    let mut body = format!(
        "\
Resources:
  TheGroup:
    Type: AWS::Personalize::DatasetGroup
    Properties:
      Name: {group}
      Domain: ECOMMERCE
      RoleArn: 'arn:aws:iam::{ACCOUNT}:role/personalize-estate'
      KmsKeyArn: 'arn:aws:kms:{region}:{ACCOUNT}:key/{KMS_KEY_ID}'
  TheSchema:
    Type: AWS::Personalize::Schema
    Properties:
      Name: {schema_name}
      Domain: ECOMMERCE
      Schema: '{schema}'
  TheDataset:
    Type: AWS::Personalize::Dataset
    Properties:
      Name: {dataset}
      DatasetType: {dataset_type}
      DatasetGroupArn: !Ref TheGroup
      SchemaArn: !Ref TheSchema
",
        group = row.group_name,
        region = row.region,
        schema_name = row.schema_name,
        dataset = row.dataset_name,
        dataset_type = row.declared_dataset_type,
    );
    // Written line by line rather than as one multi-line literal, because a literal's lines
    // are INDENTED and YAML's are the structure: each line of the document is stated as the
    // document carries it.
    if let Some(tracker_name) = row.tracker_name {
        push_lines(
            &mut body,
            &[
                "  TheTracker:".to_string(),
                "    Type: AWS::Personalize::EventTracker".to_string(),
                "    Properties:".to_string(),
                format!("      Name: {tracker_name}"),
                "      DatasetGroupArn: !Ref TheGroup".to_string(),
            ],
        );
    }
    body.push_str(
        "\
Outputs:
  GroupRef:
    Value: !Ref TheGroup
  GroupArn:
    Value: !GetAtt TheGroup.DatasetGroupArn
  SchemaRef:
    Value: !Ref TheSchema
  DatasetRef:
    Value: !Ref TheDataset
  DatasetArn:
    Value: !GetAtt TheDataset.DatasetArn
",
    );
    if row.tracker_name.is_some() {
        push_lines(
            &mut body,
            &[
                "  TrackerRef:".to_string(),
                "    Value: !Ref TheTracker".to_string(),
                "  TrackerTrackingId:".to_string(),
                "    Value: !GetAtt TheTracker.TrackingId".to_string(),
            ],
        );
    }
    body
}

/// Append each line of a YAML document to `body`, one per line.
fn push_lines(body: &mut String, lines: &[String]) {
    for line in lines {
        body.push_str(line);
        body.push('\n');
    }
}

fn rows() -> Vec<Row> {
    vec![
        // The reported estate: the dataset group, the schema, the interactions dataset and the
        // event tracker beside each other, in the JSON spelling.
        Row {
            case: "group, schema, interactions dataset and event tracker",
            region: "us-east-1",
            stack_name: "personalize-estate-interactions",
            group_name: "estate-group-a",
            schema_name: "estate-schema-a",
            dataset_name: "estate-dataset-a",
            tracker_name: Some("estate-tracker-a"),
            declared_dataset_type: "Interactions",
            canonical_dataset_type: "INTERACTIONS",
            schema_record: "Interactions",
            schema_fields: &["user_id", "item_id", "timestamp"],
            template: json_template,
        },
        // Another dataset type, in another Region, with no event tracker: the dataset's own ARN
        // segment is the type, so the type is what the published identifier differs by.
        Row {
            case: "a users dataset in another Region, with no event tracker",
            region: "eu-west-2",
            stack_name: "personalize-estate-users",
            group_name: "estate-group-b",
            schema_name: "estate-schema-b",
            dataset_name: "estate-dataset-b",
            tracker_name: None,
            declared_dataset_type: "Users",
            canonical_dataset_type: "USERS",
            schema_record: "Users",
            schema_fields: &["user_id"],
            template: json_template,
        },
        // A third dataset type, in a third Region: the dataset's own ARN segment is the type,
        // so the type is what the published identifier differs by. An event tracker is only
        // declarable beside an INTERACTIONS dataset — "the event-interactions dataset the
        // events land in has to be there before the tracker is" — so neither of these two rows
        // declares one.
        Row {
            case: "an items dataset in a third Region, with no event tracker",
            region: "us-west-1",
            stack_name: "personalize-estate-items",
            group_name: "estate-group-c",
            schema_name: "estate-schema-c",
            dataset_name: "estate-dataset-c",
            tracker_name: None,
            declared_dataset_type: "Items",
            canonical_dataset_type: "ITEMS",
            schema_record: "Items",
            schema_fields: &["item_id"],
            template: json_template,
        },
        // The YAML spelling with short-form intrinsics, and a `Domain`, a `RoleArn` and a
        // `KmsKeyArn` on the group.
        Row {
            case: "the YAML spelling, with a domain group keyed by a KMS key",
            region: "ap-southeast-2",
            stack_name: "personalize-estate-yaml",
            group_name: "estate-group-d",
            schema_name: "estate-schema-d",
            dataset_name: "estate-dataset-d",
            tracker_name: Some("estate-tracker-d"),
            declared_dataset_type: "Interactions",
            canonical_dataset_type: "INTERACTIONS",
            schema_record: "Interactions",
            schema_fields: &["user_id", "item_id", "timestamp"],
            template: yaml_template,
        },
    ]
}

/// Every resource an `AWS::Personalize::*` declaration states is one Amazon Personalize really
/// holds, under the identifier the stack published for it: the group and the schema are among
/// the ones that service LISTS, the dataset and the tracker are among its group's, and each
/// one's own read resolves the published ARN and reports the declaration back.
#[tokio::test]
async fn a_stack_creates_the_personalize_estate_it_declares() {
    for row in rows() {
        let router = build_router();
        let case = row.case;
        let region = row.region;
        let template = (row.template)(&row);

        let (status, body) = create_stack(&router, region, row.stack_name, &template).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body} \
             for the template {template:?}"
        );
        let (stack_status, body) = settled_stack(&router, region, row.stack_name).await;
        assert_eq!(
            stack_status, "CREATE_COMPLETE",
            "case {case:?}: expected the stack to reach CREATE_COMPLETE, got {body}"
        );
        let outputs = outputs_of(&body);

        // The identifier the stack publishes for each resource is the ARN Amazon Personalize
        // keys it by, read the same whichever intrinsic the template published it through.
        let group_arn = personalize_arn(region, &format!("dataset-group/{}", row.group_name));
        let schema_arn = personalize_arn(region, &format!("schema/{}", row.schema_name));
        let dataset_arn = personalize_arn(
            region,
            &format!(
                "dataset/{}/{}",
                row.group_name, row.canonical_dataset_type
            ),
        );
        for (key, expected) in [
            ("GroupRef", &group_arn),
            ("GroupArn", &group_arn),
            ("SchemaRef", &schema_arn),
            ("DatasetRef", &dataset_arn),
            ("DatasetArn", &dataset_arn),
        ] {
            assert_eq!(
                outputs.get(key).map(String::as_str),
                Some(expected.as_str()),
                "case {case:?}: expected the {key} output to be {expected}, got {outputs:?}"
            );
        }

        // ...and each of them is a resource that service LISTS, under the name the declaration
        // stated and the ARN the stack published.
        let groups = listed_dataset_groups(&router, region).await;
        assert_eq!(
            groups.get(row.group_name).map(String::as_str),
            Some(group_arn.as_str()),
            "case {case:?}: expected Amazon Personalize to list the dataset group \
             {:?} as {group_arn}, got {groups:?}",
            row.group_name
        );
        let schemas = listed_schemas(&router, region).await;
        assert_eq!(
            schemas.get(row.schema_name).map(String::as_str),
            Some(schema_arn.as_str()),
            "case {case:?}: expected Amazon Personalize to list the schema {:?} as \
             {schema_arn}, got {schemas:?}",
            row.schema_name
        );
        let datasets = listed_datasets(&router, region, &group_arn).await;
        assert_eq!(
            datasets.get(row.dataset_name).map(String::as_str),
            Some(dataset_arn.as_str()),
            "case {case:?}: expected Amazon Personalize to list the dataset {:?} of \
             {group_arn} as {dataset_arn}, got {datasets:?}",
            row.dataset_name
        );

        // ...and each one's own read resolves the published ARN and reports what the
        // declaration asked for.
        let group = described(
            &router,
            region,
            "DescribeDatasetGroup",
            "datasetGroupArn",
            &group_arn,
            "datasetGroup",
        )
        .await
        .unwrap_or_else(|| panic!("case {case:?}: no dataset group at {group_arn}"));
        assert_eq!(
            group.get("name").and_then(Value::as_str),
            Some(row.group_name),
            "case {case:?}: expected the group to carry the declared name, got {group}"
        );
        assert_eq!(
            group.get("status").and_then(Value::as_str),
            Some(ACTIVE),
            "case {case:?}: expected the group a completed stack reports to be {ACTIVE}, got \
             {group}"
        );
        let schema = described(
            &router,
            region,
            "DescribeSchema",
            "schemaArn",
            &schema_arn,
            "schema",
        )
        .await
        .unwrap_or_else(|| panic!("case {case:?}: no schema at {schema_arn}"));
        assert_eq!(
            schema.get("schema").and_then(Value::as_str),
            Some(avro_schema(row.schema_record, row.schema_fields).as_str()),
            "case {case:?}: expected the schema to hold the declared Avro document, got {schema}"
        );
        let dataset = described(
            &router,
            region,
            "DescribeDataset",
            "datasetArn",
            &dataset_arn,
            "dataset",
        )
        .await
        .unwrap_or_else(|| panic!("case {case:?}: no dataset at {dataset_arn}"));
        assert_eq!(
            dataset.get("datasetType").and_then(Value::as_str),
            Some(row.canonical_dataset_type),
            "case {case:?}: expected the dataset to be of the declared type, got {dataset}"
        );
        assert_eq!(
            dataset.get("schemaArn").and_then(Value::as_str),
            Some(schema_arn.as_str()),
            "case {case:?}: expected the dataset to be read against the declared schema, got \
             {dataset}"
        );

        // The EVENT TRACKER, where the row declares one: it is listed in its group, its
        // published ARN resolves, and the tracking id the stack publishes is the one that
        // service minted for it — a value no naming rule could compute.
        let Some(tracker_name) = row.tracker_name else {
            continue;
        };
        let tracker_arn = personalize_arn(region, &format!("event-tracker/{tracker_name}"));
        assert_eq!(
            outputs.get("TrackerRef").map(String::as_str),
            Some(tracker_arn.as_str()),
            "case {case:?}: expected the TrackerRef output to be {tracker_arn}, got {outputs:?}"
        );
        let trackers = listed_event_trackers(&router, region, &group_arn).await;
        assert_eq!(
            trackers.get(tracker_name).map(String::as_str),
            Some(tracker_arn.as_str()),
            "case {case:?}: expected Amazon Personalize to list the event tracker \
             {tracker_name:?} of {group_arn} as {tracker_arn}, got {trackers:?}"
        );
        let tracker = described(
            &router,
            region,
            "DescribeEventTracker",
            "eventTrackerArn",
            &tracker_arn,
            "eventTracker",
        )
        .await
        .unwrap_or_else(|| panic!("case {case:?}: no event tracker at {tracker_arn}"));
        assert_eq!(
            tracker.get("datasetGroupArn").and_then(Value::as_str),
            Some(group_arn.as_str()),
            "case {case:?}: expected the tracker to receive the declared group's events, got \
             {tracker}"
        );
        assert_eq!(
            outputs.get("TrackerTrackingId").map(String::as_str),
            tracker.get("trackingId").and_then(Value::as_str),
            "case {case:?}: expected the published tracking id to be the one Amazon Personalize \
             minted ({tracker}), got {outputs:?}"
        );
    }
}

/// Deleting the stack takes the estate away in Amazon Personalize itself: nothing the stack
/// created is a resource that service still holds, and the identifiers the stack published no
/// longer resolve there.
#[tokio::test]
async fn deleting_the_stack_deletes_the_personalize_estate_it_created() {
    let router = build_router();
    let case = "an estate deleted with its stack";
    let region = "us-west-2";
    let stack_name = "personalize-estate-deleted";
    let row = Row {
        case,
        region,
        stack_name,
        group_name: "estate-group-gone",
        schema_name: "estate-schema-gone",
        dataset_name: "estate-dataset-gone",
        tracker_name: Some("estate-tracker-gone"),
        declared_dataset_type: "Interactions",
        canonical_dataset_type: "INTERACTIONS",
        schema_record: "Interactions",
        schema_fields: &["user_id", "item_id", "timestamp"],
        template: json_template,
    };
    let template = (row.template)(&row);

    let (status, body) = create_stack(&router, region, stack_name, &template).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );
    let (stack_status, body) = settled_stack(&router, region, stack_name).await;
    assert_eq!(
        stack_status, "CREATE_COMPLETE",
        "case {case:?}: expected the stack to reach CREATE_COMPLETE, got {body}"
    );
    let group_arn = personalize_arn(region, &format!("dataset-group/{}", row.group_name));
    assert!(
        listed_dataset_groups(&router, region)
            .await
            .contains_key(row.group_name),
        "case {case:?}: expected the group to exist before the delete"
    );
    assert!(
        !listed_datasets(&router, region, &group_arn).await.is_empty(),
        "case {case:?}: expected the dataset to exist before the delete"
    );

    let (status, deleted) = on_stack(&router, region, "DeleteStack", stack_name).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {deleted}"
    );
    let body = deleted_stack(&router, region, stack_name).await;
    let stack_status = opt_element(&body, "StackStatus").unwrap_or_default();
    assert!(
        stack_status.is_empty() || stack_status == "DELETE_COMPLETE",
        "case {case:?}: expected the stack to be deleted, got {stack_status:?} with {body}"
    );

    let groups = listed_dataset_groups(&router, region).await;
    assert!(
        groups.is_empty(),
        "case {case:?}: expected Amazon Personalize to hold no dataset group once the stack is \
         deleted, got {groups:?}"
    );
    let schemas = listed_schemas(&router, region).await;
    assert!(
        schemas.is_empty(),
        "case {case:?}: expected Amazon Personalize to hold no schema once the stack is \
         deleted, got {schemas:?}"
    );
    // ...and the group's own handle no longer resolves there, which is that service's own
    // not-found refusal rather than an empty answer.
    let (status, refused) = personalize(
        &router,
        region,
        "DescribeDatasetGroup",
        &json!({ "datasetGroupArn": group_arn }),
    )
    .await;
    assert!(
        status >= 400,
        "case {case:?}: expected reading the deleted group {group_arn} to be refused, got \
         {status} with {refused}"
    );
    assert_eq!(
        refused.get("__type").and_then(Value::as_str),
        Some("ResourceNotFoundException"),
        "case {case:?}: expected Amazon Personalize's own not-found code for the deleted group \
         {group_arn}, got {refused}"
    );
}

/// A declaration Amazon Personalize REFUSES fails the resource and rolls the stack back, rather
/// than reporting an estate that service does not hold — and it leaves the estate of another
/// stack untouched: a dataset type outside the set that service keys a dataset by is its own
/// `InvalidInputException`, which no value invented in CloudFormation could have replaced.
#[tokio::test]
async fn a_dataset_type_personalize_refuses_fails_the_resource_and_leaves_the_rest() {
    let router = build_router();
    let region = "us-east-2";

    // The CONTROL stack: an estate that deploys, which the refused one must not disturb.
    let control = Row {
        case: "the control estate",
        region,
        stack_name: "personalize-estate-control",
        group_name: "control-group",
        schema_name: "control-schema",
        dataset_name: "control-dataset",
        tracker_name: None,
        declared_dataset_type: "Interactions",
        canonical_dataset_type: "INTERACTIONS",
        schema_record: "Interactions",
        schema_fields: &["user_id", "item_id", "timestamp"],
        template: json_template,
    };
    let (status, body) = create_stack(
        &router,
        region,
        control.stack_name,
        &(control.template)(&control),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {:?}: expected HTTP 200 from CreateStack, got {status} with body {body}",
        control.case
    );
    let (stack_status, body) = settled_stack(&router, region, control.stack_name).await;
    assert_eq!(
        stack_status, "CREATE_COMPLETE",
        "case {:?}: expected the control stack to reach CREATE_COMPLETE, got {body}",
        control.case
    );

    // Each refused declaration, and the sentence the refusal has to carry. The first two are
    // CLOUDFORMATION's own: the type's schema states the values its `DatasetType` admits, and a
    // value outside that set — another casing of one of them included — is one no handler of
    // the type could be given, so it is refused before anything is asked of Amazon Personalize.
    // The third is that SERVICE's own: a group holds at most one dataset of each type.
    let refusals: &[(&str, &str, Value, String, Option<&str>)] = &[
        (
            "a dataset type outside the set the type's schema states",
            "personalize-estate-bad-type",
            json!({
                "Name": "rejected-dataset",
                "DatasetType": "Clicks",
                "DatasetGroupArn": { "Ref": "TheGroup" },
                "SchemaArn": { "Ref": "TheSchema" },
            }),
            enum_refusal("Clicks"),
            Some(REJECTED_DATASET_TYPE_PATH),
        ),
        (
            "another casing of a value that schema states",
            "personalize-estate-cased-type",
            json!({
                "Name": "rejected-dataset",
                "DatasetType": "interactions",
                "DatasetGroupArn": { "Ref": "TheGroup" },
                "SchemaArn": { "Ref": "TheSchema" },
            }),
            enum_refusal("interactions"),
            Some(REJECTED_DATASET_TYPE_PATH),
        ),
        (
            "a dataset type the group already holds",
            "personalize-estate-duplicate-type",
            json!({
                "Name": "second-interactions",
                "DatasetType": "Interactions",
                "DatasetGroupArn": { "Ref": "TheGroup" },
                "SchemaArn": { "Ref": "TheSchema" },
            }),
            "already exists".to_string(),
            None,
        ),
    ];
    for (case, stack_name, dataset, expected_reason, expected_path) in refusals {
        let template = json!({
            "Resources": {
                "TheGroup": {
                    "Type": "AWS::Personalize::DatasetGroup",
                    "Properties": { "Name": format!("{stack_name}-group") },
                },
                "TheSchema": {
                    "Type": "AWS::Personalize::Schema",
                    "Properties": {
                        "Name": format!("{stack_name}-schema"),
                        "Schema": avro_schema(
                            "Interactions",
                            &["user_id", "item_id", "timestamp"],
                        ),
                    },
                },
                "First": {
                    "Type": "AWS::Personalize::Dataset",
                    "Properties": {
                        "Name": format!("{stack_name}-first"),
                        "DatasetType": "Interactions",
                        "DatasetGroupArn": { "Ref": "TheGroup" },
                        "SchemaArn": { "Ref": "TheSchema" },
                    },
                },
                "Rejected": {
                    "Type": "AWS::Personalize::Dataset",
                    "Properties": dataset,
                },
            },
        })
        .to_string();

        let (status, body) = create_stack(&router, region, stack_name, &template).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack \u{2014} every type the body \
             declares is one a template may declare \u{2014} got {status} with body {body}"
        );
        let (stack_status, body) = settled_stack(&router, region, stack_name).await;
        assert!(
            stack_status.starts_with("ROLLBACK") || stack_status == "CREATE_FAILED",
            "case {case:?}: expected the stack to fail rather than report an estate Amazon \
             Personalize does not hold, got {stack_status:?} with {body}"
        );
        // ...reported with the refusal's own sentence, which names what was rejected.
        let reasons = failure_reasons(&router, region, stack_name).await;
        assert!(
            reasons.iter().any(|reason| reason.contains(expected_reason)),
            "case {case:?}: expected a resource event carrying {expected_reason:?}, got \
             {reasons:?}"
        );
        // ...and, where the refusal is the schema validation's, AT the judged value's own place
        // inside the template.
        if let Some(expected_path) = expected_path {
            let paths = validation_paths(&router, region, stack_name).await;
            assert!(
                paths.iter().any(|path| path == expected_path),
                "case {case:?}: expected the validation to be reported at \
                 {expected_path:?}, got {paths:?}"
            );
        }
        // Nothing of the refused stack is left behind in that service...
        let groups = listed_dataset_groups(&router, region).await;
        assert!(
            !groups.contains_key(&format!("{stack_name}-group")),
            "case {case:?}: expected no dataset group left behind by the rolled-back stack, got \
             {groups:?}"
        );
        // ...and the CONTROL estate is still exactly what its own stack created.
        let control_group =
            personalize_arn(region, &format!("dataset-group/{}", control.group_name));
        assert_eq!(
            groups.get(control.group_name).map(String::as_str),
            Some(control_group.as_str()),
            "case {case:?}: expected the control dataset group to stay listed as \
             {control_group}, got {groups:?}"
        );
        let schemas = listed_schemas(&router, region).await;
        let control_schema = personalize_arn(region, &format!("schema/{}", control.schema_name));
        assert_eq!(
            schemas.get(control.schema_name).map(String::as_str),
            Some(control_schema.as_str()),
            "case {case:?}: expected the control schema to stay listed as {control_schema}, got \
             {schemas:?}"
        );
        let datasets = listed_datasets(&router, region, &control_group).await;
        assert!(
            datasets.contains_key(control.dataset_name),
            "case {case:?}: expected the control dataset to stay listed, got {datasets:?}"
        );
    }
}
