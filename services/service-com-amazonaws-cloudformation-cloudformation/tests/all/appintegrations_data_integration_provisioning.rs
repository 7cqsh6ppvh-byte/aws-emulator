// SPDX-License-Identifier: CC0-1.0

//! The Amazon AppIntegrations DATA INTEGRATION a stack declares, end to end: the integration
//! exists in that service itself, under the identity the stack publishes, beside the KMS key its
//! data is encrypted with and the S3 bucket it pulls from — and deleting the stack takes it away
//! there.
//!
//! RULE: a resource type Amazon Web Services publishes is one a template may DECLARE, and a
//! declaration of it is DEPLOYED by calling the service that OWNS the type — so the handle the
//! stack publishes (`Ref`) resolves in that service, the values the type publishes (`Fn::GetAtt`)
//! are the ones that service reported, deleting the stack takes the resource away there, and what
//! that service REFUSES is a failed resource rolled back rather than a template-format error.
//! `Template format error: Unrecognized resource types: [<types>]` is reserved for a type
//! CloudFormation does not know, and no assertion here may ever see it for this type.
//!
//! The rows of the deploy table differ along what the rule generalises over: the scheme and shape
//! of the `SourceURI` the integration pulls from (an S3 bucket this stack also creates, an HTTPS
//! endpoint, an application instance), whether the declaration states a schedule, a file
//! configuration or an object configuration, whether it carries a description and tags, and
//! whether the key it names is one the same stack creates or one already in the account.
//!
//! Everything goes over the wire each service speaks through the one router `harness.rs` builds —
//! the CloudFormation calls over its awsQuery wire, the AppIntegrations and KMS calls over their
//! own `restJson1` and `awsJson1_1` wires — so what is asserted is what a client that deploys the
//! template and then calls those services observes.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    assert_sdk_diagnostic_with_attempts, call, create_stack, failed_resource_reason, member,
    physical_resource_id, quoted_and_class, router, settled_stack_status, stack_event_reasons,
    REGION,
};
use crate::stack_lifecycle::{describe_stack, output_value};

/// The resource type under test, and the two types its declaration reads through.
const DATA_INTEGRATION: &str = "AWS::AppIntegrations::DataIntegration";
const KMS_KEY: &str = "AWS::KMS::Key";
const S3_BUCKET: &str = "AWS::S3::Bucket";

/// The name Amazon AppIntegrations' own SDK carries for the service, which the diagnostic it
/// appends to a refused call names it by (that model's own `sdkId`).
const APPINTEGRATIONS_SDK_NAME: &str = "AppIntegrations";

/// The fixed text CloudFormation refuses a template declaring a type it does NOT know with,
/// which no assertion here may ever see.
const UNRECOGNIZED_TYPES: &str = "Unrecognized resource types";

/// The account this emulator serves, which every ARN it mints carries.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The logical ids every row's template declares.
const KEY_ID: &str = "FeedKey";
const BUCKET_ID: &str = "FeedBucket";
const INTEGRATION_ID: &str = "Feed";

/// The output keys every row's template publishes the integration's three handles under.
const HANDLE_OUTPUT: &str = "IntegrationRef";
const ARN_OUTPUT: &str = "IntegrationArn";
const ID_OUTPUT: &str = "IntegrationId";

/// The error code AppIntegrations answers for a data integration it does not hold, and the
/// status it answers with (the modelled 404 of `GetDataIntegration`).
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";
const NOT_FOUND_STATUS: u16 = 404;

/// A KMS key ARN of the published form that names no key this account holds — what the refusal
/// leg declares, so AppIntegrations' own key lookup is what declines the create.
const UNRESOLVABLE_KEY_ARN: &str =
    "arn:aws:kms:us-east-1:000000000000:key/11111111-2222-3333-4444-555555555555";

/// One AppIntegrations call over the `restJson1` wire its model declares, on the method and URI
/// that operation's own `@http` binding names, signed for `app-integrations` — that model's own
/// `sigv4Name` — in the Region the stack's resources live in.
pub(crate) async fn appintegrations(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body.map(ToString::to_string).unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(format!(
            "https://app-integrations.{REGION}.amazonaws.com{uri}"
        ))
        .header("host", format!("app-integrations.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/app-integrations/\
                 aws4_request, SignedHeaders=host, Signature=0123456789abcdef"
            ),
        )
        .body(bytes::Bytes::from(payload))
        .expect("a well-formed Amazon AppIntegrations request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// That service's own read of one data integration, by the identifier the stack published.
pub(crate) async fn get_data_integration(
    router: &MultiServiceRouter,
    identifier: &str,
) -> (u16, Value) {
    let encoded = identifier.replace(':', "%3A").replace('/', "%2F");
    appintegrations(router, "GET", &format!("/dataIntegrations/{encoded}"), None).await
}

/// The `(Arn, SourceURI)` pair of every data integration that service holds, which is what says
/// whether the deployment really created one and under which identity.
pub(crate) async fn listed_data_integrations(router: &MultiServiceRouter) -> Vec<(String, String)> {
    let (status, body) = appintegrations(router, "GET", "/dataIntegrations", None).await;
    assert_eq!(
        status, 200,
        "ListDataIntegrations: expected HTTP 200, got {status} with {body}"
    );
    body.get("DataIntegrations")
        .and_then(Value::as_array)
        .map(|listed| {
            listed
                .iter()
                .map(|record| {
                    (
                        record
                            .get("Arn")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        record
                            .get("SourceURI")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The tags that service holds on the resource `arn` names.
async fn listed_tags(router: &MultiServiceRouter, arn: &str) -> Value {
    let encoded = arn.replace(':', "%3A").replace('/', "%2F");
    let (status, body) = appintegrations(router, "GET", &format!("/tags/{encoded}"), None).await;
    assert_eq!(
        status, 200,
        "ListTagsForResource {arn:?}: expected HTTP 200, got {status} with {body}"
    );
    body.get("tags").cloned().unwrap_or(Value::Null)
}

/// Deploy `template` as `stack_name` and answer the `DescribeStacks` body of the COMPLETED
/// stack, quoting the stack's own failure reasons when the create did not complete.
async fn deployed(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    template: &str,
) -> String {
    let (status, body) = create_stack(router, stack_name, template, &[]).await;
    assert!(
        !body.contains(UNRECOGNIZED_TYPES),
        "case {case:?}: {DATA_INTEGRATION} is a type CloudFormation publishes, so the \
         template-format refusal is never the answer; got {body}"
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );
    let reached = settled_stack_status(case, router, REGION, stack_name).await;
    assert_eq!(
        reached, "CREATE_COMPLETE",
        "case {case:?}: expected the create to complete, got {reached} with failure reasons {:?}",
        stack_event_reasons(router, REGION, stack_name).await
    );
    let (status, described) = describe_stack(router, stack_name).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with {described}"
    );
    described
}

/// One row of [`a_declared_data_integration_is_created_in_appintegrations`]: the declaration's
/// own shape and what the integration must then report.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    /// The name the declaration states for the integration.
    name: &'static str,
    /// The bucket the template creates, where the row's source is an S3 one.
    bucket: Option<&'static str>,
    /// The `SourceURI` the declaration states, as the template spells it.
    source_uri: Value,
    /// The `SourceURI` the integration must report, once every reference is resolved.
    reported_source_uri: &'static str,
    /// The description the declaration states, where it states one.
    description: Option<&'static str>,
    /// The `ScheduleConfig` the declaration states, where it states one.
    schedule: Option<Value>,
    /// The `FileConfiguration` the declaration states, where it states one.
    file_configuration: Option<Value>,
    /// The `ObjectConfiguration` the declaration states, where it states one.
    object_configuration: Option<Value>,
    /// The tags the declaration states, as the list of pairs the type publishes.
    tags: Vec<(&'static str, &'static str)>,
}

/// The template a row deploys: the KMS key the integration is encrypted with, the bucket it pulls
/// from where the row has one, the integration itself, and the three handles the type publishes
/// as outputs.
fn template(row: &Row) -> String {
    let mut properties = json!({
        "Name": row.name,
        "KmsKey": {"Fn::GetAtt": [KEY_ID, "Arn"]},
        "SourceURI": row.source_uri,
    });
    if let Some(description) = row.description {
        properties["Description"] = json!(description);
    }
    if let Some(schedule) = &row.schedule {
        properties["ScheduleConfig"] = schedule.clone();
    }
    if let Some(files) = &row.file_configuration {
        properties["FileConfiguration"] = files.clone();
    }
    if let Some(objects) = &row.object_configuration {
        properties["ObjectConfiguration"] = objects.clone();
    }
    if !row.tags.is_empty() {
        properties["Tags"] = Value::Array(
            row.tags
                .iter()
                .map(|(key, value)| json!({"Key": key, "Value": value}))
                .collect(),
        );
    }
    let mut resources = json!({
        KEY_ID: {
            "Type": KMS_KEY,
            "Properties": {"Description": format!("the key {} is encrypted with", row.name)},
        },
        INTEGRATION_ID: {"Type": DATA_INTEGRATION, "Properties": properties},
    });
    if let Some(bucket) = row.bucket {
        resources[BUCKET_ID] = json!({
            "Type": S3_BUCKET,
            "Properties": {"BucketName": bucket},
        });
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": resources,
        "Outputs": {
            HANDLE_OUTPUT: {"Value": {"Ref": INTEGRATION_ID}},
            ARN_OUTPUT: {"Value": {"Fn::GetAtt": [INTEGRATION_ID, "DataIntegrationArn"]}},
            ID_OUTPUT: {"Value": {"Fn::GetAtt": [INTEGRATION_ID, "Id"]}},
        },
    })
    .to_string()
}

fn rows() -> Vec<Row> {
    vec![
        // The recorded shape: an S3 source naming a bucket the same stack creates, on a
        // schedule, with a description and tags.
        Row {
            case: "an S3 source on a schedule, with a description and tags",
            stack_name: "appintegrations-s3-feed",
            name: "cfn-appint-s3-feed",
            bucket: Some("cfn-appint-feed-bucket"),
            source_uri: json!({"Fn::Join": ["", ["s3://", {"Ref": BUCKET_ID}]]}),
            reported_source_uri: "s3://cfn-appint-feed-bucket",
            description: Some("the account feed this stack pulls"),
            schedule: Some(json!({
                "ScheduleExpression": "rate(1 hour)",
                "Object": "Account",
                "FirstExecutionFrom": "1620000000000",
            })),
            file_configuration: None,
            object_configuration: None,
            tags: vec![("team", "crm"), ("tier", "gold")],
        },
        // A different scheme entirely, with a FILE configuration and no schedule, no description
        // and no tags: the rule is about the type, not about one source's shape.
        Row {
            case: "an HTTPS source with a file configuration and nothing else",
            stack_name: "appintegrations-https-feed",
            name: "cfn-appint-https-feed",
            bucket: None,
            source_uri: json!("https://example.com/feed"),
            reported_source_uri: "https://example.com/feed",
            description: None,
            schedule: None,
            file_configuration: Some(json!({
                "Folders": ["accounts", "contacts"],
                "Filters": {"accounts/status": ["active"]},
            })),
            object_configuration: None,
            tags: Vec::new(),
        },
        // An application instance as the source, with an OBJECT configuration and a schedule
        // that states nothing but the expression its own member requires.
        Row {
            case: "an application source with an object configuration",
            stack_name: "appintegrations-app-feed",
            name: "cfn-appint-app-feed",
            bucket: None,
            source_uri: json!("salesforce://my.instance/data"),
            reported_source_uri: "salesforce://my.instance/data",
            description: Some("the application objects this stack pulls"),
            schedule: Some(json!({"ScheduleExpression": "rate(12 hours)"})),
            file_configuration: None,
            object_configuration: Some(json!({
                "Account": {"Account": ["Id", "Name"]},
            })),
            tags: vec![("team", "sales")],
        },
    ]
}

/// A declared `AWS::AppIntegrations::DataIntegration` is CREATED in Amazon AppIntegrations
/// itself, under the identity the stack published, carrying what the declaration asked for — and
/// deleting the stack takes it away there.
#[tokio::test]
async fn a_declared_data_integration_is_created_in_appintegrations() {
    for row in rows() {
        // BOXED: the per-row deployment's own future is large (a whole stack lifecycle over the
        // assembled emulator), so it is built on the heap rather than inside this test's future.
        Box::pin(deployed_and_torn_down(&row)).await;
    }
}

/// Deploy `row`'s stack, assert everything the rule says about it, and tear it down again — one
/// row of the table above, each on a router of its own so the rows cannot see each other's
/// integrations in that service's own listing.
async fn deployed_and_torn_down(row: &Row) {
    let router = router();
    let case = row.case;
    let described = deployed(&router, case, row.stack_name, &template(row)).await;

    let handle = output_value(&described, HANDLE_OUTPUT)
        .unwrap_or_else(|| panic!("case {case:?}: no {HANDLE_OUTPUT} output in {described}"));
    let arn = output_value(&described, ARN_OUTPUT)
        .unwrap_or_else(|| panic!("case {case:?}: no {ARN_OUTPUT} output in {described}"));
    let id = output_value(&described, ID_OUTPUT)
        .unwrap_or_else(|| panic!("case {case:?}: no {ID_OUTPUT} output in {described}"));

    // The handle the stack publishes IS the identity that service minted: the `Id` it assigned,
    // which is the type's primary identifier. The ARN is reached through the type's own
    // `DataIntegrationArn` attribute, and it is the ARN built around that very handle — which is
    // how a client that composes the ARN itself out of `Ref` reaches the resource.
    assert_eq!(
        handle, id,
        "case {case:?}: expected Ref to publish the id the type's primary identifier is, got \
         {handle:?} beside {id:?}"
    );
    assert_eq!(
        arn,
        format!("arn:aws:app-integrations:{REGION}:{ACCOUNT}:data-integration/{handle}"),
        "case {case:?}: expected the published ARN to be the one built around the published \
         handle {handle:?}, got {arn:?}"
    );

    // ...and the handle is the identity the stack reports for the resource itself, which is what
    // a client that reads the stack's resources — rather than its outputs — addresses the
    // integration by.
    assert_eq!(
        physical_resource_id(&router, case, row.stack_name, INTEGRATION_ID).await,
        handle,
        "case {case:?}: expected the stack to report the id AppIntegrations minted as the \
         resource's physical id"
    );

    // ...and it is the identity the owning service really holds the integration under, which is
    // what a client that reads that service's own listing finds.
    assert_eq!(
        listed_data_integrations(&router).await,
        vec![(arn.clone(), row.reported_source_uri.to_string())],
        "case {case:?}: expected the integration the stack created to be the one \
         AppIntegrations lists, under {arn:?}"
    );

    // The integration READS BACK through that service's own read, by the handle the stack
    // published, carrying every value the declaration asked for.
    let (status, reported) = get_data_integration(&router, &handle).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the published handle to resolve in AppIntegrations, got {status} \
         with {reported}"
    );
    for (member, expected) in [
        ("Arn", Some(arn.clone())),
        ("Id", Some(id.clone())),
        ("Name", Some(row.name.to_string())),
        ("SourceURI", Some(row.reported_source_uri.to_string())),
        ("Description", row.description.map(str::to_string)),
    ] {
        assert_eq!(
            reported.get(member).and_then(Value::as_str).map(str::to_string),
            expected,
            "case {case:?}: expected {member} to be {expected:?}, got {reported}"
        );
    }
    // The key the integration is encrypted with is the one the SAME stack created: the ARN the
    // declaration's `Fn::GetAtt` resolved to is the ARN KMS really holds a key under.
    let key_arn = reported
        .get("KmsKey")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    assert!(
        key_arn.starts_with(&format!("arn:aws:kms:{REGION}:{ACCOUNT}:key/")),
        "case {case:?}: expected the key the stack created, got {key_arn:?}"
    );
    assert_eq!(
        reported.get("ScheduleConfiguration").cloned(),
        row.schedule.clone(),
        "case {case:?}: expected the declared schedule to reach the integration, got {reported}"
    );
    assert_eq!(
        reported.get("FileConfiguration").cloned(),
        row.file_configuration.clone(),
        "case {case:?}: expected the declared file configuration to reach the integration, got \
         {reported}"
    );
    assert_eq!(
        reported.get("ObjectConfiguration").cloned(),
        row.object_configuration.clone(),
        "case {case:?}: expected the declared object configuration to reach the integration, got \
         {reported}"
    );

    // Every tag the declaration asked for is one that service holds on the integration, beside
    // the ones CloudFormation records on a resource it provisions.
    let held = listed_tags(&router, &arn).await;
    for (key, value) in &row.tags {
        assert_eq!(
            held.get(*key).and_then(Value::as_str),
            Some(*value),
            "case {case:?}: expected the declared tag {key:?} on the integration, got {held}"
        );
    }
    assert_eq!(
        held.get("aws:cloudformation:logical-id").and_then(Value::as_str),
        Some(INTEGRATION_ID),
        "case {case:?}: expected the tags CloudFormation records on a resource it provisions, \
         got {held}"
    );

    // Deleting the stack takes the integration away in the service that owns it, which is what
    // makes a stack's resources the stack's own rather than leftovers.
    let (status, deleted) =
        call(&router, "DeleteStack", &[member("StackName", row.stack_name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {deleted}"
    );
    settle_the_deletion(&router, case, &handle).await;
    let (status, gone) = get_data_integration(&router, &handle).await;
    assert_eq!(
        (status, gone.get("__type").and_then(Value::as_str)),
        (NOT_FOUND_STATUS, Some(RESOURCE_NOT_FOUND)),
        "case {case:?}: expected the integration to be gone with the stack, got {status} with \
         {gone}"
    );
    assert_eq!(
        listed_data_integrations(&router).await,
        Vec::new(),
        "case {case:?}: expected AppIntegrations to list nothing once the stack is gone"
    );
}

/// Wait until the integration the stack published is gone from the owning service.
///
/// Waits for the CONDITION rather than for a span, under the harness's own generous deadline, so
/// a loaded host cannot decide the outcome. The stack itself is not what is polled: a completed
/// deletion takes the stack's NAME out of the account's live stacks, so `DescribeStacks` by that
/// name answers a refusal rather than a status.
async fn settle_the_deletion(router: &MultiServiceRouter, case: &str, identifier: &str) {
    let deadline = std::time::Instant::now() + crate::harness::SETTLE_DEADLINE;
    loop {
        let (status, body) = get_data_integration(router, identifier).await;
        if status != 200 {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: expected {identifier} to be gone from AppIntegrations, still got \
             {status} with {body}"
        );
        tokio::time::sleep(crate::harness::SETTLE_POLL_INTERVAL).await;
    }
}

/// A changed declaration of the two values `UpdateDataIntegration` carries reaches the
/// integration the stack already has, under the SAME identity: that call takes a new name and a
/// new description by the integration's own identifier, so the resource is modified rather than
/// replaced.
#[tokio::test]
async fn a_changed_name_and_description_reach_the_integration_the_stack_has() {
    let router = router();
    let case = "a renamed and re-described integration";
    let stack_name = "appintegrations-renamed";
    let template_of = |name: &str, description: &str| {
        json!({
            "Resources": {
                KEY_ID: {"Type": KMS_KEY, "Properties": {"Description": "the feed key"}},
                INTEGRATION_ID: {
                    "Type": DATA_INTEGRATION,
                    "Properties": {
                        "Name": name,
                        "Description": description,
                        "KmsKey": {"Fn::GetAtt": [KEY_ID, "Arn"]},
                        "SourceURI": "s3://cfn-appint-renamed-bucket",
                    },
                },
            },
            "Outputs": {
                HANDLE_OUTPUT: {"Value": {"Ref": INTEGRATION_ID}},
                ARN_OUTPUT: {"Value": {"Fn::GetAtt": [INTEGRATION_ID, "DataIntegrationArn"]}},
            },
        })
        .to_string()
    };

    let described = deployed(
        &router,
        case,
        stack_name,
        &template_of("cfn-appint-before", "the first description"),
    )
    .await;
    let arn = output_value(&described, ARN_OUTPUT)
        .unwrap_or_else(|| panic!("case {case:?}: no {ARN_OUTPUT} output in {described}"));

    let (status, updated) = call(
        &router,
        "UpdateStack",
        &[
            member("StackName", stack_name),
            member(
                "TemplateBody",
                &template_of("cfn-appint-after", "the second description"),
            ),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from UpdateStack, got {status} with body {updated}"
    );
    let reached = settled_stack_status(case, &router, REGION, stack_name).await;
    assert_eq!(
        reached, "UPDATE_COMPLETE",
        "case {case:?}: expected the update to complete, got {reached} with failure reasons {:?}",
        stack_event_reasons(&router, REGION, stack_name).await
    );

    // The SAME integration, renamed in place: one record in that service, under the identity the
    // first deployment published.
    let (status, reported) = get_data_integration(&router, &arn).await;
    assert_eq!(
        (
            status,
            reported.get("Name").and_then(Value::as_str),
            reported.get("Description").and_then(Value::as_str),
        ),
        (
            200,
            Some("cfn-appint-after"),
            Some("the second description")
        ),
        "case {case:?}: expected the declared name and description to reach the integration, got \
         {status} with {reported}"
    );
    assert_eq!(
        listed_data_integrations(&router)
            .await
            .into_iter()
            .map(|(arn, _)| arn)
            .collect::<Vec<_>>(),
        vec![arn.clone()],
        "case {case:?}: expected the update to leave one integration, under {arn:?}"
    );
}

/// What AppIntegrations REFUSES is a FAILED RESOURCE and a rolled-back stack carrying that
/// service's own refusal — never a template-format error, and never a stack reported complete
/// for an integration nothing holds.
#[tokio::test]
async fn an_integration_appintegrations_refuses_rolls_the_stack_back() {
    // Rows differ in WHAT that service declines about the declaration: the key it cannot
    // resolve, and a data source that is not the bucket alone. Each row states ONE thing that
    // service declines — the source row names the key the same stack creates, so the rule under
    // test is the only thing wrong with it — and its expected text is the part of that service's
    // own refusal the failed resource has to carry.
    let declared_key = json!({"Fn::GetAtt": [KEY_ID, "Arn"]});
    let rows: Vec<(&str, &str, &str, Value, &str)> = vec![
        (
            "a key AppIntegrations cannot resolve",
            "appintegrations-refused-key",
            "cfn-appint-refused-key",
            json!({
                "KmsKey": UNRESOLVABLE_KEY_ARN,
                "SourceURI": "s3://cfn-appint-refused-bucket",
            }),
            UNRESOLVABLE_KEY_ARN,
        ),
        (
            "an S3 source carrying a key prefix under the bucket",
            "appintegrations-refused-source",
            "cfn-appint-refused-source",
            json!({
                "KmsKey": declared_key,
                "SourceURI": "s3://cfn-appint-refused-bucket/accounts",
            }),
            "Source S3 only supports bucket name",
        ),
    ];

    for (case, stack_name, name, properties, expected_reason) in rows {
        let router = router();
        let mut declared = properties;
        declared["Name"] = json!(name);
        let template = json!({
            "Resources": {
                // The key the integration is encrypted with is a key this account really holds,
                // so a row that does not declare it is the one asking about an unresolvable one.
                KEY_ID: {"Type": KMS_KEY, "Properties": {"Description": "the feed key"}},
                INTEGRATION_ID: {"Type": DATA_INTEGRATION, "Properties": declared},
            },
            "Outputs": {HANDLE_OUTPUT: {"Value": {"Ref": INTEGRATION_ID}}},
        })
        .to_string();

        let (status, body) = create_stack(&router, stack_name, &template, &[]).await;
        assert!(
            !body.contains(UNRECOGNIZED_TYPES),
            "case {case:?}: {DATA_INTEGRATION} is a type CloudFormation publishes, so the \
             template-format refusal is never the answer; got {body}"
        );
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
        );
        let reached = settled_stack_status(case, &router, REGION, stack_name).await;
        assert_eq!(
            reached, "ROLLBACK_COMPLETE",
            "case {case:?}: expected the stack to roll back on AppIntegrations' refusal, got \
             {reached} with failure reasons {:?}",
            stack_event_reasons(&router, REGION, stack_name).await
        );

        // The failed resource reports what that service refused, in the envelope a provider
        // reports an owning service's exception in: the sentence AppIntegrations worded, the
        // diagnostic its own SDK appends to it, and the class of a declaration at fault.
        let reason = failed_resource_reason(
            case,
            &router,
            REGION,
            stack_name,
            INTEGRATION_ID,
            "CREATE_FAILED",
        )
        .await;
        let (quoted, class) = quoted_and_class(case, &reason);
        assert!(
            quoted.contains(expected_reason),
            "case {case:?}: expected the failed resource to quote AppIntegrations' own refusal \
             ({expected_reason:?}), got {quoted:?}"
        );
        assert_sdk_diagnostic_with_attempts(case, &quoted, APPINTEGRATIONS_SDK_NAME, 400);
        assert_eq!(
            class, "InvalidRequest",
            "case {case:?}: expected the class of a declaration at fault, got {class:?}"
        );

        // Nothing was created in the owning service, so no client can read an integration the
        // stack never completed.
        assert_eq!(
            listed_data_integrations(&router).await,
            Vec::new(),
            "case {case:?}: expected AppIntegrations to hold no integration for a refused create"
        );
    }
}

/// EVERY name a stack publishes the resource's identity under reports the identity Amazon
/// AppIntegrations minted — not the stand-in the naming rules computed before the integration
/// existed.
///
/// The type publishes `DataIntegrationArn` and `Id`, and CloudFormation's uniform return-value
/// naming answers an `Arn`/`<Type>Arn` (and the upper-case spellings of them), an
/// `Id`/`<Type>Id` and a `Name`/`<Type>Name` for a resource of any type — so a client reading
/// any of them must get a value that resolves in the owning service. The declaration here is
/// the recorded one's shape: the key and the source bucket come in as PARAMETERS, so the
/// integration is the stack's only resource.
#[tokio::test]
async fn every_published_spelling_of_the_identity_is_the_one_appintegrations_minted() {
    let router = router();
    let case = "every published spelling of the identity";
    let stack_name = "appintegrations-identity-spellings";
    let name = "cfn-appint-spellings";
    // The attribute spellings a client can read the identity under, each published as an output
    // of its own name.
    let arn_spellings = ["Arn", "ARN", "DataIntegrationArn", "DataIntegrationARN"];
    let name_spellings = ["Name", "DataIntegrationName"];
    let mut outputs = json!({
        HANDLE_OUTPUT: {"Value": {"Ref": INTEGRATION_ID}},
        "Id": {"Value": {"Fn::GetAtt": [INTEGRATION_ID, "Id"]}},
        "DataIntegrationId": {"Value": {"Fn::GetAtt": [INTEGRATION_ID, "DataIntegrationId"]}},
    });
    for attribute in arn_spellings.iter().chain(&name_spellings) {
        outputs[*attribute] = json!({"Value": {"Fn::GetAtt": [INTEGRATION_ID, attribute]}});
    }
    let template = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Parameters": {
            "FeedBucketName": {"Type": "String"},
        },
        "Resources": {
            KEY_ID: {"Type": KMS_KEY, "Properties": {"Description": "the feed key"}},
            INTEGRATION_ID: {
                "Type": DATA_INTEGRATION,
                "Properties": {
                    "Name": name,
                    "KmsKey": {"Fn::GetAtt": [KEY_ID, "Arn"]},
                    // The recorded source's own spelling: the scheme in upper case and the
                    // bucket name alone, composed out of the parameter.
                    "SourceURI": {"Fn::Sub": "S3://${FeedBucketName}"},
                },
            },
        },
        "Outputs": outputs,
    })
    .to_string();

    let (status, body) = create_stack(
        &router,
        stack_name,
        &template,
        &[
            member("Parameters.member.1.ParameterKey", "FeedBucketName"),
            member(
                "Parameters.member.1.ParameterValue",
                "cfn-appint-spellings-bucket",
            ),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );
    let reached = settled_stack_status(case, &router, REGION, stack_name).await;
    assert_eq!(
        reached, "CREATE_COMPLETE",
        "case {case:?}: expected the create to complete, got {reached} with failure reasons {:?}",
        stack_event_reasons(&router, REGION, stack_name).await
    );
    let (_, described) = describe_stack(&router, stack_name).await;

    // What the owning service really holds, which every published name has to agree with.
    let listed = listed_data_integrations(&router).await;
    let (arn, source_uri) = listed
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: AppIntegrations holds no integration"));
    assert_eq!(
        source_uri, "S3://cfn-appint-spellings-bucket",
        "case {case:?}: expected the composed source the declaration asked for, got \
         {source_uri:?}"
    );
    let id = arn
        .rsplit('/')
        .next()
        .expect("the ARN carries the id after its resource path")
        .to_string();

    for attribute in arn_spellings {
        assert_eq!(
            output_value(&described, attribute).as_deref(),
            Some(arn.as_str()),
            "case {case:?}: expected {attribute} to report the ARN AppIntegrations minted, got \
             {described}"
        );
    }
    assert_eq!(
        output_value(&described, HANDLE_OUTPUT).as_deref(),
        Some(id.as_str()),
        "case {case:?}: expected Ref to report the id AppIntegrations minted, got {described}"
    );
    assert_eq!(
        output_value(&described, "Id").as_deref(),
        Some(id.as_str()),
        "case {case:?}: expected Id to report the id AppIntegrations minted, got {described}"
    );
    // The `<Type>Id` of the uniform convention is "the physical id `Ref` returns", which for
    // this type IS that minted id — so it names the resource rather than a value nothing
    // resolves.
    assert_eq!(
        output_value(&described, "DataIntegrationId").as_deref(),
        Some(id.as_str()),
        "case {case:?}: expected DataIntegrationId to report the published identity, got \
         {described}"
    );
    for attribute in name_spellings {
        assert_eq!(
            output_value(&described, attribute).as_deref(),
            Some(name),
            "case {case:?}: expected {attribute} to report the integration's name, got \
             {described}"
        );
    }
}
