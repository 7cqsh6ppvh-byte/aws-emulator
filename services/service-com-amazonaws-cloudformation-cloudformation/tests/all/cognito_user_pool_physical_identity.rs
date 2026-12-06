// SPDX-License-Identifier: CC0-1.0

//! The physical resource id a stack publishes for an Amazon Cognito user pool, end to end over
//! CloudFormation's awsQuery wire with the owning service mounted beside it.
//!
//! RULE under test: **the physical resource id of a resource whose identity the OWNING service
//! assigns is the identifier that service's own create answered with, and every reader of the
//! stack's resources reports that one value** — for an `AWS::Cognito::UserPool` it is the
//! `UserPoolId` `CreateUserPool` minted (`UserPoolIdType`, length 1..55, `@pattern
//! ^[\w-]+_[0-9a-zA-Z]+$`, the `<region>_<suffix>` form,
//! `smithy_query(query="shape",shape="UserPoolIdType")`), never the name CloudFormation
//! computed for the resource, which is only what the create was made under. Four things follow,
//! and all of them are asserted here:
//!
//! * `Ref`, `DescribeStackResources`, `DescribeStackResource` and `ListStackResources` all
//!   carry that same identifier;
//! * it is the handle the owning service's own calls take — `DescribeUserPool`,
//!   `AdminCreateUser` and `ListUsers` are served by nothing but the value the stack published,
//!   so a template feeding a `Ref` of the pool to an app client, to an authorizer or to
//!   application config feeds a usable `UserPoolId`;
//! * the stack is addressable BY that identifier, so the pool found in the owning service can
//!   be traced back to the stack that owns it;
//! * deleting the stack takes the pool with it, which is what makes the published id a handle
//!   on a real pool rather than a string the stack kept.
//!
//! The rows differ along what the rule generalises over: whether the template NAMES the pool or
//! leaves CloudFormation to name it, the Region the stack is created in (which the minted id
//! carries), and the pool's own configuration — admin-create-only, self-service sign-up, and a
//! declaration carrying no properties at all. The ids are per-run, so what a row asserts is the
//! FORM of the published identifier, the agreement between the readers, and the round trip
//! through the owning service; every expected value is one the same run produced.
//!
//! `cognito_user_pool_return_values.rs` is the suite of the pool's published ATTRIBUTES and
//! `cognito_user_pool_client_identity.rs` of an app client's own identity; this one is about
//! the pool's physical resource id and what it addresses.

use serde_json::{json, Map, Value};
use service_com_amazonaws_cloudformation_cloudformation::state::status;
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call_in, member, router, settled_stack, xml_blocks, xml_text, REGION};

/// The resource type this suite deploys.
const USER_POOL: &str = "AWS::Cognito::UserPool";

/// The logical id every row declares its pool under.
const LOGICAL_ID: &str = "Pool";

/// The output key carrying `Ref` of the pool.
const REF_KEY: &str = "PoolRef";

/// Amazon Cognito user pools' signing name and the service shape an awsJson `X-Amz-Target`
/// names an operation under, as its own model declares them (`sigv4Name: cognito-idp`, service
/// shape `AWSCognitoIdentityProviderService`, `smithy_query(query="service_info")`).
const COGNITO_IDP: (&str, &str) = ("cognito-idp", "AWSCognitoIdentityProviderService");

/// The awsJson version that service declares (`awsJson1_1`).
const AWS_JSON_1_1: &str = "application/x-amz-json-1.1";

/// One declared pool: where the stack lives, how the declaration names and configures the pool,
/// and the user a row creates in it through the published identifier.
struct Row {
    case: &'static str,
    stack: &'static str,
    region: &'static str,
    /// The `UserPoolName` the template declares, or `None` for a pool CloudFormation names.
    declared_name: Option<&'static str>,
    /// The properties the declaration states beside the name.
    properties: Value,
    /// The user the row creates in the pool by the identifier the stack published.
    user: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            // The reported case: a pool only an administrator may create users in.
            case: "a pool the template names, admin-create-only",
            stack: "cfn-pool-identity-admin-only",
            region: REGION,
            declared_name: Some("ci-admin-only-pool"),
            properties: json!({"AdminCreateUserConfig": {"AllowAdminCreateUserOnly": true}}),
            user: "admin-only-user",
        },
        Row {
            case: "a pool CloudFormation names itself",
            stack: "cfn-pool-identity-generated-name",
            region: REGION,
            declared_name: None,
            properties: json!({"MfaConfiguration": "OFF"}),
            user: "generated-name-user",
        },
        Row {
            case: "a pool in another Region, self-service sign-up",
            stack: "cfn-pool-identity-elsewhere",
            region: "eu-west-2",
            declared_name: Some("ci-elsewhere-pool"),
            properties: json!({"AdminCreateUserConfig": {"AllowAdminCreateUserOnly": false}}),
            user: "elsewhere-user",
        },
        Row {
            case: "a pool declared with no properties at all",
            stack: "cfn-pool-identity-bare",
            region: "us-west-2",
            declared_name: None,
            properties: json!({}),
            user: "bare-pool-user",
        },
    ]
}

/// The one-resource template a row deploys, publishing `Ref` of the pool as an output.
fn template(row: &Row) -> String {
    let mut properties: Map<String, Value> = row
        .properties
        .as_object()
        .cloned()
        .unwrap_or_else(Map::new);
    if let Some(name) = row.declared_name {
        properties.insert("UserPoolName".to_string(), json!(name));
    }
    json!({
        "Resources": {
            LOGICAL_ID: {"Type": USER_POOL, "Properties": Value::Object(properties)},
        },
        "Outputs": {REF_KEY: {"Value": {"Ref": LOGICAL_ID}}},
    })
    .to_string()
}

/// Whether `value` is an identifier Amazon Cognito MINTED for a pool of `region`:
/// `UserPoolIdType`'s `^[\w-]+_[0-9a-zA-Z]+$` built on the Region the pool lives in, the form
/// no name CloudFormation computes satisfies. The separator is the LAST underscore, because the
/// first half admits one too.
fn is_minted_pool_id(region: &str, value: &str) -> bool {
    value.rsplit_once('_').is_some_and(|(prefix, suffix)| {
        prefix == region
            && !suffix.is_empty()
            && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })
}

/// The `PhysicalResourceId` a resource-reporting answer carries for one logical id, read member
/// by member so a resource's physical id stays paired with its own logical id.
fn reported_physical_id(case: &str, reader: &str, body: &str, logical_id: &str) -> String {
    xml_blocks(body, "member")
        .into_iter()
        .find(|entry| xml_text(entry, "LogicalResourceId").as_deref() == Some(logical_id))
        .and_then(|entry| xml_text(&entry, "PhysicalResourceId"))
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected {reader} to report a PhysicalResourceId for \
                 {logical_id}, got {body}"
            )
        })
}

/// One awsQuery call of CloudFormation in the row's Region, asserted served.
async fn cloudformation(
    router: &MultiServiceRouter,
    row: &Row,
    action: &str,
    members: &[(String, String)],
) -> String {
    let case = row.case;
    let (status_code, body) = call_in(router, row.region, action, members).await;
    assert_eq!(
        status_code, 200,
        "case {case:?}: expected {action} to be served, got {status_code} with {body}"
    );
    body
}

/// One awsJson1.1 call to Amazon Cognito user pools over the same router, signed for the row's
/// Region the way a client's SDK signs it: the HTTP status and the parsed answer.
async fn cognito(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    request: &Value,
) -> (u16, Value) {
    let (signing_name, target_prefix) = COGNITO_IDP;
    let http_request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{signing_name}.{region}.amazonaws.com/"))
        .header("host", format!("{signing_name}.{region}.amazonaws.com"))
        .header("content-type", AWS_JSON_1_1)
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/{signing_name}/\
                 aws4_request, SignedHeaders=host;x-amz-target, Signature=0123456789abcdef"
            ),
        )
        .body(bytes::Bytes::from(request.to_string()))
        .expect("a well-formed awsJson request");
    let response = router.dispatch(http_request).await;
    let status_code = response.status().as_u16();
    let document: Value = serde_json::from_slice(&response.into_body()).unwrap_or(Value::Null);
    (status_code, document)
}

/// The wire error code of an awsJson error body: its `__type`, without the shape namespace.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The value of one stack output.
fn output_value(case: &str, described: &str, key: &str) -> String {
    xml_blocks(described, "member")
        .into_iter()
        .find(|entry| xml_text(entry, "OutputKey").as_deref() == Some(key))
        .and_then(|entry| xml_text(&entry, "OutputValue"))
        .unwrap_or_else(|| panic!("case {case:?}: expected the output {key:?}, got {described}"))
}

#[tokio::test]
async fn a_user_pools_physical_id_is_the_identifier_amazon_cognito_minted() {
    let router = router();
    for row in rows() {
        let case = row.case;

        let created = cloudformation(
            &router,
            &row,
            "CreateStack",
            &[
                member("StackName", row.stack),
                member("TemplateBody", &template(&row)),
            ],
        )
        .await;
        let stack_id = xml_text(&created, "StackId")
            .unwrap_or_else(|| panic!("case {case:?}: expected a StackId, got {created}"));

        let described = settled_stack(case, &router, row.region, row.stack).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::CREATE_COMPLETE),
            "case {case:?}: expected the create to complete, got {described}"
        );

        // Every reader of the stack's resources, beside the `Ref` the template published.
        let resources = cloudformation(
            &router,
            &row,
            "DescribeStackResources",
            &[member("StackName", row.stack)],
        )
        .await;
        let one_resource = cloudformation(
            &router,
            &row,
            "DescribeStackResource",
            &[
                member("StackName", row.stack),
                member("LogicalResourceId", LOGICAL_ID),
            ],
        )
        .await;
        let summaries = cloudformation(
            &router,
            &row,
            "ListStackResources",
            &[member("StackName", row.stack)],
        )
        .await;
        let published = vec![
            (
                "DescribeStackResources",
                reported_physical_id(case, "DescribeStackResources", &resources, LOGICAL_ID),
            ),
            (
                "DescribeStackResource",
                xml_text(&one_resource, "PhysicalResourceId").unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: expected DescribeStackResource to report a physical id, \
                         got {one_resource}"
                    )
                }),
            ),
            (
                "ListStackResources",
                reported_physical_id(case, "ListStackResources", &summaries, LOGICAL_ID),
            ),
            ("Ref", output_value(case, &described, REF_KEY)),
        ];

        // The symptom itself, over every reader: the published identifier is the
        // `<region>_<suffix>` the owning service minted, and all four readers agree on it.
        let pool_id = published[0].1.clone();
        for (reader, reported) in &published {
            assert!(
                is_minted_pool_id(row.region, reported),
                "case {case:?}: expected {reader} to report the UserPoolId Amazon Cognito minted \
                 for a pool of {}, got {reported:?}",
                row.region
            );
            assert_eq!(
                *reported, pool_id,
                "case {case:?}: expected every reader of the stack's resources to report one \
                 identifier ({pool_id:?}), {reader} reports {reported:?}"
            );
        }

        // The owning service holds the pool under that identifier and under the NAME the create
        // was made under, which is a different value: the name is not the pool's identity.
        let (status_code, answer) = cognito(
            &router,
            row.region,
            "DescribeUserPool",
            &json!({"UserPoolId": pool_id}),
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: expected DescribeUserPool({pool_id}) — driven by nothing but the \
             identifier the stack published — to be served, got {status_code} with {answer}"
        );
        assert_eq!(
            answer.pointer("/UserPool/Id").and_then(Value::as_str),
            Some(pool_id.as_str()),
            "case {case:?}: expected the pool the stack published, got {answer}"
        );
        let held_name = answer
            .pointer("/UserPool/Name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if let Some(declared) = row.declared_name {
            assert_eq!(
                held_name, declared,
                "case {case:?}: expected the pool to be held under the declared name, got \
                 {held_name:?}"
            );
        }
        assert!(
            !held_name.is_empty() && held_name != pool_id,
            "case {case:?}: expected the name the create was made under to be a value of its own \
             beside the identifier {pool_id:?}, got {held_name:?}"
        );

        // ...and that identifier is what every call on the pool takes: a user created through it
        // is a user the pool really holds.
        let (status_code, answer) = cognito(
            &router,
            row.region,
            "AdminCreateUser",
            &json!({"UserPoolId": pool_id, "Username": row.user}),
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: expected AdminCreateUser in the pool the stack published to be \
             served, got {status_code} with {answer}"
        );
        let (status_code, answer) = cognito(
            &router,
            row.region,
            "ListUsers",
            &json!({"UserPoolId": pool_id}),
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: expected ListUsers({pool_id}) to be served, got {status_code} with \
             {answer}"
        );
        let listed: Vec<String> = answer
            .get("Users")
            .and_then(Value::as_array)
            .map(|users| {
                users
                    .iter()
                    .filter_map(|user| user.get("Username").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            listed.iter().any(|username| username == row.user),
            "case {case:?}: expected the pool to list the user created through the published \
             identifier ({:?}), got {listed:?}",
            row.user
        );

        // The stack is addressable BY the published identifier, so the pool found in the owning
        // service can be traced back to the stack that owns it.
        let by_physical_id = cloudformation(
            &router,
            &row,
            "DescribeStackResources",
            &[member("PhysicalResourceId", &pool_id)],
        )
        .await;
        assert_eq!(
            xml_text(&by_physical_id, "StackName").as_deref(),
            Some(row.stack),
            "case {case:?}: expected the published identifier to resolve the stack holding the \
             pool, got {by_physical_id}"
        );
        assert_eq!(
            reported_physical_id(
                case,
                "DescribeStackResources by physical id",
                &by_physical_id,
                LOGICAL_ID
            ),
            pool_id,
            "case {case:?}: expected the same identifier on the resource the lookup found, got \
             {by_physical_id}"
        );

        // Deleting the stack takes the pool with it: the identifier addressed a real pool, so it
        // stops resolving once the stack is gone.
        cloudformation(
            &router,
            &row,
            "DeleteStack",
            &[member("StackName", row.stack)],
        )
        .await;
        let deleted = settled_stack(case, &router, row.region, &stack_id).await;
        assert_eq!(
            xml_text(&deleted, "StackStatus").as_deref(),
            Some(status::DELETE_COMPLETE),
            "case {case:?}: expected the delete to complete, got {deleted}"
        );
        let (status_code, answer) = cognito(
            &router,
            row.region,
            "DescribeUserPool",
            &json!({"UserPoolId": pool_id}),
        )
        .await;
        assert_eq!(
            (status_code, error_code(&answer).as_str()),
            (400, "ResourceNotFoundException"),
            "case {case:?}: expected the deleted stack to have taken the pool {pool_id:?} with \
             it, got {status_code} with {answer}"
        );
    }
}
