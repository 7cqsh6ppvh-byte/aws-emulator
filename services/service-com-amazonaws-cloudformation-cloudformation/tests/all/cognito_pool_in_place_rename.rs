// SPDX-License-Identifier: CC0-1.0

//! Renaming an Amazon Cognito pool a stack manages, end to end: the CloudFormation calls over
//! its awsQuery wire, the pool reads over the owning service's own awsJson wire.
//!
//! RULE under test: **a resource whose owning service identifies it by an identifier THAT
//! SERVICE minted, and whose update call takes that identifier together with a new name, is
//! RENAMED IN PLACE by a deployment** — the stack keeps publishing the same physical resource
//! id, the owning service reports the new name on that same resource, and everything
//! registered against the resource survives, because nothing was created or deleted. For the
//! two pools of this service family that is `UpdateIdentityPool`, which takes an
//! `IdentityPoolId` beside a required `IdentityPoolName`, and `UpdateUserPool`, which takes a
//! `UserPoolId` beside a `PoolName`.
//!
//! The rows differ along what the rule generalises over: WHICH type (and so which owning
//! service and which minted-identifier form) is renamed, whether the create declared a name at
//! all — a pool CloudFormation named, given a name of its own by the update — the FORM and the
//! LENGTH of the new name, over the whole character class its member admits and at the longest
//! value it takes, and whether another in-place property changes in the same deployment.
//!
//! The second test is the same rule read where a change set PREVIEWS the rename: the plan and
//! the deployment share one reading of what a changed property does to the resource, so a
//! rename is a `Modify` whose `Replacement` is false and whose detail for the name requires no
//! recreation.
//!
//! Every value a row asserts is one the request stated or the owning service answered; the
//! pool ids are per-run, so what is asserted of them is the FORM and that they do not move.

use serde_json::{json, Value};
use service_com_amazonaws_cloudformation_cloudformation::state::change_plan::{
    replacement, requires_recreation,
};
use service_com_amazonaws_cloudformation_cloudformation::state::{change_action, status};
use smithy_server_runtime::MultiServiceRouter;

use crate::change_set_lifecycle::settle_the_store;
use crate::harness::{
    call, create_stack, member, physical_resource_id, router_with_engine, settled_stack, xml_blocks,
    xml_text, REGION,
};

/// The logical id every row declares its pool under.
const LOGICAL_ID: &str = "Pool";

/// The signing name and awsJson target prefix of each owning service: Amazon Cognito Identity
/// (`sigv4Name: cognito-identity`, service shape `AWSCognitoIdentityService`) and Amazon
/// Cognito user pools (`sigv4Name: cognito-idp`, service shape
/// `AWSCognitoIdentityProviderService`), both `awsJson1_1`.
const COGNITO_IDENTITY: (&str, &str) = ("cognito-identity", "AWSCognitoIdentityService");
const COGNITO_IDP: (&str, &str) = ("cognito-idp", "AWSCognitoIdentityProviderService");

/// Which pool a row deploys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pool {
    Identity,
    User,
}

impl Pool {
    /// The resource type a row declares.
    fn resource_type(self) -> &'static str {
        match self {
            Pool::Identity => "AWS::Cognito::IdentityPool",
            Pool::User => "AWS::Cognito::UserPool",
        }
    }

    /// The property the declaration names the pool in.
    fn name_property(self) -> &'static str {
        match self {
            Pool::Identity => "IdentityPoolName",
            Pool::User => "UserPoolName",
        }
    }
}

/// One rename: the pool a stack creates, the revision that renames it, and the name the owning
/// service must then report for it.
struct Row {
    case: &'static str,
    stack: &'static str,
    pool: Pool,
    /// The properties the stack is created with.
    created: Value,
    /// The properties the update declares.
    revised: Value,
    /// The name the owning service must report for the pool once the update has settled.
    expected_name: String,
    /// The principal the row registers against the pool before the rename: a developer user
    /// identifier for an identity pool, a user name for a user pool.
    registered: &'static str,
}

/// The longest `IdentityPoolName` the owning API admits, over the whole character class its
/// pattern names: `@length(min: 1, max: 128)` with `@pattern ^[\w\s+=,.@-]+$`
/// (`smithy_query(query="operation",operation="UpdateIdentityPool")`, member
/// `IdentityPoolName`). A row renames a pool to exactly this, so the bound itself is driven
/// rather than a comfortable value inside it.
fn longest_identity_pool_name() -> String {
    let mut name = "renamed pool+with=every,class.of@character-_".to_string();
    while name.chars().count() < 128 {
        name.push('x');
    }
    name
}

fn rows() -> Vec<Row> {
    let longest = longest_identity_pool_name();
    vec![
        Row {
            case: "an identity pool renamed and nothing else",
            stack: "cognito-rename-identity-pool",
            pool: Pool::Identity,
            created: json!({
                "IdentityPoolName": "cfn_rename_pool_before",
                "AllowUnauthenticatedIdentities": false,
                "DeveloperProviderName": "cfn_rename_backend",
            }),
            revised: json!({
                "IdentityPoolName": "cfn_rename_pool_after",
                "AllowUnauthenticatedIdentities": false,
                "DeveloperProviderName": "cfn_rename_backend",
            }),
            expected_name: "cfn_rename_pool_after".to_string(),
            registered: "backend-user-renamed-alone",
        },
        Row {
            case: "an identity pool CloudFormation named, given a name of its own by the update",
            stack: "cognito-rename-generated-identity-pool",
            pool: Pool::Identity,
            created: json!({
                "AllowUnauthenticatedIdentities": false,
                "DeveloperProviderName": "cfn_rename_generated_backend",
            }),
            revised: json!({
                "IdentityPoolName": "cfn_named_after_generation",
                "AllowUnauthenticatedIdentities": false,
                "DeveloperProviderName": "cfn_rename_generated_backend",
            }),
            expected_name: "cfn_named_after_generation".to_string(),
            registered: "backend-user-named-after-generation",
        },
        Row {
            case: "an identity pool renamed to the longest name the member admits, with another \
                   in-place property changed in the same deployment",
            stack: "cognito-rename-identity-pool-bound",
            pool: Pool::Identity,
            created: json!({
                "IdentityPoolName": "cfn_rename_bound_before",
                "AllowUnauthenticatedIdentities": false,
                "AllowClassicFlow": false,
                "DeveloperProviderName": "cfn_rename_bound_backend",
            }),
            revised: json!({
                "IdentityPoolName": longest.clone(),
                "AllowUnauthenticatedIdentities": true,
                "AllowClassicFlow": true,
                "DeveloperProviderName": "cfn_rename_bound_backend",
            }),
            expected_name: longest,
            registered: "backend-user-at-the-bound",
        },
        Row {
            // The same rule on the other type, whose owning service is another service
            // altogether: a user pool is identified by the `<region>_<id>` it minted.
            case: "a user pool renamed, whose users the rename keeps",
            stack: "cognito-rename-user-pool",
            pool: Pool::User,
            created: json!({
                "UserPoolName": "cfn-rename-user-pool-before",
                "MfaConfiguration": "OFF",
            }),
            revised: json!({
                "UserPoolName": "cfn-rename-user-pool-after",
                "MfaConfiguration": "OFF",
            }),
            expected_name: "cfn-rename-user-pool-after".to_string(),
            registered: "rename-keeps-this-user",
        },
    ]
}

/// The one-resource template a row deploys, with the pool's `Ref` published as an output.
fn template(pool: Pool, properties: &Value) -> String {
    json!({
        "Resources": {
            LOGICAL_ID: {"Type": pool.resource_type(), "Properties": properties},
        },
        "Outputs": {LOGICAL_ID: {"Value": {"Ref": LOGICAL_ID}}},
    })
    .to_string()
}

/// One awsJson1.1 call to an owning service over the same router, signed the way a client's
/// SDK signs it: the HTTP status and the parsed answer.
async fn aws_json(
    router: &MultiServiceRouter,
    service: (&str, &str),
    operation: &str,
    request: &Value,
) -> (u16, Value) {
    let (signing_name, target_prefix) = service;
    let http_request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{signing_name}.{REGION}.amazonaws.com/"))
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/\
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

/// Whether `value` is the identifier the owning service MINTS for a pool of this kind, which
/// is what the stack publishes for it: `IdentityPoolId`'s `^[\w-]+:[0-9a-f-]+$` for an
/// identity pool and `UserPoolIdType`'s `^[\w-]+_[0-9a-zA-Z]+$` for a user pool — neither of
/// them a name CloudFormation could have computed.
fn is_minted_pool_id(pool: Pool, value: &str) -> bool {
    match pool {
        Pool::Identity => value.split_once(':').is_some_and(|(region, guid)| {
            region == REGION
                && !guid.is_empty()
                && guid
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
        }),
        Pool::User => value.rsplit_once('_').is_some_and(|(region, id)| {
            region == REGION && !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
        }),
    }
}

/// The `DeveloperProviderName` a row's identity pool is created with — the "domain" its
/// developer identities are registered under.
fn developer_provider(row: &Row) -> String {
    row.created["DeveloperProviderName"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {:?}: an identity-pool row declares the developer provider its identities \
                 are registered under",
                row.case
            )
        })
        .to_string()
}

/// Register the row's principal against the pool, and answer the value a later read must still
/// resolve for it: the `IdentityId` a developer identity was registered under, or the
/// `Username` the user pool holds.
async fn register(router: &MultiServiceRouter, row: &Row, pool_id: &str) -> String {
    let case = row.case;
    match row.pool {
        Pool::Identity => {
            let (status_code, answer) = aws_json(
                router,
                COGNITO_IDENTITY,
                "GetOpenIdTokenForDeveloperIdentity",
                &json!({
                    "IdentityPoolId": pool_id,
                    "Logins": {developer_provider(row): row.registered},
                }),
            )
            .await;
            assert_eq!(
                status_code, 200,
                "case {case:?}: expected the developer identity to be registered in the pool the \
                 stack created, got {status_code} with {answer}"
            );
            answer["IdentityId"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the registration answers an IdentityId: {answer}")
                })
                .to_string()
        }
        Pool::User => {
            let (status_code, answer) = aws_json(
                router,
                COGNITO_IDP,
                "AdminCreateUser",
                &json!({"UserPoolId": pool_id, "Username": row.registered}),
            )
            .await;
            assert_eq!(
                status_code, 200,
                "case {case:?}: expected the user to be created in the pool the stack created, \
                 got {status_code} with {answer}"
            );
            row.registered.to_string()
        }
    }
}

/// What the pool still holds for the row's principal, read back through the owning service's
/// own call: the `IdentityId` the developer user identifier resolves to, or the `Username` the
/// user pool reports.
async fn still_registered(router: &MultiServiceRouter, row: &Row, pool_id: &str) -> String {
    let case = row.case;
    match row.pool {
        Pool::Identity => {
            let (status_code, answer) = aws_json(
                router,
                COGNITO_IDENTITY,
                "LookupDeveloperIdentity",
                &json!({
                    "IdentityPoolId": pool_id,
                    "DeveloperUserIdentifier": row.registered,
                }),
            )
            .await;
            assert_eq!(
                status_code, 200,
                "case {case:?}: expected the developer identity to survive the rename, got \
                 {status_code} with {answer}"
            );
            answer["IdentityId"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the lookup answers an IdentityId: {answer}")
                })
                .to_string()
        }
        Pool::User => {
            let (status_code, answer) = aws_json(
                router,
                COGNITO_IDP,
                "AdminGetUser",
                &json!({"UserPoolId": pool_id, "Username": row.registered}),
            )
            .await;
            assert_eq!(
                status_code, 200,
                "case {case:?}: expected the user to survive the rename, got {status_code} with \
                 {answer}"
            );
            answer["Username"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: the read answers a Username: {answer}"))
                .to_string()
        }
    }
}

/// The name the owning service reports for the pool the stack published, read by that id
/// alone: `DescribeIdentityPool`'s `IdentityPoolName`, or `DescribeUserPool`'s `UserPool.Name`.
async fn held_name(router: &MultiServiceRouter, case: &str, pool: Pool, pool_id: &str) -> String {
    let (service, operation, request, pointer) = match pool {
        Pool::Identity => (
            COGNITO_IDENTITY,
            "DescribeIdentityPool",
            json!({"IdentityPoolId": pool_id}),
            "/IdentityPoolName",
        ),
        Pool::User => (
            COGNITO_IDP,
            "DescribeUserPool",
            json!({"UserPoolId": pool_id}),
            "/UserPool/Name",
        ),
    };
    let (status_code, answer) = aws_json(router, service, operation, &request).await;
    assert_eq!(
        status_code, 200,
        "case {case:?}: expected {operation}({pool_id}) — driven by nothing but the published id \
         — to be served, got {status_code} with {answer}"
    );
    answer
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a name at {pointer}, got {answer}"))
        .to_string()
}

/// A rename is applied to the pool the stack already has: the published id does not move, the
/// owning service reports the new name on it, and what was registered against it is still
/// there.
#[tokio::test]
async fn a_renamed_pool_is_updated_in_place_and_keeps_what_is_registered_against_it() {
    for row in rows() {
        let case = row.case;
        let (router, engine) = router_with_engine();

        let (status_code, body) = create_stack(
            &router,
            row.stack,
            &template(row.pool, &row.created),
            &[],
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: expected CreateStack to be served, got {status_code} with {body}"
        );
        settle_the_store(&router, &engine).await;
        let described = settled_stack(case, &router, REGION, row.stack).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::CREATE_COMPLETE),
            "case {case:?}: expected the create to complete, got {described}"
        );

        let before = physical_resource_id(&router, case, row.stack, LOGICAL_ID).await;
        assert!(
            is_minted_pool_id(row.pool, &before),
            "case {case:?}: expected the stack to publish the id the owning service minted, got \
             {before:?}"
        );
        let registered = register(&router, &row, &before).await;

        let (status_code, body) = call(
            &router,
            "UpdateStack",
            &[
                member("StackName", row.stack),
                member("TemplateBody", &template(row.pool, &row.revised)),
            ],
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: expected UpdateStack to be served, got {status_code} with {body}"
        );
        settle_the_store(&router, &engine).await;
        let described = settled_stack(case, &router, REGION, row.stack).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::UPDATE_COMPLETE),
            "case {case:?}: expected the renaming update to complete, got {described}"
        );

        // The pool kept its identity: the rename is a modification of the pool, so the handle
        // every consumer holds is the one the create published.
        let after = physical_resource_id(&router, case, row.stack, LOGICAL_ID).await;
        assert_eq!(
            after, before,
            "case {case:?}: expected the rename to keep the pool the stack created ({before:?}), \
             got {after:?}"
        );

        // ...the owning service really holds the new name on that same pool...
        let held = held_name(&router, case, row.pool, &after).await;
        assert_eq!(
            held, row.expected_name,
            "case {case:?}: expected the owning service to report the declared name {:?}, got \
             {held:?}",
            row.expected_name
        );

        // ...and nothing registered against the pool was thrown away with it.
        let still = still_registered(&router, &row, &after).await;
        assert_eq!(
            still, registered,
            "case {case:?}: expected the rename to keep what was registered against the pool \
             ({registered:?}), got {still:?}"
        );
    }
}

/// Every `(Name, RequiresRecreation)` pair one planned change's `Details` carries.
fn reported_details(change: &str) -> Vec<(String, String)> {
    xml_blocks(change, "Details")
        .first()
        .map(|details| {
            xml_blocks(details, "member")
                .iter()
                .map(|entry| {
                    (
                        xml_text(entry, "Name").unwrap_or_default(),
                        xml_text(entry, "RequiresRecreation").unwrap_or_default(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The preview of the same rename: the plan and the deployment share one reading of what a
/// changed property does to the resource, so a renamed pool is a `Modify` that replaces
/// nothing.
#[tokio::test]
async fn a_change_set_reports_a_renamed_pool_as_a_modification() {
    let (router, engine) = router_with_engine();
    for row in rows() {
        let case = row.case;
        let (status_code, body) = create_stack(
            &router,
            row.stack,
            &template(row.pool, &row.created),
            &[],
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: expected CreateStack to be served, got {status_code} with {body}"
        );
        settle_the_store(&router, &engine).await;

        let (status_code, body) = call(
            &router,
            "CreateChangeSet",
            &[
                member("StackName", row.stack),
                member("ChangeSetName", "the-rename"),
                member("TemplateBody", &template(row.pool, &row.revised)),
            ],
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: expected CreateChangeSet to be served, got {status_code} with {body}"
        );
        settle_the_store(&router, &engine).await;

        let (status_code, body) = call(
            &router,
            "DescribeChangeSet",
            &[
                member("StackName", row.stack),
                member("ChangeSetName", "the-rename"),
            ],
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: expected DescribeChangeSet to be served, got {status_code} with {body}"
        );

        let changes = xml_blocks(&body, "ResourceChange");
        assert_eq!(
            changes.len(),
            1,
            "case {case:?}: expected the revision to plan one change, got {body}"
        );
        let change = &changes[0];
        assert_eq!(
            xml_text(change, "Action").as_deref(),
            Some(change_action::MODIFY),
            "case {case:?}: expected the rename to be planned as a Modify, got {change}"
        );
        assert_eq!(
            xml_text(change, "Replacement").as_deref(),
            Some(replacement::FALSE),
            "case {case:?}: expected the rename to replace nothing, got {change}"
        );
        assert_eq!(
            xml_text(change, "PolicyAction"),
            None,
            "case {case:?}: expected no action on the existing pool, got {change}"
        );
        let details = reported_details(change);
        assert!(
            details.contains(&(
                row.pool.name_property().to_string(),
                requires_recreation::NEVER.to_string(),
            )),
            "case {case:?}: expected the detail for {:?} to require no recreation, got {details:?}",
            row.pool.name_property()
        );
    }
}
