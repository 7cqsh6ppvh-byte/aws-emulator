// SPDX-License-Identifier: CC0-1.0

//! What a stack publishes for an `AWS::Cognito::IdentityPoolRoleAttachment`, end to end over
//! the awsQuery wire with the owning service mounted beside CloudFormation.
//!
//! RULE under test: **a resource type that declares no entity of its own in the owning API —
//! a CONFIGURATION of one other resource, which that API addresses by that resource's own
//! identifier and nothing else — has that identifier as its physical resource id**, which is
//! what `Ref`, a `Fn::GetAtt`-free output and `DescribeStackResources` report for it. For
//! this type the configuration is a pool's role configuration: a pool has at most one, which
//! `SetIdentityPoolRoles` replaces and `GetIdentityPoolRoles` reports, each addressed by the
//! `IdentityPoolId` alone — so the attachment's `Ref` is the `REGION:GUID` the pool's own
//! create answered with, never a name CloudFormation generated, which no call of that service
//! takes.
//!
//! The other half of the rule is that the published value ANSWERS: the configuration a
//! declaration states is really in force in Amazon Cognito Identity, so
//! `GetIdentityPoolRoles` driven by nothing but the `Ref` reports exactly what the template
//! declared.
//!
//! The rows differ along what the rule generalises over — which pool the attachment is on,
//! the role configuration it declares (the authenticated role alone, the unauthenticated role
//! alone, both roles with a per-provider role mapping, and no role at all) and how the
//! declaration names the pool (a `Ref` to a pool of the same stack, and a literal pool id of
//! a pool the stack does not own). What follows from the identity is driven too: a deployment
//! that swaps the roles IN PLACE keeps the published value, because the pool is what the
//! attachment is, while one that re-points the attachment at ANOTHER pool publishes that
//! pool's id instead.
//!
//! The pool ids are per-run, so what every row asserts is the FORM and the round trip, never
//! a recorded value.
//!
//! `cognito_principal_tag_identity.rs` is the same rule for the type whose identity is a
//! PAIR; `cognito_resource_types.rs` is the catalogue suite — that a template may declare
//! every published Amazon Cognito type at all.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};
use service_com_amazonaws_cloudformation_cloudformation::state::status;
use smithy_server_runtime::MultiServiceRouter;

use crate::change_set_lifecycle::settle_the_store;
use crate::harness::{
    call, create_stack, member, physical_resource_id, router_with_engine, settled_stack, xml_text,
    REGION,
};
use crate::stack_lifecycle::output_value;

/// The type under test, and the pool type its attachments configure.
const ROLE_ATTACHMENT_TYPE: &str = "AWS::Cognito::IdentityPoolRoleAttachment";
const IDENTITY_POOL_TYPE: &str = "AWS::Cognito::IdentityPool";

/// Amazon Cognito Identity's signing name and the service shape an awsJson `X-Amz-Target`
/// names an operation under, from that service's own model.
const COGNITO_IDENTITY: (&str, &str) = ("cognito-identity", "AWSCognitoIdentityService");

/// The public login provider the stacks' pools are fronted by, so a role MAPPING keyed by it
/// names a provider the pool is really configured with.
const PUBLIC_PROVIDER: &str = "accounts.google.com";

/// One role ARN of the account this emulator serves — the only form a role an identity pool
/// is configured with may take ("the value will be the Role ARN",
/// `smithy_query(query="operation",operation="SetIdentityPoolRoles")`, member `Roles`).
fn role_arn(name: &str) -> String {
    format!("arn:aws:iam::{}:role/{name}", engine::emulator_account_id())
}

/// One declared attachment: the pool it is on, the role configuration it states, and what
/// `GetIdentityPoolRoles` must then report for that pool.
struct Row {
    case: &'static str,
    logical_id: &'static str,
    /// The logical id of the `AWS::Cognito::IdentityPool` the attachment is declared on.
    pool: &'static str,
    /// The attachment's properties beside `IdentityPoolId`.
    declared: fn() -> Value,
    /// The `Roles` map the owning service must report, as `(role type, role ARN)` pairs.
    roles: Vec<(&'static str, String)>,
    /// The providers the reported `RoleMappings` must be keyed by.
    mapped_providers: &'static [&'static str],
}

/// The rows: every shape of role configuration the type can declare, each on its own pool.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an attachment that sets the authenticated role alone",
            logical_id: "AuthenticatedOnly",
            pool: "FirstPool",
            declared: || json!({"Roles": {"authenticated": role_arn("cfn-attached-auth")}}),
            roles: vec![("authenticated", role_arn("cfn-attached-auth"))],
            mapped_providers: &[],
        },
        Row {
            case: "an attachment that sets the unauthenticated role alone",
            logical_id: "UnauthenticatedOnly",
            pool: "SecondPool",
            declared: || {
                json!({"Roles": {"unauthenticated": role_arn("cfn-attached-unauth")}})
            },
            roles: vec![("unauthenticated", role_arn("cfn-attached-unauth"))],
            mapped_providers: &[],
        },
        Row {
            case: "an attachment that sets both roles and a role mapping",
            logical_id: "BothRolesMapped",
            pool: "ThirdPool",
            declared: || {
                json!({
                    "Roles": {
                        "authenticated": role_arn("cfn-attached-both-auth"),
                        "unauthenticated": role_arn("cfn-attached-both-unauth"),
                    },
                    "RoleMappings": {
                        "theProvider": {
                            "IdentityProvider": PUBLIC_PROVIDER,
                            "Type": "Token",
                            "AmbiguousRoleResolution": "AuthenticatedRole",
                        }
                    },
                })
            },
            roles: vec![
                ("authenticated", role_arn("cfn-attached-both-auth")),
                ("unauthenticated", role_arn("cfn-attached-both-unauth")),
            ],
            mapped_providers: &[PUBLIC_PROVIDER],
        },
        Row {
            case: "an attachment that declares no role at all",
            logical_id: "NoRoles",
            pool: "FourthPool",
            declared: || json!({}),
            roles: Vec::new(),
            mapped_providers: &[],
        },
    ]
}

/// The declaration of one identity pool fronted by the public login provider above.
fn pool_declaration(name: &str) -> Value {
    json!({
        "Type": IDENTITY_POOL_TYPE,
        "Properties": {
            "IdentityPoolName": name,
            "AllowUnauthenticatedIdentities": false,
            "SupportedLoginProviders": {PUBLIC_PROVIDER: "123.apps.googleusercontent.com"},
        }
    })
}

/// The template the table deploys: one pool per row and every row's attachment, with an
/// output per resource so each `Ref` is read off the wire.
fn table_template(rows: &[Row]) -> String {
    let mut resources = Map::new();
    let mut outputs = Map::new();
    for row in rows {
        resources.insert(
            row.pool.to_string(),
            pool_declaration(&format!("attach_{}", row.logical_id.to_ascii_lowercase())),
        );
        outputs.insert(row.pool.to_string(), json!({"Value": {"Ref": row.pool}}));
        let mut properties = (row.declared)();
        properties
            .as_object_mut()
            .expect("the declared members are an object")
            .insert("IdentityPoolId".to_string(), json!({"Ref": row.pool}));
        resources.insert(
            row.logical_id.to_string(),
            json!({"Type": ROLE_ATTACHMENT_TYPE, "Properties": properties}),
        );
        outputs.insert(
            row.logical_id.to_string(),
            json!({"Value": {"Ref": row.logical_id}}),
        );
    }
    json!({"Resources": resources, "Outputs": outputs}).to_string()
}

/// Whether `value` is an identity pool id of the form the owning service mints:
/// `<region>:<guid>`, the modelled `^[\w-]+:[0-9a-f-]+$`.
fn is_minted_pool_id(value: &str) -> bool {
    value.split_once(':').is_some_and(|(region, guid)| {
        region == REGION
            && !guid.is_empty()
            && guid
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
    })
}

/// One awsJson1.1 call to Amazon Cognito Identity over the same router: the HTTP status and
/// the parsed answer.
async fn cognito_identity(
    router: &MultiServiceRouter,
    operation: &str,
    request: &Value,
) -> (u16, Value) {
    let (signing_name, target_prefix) = COGNITO_IDENTITY;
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

/// The role configuration the owning service reports for one pool, read by that id alone:
/// the `Roles` map and the providers the `RoleMappings` are keyed by.
async fn configured_roles(
    router: &MultiServiceRouter,
    case: &str,
    pool_id: &str,
) -> (BTreeMap<String, String>, Vec<String>) {
    let (status_code, answer) = cognito_identity(
        router,
        "GetIdentityPoolRoles",
        &json!({"IdentityPoolId": pool_id}),
    )
    .await;
    assert_eq!(
        status_code, 200,
        "case {case:?}: expected GetIdentityPoolRoles({pool_id}) — driven by nothing but the \
         published id — to be served, got {status_code} with {answer}"
    );
    let roles = answer["Roles"]
        .as_object()
        .map(|roles| {
            roles
                .iter()
                .map(|(role_type, role_arn)| {
                    (
                        role_type.clone(),
                        role_arn.as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let providers = answer["RoleMappings"]
        .as_object()
        .map(|mappings| mappings.keys().cloned().collect())
        .unwrap_or_default();
    (roles, providers)
}

/// The expected `Roles` map of a row, as the comparison takes it.
fn expected_roles(roles: &[(&str, String)]) -> BTreeMap<String, String> {
    roles
        .iter()
        .map(|(role_type, role_arn)| ((*role_type).to_string(), role_arn.clone()))
        .collect()
}

/// Every declared attachment publishes the pool it configures, and that pool answers with the
/// configuration the template declared.
#[tokio::test]
async fn a_declared_attachment_publishes_the_pool_it_configures() {
    let (router, engine) = router_with_engine();
    let rows = rows();
    let stack_name = "cognito-role-attachment-ids";
    let (status_code, body) = create_stack(&router, stack_name, &table_template(&rows), &[]).await;
    assert_eq!(
        status_code, 200,
        "expected HTTP 200 from CreateStack, got {status_code} with body {body}"
    );
    settle_the_store(&router, &engine).await;
    let described = settled_stack("the deployment", &router, REGION, stack_name).await;
    assert_eq!(
        xml_text(&described, "StackStatus").as_deref(),
        Some(status::CREATE_COMPLETE),
        "expected the stack to reach {:?}, got body {described}",
        status::CREATE_COMPLETE
    );

    for row in &rows {
        let case = row.case;
        // The pool's own `Ref` is the identifier the owning service minted, which is what
        // makes the attachment's published value callable at all.
        let pool_id = output_value(&described, row.pool).unwrap_or_default();
        assert!(
            is_minted_pool_id(&pool_id),
            "case {case:?}: expected the pool's output to carry the REGION:GUID id the owning \
             service minted, got {pool_id:?}"
        );
        let published = output_value(&described, row.logical_id).unwrap_or_default();
        assert_eq!(
            published, pool_id,
            "case {case:?}: expected the Ref of the attachment to be the pool it configures \
             {pool_id:?}, got {published:?}"
        );
        // The same identifier is what the stack reports for the resource: a `Ref` IS the
        // physical resource id, so the two cannot differ.
        let reported = physical_resource_id(&router, case, stack_name, row.logical_id).await;
        assert_eq!(
            reported, published,
            "case {case:?}: expected DescribeStackResource to report the same physical id \
             {published:?}, got {reported:?}"
        );
        // A client that holds nothing but the published value reaches the configuration the
        // attachment put in force.
        let (roles, providers) = configured_roles(&router, case, &published).await;
        assert_eq!(
            roles,
            expected_roles(&row.roles),
            "case {case:?}: expected the declared roles to be the ones the owning service \
             reports, got {roles:?}"
        );
        assert_eq!(
            providers, row.mapped_providers,
            "case {case:?}: expected the role mappings to be keyed by {:?}, got {providers:?}",
            row.mapped_providers
        );
    }
}

/// How a row's declaration names the pool its attachment is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PoolSource {
    /// A `Ref` to an `AWS::Cognito::IdentityPool` of the same stack.
    DeclaredInTheStack,
    /// The literal `REGION:GUID` of a pool the stack does not own.
    OutsideTheStack,
}

/// The template of a one-attachment stack: the pool where the row declares one, and the
/// attachment with the roles given.
fn swap_template(source: PoolSource, pool_id: &str, roles: &Value) -> String {
    let mut resources = Map::new();
    let identity_pool_id = match source {
        PoolSource::DeclaredInTheStack => {
            resources.insert(
                "Pool".to_string(),
                pool_declaration("attach_swap_in_stack"),
            );
            json!({"Ref": "Pool"})
        }
        PoolSource::OutsideTheStack => Value::String(pool_id.to_string()),
    };
    resources.insert(
        "Attachment".to_string(),
        json!({
            "Type": ROLE_ATTACHMENT_TYPE,
            "Properties": {"IdentityPoolId": identity_pool_id, "Roles": roles},
        }),
    );
    json!({
        "Resources": resources,
        "Outputs": {"Attachment": {"Value": {"Ref": "Attachment"}}},
    })
    .to_string()
}

/// Create one identity pool through the owning service's own call and answer its id.
async fn pool_outside_the_stack(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status_code, created) = cognito_identity(
        router,
        "CreateIdentityPool",
        &json!({
            "IdentityPoolName": name,
            "AllowUnauthenticatedIdentities": false,
            "SupportedLoginProviders": {PUBLIC_PROVIDER: "123.apps.googleusercontent.com"},
        }),
    )
    .await;
    assert_eq!(
        status_code, 200,
        "case {case:?}: expected CreateIdentityPool to be served, got {status_code} with \
         {created}"
    );
    created["IdentityPoolId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the create answers a pool id: {created}"))
        .to_string()
}

/// A deployment that swaps the roles IN PLACE keeps the published value, whichever way the
/// declaration names the pool: the attachment IS the pool's role configuration, so changing
/// what that configuration says moves no identity.
#[tokio::test]
async fn swapping_the_roles_in_place_keeps_the_published_pool() {
    let cases: &[(&str, PoolSource, &str)] = &[
        (
            "a pool of the same stack, named by a Ref",
            PoolSource::DeclaredInTheStack,
            "cognito-role-swap-in-stack",
        ),
        (
            "a pool the stack does not own, named by its literal id",
            PoolSource::OutsideTheStack,
            "cognito-role-swap-outside",
        ),
    ];
    for (case, source, stack_name) in cases {
        let (router, engine) = router_with_engine();
        let outside = match source {
            PoolSource::OutsideTheStack => {
                pool_outside_the_stack(&router, case, "attach_swap_outside").await
            }
            PoolSource::DeclaredInTheStack => String::new(),
        };
        let before = json!({"authenticated": role_arn("cfn-swap-before")});
        let (status_code, body) = create_stack(
            &router,
            stack_name,
            &swap_template(*source, &outside, &before),
            &[],
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: expected CreateStack to be served, got {status_code} with {body}"
        );
        settle_the_store(&router, &engine).await;
        let described = settled_stack(case, &router, REGION, stack_name).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::CREATE_COMPLETE),
            "case {case:?}: expected the create to complete, got {described}"
        );
        let published = output_value(&described, "Attachment").unwrap_or_default();
        assert!(
            is_minted_pool_id(&published),
            "case {case:?}: expected the attachment's Ref to be a REGION:GUID pool id, got \
             {published:?}"
        );
        if *source == PoolSource::OutsideTheStack {
            assert_eq!(
                published, outside,
                "case {case:?}: expected the Ref to be the pool the declaration named \
                 {outside:?}, got {published:?}"
            );
        }
        let (roles, _) = configured_roles(&router, case, &published).await;
        assert_eq!(
            roles,
            expected_roles(&[("authenticated", role_arn("cfn-swap-before"))]),
            "case {case:?}: expected the declared role to be in force before the swap, got \
             {roles:?}"
        );

        // The swap: another role on the same pool.
        let after = json!({
            "authenticated": role_arn("cfn-swap-after"),
            "unauthenticated": role_arn("cfn-swap-after-unauth"),
        });
        let (status_code, body) = call(
            &router,
            "UpdateStack",
            &[
                member("StackName", stack_name),
                member(
                    "TemplateBody",
                    &swap_template(*source, &outside, &after),
                ),
            ],
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: expected UpdateStack to be served, got {status_code} with {body}"
        );
        settle_the_store(&router, &engine).await;
        let described = settled_stack(case, &router, REGION, stack_name).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::UPDATE_COMPLETE),
            "case {case:?}: expected the swapping update to complete, got {described}"
        );
        let after_published = output_value(&described, "Attachment").unwrap_or_default();
        assert_eq!(
            after_published, published,
            "case {case:?}: expected the in-place swap to keep the published pool \
             {published:?}, got {after_published:?}"
        );
        let reported = physical_resource_id(&router, case, stack_name, "Attachment").await;
        assert_eq!(
            reported, published,
            "case {case:?}: expected the stack to report the same physical id {published:?}, \
             got {reported:?}"
        );
        let (roles, _) = configured_roles(&router, case, &published).await;
        assert_eq!(
            roles,
            expected_roles(&[
                ("authenticated", role_arn("cfn-swap-after")),
                ("unauthenticated", role_arn("cfn-swap-after-unauth")),
            ]),
            "case {case:?}: expected the swapped roles to be in force on the same pool, got \
             {roles:?}"
        );
    }
}

/// The template of the two-pool stack the move deploys: both pools, and the attachment on
/// the one `attached` names.
fn move_template(attached: &str, roles: &Value) -> String {
    json!({
        "Resources": {
            "PoolA": pool_declaration("attach_move_pool_a"),
            "PoolB": pool_declaration("attach_move_pool_b"),
            "Attachment": {
                "Type": ROLE_ATTACHMENT_TYPE,
                "Properties": {"IdentityPoolId": {"Ref": attached}, "Roles": roles},
            },
        },
        "Outputs": {
            "PoolA": {"Value": {"Ref": "PoolA"}},
            "PoolB": {"Value": {"Ref": "PoolB"}},
            "AttachedPool": {"Value": {"Ref": "Attachment"}},
        },
    })
    .to_string()
}

/// Re-pointing the attachment at ANOTHER pool is the one change that moves the published
/// value: the identity is the pool, so the stack publishes the new pool's id and that pool
/// is the one holding the roles.
#[tokio::test]
async fn moving_the_attachment_to_another_pool_publishes_that_pool() {
    let case = "a role attachment moved from one pool to another";
    let (router, engine) = router_with_engine();
    let stack_name = "cognito-role-attachment-move";
    let roles = json!({"authenticated": role_arn("cfn-move-auth")});
    let (status_code, body) = create_stack(
        &router,
        stack_name,
        &move_template("PoolA", &roles),
        &[],
    )
    .await;
    assert_eq!(
        status_code, 200,
        "case {case:?}: expected CreateStack to be served, got {status_code} with {body}"
    );
    settle_the_store(&router, &engine).await;
    let described = settled_stack(case, &router, REGION, stack_name).await;
    assert_eq!(
        xml_text(&described, "StackStatus").as_deref(),
        Some(status::CREATE_COMPLETE),
        "case {case:?}: expected the create to complete, got {described}"
    );
    let pool_a = output_value(&described, "PoolA").unwrap_or_default();
    let pool_b = output_value(&described, "PoolB").unwrap_or_default();
    assert!(
        is_minted_pool_id(&pool_a) && is_minted_pool_id(&pool_b) && pool_a != pool_b,
        "case {case:?}: expected two distinct minted pool ids, got {pool_a:?} and {pool_b:?}"
    );
    let attached = output_value(&described, "AttachedPool").unwrap_or_default();
    assert_eq!(
        attached, pool_a,
        "case {case:?}: expected the attachment to publish the pool it was declared on \
         {pool_a:?}, got {attached:?}"
    );

    let (status_code, body) = call(
        &router,
        "UpdateStack",
        &[
            member("StackName", stack_name),
            member("TemplateBody", &move_template("PoolB", &roles)),
        ],
    )
    .await;
    assert_eq!(
        status_code, 200,
        "case {case:?}: expected UpdateStack to be served, got {status_code} with {body}"
    );
    settle_the_store(&router, &engine).await;
    let described = settled_stack(case, &router, REGION, stack_name).await;
    assert_eq!(
        xml_text(&described, "StackStatus").as_deref(),
        Some(status::UPDATE_COMPLETE),
        "case {case:?}: expected the move to complete, got {described}"
    );
    let moved = output_value(&described, "AttachedPool").unwrap_or_default();
    assert_eq!(
        moved, pool_b,
        "case {case:?}: expected the moved attachment to publish the pool it is now on \
         {pool_b:?}, got {moved:?}"
    );
    let reported = physical_resource_id(&router, case, stack_name, "Attachment").await;
    assert_eq!(
        reported, pool_b,
        "case {case:?}: expected the stack to report the new pool as the physical id \
         {pool_b:?}, got {reported:?}"
    );
    // The configuration really followed the attachment: the pool it is on now holds the
    // roles it declares.
    let (roles_on_b, _) = configured_roles(&router, case, &pool_b).await;
    assert_eq!(
        roles_on_b,
        expected_roles(&[("authenticated", role_arn("cfn-move-auth"))]),
        "case {case:?}: expected the declared role to be in force on the pool the attachment \
         moved to, got {roles_on_b:?}"
    );
}
