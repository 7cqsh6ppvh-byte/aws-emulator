// SPDX-License-Identifier: CC0-1.0

//! What a stack does with an `AWS::AppSync::*` declaration that STATES a value AWS AppSync
//! assigns, and with one that moves a channel namespace to another Event API.
//!
//! RULE under test: **a property a resource type's schema marks READ-ONLY is a value the
//! owning service computes, not an input any handler of the type takes — so a declaration
//! that states one deploys as though it had not, and what the stack publishes for that
//! property (through `Fn::GetAtt`, and through `Ref` where the type is named by it) is the
//! value the OWNING service assigned, never the one the template spelled.** Its companion:
//! **a property that ADDRESSES the resource — the `ApiId` every call on a channel namespace
//! binds as its first URI label, which no update takes a new value for — is create-only, so a
//! declaration naming another API asks for a different namespace, which the deployment creates
//! on that API and then takes away from the old one.**
//!
//! Why it matters: a template that carries a resource's own ARN or id beside its inputs — what
//! a generator, an exported stack or a hand-edited template routinely does — deploys on AWS and
//! the service's own value wins. A deployment that refused it would refuse a template AWS
//! accepts, leaving no resource at all and every dependent output unavailable; one that SENT it
//! would address a resource that does not exist. And a stack that cannot move a namespace to
//! another API leaves the deployment on the previous one.
//!
//! The one read-only property of these types whose own handler REFUSES the declaration instead
//! is the `ApiKeyId` of `AWS::AppSync::ApiKey`, which is why no row here states it:
//! `appsync_api_key_read_only_id.rs` is the suite over that answer.
//!
//! The rows differ along what the rule generalises over: which `AWS::AppSync::*` type the
//! declaration is of, which read-only property it states (an id, an ARN, the endpoint map, the
//! key a caller presents), how many at once, the form of the stated value (plain text, an
//! `Fn::Sub`, a document), whether it is stated on the CREATE or added by an UPDATE, and — for
//! the create-only companion — whether the change moves the namespace or only rewrites what the
//! update really takes.
//!
//! Every expected value is read from AWS AppSync itself over that service's own `restJson1`
//! wire, never out of the answer being checked.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::appsync_event_and_merged_api_resources::appsync;
use crate::harness::{
    call, create_stack, member, physical_resource_id, settled_stack, settled_stack_status,
    stack_event_reasons, xml_texts, REGION,
};

/// The two statuses a deployment of these rows settles in.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";

/// The `EventConfig` every Event API below is declared with: the authorization a publisher and
/// a subscriber are admitted under, which `CreateApi` requires.
fn event_config() -> Value {
    json!({
        "AuthProviders": [{ "AuthType": "API_KEY" }],
        "ConnectionAuthModes": [{ "AuthType": "API_KEY" }],
        "DefaultPublishAuthModes": [{ "AuthType": "API_KEY" }],
        "DefaultSubscribeAuthModes": [{ "AuthType": "API_KEY" }]
    })
}

/// The values the rows SPELL for a property AppSync assigns — a fabricated id, the ARNs built
/// on it and the endpoints of an API nothing serves. None of them may reach a resource.
const SPELLED_API_ID: &str = "spelledapiid0123456789abcd";
const SPELLED_API_ARN: &str = "arn:aws:appsync:us-east-1:111122223333:apis/spelledapiid0123456789abcd";
const SPELLED_NAMESPACE_ARN: &str = "arn:aws:appsync:us-east-1:111122223333:apis/\
                                     spelledapiid0123456789abcd/channelNamespace/default";
const SPELLED_DATA_SOURCE_ARN: &str = "arn:aws:appsync:us-east-1:111122223333:apis/\
                                       spelledapiid0123456789abcd/datasources/Local";
const SPELLED_KEY: &str = "da2-spelledapikey0123456789";
const SPELLED_ENDPOINT: &str = "spelled.endpoint.invalid";

/// The name every channel namespace below is created under, which is also the segment its ARN
/// ends in.
const NAMESPACE: &str = "default";

/// The name the data source rows create, which is what `GetDataSource` addresses it by.
const DATA_SOURCE: &str = "Local";

/// Which estate one row deploys, so the row's own read-back goes to the service's own read of
/// the resource the declaration was of.
#[derive(Debug, Clone, Copy)]
enum Estate {
    /// An Event API alone.
    EventApi,
    /// An Event API with one channel namespace on it.
    ChannelNamespace,
    /// A GraphQL API with one data source.
    DataSource,
    /// A GraphQL API with one API key.
    ApiKey,
}

/// One row: a template whose declaration states values AppSync assigns, and the estate its
/// published values are read back through.
struct Row {
    case: &'static str,
    stack: &'static str,
    estate: Estate,
    template: String,
}

/// Every row's template, built where the row is read so each one's declaration is right beside
/// the read-back it is judged by.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an Event API stating its id, its ARN and the endpoints it is served at",
            stack: "appsync-read-only-event-api",
            estate: Estate::EventApi,
            template: json!({
                "Resources": {
                    "Events": {
                        "Type": "AWS::AppSync::Api",
                        "Properties": {
                            "Name": "read-only-events",
                            "OwnerContact": "platform",
                            "ApiId": SPELLED_API_ID,
                            "ApiArn": { "Fn::Sub": SPELLED_API_ARN },
                            "Dns": { "HTTP": SPELLED_ENDPOINT, "REALTIME": SPELLED_ENDPOINT },
                            "EventConfig": event_config()
                        }
                    }
                },
                "Outputs": {
                    "ApiIdOut": { "Value": { "Fn::GetAtt": ["Events", "ApiId"] } },
                    "ApiArnOut": { "Value": { "Fn::GetAtt": ["Events", "ApiArn"] } },
                    "ApiRef": { "Value": { "Ref": "Events" } },
                    "HttpDns": { "Value": { "Fn::GetAtt": ["Events", "Dns.Http"] } },
                    "RealtimeDns": { "Value": { "Fn::GetAtt": ["Events", "Dns.Realtime"] } }
                }
            })
            .to_string(),
        },
        Row {
            case: "a channel namespace stating the ARN AppSync builds for it",
            stack: "appsync-read-only-namespace",
            estate: Estate::ChannelNamespace,
            template: json!({
                "Resources": {
                    "Events": {
                        "Type": "AWS::AppSync::Api",
                        "Properties": {
                            "Name": "read-only-namespace-events",
                            "EventConfig": event_config()
                        }
                    },
                    "Default": {
                        "Type": "AWS::AppSync::ChannelNamespace",
                        "Properties": {
                            "ApiId": { "Fn::GetAtt": ["Events", "ApiId"] },
                            "Name": NAMESPACE,
                            "PublishAuthModes": [{ "AuthType": "API_KEY" }],
                            "ChannelNamespaceArn": { "Fn::Sub": SPELLED_NAMESPACE_ARN }
                        }
                    }
                },
                "Outputs": {
                    "ApiIdOut": { "Value": { "Fn::GetAtt": ["Events", "ApiId"] } },
                    "ApiArnOut": { "Value": { "Fn::GetAtt": ["Events", "ApiArn"] } },
                    "NamespaceArnOut": {
                        "Value": { "Fn::GetAtt": ["Default", "ChannelNamespaceArn"] }
                    },
                    "NamespaceRef": { "Value": { "Ref": "Default" } }
                }
            })
            .to_string(),
        },
        Row {
            case: "a data source stating its ARN, on an API stating its id and ARN",
            stack: "appsync-read-only-data-source",
            estate: Estate::DataSource,
            template: data_source_template(Some(SPELLED_DATA_SOURCE_ARN)),
        },
        Row {
            case: "an API key stating the key a caller presents and its ARN",
            stack: "appsync-read-only-api-key",
            estate: Estate::ApiKey,
            template: json!({
                "Resources": {
                    "Api": {
                        "Type": "AWS::AppSync::GraphQLApi",
                        "Properties": {
                            "Name": "read-only-key-api",
                            "AuthenticationType": "API_KEY"
                        }
                    },
                    "Key": {
                        "Type": "AWS::AppSync::ApiKey",
                        "Properties": {
                            "ApiId": { "Fn::GetAtt": ["Api", "ApiId"] },
                            "Description": "the publisher's key",
                            "ApiKey": SPELLED_KEY,
                            "Arn": format!("{SPELLED_API_ARN}/apikeys/{SPELLED_KEY}")
                        }
                    }
                },
                "Outputs": {
                    "ApiIdOut": { "Value": { "Fn::GetAtt": ["Api", "ApiId"] } },
                    "KeyOut": { "Value": { "Fn::GetAtt": ["Key", "ApiKey"] } },
                    "KeyIdOut": { "Value": { "Fn::GetAtt": ["Key", "ApiKeyId"] } },
                    "KeyRef": { "Value": { "Ref": "Key" } }
                }
            })
            .to_string(),
        },
    ]
}

/// The GraphQL API and data source template, with the data source's read-only ARN stated or
/// left out — the same declaration either way, which is what the UPDATE row below turns on.
fn data_source_template(stated_arn: Option<&str>) -> String {
    let mut properties = json!({
        "ApiId": { "Fn::GetAtt": ["Api", "ApiId"] },
        "Name": DATA_SOURCE,
        "Type": "NONE"
    });
    if let Some(arn) = stated_arn {
        properties["DataSourceArn"] = Value::String(arn.to_string());
    }
    json!({
        "Resources": {
            "Api": {
                "Type": "AWS::AppSync::GraphQLApi",
                "Properties": {
                    "Name": "read-only-source-api",
                    "AuthenticationType": "API_KEY",
                    "ApiId": SPELLED_API_ID,
                    "Arn": SPELLED_API_ARN
                }
            },
            "Local": { "Type": "AWS::AppSync::DataSource", "Properties": properties }
        },
        "Outputs": {
            "ApiIdOut": { "Value": { "Fn::GetAtt": ["Api", "ApiId"] } },
            "SourceArnOut": { "Value": { "Fn::GetAtt": ["Local", "DataSourceArn"] } },
            "SourceRef": { "Value": { "Ref": "Local" } }
        }
    })
    .to_string()
}

/// The stack's outputs, keyed by `OutputKey`: the answer carries one `OutputValue` per key, so
/// the two parallel lists zip.
fn outputs_of(case: &str, described: &str) -> BTreeMap<String, String> {
    let keys = xml_texts(described, "OutputKey");
    let values = xml_texts(described, "OutputValue");
    assert_eq!(
        keys.len(),
        values.len(),
        "case {case:?}: expected one OutputValue per OutputKey {keys:?}, got {values:?}"
    );
    keys.into_iter().zip(values).collect()
}

/// One output's value, or a panic naming the case and what the stack published.
fn output(outputs: &BTreeMap<String, String>, key: &str, case: &str) -> String {
    outputs
        .get(key)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected the output {key:?}, got {outputs:?}"))
}

/// One AppSync read that must answer, as the record it reports.
async fn read(router: &MultiServiceRouter, case: &str, uri: &str, member: &str) -> Value {
    let (status, body) = appsync(router, uri).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from a read of {uri}, got {status} with body {body}"
    );
    body.get(member)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member} in {body}"))
}

/// One text member of a reported record.
fn text(record: &Value, member: &str, case: &str) -> String {
    record
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member} in {record}"))
        .to_string()
}

/// Every row: the stack deploys, and every value it publishes for a read-only property is the
/// one AWS AppSync assigned rather than the one the template spelled.
#[tokio::test]
async fn a_declared_read_only_property_is_ignored_and_the_services_value_wins() {
    for row in rows() {
        let case = row.case;
        let router = crate::harness::router();
        let (status, body) = create_stack(&router, row.stack, &row.template, &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
        );
        let settled = settled_stack_status(case, &router, REGION, row.stack).await;
        assert_eq!(
            settled,
            CREATE_COMPLETE,
            "case {case:?}: expected the stack to deploy, got {settled:?} with the stack's own \
             account {:?}",
            stack_event_reasons(&router, REGION, row.stack).await
        );
        let described = settled_stack(case, &router, REGION, row.stack).await;
        let outputs = outputs_of(case, &described);

        // Whatever the row declared, no value the template spelled is anywhere in what the
        // stack published.
        for (key, published) in &outputs {
            for spelled in [
                SPELLED_API_ID,
                SPELLED_API_ARN,
                SPELLED_NAMESPACE_ARN,
                SPELLED_DATA_SOURCE_ARN,
                SPELLED_KEY,
                SPELLED_ENDPOINT,
            ] {
                assert!(
                    !published.contains(spelled),
                    "case {case:?}: expected the output {key:?} to carry no value the template \
                     spelled, got {published:?} which carries {spelled:?}"
                );
            }
        }

        let api_id = output(&outputs, "ApiIdOut", case);
        match row.estate {
            Estate::EventApi => {
                let api = read(&router, case, &format!("/v2/apis/{api_id}"), "api").await;
                let api_arn = text(&api, "apiArn", case);
                assert_eq!(
                    (
                        text(&api, "apiId", case),
                        output(&outputs, "ApiArnOut", case),
                        output(&outputs, "ApiRef", case),
                        physical_resource_id(&router, case, row.stack, "Events").await,
                    ),
                    (
                        api_id.clone(),
                        api_arn.clone(),
                        api_arn.clone(),
                        api_arn.clone()
                    ),
                    "case {case:?}: expected the id, the ARN, the Ref and the physical id to be \
                     the ones AppSync assigned, got {api}"
                );
                let dns = api
                    .get("dns")
                    .cloned()
                    .unwrap_or_else(|| panic!("case {case:?}: expected the dns records in {api}"));
                assert_eq!(
                    (
                        output(&outputs, "HttpDns", case),
                        output(&outputs, "RealtimeDns", case)
                    ),
                    (text(&dns, "HTTP", case), text(&dns, "REALTIME", case)),
                    "case {case:?}: expected the endpoints AppSync serves the API at, got {api}"
                );
            }
            Estate::ChannelNamespace => {
                let namespace = read(
                    &router,
                    case,
                    &format!("/v2/apis/{api_id}/channelNamespaces/{NAMESPACE}"),
                    "channelNamespace",
                )
                .await;
                let published = output(&outputs, "NamespaceArnOut", case);
                // The namespace's ARN is the one AppSync built UNDER the API it was created on:
                // exactly `<ApiArn>/channelNamespace/<name>`.
                assert_eq!(
                    (
                        published.clone(),
                        output(&outputs, "NamespaceRef", case),
                        physical_resource_id(&router, case, row.stack, "Default").await,
                    ),
                    (
                        text(&namespace, "channelNamespaceArn", case),
                        published.clone(),
                        published.clone()
                    ),
                    "case {case:?}: expected the ARN AppSync assigned, got {namespace}"
                );
                let expected = format!(
                    "{}/channelNamespace/{NAMESPACE}",
                    output(&outputs, "ApiArnOut", case)
                );
                assert_eq!(
                    published, expected,
                    "case {case:?}: expected the ARN to be built on the API that holds the \
                     namespace, got {published:?}"
                );
            }
            Estate::DataSource => {
                let source = read(
                    &router,
                    case,
                    &format!("/v1/apis/{api_id}/datasources/{DATA_SOURCE}"),
                    "dataSource",
                )
                .await;
                let published = output(&outputs, "SourceArnOut", case);
                assert_eq!(
                    (published.clone(), output(&outputs, "SourceRef", case)),
                    (text(&source, "dataSourceArn", case), published.clone()),
                    "case {case:?}: expected the ARN AppSync assigned, got {source}"
                );
            }
            Estate::ApiKey => {
                let keys = read(&router, case, &format!("/v1/apis/{api_id}/apikeys"), "apiKeys")
                    .await;
                let held: Vec<String> = keys
                    .as_array()
                    .map(|list| list.iter().map(|key| text(key, "id", case)).collect())
                    .unwrap_or_default();
                let published = output(&outputs, "KeyOut", case);
                assert_eq!(
                    (held.clone(), output(&outputs, "KeyIdOut", case)),
                    (vec![published.clone()], published.clone()),
                    "case {case:?}: expected the key AppSync generated, got {keys}"
                );
                // What IDENTIFIES the resource is the ARN built on that key under the API that
                // holds it, which is the ARN AppSync reports for the API itself.
                let api = read(&router, case, &format!("/v1/apis/{api_id}"), "graphqlApi").await;
                assert_eq!(
                    output(&outputs, "KeyRef", case),
                    format!("{}/apikeys/{published}", text(&api, "arn", case)),
                    "case {case:?}: expected the Ref to be the ARN built on the key AppSync \
                     generated, under the API {api} AppSync reports"
                );
            }
        }
    }
}

/// An UPDATE that adds the read-only property to a declaration the stack already deployed is
/// applied as though it had not: the stack completes and the resource keeps the ARN AppSync
/// built for it.
#[tokio::test]
async fn an_update_that_adds_a_read_only_property_leaves_the_assigned_value_in_force() {
    let case = "an update naming the data source's own ARN";
    let stack = "appsync-read-only-update";
    let router = crate::harness::router();
    let (status, body) = create_stack(&router, stack, &data_source_template(None), &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );
    let settled = settled_stack_status(case, &router, REGION, stack).await;
    assert_eq!(
        settled, CREATE_COMPLETE,
        "case {case:?}: expected the stack to deploy, got {settled:?}"
    );
    let created = outputs_of(case, &settled_stack(case, &router, REGION, stack).await);

    let (status, body) = call(
        &router,
        "UpdateStack",
        &[
            member("StackName", stack),
            member(
                "TemplateBody",
                &data_source_template(Some(SPELLED_DATA_SOURCE_ARN)),
            ),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from UpdateStack, got {status} with body {body}"
    );
    let settled = settled_stack_status(case, &router, REGION, stack).await;
    assert_eq!(
        settled,
        UPDATE_COMPLETE,
        "case {case:?}: expected the update to go through, got {settled:?} with the stack's own \
         account {:?}",
        stack_event_reasons(&router, REGION, stack).await
    );
    let updated = outputs_of(case, &settled_stack(case, &router, REGION, stack).await);

    let api_id = output(&updated, "ApiIdOut", case);
    let source = read(
        &router,
        case,
        &format!("/v1/apis/{api_id}/datasources/{DATA_SOURCE}"),
        "dataSource",
    )
    .await;
    assert_eq!(
        (
            output(&updated, "SourceArnOut", case),
            output(&updated, "ApiIdOut", case)
        ),
        (
            text(&source, "dataSourceArn", case),
            output(&created, "ApiIdOut", case)
        ),
        "case {case:?}: expected the update to leave the ARN AppSync built in force, got {source}"
    );
}

/// The two Event APIs and the namespace the create-only rows deploy, with the namespace on the
/// API `on` names and carrying `handlers`.
fn namespace_template(on: &str, handlers: &str) -> String {
    json!({
        "Resources": {
            "First": {
                "Type": "AWS::AppSync::Api",
                "Properties": { "Name": "moved-first", "EventConfig": event_config() }
            },
            "Second": {
                "Type": "AWS::AppSync::Api",
                "Properties": { "Name": "moved-second", "EventConfig": event_config() }
            },
            "Default": {
                "Type": "AWS::AppSync::ChannelNamespace",
                "Properties": {
                    "ApiId": { "Fn::GetAtt": [on, "ApiId"] },
                    "Name": NAMESPACE,
                    "CodeHandlers": handlers
                }
            }
        },
        "Outputs": {
            "FirstId": { "Value": { "Fn::GetAtt": ["First", "ApiId"] } },
            "SecondId": { "Value": { "Fn::GetAtt": ["Second", "ApiId"] } },
            "NamespaceArnOut": { "Value": { "Fn::GetAtt": ["Default", "ChannelNamespaceArn"] } }
        }
    })
    .to_string()
}

/// The handler module the namespace is created with, and the one an in-place update swaps in:
/// `CodeHandlers` is a member `UpdateChannelNamespace` takes, so a change to it is a change to
/// the namespace the stack already has.
const HANDLERS: &str =
    "export function onPublish(ctx){ return ctx.events; } export function onSubscribe(ctx){}";
const REWRITTEN_HANDLERS: &str =
    "export function onPublish(ctx){ return ctx.events; } export function onSubscribe(){}";

/// Moving a channel namespace's `ApiId` REPLACES it — the namespace is created on the API the
/// update names and taken away from the one it was on — while a change to what the update
/// really takes is applied in place, leaving the same namespace serving.
#[tokio::test]
async fn moving_a_namespaces_api_replaces_it_and_a_handler_change_does_not() {
    // (case, the API the update points the namespace at, the handlers it declares, whether the
    // namespace is replaced).
    let rows: &[(&str, &str, &str, bool)] = &[
        (
            "the update points the namespace at the second API",
            "Second",
            HANDLERS,
            true,
        ),
        (
            "the update rewrites only the handlers the namespace runs",
            "First",
            REWRITTEN_HANDLERS,
            false,
        ),
    ];
    for (case, on, handlers, replaced) in rows {
        let router = crate::harness::router();
        let stack = "appsync-namespace-moved";
        let (status, body) =
            create_stack(&router, stack, &namespace_template("First", HANDLERS), &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
        );
        let settled = settled_stack_status(case, &router, REGION, stack).await;
        assert_eq!(
            settled, CREATE_COMPLETE,
            "case {case:?}: expected the stack to deploy, got {settled:?}"
        );
        let created = outputs_of(case, &settled_stack(case, &router, REGION, stack).await);
        let first = output(&created, "FirstId", case);
        let second = output(&created, "SecondId", case);

        let (status, body) = call(
            &router,
            "UpdateStack",
            &[
                member("StackName", stack),
                member("TemplateBody", &namespace_template(on, handlers)),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from UpdateStack, got {status} with body {body}"
        );
        let settled = settled_stack_status(case, &router, REGION, stack).await;
        assert_eq!(
            settled,
            UPDATE_COMPLETE,
            "case {case:?}: expected the update to go through, got {settled:?} with the stack's \
             own account {:?}",
            stack_event_reasons(&router, REGION, stack).await
        );
        let updated = outputs_of(case, &settled_stack(case, &router, REGION, stack).await);
        let published = output(&updated, "NamespaceArnOut", case);

        // The API the namespace now lives on is the one the update named, and the namespace
        // AppSync holds there carries the declared handlers.
        let holding = if *replaced { &second } else { &first };
        let namespace = read(
            &router,
            case,
            &format!("/v2/apis/{holding}/channelNamespaces/{NAMESPACE}"),
            "channelNamespace",
        )
        .await;
        assert_eq!(
            (
                published.clone(),
                text(&namespace, "codeHandlers", case),
                physical_resource_id(&router, case, stack, "Default").await,
            ),
            (
                text(&namespace, "channelNamespaceArn", case),
                (*handlers).to_string(),
                published.clone()
            ),
            "case {case:?}: expected the namespace AppSync holds on {holding:?} to be the one \
             the stack published, got {namespace}"
        );

        // ...and a replacement leaves nothing behind on the API it moved off, while an in-place
        // change leaves the namespace exactly where it was.
        let (status, left) = appsync(
            &router,
            &format!("/v2/apis/{first}/channelNamespaces/{NAMESPACE}"),
        )
        .await;
        let expected = if *replaced { 404 } else { 200 };
        assert_eq!(
            status, expected,
            "case {case:?}: expected the first API's namespace read to answer {expected}, got \
             {status} with body {left}"
        );
        // A replacement changed the ARN, since the ARN carries the API that holds the
        // namespace; an in-place change left it exactly as it was.
        let before = output(&created, "NamespaceArnOut", case);
        assert_eq!(
            published == before,
            !*replaced,
            "case {case:?}: expected the published ARN to change only on a replacement, got \
             {before:?} then {published:?}"
        );
    }
}
