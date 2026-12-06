// SPDX-License-Identifier: CC0-1.0

//! `AWS::ApiGateway::ApiKey` under an UPDATE, end to end over the awsQuery wire with Amazon
//! API Gateway mounted beside CloudFormation.
//!
//! RULE under test: **a declaration that restates a property of a resource type its owning
//! service fixes when it CREATES the resource asks for a different resource — the change set
//! previews it as a `Modify` with `Replacement: True` and executing it creates a new physical
//! resource and takes the superseded one away — while a change to a property that service's
//! own update call writes is applied to the resource that exists, which keeps the identifier
//! the stack published for it.** For an api key the first group is the key's `Name`, its
//! `GenerateDistinctId` and its `Value` — API Gateway's `CreateApiKey` takes all three and the
//! key's own registry schema fixes them — and the second is everything else the type
//! publishes, which `UpdateApiKey`'s patch surface writes (`/description`, `/enabled`,
//! `/customerId`, `/stages`).
//!
//! The rows differ along what the rule generalises over: WHICH property the update restates —
//! one of the three the create fixes, and three of the ones the patch writes (a string, a
//! boolean and the key's customer binding) — over one stack that declares a single key.
//!
//! Why it matters: a client that previews such an update has to see the replacement warning
//! before it executes one, and a template that only re-describes a key must not fail the whole
//! update: either way the stack is left needing manual intervention.

use serde_json::{json, Value};
use service_com_amazonaws_cloudformation_cloudformation::state::status;
use smithy_server_runtime::MultiServiceRouter;

use crate::apigateway_vpc_link_resources::{apigateway, member_text};
use crate::stack_lifecycle::{
    call, create_stack, member, output_value, resource_event_reason, router, settled_stack,
    xml_blocks, xml_text, xml_texts,
};

/// The logical id the key is declared under.
const KEY: &str = "Key";

/// The `Value` the row that restates one declares: API Gateway requires a key value of at
/// least twenty characters ("the value of the API key… must be at least 20 characters long"),
/// so both the created and the restated value are that long. A key's value is unique across
/// the account, so only that row states one at all.
const VALUE: &str = "0123456789abcdefghij";
const OTHER_VALUE: &str = "jihgfedcba9876543210";

/// What the rule says one row's change does to the key.
#[derive(Debug, PartialEq, Eq)]
enum Expected {
    /// The key cannot take the value anew: the plan previews a replacement and the deployment
    /// creates a new key.
    Replaced,
    /// The owning service's own update call writes it: the key keeps its identifier.
    Changed,
}

/// One row: the property the update restates, and what the rule says about it.
struct Row {
    case: &'static str,
    stack: &'static str,
    change_set: &'static str,
    /// The properties the stack is created with, beside the key's name.
    created: fn() -> Value,
    /// The properties the update declares.
    updated: fn() -> Value,
    expected: Expected,
}

/// The key as created: a named, enabled key with a description.
fn base() -> Value {
    json!({
        "Name": "deployed-key",
        "Description": "the deployed key",
        "Enabled": true,
    })
}

/// [`base`] with one property restated.
fn restated(property: &str, value: Value) -> Value {
    let mut properties = base();
    properties[property] = value;
    properties
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the key's Name restated",
            stack: "apikey-name-change",
            change_set: "rename-the-key",
            created: base,
            updated: || restated("Name", json!("renamed-key")),
            expected: Expected::Replaced,
        },
        Row {
            case: "the key's GenerateDistinctId restated",
            stack: "apikey-distinct-id-change",
            change_set: "generate-a-distinct-id",
            // A key whose value API Gateway generates, so the row that turns the flag on asks
            // for exactly the change the recorded case does.
            created: || json!({ "Name": "distinct-key", "Enabled": true }),
            updated: || json!({ "Name": "distinct-key", "Enabled": true, "GenerateDistinctId": true }),
            expected: Expected::Replaced,
        },
        Row {
            case: "the key's Value restated",
            stack: "apikey-value-change",
            change_set: "revalue-the-key",
            created: || restated("Value", json!(VALUE)),
            updated: || restated("Value", json!(OTHER_VALUE)),
            expected: Expected::Replaced,
        },
        Row {
            case: "the key's Description restated",
            stack: "apikey-description-change",
            change_set: "redescribe-the-key",
            created: base,
            updated: || restated("Description", json!("the redescribed key")),
            expected: Expected::Changed,
        },
        Row {
            case: "the key disabled",
            stack: "apikey-enabled-change",
            change_set: "disable-the-key",
            created: base,
            updated: || restated("Enabled", json!(false)),
            expected: Expected::Changed,
        },
        Row {
            case: "the key bound to a customer",
            stack: "apikey-customer-change",
            change_set: "bind-the-key-to-a-customer",
            created: base,
            updated: || restated("CustomerId", json!("customer-9")),
            expected: Expected::Changed,
        },
    ]
}

/// The template one row deploys: the key alone, publishing the id API Gateway minted for it.
fn template(properties: Value) -> String {
    json!({
        "Resources": { KEY: { "Type": "AWS::ApiGateway::ApiKey", "Properties": properties } },
        "Outputs": { "KeyId": { "Value": { "Ref": KEY } } },
    })
    .to_string()
}

/// Deploy a template and assert the create completed, answering the settled `DescribeStacks`
/// body.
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
        "case {case:?}: expected the create to complete, got {described}"
    );
    described
}

/// Poll `DescribeChangeSet` until the change set reports a status its computation is no longer
/// in flight in, and answer that body.
async fn settled_change_set(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    change_set: &str,
) -> String {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let (http_status, body) = call(
            router,
            "DescribeChangeSet",
            &[
                member("StackName", stack),
                member("ChangeSetName", change_set),
            ],
        )
        .await;
        assert_eq!(
            http_status, 200,
            "case {case:?}: expected DescribeChangeSet to succeed, got {http_status} {body}"
        );
        let reported = xml_text(&body, "Status").unwrap_or_default();
        if !reported.is_empty()
            && !reported.ends_with("_PENDING")
            && !reported.ends_with("_IN_PROGRESS")
        {
            return body;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: expected the change set to settle, got {reported:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// The `(LogicalResourceId, Action, Replacement)` of every resource change the plan carries.
fn planned(body: &str) -> Vec<(String, String, String)> {
    xml_blocks(body, "ResourceChange")
        .iter()
        .map(|block| {
            (
                xml_text(block, "LogicalResourceId").unwrap_or_default(),
                xml_text(block, "Action").unwrap_or_default(),
                xml_text(block, "Replacement").unwrap_or_default(),
            )
        })
        .collect()
}

/// The `Name`s the plan's details report as the properties the change targets.
fn targeted_properties(body: &str) -> Vec<String> {
    xml_blocks(body, "Target")
        .iter()
        .filter_map(|block| xml_text(block, "Name"))
        .collect()
}

/// The `RequiresRecreation` of every detail the plan carries.
fn requires_recreation(body: &str) -> Vec<String> {
    xml_blocks(body, "Target")
        .iter()
        .filter_map(|block| xml_text(block, "RequiresRecreation"))
        .collect()
}

/// `GetApiKey`: the HTTP status and the record API Gateway holds under `id`.
async fn api_key(router: &MultiServiceRouter, id: &str) -> (u16, Value) {
    apigateway(router, "GET", &format!("/apikeys/{id}?includeValue=true")).await
}

/// Poll until API Gateway no longer holds the key `id`, which is what the replacement's
/// cleanup takes away.
async fn gone(router: &MultiServiceRouter, case: &str, id: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let (http_status, body) = api_key(router, id).await;
        if http_status == 404 {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: expected the superseded key {id} to be taken away, got {http_status} \
             {body}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_restated_create_only_property_replaces_an_api_key_and_every_other_change_is_applied() {
    let router = router();
    for row in rows() {
        let case = row.case;
        let described = deployed(&router, case, row.stack, &template((row.created)())).await;
        let before = output_value(&described, "KeyId").unwrap_or_default();
        assert!(
            !before.is_empty(),
            "case {case:?}: expected the stack to publish the key's id, got {described}"
        );

        // The PLAN: a change set over the restated declaration.
        let (http_status, body) = call(
            &router,
            "CreateChangeSet",
            &[
                member("StackName", row.stack),
                member("ChangeSetName", row.change_set),
                member("TemplateBody", &template((row.updated)())),
            ],
        )
        .await;
        assert_eq!(
            http_status, 200,
            "case {case:?}: expected CreateChangeSet to succeed, got {http_status} {body}"
        );
        let plan = settled_change_set(&router, case, row.stack, row.change_set).await;
        let expected_replacement = match row.expected {
            Expected::Replaced => "True",
            Expected::Changed => "False",
        };
        assert_eq!(
            planned(&plan),
            vec![(
                KEY.to_string(),
                "Modify".to_string(),
                expected_replacement.to_string()
            )],
            "case {case:?}: expected the plan to be one Modify with Replacement \
             {expected_replacement}, got {plan}"
        );
        let expected_recreation = match row.expected {
            Expected::Replaced => "Always",
            Expected::Changed => "Never",
        };
        assert!(
            requires_recreation(&plan)
                .iter()
                .all(|reported| reported == expected_recreation),
            "case {case:?}: expected every detail to require recreation {expected_recreation}, \
             got {:?} over {:?}",
            requires_recreation(&plan),
            targeted_properties(&plan)
        );

        // ...and executing it does what the plan previewed.
        let (http_status, body) = call(
            &router,
            "ExecuteChangeSet",
            &[
                member("StackName", row.stack),
                member("ChangeSetName", row.change_set),
            ],
        )
        .await;
        assert_eq!(
            http_status, 200,
            "case {case:?}: expected ExecuteChangeSet to be accepted, got {http_status} {body}"
        );
        let settled = settled_stack(&router, case, row.stack).await;
        assert_eq!(
            xml_text(&settled, "StackStatus").as_deref(),
            Some(status::UPDATE_COMPLETE),
            "case {case:?}: expected the update to complete, got {settled}; the key reported {:?}",
            resource_event_reason(&router, row.stack, KEY, "UPDATE_FAILED").await
        );
        let after = output_value(&settled, "KeyId").unwrap_or_default();

        // What API Gateway holds afterwards: the declaration the update submitted, under an id
        // the rule decides — a new one for a replacement, the one in force otherwise.
        let (http_status, live) = api_key(&router, &after).await;
        assert_eq!(
            http_status, 200,
            "case {case:?}: expected GetApiKey({after}) to answer 200, got {http_status} {live}"
        );
        let declared = (row.updated)();
        for member in ["name", "description", "customerId"] {
            let property = format!("{}{}", member[..1].to_uppercase(), &member[1..]);
            assert_eq!(
                member_text(&live, member),
                declared
                    .get(&property)
                    .and_then(Value::as_str)
                    .map(str::to_string),
                "case {case:?}: expected the live key's {member} to be the declared {property}, \
                 got {live}"
            );
        }
        assert_eq!(
            live.get("enabled").and_then(Value::as_bool),
            declared.get("Enabled").and_then(Value::as_bool),
            "case {case:?}: expected the live key to carry the declared Enabled, got {live}"
        );
        // The VALUE a declaration states is the one the key is minted with, so the key in force
        // after a replacement really carries the restated value rather than the superseded
        // one. A declaration that states none left the value to API Gateway, which is nothing
        // to compare.
        if let Some(value) = declared.get("Value").and_then(Value::as_str) {
            assert_eq!(
                member_text(&live, "value").as_deref(),
                Some(value),
                "case {case:?}: expected the live key to carry the declared Value, got {live}"
            );
        }
        match row.expected {
            Expected::Replaced => {
                assert_ne!(
                    after, before,
                    "case {case:?}: expected the replacement to publish a new key id, got \
                     {after:?}"
                );
                gone(&router, case, &before).await;
            }
            Expected::Changed => {
                assert_eq!(
                    after, before,
                    "case {case:?}: expected the key to keep the id the stack published, got \
                     {after:?}"
                );
            }
        }
        // Whatever the rule did, the account holds exactly one key the stack is responsible
        // for: a replacement that left the superseded key behind, or a change that created a
        // second one, would show here.
        let (http_status, listed) = apigateway(&router, "GET", "/apikeys").await;
        assert_eq!(
            http_status, 200,
            "case {case:?}: expected GetApiKeys to answer 200, got {http_status} {listed}"
        );
        let held: Vec<String> = listed
            .get("item")
            .and_then(Value::as_array)
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(|entry| member_text(entry, "id"))
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            held,
            vec![after.clone()],
            "case {case:?}: expected the account to hold only the key in force, got {listed}"
        );
        // ...and the stack is deleted, so the next row's account is empty again.
        let (http_status, body) = call(
            &router,
            "DeleteStack",
            &[member("StackName", row.stack)],
        )
        .await;
        assert_eq!(
            http_status, 200,
            "case {case:?}: expected DeleteStack to be accepted, got {http_status} {body}"
        );
        let settled = settled_stack(&router, case, row.stack).await;
        assert!(
            settled.is_empty() || xml_texts(&settled, "StackStatus").contains(&"DELETE_COMPLETE".to_string()),
            "case {case:?}: expected the stack to be deleted, got {settled}"
        );
        gone(&router, case, &after).await;
    }
}
