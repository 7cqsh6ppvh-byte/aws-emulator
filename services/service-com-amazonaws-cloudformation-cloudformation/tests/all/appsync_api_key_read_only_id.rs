// SPDX-License-Identifier: CC0-1.0

//! What a deployment does with an `AWS::AppSync::ApiKey` declaration that STATES the key's own
//! id, end to end over the awsQuery wire and read back in AWS AppSync itself.
//!
//! RULE under test: **the `ApiKeyId` of `AWS::AppSync::ApiKey` is the id AWS AppSync mints for
//! the key — `CreateApiKey` takes no member naming it and `UpdateApiKey` takes the existing one
//! only as the URI label that addresses the key — and this type's own handler REFUSES a
//! declaration that states it: the resource fails with the handler's own sentence
//! `ApiKeyId is a read-only property.`, quoted in the envelope every handler refusal is reported
//! in and classified `InvalidRequest`, so a create rolls the stack back with nothing created and
//! an update rolls it back leaving the key AppSync already minted exactly as it was.** Its
//! companion, the answer every other read-only property of these types gets, is one file over:
//! the key a caller presents and the ARN built on it are IGNORED, as
//! `appsync_read_only_and_create_only_properties.rs` holds.
//!
//! Why it matters: a template CloudFormation refuses must not be reported as deployed. A client
//! that is told `UPDATE_COMPLETE` for a declaration whose `ApiKeyId` was silently dropped
//! believes the id it wrote is in force — and drift detection, change sets and every piece of
//! automation keyed off that status proceed on a template AWS would have failed.
//!
//! The rows differ along what the rule generalises over: whether the declaration states the id
//! on the CREATE or adds it by an UPDATE, the form of the stated value (a well-formed `da2-` id
//! AppSync never minted, a value that is no key id at all, and the id AppSync really did mint),
//! and — as the controls — the same declaration with the id left out and one carrying only the
//! read-only properties this handler ignores.
//!
//! Nothing here waits out a span: every stack is polled to its terminal status.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::appsync_event_and_merged_api_resources::appsync;
use crate::harness::{
    call, create_stack, member, quoted_and_class, settled_stack, settled_stack_status,
    stack_event_reasons, xml_blocks, xml_text, xml_texts, REGION,
};
use service_com_amazonaws_cloudformation_cloudformation::state::{resource_status, status};

/// The logical ids every template below declares its two resources under.
const API: &str = "Gql";
const KEY: &str = "AccessKey";

/// The property the handler refuses a declaration for, which is also the `Fn::GetAtt` attribute
/// the stack publishes the minted id through.
const KEY_ID: &str = "ApiKeyId";

/// The `HandlerErrorCode` class a provider reports a refused REQUEST under. Source: the model's
/// `HandlerErrorCode` enum, through `state::provisioning::HANDLER_ERROR_INVALID_REQUEST`.
const INVALID_REQUEST: &str = "InvalidRequest";

/// The ids a template SPELLS for the key: a well-formed value in the shape AWS AppSync publishes
/// an API key id in — the `da2` key version that service's own `ApiKey` documentation names
/// (`smithy_query(query="doc",shape="ApiKey")`) — and a value that is no key id at all. Neither
/// may reach a resource.
const FORGED_KEY_ID: &str = "da2-forgedapikeyid00000000";
const MALFORMED_KEY_ID: &str = "not-a-key-id";

/// The two read-only properties of this type its handler IGNORES, for the control row that
/// carries them: the key a caller presents and the ARN built on it.
const IGNORED_KEY: &str = "da2-ignoredapikey00000000";
const IGNORED_ARN: &str =
    "arn:aws:appsync:us-east-1:111122223333:apis/ignoredapiid/apikeys/da2-ignoredapikey00000000";

/// The descriptions the create and the update declare, so an applied update is visible in the
/// key AppSync holds and a refused one is visible by its absence.
const FIRST: &str = "first";
const SECOND: &str = "second";

/// One template: a GraphQL API admitting callers by API key, one key on it carrying
/// `description`, and whichever read-only properties the row states beside them.
fn template(description: &str, stated_key_id: Option<&str>, key_and_arn: bool) -> String {
    let mut properties = json!({
        "ApiId": { "Fn::GetAtt": [API, "ApiId"] },
        "Description": description,
    });
    if let Some(key_id) = stated_key_id {
        properties[KEY_ID] = Value::String(key_id.to_string());
    }
    if key_and_arn {
        properties["ApiKey"] = Value::String(IGNORED_KEY.to_string());
        properties["Arn"] = Value::String(IGNORED_ARN.to_string());
    }
    let mut resources = Map::new();
    resources.insert(
        API.to_string(),
        json!({
            "Type": "AWS::AppSync::GraphQLApi",
            "Properties": { "Name": "api-key-read-only-id", "AuthenticationType": "API_KEY" }
        }),
    );
    resources.insert(
        KEY.to_string(),
        json!({ "Type": "AWS::AppSync::ApiKey", "Properties": properties }),
    );
    json!({
        "Resources": Value::Object(resources),
        "Outputs": {
            "ApiIdOut": { "Value": { "Fn::GetAtt": [API, "ApiId"] } },
            "KeyIdOut": { "Value": { "Fn::GetAtt": [KEY, KEY_ID] } }
        }
    })
    .to_string()
}

/// One output's value, read off the settled stack's `DescribeStacks` body.
fn output(case: &str, described: &str, key: &str) -> String {
    let keys = xml_texts(described, "OutputKey");
    let values = xml_texts(described, "OutputValue");
    assert_eq!(
        keys.len(),
        values.len(),
        "case {case:?}: expected one OutputValue per OutputKey {keys:?}, got {values:?}"
    );
    keys.iter()
        .position(|published| published == key)
        .and_then(|at| values.get(at).cloned())
        .unwrap_or_else(|| panic!("case {case:?}: expected the output {key:?} in {described}"))
}

/// The `ResourceStatusReason` of every event about the declared key whose status is `status`.
async fn key_event_reasons(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    reported: &str,
) -> Vec<String> {
    let (code, body) = call(
        router,
        "DescribeStackEvents",
        &[member("StackName", stack)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: the stack's events must be readable, got {code} {body}"
    );
    xml_blocks(&body, "member")
        .iter()
        .filter(|event| {
            xml_text(event, "LogicalResourceId").as_deref() == Some(KEY)
                && xml_text(event, "ResourceStatus").as_deref() == Some(reported)
        })
        .map(|event| xml_text(event, "ResourceStatusReason").unwrap_or_default())
        .collect()
}

/// The keys AWS AppSync itself holds on one API, as `(id, description)` pairs in wire order.
async fn held_keys(router: &MultiServiceRouter, case: &str, api_id: &str) -> Vec<(String, String)> {
    let (code, body) = appsync(router, &format!("/v1/apis/{api_id}/apikeys")).await;
    assert_eq!(
        code, 200,
        "case {case:?}: ListApiKeys must answer 200, got {code} with body {body}"
    );
    let listed = body
        .get("apiKeys")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    listed
        .iter()
        .map(|key| {
            (
                key.get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                key.get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

/// The one refusal every row that states the key's own id must be reported with.
fn expected_refusal() -> Vec<(String, String)> {
    vec![(
        format!("{KEY_ID} is a read-only property."),
        INVALID_REQUEST.to_string(),
    )]
}

/// A CREATE whose `AWS::AppSync::ApiKey` states the key's own id fails that resource and rolls
/// the stack back with nothing created; the same declaration without it deploys and the stack
/// publishes the id AppSync minted.
#[tokio::test]
async fn a_create_stating_the_keys_own_id_fails_the_resource() {
    // (case, the id the template spells, the stack's settled status).
    let rows: &[(&str, Option<&str>, &str)] = &[
        (
            "a create stating a well-formed id AppSync never minted",
            Some(FORGED_KEY_ID),
            status::ROLLBACK_COMPLETE,
        ),
        (
            "a create stating a value that is no key id at all",
            Some(MALFORMED_KEY_ID),
            status::ROLLBACK_COMPLETE,
        ),
        (
            "a create stating no id of its own",
            None,
            status::CREATE_COMPLETE,
        ),
    ];
    for (case, stated, expected) in rows {
        let router = crate::harness::router();
        let stack = "appsync-api-key-read-only-id-create";
        let (code, body) =
            create_stack(&router, stack, &template(FIRST, *stated, false), &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must answer 200 — the request itself is valid — got \
             {code} {body}"
        );
        let settled = settled_stack_status(case, &router, REGION, stack).await;
        assert_eq!(
            settled, *expected,
            "case {case:?}: expected the stack to settle {expected}, got {settled:?} with the \
             stack's own account {:?}",
            stack_event_reasons(&router, REGION, stack).await
        );

        if *expected == status::ROLLBACK_COMPLETE {
            let failures =
                key_event_reasons(&router, case, stack, resource_status::CREATE_FAILED).await;
            let reported: Vec<(String, String)> = failures
                .iter()
                .map(|reason| quoted_and_class(case, reason))
                .collect();
            assert_eq!(
                reported,
                expected_refusal(),
                "case {case:?}: expected one CREATE_FAILED carrying the handler's read-only \
                 sentence, got {failures:?}"
            );
            // Nothing is left behind: the rollback took the API the key would have been made on
            // with it, so AppSync holds no API at all.
            let (code, listed) = appsync(&router, "/v1/apis").await;
            let apis = listed
                .get("graphqlApis")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or_default();
            assert_eq!(
                (code, apis),
                (200, 0),
                "case {case:?}: a refused declaration must leave no API and no key behind, got \
                 {code} with body {listed}"
            );
            continue;
        }

        // The control row deployed, and what the stack publishes for the key's id is the one
        // AppSync minted — which is the key that service holds, under the declared description.
        let described = settled_stack(case, &router, REGION, stack).await;
        let api_id = output(case, &described, "ApiIdOut");
        let published = output(case, &described, "KeyIdOut");
        assert_eq!(
            held_keys(&router, case, &api_id).await,
            vec![(published.clone(), FIRST.to_string())],
            "case {case:?}: expected the key AppSync minted to be the one the stack published \
             ({published:?})"
        );
    }
}

/// An UPDATE that states the key's own id fails that resource and rolls the stack back, leaving
/// the key AppSync minted and its description exactly as they were; the same update without the
/// id — and one carrying only the read-only properties this handler ignores — is applied in
/// place, keeping the same key id and changing only what `UpdateApiKey` takes.
#[tokio::test]
async fn an_update_stating_the_keys_own_id_rolls_the_stack_back() {
    /// What the row's update states for the key's own id.
    #[derive(Debug, Clone, Copy)]
    enum Stated {
        /// Nothing: the id is left out.
        Nothing,
        /// A value AppSync never minted.
        Forged(&'static str),
        /// The id AppSync really did mint for this stack's key.
        TheMintedId,
    }
    // (case, what the update states for the id, whether it states the two ignored properties,
    // the stack's settled status).
    let rows: &[(&str, Stated, bool, &str)] = &[
        (
            "an update adding a well-formed id AppSync never minted",
            Stated::Forged(FORGED_KEY_ID),
            false,
            status::UPDATE_ROLLBACK_COMPLETE,
        ),
        (
            "an update adding a value that is no key id at all",
            Stated::Forged(MALFORMED_KEY_ID),
            false,
            status::UPDATE_ROLLBACK_COMPLETE,
        ),
        (
            "an update restating the id AppSync really minted",
            Stated::TheMintedId,
            false,
            status::UPDATE_ROLLBACK_COMPLETE,
        ),
        (
            "an update stating the key and the ARN this handler ignores",
            Stated::Nothing,
            true,
            status::UPDATE_COMPLETE,
        ),
        (
            "the same update with the key's own id left out",
            Stated::Nothing,
            false,
            status::UPDATE_COMPLETE,
        ),
    ];
    for (case, stated, key_and_arn, expected) in rows {
        let router = crate::harness::router();
        let stack = "appsync-api-key-read-only-id-update";
        let (code, body) = create_stack(&router, stack, &template(FIRST, None, false), &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must answer 200, got {code} {body}"
        );
        let settled = settled_stack_status(case, &router, REGION, stack).await;
        assert_eq!(
            settled,
            status::CREATE_COMPLETE,
            "case {case:?}: expected the stack to deploy, got {settled:?} with the stack's own \
             account {:?}",
            stack_event_reasons(&router, REGION, stack).await
        );
        let created = settled_stack(case, &router, REGION, stack).await;
        let api_id = output(case, &created, "ApiIdOut");
        let minted = output(case, &created, "KeyIdOut");

        let states = match stated {
            Stated::Nothing => None,
            Stated::Forged(spelled) => Some((*spelled).to_string()),
            Stated::TheMintedId => Some(minted.clone()),
        };
        let (code, body) = call(
            &router,
            "UpdateStack",
            &[
                member("StackName", stack),
                member(
                    "TemplateBody",
                    &template(SECOND, states.as_deref(), *key_and_arn),
                ),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: UpdateStack must answer 200 — the request itself is valid — got \
             {code} {body}"
        );
        let settled = settled_stack_status(case, &router, REGION, stack).await;
        assert_eq!(
            settled, *expected,
            "case {case:?}: expected the stack to settle {expected}, got {settled:?} with the \
             stack's own account {:?}",
            stack_event_reasons(&router, REGION, stack).await
        );

        let refused = *expected == status::UPDATE_ROLLBACK_COMPLETE;
        let failures =
            key_event_reasons(&router, case, stack, resource_status::UPDATE_FAILED).await;
        let reported: Vec<(String, String)> = failures
            .iter()
            .map(|reason| quoted_and_class(case, reason))
            .collect();
        assert_eq!(
            reported,
            if refused {
                expected_refusal()
            } else {
                Vec::new()
            },
            "case {case:?}: expected the resource failures of a {expected} update, got \
             {failures:?}"
        );

        // Either way the key is the one AppSync minted for the create — a refused update
        // changes nothing, an applied one changes only what `UpdateApiKey` takes.
        let updated = settled_stack(case, &router, REGION, stack).await;
        let description = if refused { FIRST } else { SECOND };
        assert_eq!(
            (
                output(case, &updated, "KeyIdOut"),
                held_keys(&router, case, &api_id).await
            ),
            (
                minted.clone(),
                vec![(minted.clone(), description.to_string())]
            ),
            "case {case:?}: expected the key AppSync minted ({minted:?}) to be in force, \
             described {description:?}"
        );
    }
}
