// SPDX-License-Identifier: CC0-1.0

//! The tags a stack-provisioned `AWS::AppSync::Api`, its `AWS::AppSync::ChannelNamespace` and
//! an `AWS::AppSync::GraphQLApi` carry once the stack has UPDATED them IN PLACE.
//!
//! RULE: an in-place update reconciles the tag set CloudFormation is the source of onto the
//! LIVE resource through the owning service's own tagging calls — every AppSync `tags` member
//! is on a create, and no call that changes one of these resources carries a tag — so the keys
//! the template and the stack now state are in force on the resource's ARN immediately
//! (`appsync:ListTagsForResource`), a key a previous deployment of the stack gave the resource
//! and no longer states is taken away, and a key written through that service's own
//! `appsync:TagResource` is none of CloudFormation's and survives the update untouched.
//!
//! The rows differ along what the rule generalises over: which taggable AppSync type the
//! template declares (an Event API, a channel namespace on it, a GraphQL API), how the tag set
//! moves (a value re-valued, a key added, a key dropped, a set left exactly as it was), where
//! the change is stated (the resource's own `Tags`, the stack-level `Tags`), whether anything
//! BESIDE the tags changed (a scalar property, or nothing at all), and whether a key was put on
//! the live resource out of band.
//!
//! No expected value is read out of the answer being checked: each tag set is computed from
//! what the row states, and the ARNs the reads are taken by are the ones the stack publishes
//! and AppSync reports. Everything goes over the wire each service speaks through the one
//! router `harness.rs` builds.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, create_stack, member, router, settled_stack, xml_text, xml_texts, REGION};
use crate::lambda_function_stack_tags::{percent_encoded, tag_members};

/// The logical ids every template here declares its resources under.
const API_LOGICAL_ID: &str = "Events";
const NAMESPACE_LOGICAL_ID: &str = "Ns";
const GRAPHQL_LOGICAL_ID: &str = "Graph";

/// The channel namespace every Event API row declares, whose name is fixed when the namespace
/// is made (a declaration naming another one asks for a different namespace).
const NAMESPACE_NAME: &str = "default";

/// One AWS AppSync call over the `restJson1` wire its model declares, on the URI that
/// operation's own `@http` binding names, signed for `appsync` — that model's own `sigv4Name`.
async fn appsync(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = match body {
        Some(document) => bytes::Bytes::from(document.to_string()),
        None => bytes::Bytes::new(),
    };
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://appsync.{REGION}.amazonaws.com{uri}"))
        .header("host", format!("appsync.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/appsync/\
                 aws4_request, SignedHeaders=host, Signature=0123456789abcdef"
            ),
        )
        .body(payload)
        .expect("a well-formed AWS AppSync request");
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

/// `appsync:ListTagsForResource(resourceArn)` as the map a client reads: the tags AppSync holds
/// on the resource right now.
async fn held_tags(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
) -> BTreeMap<String, String> {
    let (status, read) = appsync(
        router,
        "GET",
        &format!("/v1/tags/{}", percent_encoded(arn)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListTagsForResource({arn:?}) must answer 200, got {status} {read}"
    );
    read.get("tags")
        .and_then(Value::as_object)
        .map(|tags| {
            tags.iter()
                .map(|(key, value)| {
                    (
                        key.clone(),
                        value.as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `appsync:TagResource`: put `tags` on the resource `arn` names, outside the template.
async fn tag_out_of_band(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
    tags: &[(&str, &str)],
) {
    if tags.is_empty() {
        return;
    }
    let body = json!({
        "tags": tags
            .iter()
            .map(|(key, value)| ((*key).to_string(), Value::String((*value).to_string())))
            .collect::<Map<String, Value>>()
    });
    let (status, answered) = appsync(
        router,
        "POST",
        &format!("/v1/tags/{}", percent_encoded(arn)),
        Some(&body),
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "case {case:?}: TagResource({arn:?}) must be accepted, got {status} {answered}"
    );
}

/// What `GetApi` reports for the Event API `api_id` names.
async fn reported_api(router: &MultiServiceRouter, case: &str, api_id: &str) -> Value {
    let (status, read) = appsync(router, "GET", &format!("/v2/apis/{api_id}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetApi({api_id:?}) must answer 200, got {status} {read}"
    );
    read.get("api").cloned().unwrap_or(Value::Null)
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

/// One output's value, or a panic naming the case and what was there.
fn output(outputs: &BTreeMap<String, String>, key: &str, case: &str) -> String {
    outputs
        .get(key)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected the output {key:?}, got {outputs:?}"))
}

/// A declared `Tags` property as the `[{Key, Value}]` list a template writes it in.
fn declared_tags(tags: &[(&str, &str)]) -> Value {
    Value::Array(
        tags.iter()
            .map(|(key, value)| json!({ "Key": key, "Value": value }))
            .collect(),
    )
}

/// The `EventConfig` every Event API row declares: the one authorization provider and the
/// connection, publish and subscribe modes that provider serves.
fn event_config() -> Value {
    json!({
        "AuthProviders": [{ "AuthType": "API_KEY" }],
        "ConnectionAuthModes": [{ "AuthType": "API_KEY" }],
        "DefaultPublishAuthModes": [{ "AuthType": "API_KEY" }],
        "DefaultSubscribeAuthModes": [{ "AuthType": "API_KEY" }]
    })
}

/// The tag set a resource must end up carrying: the keys its declaration states, the keys the
/// stack states that the declaration does not, and every key put on it out of band that neither
/// states.
///
/// The three `aws:cloudformation:*` records CloudFormation keeps are not among them: that
/// service's own `TagKey` rule refuses the reserved namespace to a caller, so no provisioning
/// call carries one.
fn expected_tags(
    declared: &[(&str, &str)],
    stack_tags: &[(&str, &str)],
    out_of_band: &[(&str, &str)],
) -> BTreeMap<String, String> {
    let mut expected: BTreeMap<String, String> = BTreeMap::new();
    for (key, value) in out_of_band.iter().chain(stack_tags).chain(declared) {
        expected.insert((*key).to_string(), (*value).to_string());
    }
    expected
}

/// One row of the Event API table.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The `OwnerContact` the create declares, and the one the update declares — the scalar an
    /// in-place `UpdateApi` carries.
    owner_before: &'static str,
    owner_after: &'static str,
    /// The API declaration's own `Tags`, before and after.
    api_tags_before: &'static [(&'static str, &'static str)],
    api_tags_after: &'static [(&'static str, &'static str)],
    /// The namespace declaration's own `Tags`, before and after.
    namespace_tags_before: &'static [(&'static str, &'static str)],
    namespace_tags_after: &'static [(&'static str, &'static str)],
    /// The stack-level `Tags` the create supplies, and the ones the update supplies.
    stack_tags_before: &'static [(&'static str, &'static str)],
    stack_tags_after: &'static [(&'static str, &'static str)],
    /// What `appsync:TagResource` put on the live API, and on the live namespace, between the
    /// create and the update.
    api_out_of_band: &'static [(&'static str, &'static str)],
    namespace_out_of_band: &'static [(&'static str, &'static str)],
}

const ROWS: &[Row] = &[
    Row {
        case: "a declared tag re-valued on the API and on its namespace, beside a scalar change",
        stack: "appsync-evt-tags-revalued",
        owner_before: "platform",
        owner_after: "payments",
        api_tags_before: &[("api-tag", "v1")],
        api_tags_after: &[("api-tag", "v2")],
        namespace_tags_before: &[("ns-tag", "v1")],
        namespace_tags_after: &[("ns-tag", "v2")],
        stack_tags_before: &[("owner-team", "platform")],
        stack_tags_after: &[("owner-team", "platform")],
        api_out_of_band: &[],
        namespace_out_of_band: &[],
    },
    Row {
        case: "a declared key dropped from the API and one added to the namespace",
        stack: "appsync-evt-tags-added-dropped",
        owner_before: "platform",
        owner_after: "platform",
        api_tags_before: &[("tier", "gold"), ("app", "orders")],
        api_tags_after: &[("app", "orders")],
        namespace_tags_before: &[],
        namespace_tags_after: &[("ns-tag", "introduced")],
        stack_tags_before: &[("owner-team", "platform")],
        stack_tags_after: &[("owner-team", "platform")],
        api_out_of_band: &[],
        namespace_out_of_band: &[],
    },
    Row {
        case: "the tag sets alone changed, with a key set out of band on each resource",
        stack: "appsync-evt-tags-out-of-band",
        owner_before: "platform",
        owner_after: "platform",
        api_tags_before: &[("api-tag", "v1")],
        api_tags_after: &[("api-tag", "v2")],
        namespace_tags_before: &[("ns-tag", "v1")],
        namespace_tags_after: &[("ns-tag", "v1")],
        stack_tags_before: &[("environment", "test")],
        stack_tags_after: &[("environment", "production")],
        api_out_of_band: &[("set-out-of-band", "kept")],
        namespace_out_of_band: &[("ns-set-out-of-band", "kept")],
    },
    Row {
        case: "the stack's own Tags restated with no declaration touched at all",
        stack: "appsync-evt-stack-tags-only",
        owner_before: "platform",
        owner_after: "platform",
        api_tags_before: &[("api-tag", "v1")],
        api_tags_after: &[("api-tag", "v1")],
        namespace_tags_before: &[("ns-tag", "v1")],
        namespace_tags_after: &[("ns-tag", "v1")],
        stack_tags_before: &[("environment", "test"), ("retired-key", "yes")],
        stack_tags_after: &[("environment", "test")],
        api_out_of_band: &[],
        namespace_out_of_band: &[],
    },
];

/// One row's template at the stated owner contact and tag sets.
fn event_api_template(
    row: &Row,
    owner: &str,
    api_tags: &[(&str, &str)],
    namespace_tags: &[(&str, &str)],
) -> String {
    let mut api_properties = json!({
        "Name": format!("{}-api", row.stack),
        "OwnerContact": owner,
        "EventConfig": event_config()
    });
    if !api_tags.is_empty() {
        api_properties["Tags"] = declared_tags(api_tags);
    }
    let mut namespace_properties = json!({
        "ApiId": { "Fn::GetAtt": [API_LOGICAL_ID, "ApiId"] },
        "Name": NAMESPACE_NAME
    });
    if !namespace_tags.is_empty() {
        namespace_properties["Tags"] = declared_tags(namespace_tags);
    }
    json!({
        "Resources": {
            API_LOGICAL_ID: { "Type": "AWS::AppSync::Api", "Properties": api_properties },
            NAMESPACE_LOGICAL_ID: {
                "Type": "AWS::AppSync::ChannelNamespace",
                "Properties": namespace_properties
            }
        },
        "Outputs": {
            "ApiIdOut": { "Value": { "Fn::GetAtt": [API_LOGICAL_ID, "ApiId"] } },
            "ApiArnOut": { "Value": { "Fn::GetAtt": [API_LOGICAL_ID, "ApiArn"] } },
            "NamespaceArnOut": { "Value": { "Ref": NAMESPACE_LOGICAL_ID } }
        }
    })
    .to_string()
}

#[tokio::test]
async fn an_in_place_update_reconciles_an_event_api_and_namespace_tag_set() {
    for row in ROWS {
        let case = row.case;
        let router = router();

        let created = event_api_template(
            row,
            row.owner_before,
            row.api_tags_before,
            row.namespace_tags_before,
        );
        let members = tag_members(row.stack_tags_before);
        let (status, body) = create_stack(&router, row.stack, &created, &members).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateStack must be accepted, got {status} {body}"
        );
        let described = settled_stack(case, &router, REGION, row.stack).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some("CREATE_COMPLETE"),
            "case {case:?}: the stack must deploy, got {described}"
        );
        let outputs = outputs_of(case, &described);
        let api_id = output(&outputs, "ApiIdOut", case);
        let api_arn = output(&outputs, "ApiArnOut", case);
        let namespace_arn = output(&outputs, "NamespaceArnOut", case);

        // What the CREATE left on each resource, which is the set the update has to move.
        let held = held_tags(&router, case, &api_arn).await;
        let expected = expected_tags(row.api_tags_before, row.stack_tags_before, &[]);
        assert_eq!(
            held, expected,
            "case {case:?}: the created API ({api_arn:?}) must carry {expected:?}, got {held:?}"
        );
        let held = held_tags(&router, case, &namespace_arn).await;
        let expected = expected_tags(row.namespace_tags_before, row.stack_tags_before, &[]);
        assert_eq!(
            held, expected,
            "case {case:?}: the created namespace ({namespace_arn:?}) must carry {expected:?}, \
             got {held:?}"
        );

        // ...and the keys something OTHER than the template puts on them.
        tag_out_of_band(&router, case, &api_arn, row.api_out_of_band).await;
        tag_out_of_band(&router, case, &namespace_arn, row.namespace_out_of_band).await;

        let revised = event_api_template(
            row,
            row.owner_after,
            row.api_tags_after,
            row.namespace_tags_after,
        );
        let mut members = vec![
            member("StackName", row.stack),
            member("TemplateBody", &revised),
        ];
        members.extend(tag_members(row.stack_tags_after));
        let (status, body) = call(&router, "UpdateStack", &members).await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateStack must be accepted, got {status} {body}"
        );
        let described = settled_stack(case, &router, REGION, row.stack).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some("UPDATE_COMPLETE"),
            "case {case:?}: the update must complete, got {described}"
        );

        // The update was IN PLACE: the identities the stack publishes did not move, and the
        // scalar the API's own update carries is the declared one.
        let updated = outputs_of(case, &described);
        for key in ["ApiIdOut", "ApiArnOut", "NamespaceArnOut"] {
            assert_eq!(
                output(&updated, key, case),
                output(&outputs, key, case),
                "case {case:?}: an in-place update keeps the output {key:?}, got {updated:?}"
            );
        }
        let reported = reported_api(&router, case, &api_id).await;
        assert_eq!(
            reported.get("ownerContact").and_then(Value::as_str),
            Some(row.owner_after),
            "case {case:?}: expected the declared OwnerContact {:?}, got {reported}",
            row.owner_after
        );

        // THE RULE: the tag set each live resource carries is the one the updated template and
        // the update's own stack tags state, plus the keys CloudFormation never applied.
        let held = held_tags(&router, case, &api_arn).await;
        let expected = expected_tags(
            row.api_tags_after,
            row.stack_tags_after,
            row.api_out_of_band,
        );
        assert_eq!(
            held, expected,
            "case {case:?}: after the update the API ({api_arn:?}) must carry {expected:?}, got \
             {held:?}"
        );
        let held = held_tags(&router, case, &namespace_arn).await;
        let expected = expected_tags(
            row.namespace_tags_after,
            row.stack_tags_after,
            row.namespace_out_of_band,
        );
        assert_eq!(
            held, expected,
            "case {case:?}: after the update the namespace ({namespace_arn:?}) must carry \
             {expected:?}, got {held:?}"
        );
    }
}

/// One row of the GraphQL API table — the sibling type the same rule covers:
/// `CreateGraphqlApi` carries the tags and `UpdateGraphqlApi` carries none.
struct GraphqlRow {
    case: &'static str,
    stack: &'static str,
    /// The `XrayEnabled` flag the create declares and the one the update declares, so a row
    /// can change a scalar beside the tags or nothing at all.
    xray_before: bool,
    xray_after: bool,
    tags_before: &'static [(&'static str, &'static str)],
    tags_after: &'static [(&'static str, &'static str)],
    stack_tags: &'static [(&'static str, &'static str)],
    out_of_band: &'static [(&'static str, &'static str)],
}

const GRAPHQL_ROWS: &[GraphqlRow] = &[
    GraphqlRow {
        case: "a declared tag re-valued on a GraphQL API, beside a scalar change",
        stack: "appsync-graphql-tags-revalued",
        xray_before: false,
        xray_after: true,
        tags_before: &[("api-tag", "v1")],
        tags_after: &[("api-tag", "v2")],
        stack_tags: &[("owner-team", "platform")],
        out_of_band: &[],
    },
    GraphqlRow {
        case: "a declared key dropped from a GraphQL API, with a key set out of band",
        stack: "appsync-graphql-tags-dropped",
        xray_before: false,
        xray_after: false,
        tags_before: &[("tier", "gold"), ("app", "notes")],
        tags_after: &[("app", "notes")],
        stack_tags: &[("owner-team", "platform")],
        out_of_band: &[("set-out-of-band", "kept")],
    },
];

/// One GraphQL API row's template at the stated flag and tag set.
fn graphql_template(row: &GraphqlRow, xray: bool, tags: &[(&str, &str)]) -> String {
    let mut properties = json!({
        "Name": format!("{}-api", row.stack),
        "AuthenticationType": "API_KEY",
        "XrayEnabled": xray
    });
    if !tags.is_empty() {
        properties["Tags"] = declared_tags(tags);
    }
    json!({
        "Resources": {
            GRAPHQL_LOGICAL_ID: { "Type": "AWS::AppSync::GraphQLApi", "Properties": properties }
        },
        "Outputs": {
            "ApiArnOut": { "Value": { "Ref": GRAPHQL_LOGICAL_ID } },
            "ApiIdOut": { "Value": { "Fn::GetAtt": [GRAPHQL_LOGICAL_ID, "ApiId"] } }
        }
    })
    .to_string()
}

#[tokio::test]
async fn an_in_place_update_reconciles_a_graphql_api_tag_set() {
    for row in GRAPHQL_ROWS {
        let case = row.case;
        let router = router();

        let created = graphql_template(row, row.xray_before, row.tags_before);
        let (status, body) =
            create_stack(&router, row.stack, &created, &tag_members(row.stack_tags)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateStack must be accepted, got {status} {body}"
        );
        let described = settled_stack(case, &router, REGION, row.stack).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some("CREATE_COMPLETE"),
            "case {case:?}: the stack must deploy, got {described}"
        );
        let outputs = outputs_of(case, &described);
        let api_arn = output(&outputs, "ApiArnOut", case);

        let held = held_tags(&router, case, &api_arn).await;
        let expected = expected_tags(row.tags_before, row.stack_tags, &[]);
        assert_eq!(
            held, expected,
            "case {case:?}: the created API ({api_arn:?}) must carry {expected:?}, got {held:?}"
        );
        tag_out_of_band(&router, case, &api_arn, row.out_of_band).await;

        let revised = graphql_template(row, row.xray_after, row.tags_after);
        let mut members = vec![
            member("StackName", row.stack),
            member("TemplateBody", &revised),
        ];
        members.extend(tag_members(row.stack_tags));
        let (status, body) = call(&router, "UpdateStack", &members).await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateStack must be accepted, got {status} {body}"
        );
        let described = settled_stack(case, &router, REGION, row.stack).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some("UPDATE_COMPLETE"),
            "case {case:?}: the update must complete, got {described}"
        );
        let updated = outputs_of(case, &described);
        assert_eq!(
            output(&updated, "ApiArnOut", case),
            api_arn,
            "case {case:?}: an in-place update keeps the API's ARN, got {updated:?}"
        );

        // THE RULE, for the sibling type: the declared set is in force on the live API and the
        // key CloudFormation never applied is still there.
        let held = held_tags(&router, case, &api_arn).await;
        let expected = expected_tags(row.tags_after, row.stack_tags, row.out_of_band);
        assert_eq!(
            held, expected,
            "case {case:?}: after the update the API ({api_arn:?}) must carry {expected:?}, got \
             {held:?}"
        );
    }
}
