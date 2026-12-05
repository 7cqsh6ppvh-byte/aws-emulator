// SPDX-License-Identifier: CC0-1.0

//! What a stack PUBLISHES as the identity of an `AWS::AppIntegrations::DataIntegration`, and how
//! that identity relates to the ARN the integration also publishes.
//!
//! RULE: where the service that owns a resource type mints BOTH an opaque identifier and an ARN
//! built around it, the stack publishes that identifier as the resource's physical id — what
//! `Ref` and the uniform `Id`/`<Type>Id` attributes resolve to — and the ARN only under the
//! attribute names that carry an ARN, so a client that composes the ARN itself out of `Ref`
//! reaches the same resource the owning service reports.
//!
//! For this type that identifier is the `Id` `CreateDataIntegration` answers, whose target shape
//! is the `UUID` of that service's own model (`smithy_query(query="shape", shape="UUID")`:
//! `^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$`), while its `Arn` targets
//! that model's `Arn` — two distinct values, which is why `Ref` cannot answer the ARN.
//!
//! The rows differ along what the rule generalises over: HOW MANY integrations one stack declares
//! (so the ids a stack publishes are distinct per resource), the shape and scheme of each one's
//! `SourceURI`, and whether its declaration names a key the same stack creates or carries a
//! description and tags. Every assertion goes over the wire each service speaks through the one
//! router `harness.rs` builds, so what is checked is what a client that deploys the template and
//! then calls AppIntegrations observes.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::appintegrations_data_integration_provisioning::{
    get_data_integration, listed_data_integrations,
};
use crate::harness::{
    create_stack, physical_resource_id, router, settled_stack_status, stack_event_reasons, REGION,
};
use crate::stack_lifecycle::{describe_stack, output_value};

/// The types a row's template declares.
const DATA_INTEGRATION: &str = "AWS::AppIntegrations::DataIntegration";
const KMS_KEY: &str = "AWS::KMS::Key";

/// The logical id of the key every row's integrations are encrypted with.
const KEY_ID: &str = "RowKey";

/// The account this emulator serves, which every ARN it mints carries.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The ARN namespace and resource path an AppIntegrations data integration's ARN carries (that
/// model's own `awsService.arnNamespace`, and the path its `Arn` member's values are built with).
const ARN_NAMESPACE: &str = "app-integrations";
const RESOURCE_PATH: &str = "data-integration";

/// One integration a row declares.
struct Declared {
    /// The logical id the template declares it under, which also names its three outputs.
    logical_id: &'static str,
    /// The `Name` the declaration states.
    name: &'static str,
    /// The `SourceURI` the declaration states, as the template spells it.
    source_uri: &'static str,
    /// The description the declaration states, where it states one.
    description: Option<&'static str>,
    /// The tags the declaration states, as the list of pairs the type publishes.
    tags: Vec<(&'static str, &'static str)>,
}

/// One row of [`the_published_identity_is_the_minted_id_and_the_arn_is_built_around_it`].
struct Row {
    case: &'static str,
    stack_name: &'static str,
    integrations: Vec<Declared>,
}

fn rows() -> Vec<Row> {
    vec![
        // One integration pulling from an S3 bucket, with a description and tags — the shape a
        // client that reads the identity out of the stack deploys.
        Row {
            case: "one S3-sourced integration with a description and tags",
            stack_name: "appint-identity-single",
            integrations: vec![Declared {
                logical_id: "Feed",
                name: "identity-single-feed",
                source_uri: "S3://appint-identity-single-bucket",
                description: Some("the single feed"),
                tags: vec![("Owner", "platform")],
            }],
        },
        // Three integrations in ONE stack, each pulling from a source of another scheme and
        // shape, none of them carrying a description or a tag: the identity a stack publishes is
        // the resource's own, so three resources publish three distinct ones.
        Row {
            case: "three integrations of differing source schemes",
            stack_name: "appint-identity-many",
            integrations: vec![
                Declared {
                    logical_id: "BucketFeed",
                    name: "identity-many/bucket.feed",
                    source_uri: "s3://appint-identity-many-bucket",
                    description: None,
                    tags: Vec::new(),
                },
                Declared {
                    logical_id: "HttpsFeed",
                    name: "identity_many-https-feed",
                    source_uri: "https://feeds.example.com/orders",
                    description: Some("the endpoint feed"),
                    tags: Vec::new(),
                },
                Declared {
                    logical_id: "AppFeed",
                    name: "i",
                    source_uri: "Salesforce://AppFlow/appint-identity-many",
                    description: None,
                    tags: vec![("Tier", "gold"), ("Owner", "platform")],
                },
            ],
        },
    ]
}

/// The template a row deploys: the key its integrations are encrypted with, the integrations
/// themselves, and for each one the three handles the type publishes — `Ref`, the `Id` attribute
/// and the `DataIntegrationArn` attribute.
fn template(row: &Row) -> String {
    let mut resources = json!({
        KEY_ID: {"Type": KMS_KEY, "Properties": {"Description": "the key the row's feeds use"}},
    });
    let mut outputs = json!({});
    for declared in &row.integrations {
        let mut properties = json!({
            "Name": declared.name,
            "KmsKey": {"Fn::GetAtt": [KEY_ID, "Arn"]},
            "SourceURI": declared.source_uri,
        });
        if let Some(description) = declared.description {
            properties["Description"] = json!(description);
        }
        if !declared.tags.is_empty() {
            properties["Tags"] = Value::Array(
                declared
                    .tags
                    .iter()
                    .map(|(key, value)| json!({"Key": key, "Value": value}))
                    .collect(),
            );
        }
        resources[declared.logical_id] = json!({
            "Type": DATA_INTEGRATION,
            "Properties": properties,
        });
        outputs[ref_output(declared)] = json!({"Value": {"Ref": declared.logical_id}});
        outputs[id_output(declared)] =
            json!({"Value": {"Fn::GetAtt": [declared.logical_id, "Id"]}});
        outputs[arn_output(declared)] =
            json!({"Value": {"Fn::GetAtt": [declared.logical_id, "DataIntegrationArn"]}});
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": resources,
        "Outputs": outputs,
    })
    .to_string()
}

/// The output keys one declared integration's three handles are published under.
fn ref_output(declared: &Declared) -> String {
    format!("{}Ref", declared.logical_id)
}
fn id_output(declared: &Declared) -> String {
    format!("{}Id", declared.logical_id)
}
fn arn_output(declared: &Declared) -> String {
    format!("{}Arn", declared.logical_id)
}

/// Whether `value` is one of the identifiers that service's `UUID` shape admits: eight, four,
/// four, four and twelve lower-case hexadecimal characters, hyphen-separated.
///
/// Source: `smithy_query(query="shape", shape="UUID")` on that service's own model, which is the
/// target of `CreateDataIntegrationResponse$Id`.
fn is_a_uuid(value: &str) -> bool {
    let groups: Vec<&str> = value.split('-').collect();
    groups.len() == 5
        && [8, 4, 4, 4, 12].iter().zip(&groups).all(|(width, group)| {
            group.len() == *width
                && group
                    .chars()
                    .all(|character| matches!(character, '0'..='9' | 'a'..='f'))
        })
}

/// The ARN a client composes itself out of the handle the stack published, which is the one thing
/// the published identity has to be good for.
fn composed_arn(handle: &str) -> String {
    format!("arn:aws:{ARN_NAMESPACE}:{REGION}:{ACCOUNT}:{RESOURCE_PATH}/{handle}")
}

#[tokio::test]
async fn the_published_identity_is_the_minted_id_and_the_arn_is_built_around_it() {
    for row in rows() {
        Box::pin(one_row(&row)).await;
    }
}

/// Deploy one row's stack and assert the rule over every integration it declares.
async fn one_row(row: &Row) {
    let router = router();
    let case = row.case;
    let described = deployed(&router, case, row.stack_name, &template(row)).await;

    // What the owning service really holds, keyed by the ARN it reports for the integration.
    let listed = listed_data_integrations(&router).await;
    assert_eq!(
        listed.len(),
        row.integrations.len(),
        "case {case:?}: expected AppIntegrations to hold one integration per declaration, got \
         {listed:?}"
    );

    let mut handles = Vec::new();
    for declared in &row.integrations {
        let logical_id = declared.logical_id;
        let handle = output_value(&described, &ref_output(declared)).unwrap_or_else(|| {
            panic!("case {case:?}: no Ref output for {logical_id} in {described}")
        });
        let id = output_value(&described, &id_output(declared)).unwrap_or_else(|| {
            panic!("case {case:?}: no Id output for {logical_id} in {described}")
        });
        let arn = output_value(&described, &arn_output(declared)).unwrap_or_else(|| {
            panic!("case {case:?}: no DataIntegrationArn output for {logical_id} in {described}")
        });

        // The handle is the OPAQUE IDENTIFIER that service minted, not the ARN around it.
        assert!(
            is_a_uuid(&handle),
            "case {case:?}/{logical_id}: expected Ref to publish the minted identifier, which is \
             a UUID, got {handle:?}"
        );
        assert_eq!(
            handle, id,
            "case {case:?}/{logical_id}: expected Ref and the published Id to be the one \
             identity, got {handle:?} beside {id:?}"
        );
        assert_ne!(
            handle, arn,
            "case {case:?}/{logical_id}: expected Ref to publish the identifier rather than the \
             ARN, got {handle:?}"
        );

        // ...and the ARN a client composes from it is the ARN the type publishes AND the one the
        // owning service reports for the integration.
        assert_eq!(
            arn,
            composed_arn(&handle),
            "case {case:?}/{logical_id}: expected the published ARN to be the one composed from \
             the handle {handle:?}, got {arn:?}"
        );
        let listed_source = listed
            .iter()
            .find(|(listed_arn, _)| *listed_arn == composed_arn(&handle))
            .map(|(_, source)| source.clone());
        assert_eq!(
            listed_source.as_deref(),
            Some(declared.source_uri),
            "case {case:?}/{logical_id}: expected the ARN composed from the handle to be the one \
             AppIntegrations lists, with the declared source; got {listed:?}"
        );

        // ...and the handle is what the stack reports for the resource and what resolves in the
        // owning service.
        assert_eq!(
            physical_resource_id(&router, case, row.stack_name, logical_id).await,
            handle,
            "case {case:?}/{logical_id}: expected the stack to report the minted identifier as \
             the resource's physical id"
        );
        let (status, reported) = get_data_integration(&router, &handle).await;
        assert_eq!(
            (status, reported.get("Name").and_then(Value::as_str)),
            (200, Some(declared.name)),
            "case {case:?}/{logical_id}: expected the published handle to resolve in \
             AppIntegrations, got {status} with {reported}"
        );
        assert_eq!(
            reported.get("Id").and_then(Value::as_str),
            Some(handle.as_str()),
            "case {case:?}/{logical_id}: expected the integration's own Id to be the published \
             handle, got {reported}"
        );
        handles.push(handle);
    }

    // Each resource publishes an identity of its OWN: a stack that declares several publishes
    // several distinct ones.
    let mut distinct = handles.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(
        distinct.len(),
        handles.len(),
        "case {case:?}: expected one identity per declared integration, got {handles:?}"
    );
}

/// Deploy `template` as `stack_name` and answer the `DescribeStacks` body of the COMPLETED stack,
/// quoting the stack's own failure reasons when the create did not complete.
async fn deployed(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    template: &str,
) -> String {
    let (status, body) = create_stack(router, stack_name, template, &[]).await;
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
