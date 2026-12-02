// SPDX-License-Identifier: CC0-1.0

//! WHICH Lambda targets `RegisterTargets` accepts for a `lambda` target group, and what it
//! refuses one the load balancer could never invoke with.
//!
//! The rule under test: **a `lambda` target group registers a function so that requests
//! forwarded to the group are INVOKED on it, so the registration is admitted only by the
//! FUNCTION's own resource-based policy — a statement allowing `lambda:InvokeFunction` to
//! `elasticloadbalancing.amazonaws.com` whose conditions hold for THAT target group
//! (`aws:SourceArn`) and the invoking account (`aws:SourceAccount`). A registration no such
//! statement admits is refused with HTTP 400 under the error code `AccessDenied`, naming the
//! function and the target group the request carried, and stores nothing.**
//!
//! `AddPermission$Principal` is what names the grantee — "for Amazon Web Services services, the
//! principal is a domain-style identifier that the service defines… If you specify a service,
//! use `SourceArn` or `SourceAccount` to limit who can invoke the function" — and
//! `AddPermission$SourceArn` is the invoking resource the grant is narrowed to, compared as an
//! ARN ("Lambda configures the comparison using the `StringLike` operator"), which is why a
//! wildcard in it matches. `lambda:InvokeFunction` is the action an invocation performs
//! (`Invoke` "requires permission for the `lambda:InvokeFunction` action"), and
//! `TargetDescription$Id` ("if the target type is lambda, specify the ARN of the Lambda
//! function") is what a registration of such a group carries — a function, a version or an
//! alias of one.
//!
//! What this suite drives that its siblings do not: they take the same decision on the DATA
//! plane, per forwarded request (`all/alb_lambda_target_invoke_grant.rs`); the rows here take
//! it on the CONTROL plane, where it decides whether the registration exists at all. The rows
//! span the shape of the grant — the principal it is written for, the action it allows, what it
//! is narrowed by, and the identity of the function it is written on (the function itself or an
//! ALIAS of it, which is what the registration may name) — because every one of those decides
//! the same call.
//!
//! Every row drives the real wire path: the function is a real deployment package created
//! through Lambda's OWN API on the Lambda emulator mounted on this suite's engine, each grant
//! is written and withdrawn through Lambda's own `AddPermission` / `RemovePermission`, and what
//! the call stored is read back through this service's own `DescribeTargetHealth`.

use serde_json::{json, Value};

use crate::alb_lambda_target::emulator;
use crate::alb_lambda_target_published_address::{activate_functions, lambda, package, HANDLER, RUNTIME};
use crate::provisioning_loop::{account, action, call, members, p, Reply, REGION};
use crate::target_group_attributes_and_modification::create_target_group;

/// The function every row registers, and the alias one row registers instead.
const FUNCTION: &str = "elbv2-registration-grant";
const ALIAS: &str = "live";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern. Nothing is
/// invoked here, so nothing of it is read.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The target group each row registers into, and a SECOND group of the same account — the one a
/// wrongly-narrowed grant names.
const TARGET_GROUP: &str = "registration-grant-tg";
const OTHER_TARGET_GROUP: &str = "registration-grant-other-tg";

/// The service principal a load balancer invokes a function as, and the action an invocation
/// performs.
const SERVICE_PRINCIPAL: &str = "elasticloadbalancing.amazonaws.com";
const INVOKE_ACTION: &str = "lambda:InvokeFunction";

/// The error code and status a registration the function's policy does not admit earns.
const ACCESS_DENIED: &str = "AccessDenied";
const REFUSED_STATUS: u16 = 400;

/// One row: the grant the function carries when `RegisterTargets` is called, and whether the
/// registration must be stored.
struct Row {
    case: &'static str,
    /// The statement `AddPermission` writes, minus the `StatementId` the row is given. `None`
    /// for the row whose function carries no resource-based policy at all.
    grant: Option<Value>,
    /// Whether the call must be served and the target stored.
    registered: bool,
}

/// The rows: one per SHAPE of grant. `group` is the target group the registration is asked of,
/// `other` a second group of the same account, and `wildcard` an ARN pattern covering the first
/// group — the form `AddPermission$SourceArn`'s documented `StringLike` comparison admits.
fn rows(group: &str, other: &str, wildcard: &str) -> Vec<Row> {
    vec![
        Row {
            case: "no resource-based policy at all",
            grant: None,
            registered: false,
        },
        Row {
            case: "the documented grant, narrowed to the group being registered into",
            grant: Some(json!({
                "Action": INVOKE_ACTION,
                "Principal": SERVICE_PRINCIPAL,
                "SourceArn": group,
            })),
            registered: true,
        },
        Row {
            case: "a grant narrowed to another target group of the same account",
            grant: Some(json!({
                "Action": INVOKE_ACTION,
                "Principal": SERVICE_PRINCIPAL,
                "SourceArn": other,
            })),
            registered: false,
        },
        Row {
            case: "a grant narrowed by an ARN pattern that covers the group",
            grant: Some(json!({
                "Action": INVOKE_ACTION,
                "Principal": SERVICE_PRINCIPAL,
                "SourceArn": wildcard,
            })),
            registered: true,
        },
        Row {
            case: "a grant narrowed to no invoking resource at all",
            grant: Some(json!({
                "Action": INVOKE_ACTION,
                "Principal": SERVICE_PRINCIPAL,
            })),
            registered: true,
        },
        Row {
            case: "a grant written for another service principal",
            grant: Some(json!({
                "Action": INVOKE_ACTION,
                "Principal": "apigateway.amazonaws.com",
                "SourceArn": group,
            })),
            registered: false,
        },
        Row {
            case: "a grant of another action of the same service",
            grant: Some(json!({
                "Action": "lambda:GetFunction",
                "Principal": SERVICE_PRINCIPAL,
                "SourceArn": group,
            })),
            registered: false,
        },
        Row {
            case: "a grant of every action of the service",
            grant: Some(json!({
                "Action": "lambda:*",
                "Principal": SERVICE_PRINCIPAL,
                "SourceArn": group,
            })),
            registered: true,
        },
        Row {
            case: "a grant narrowed to the account the load balancer belongs to",
            grant: Some(json!({
                "Action": INVOKE_ACTION,
                "Principal": SERVICE_PRINCIPAL,
                "SourceArn": group,
                "SourceAccount": account(),
            })),
            registered: true,
        },
        Row {
            case: "a grant narrowed to another account",
            grant: Some(json!({
                "Action": INVOKE_ACTION,
                "Principal": SERVICE_PRINCIPAL,
                "SourceArn": group,
                // A well-formed account id of twelve digits (`SourceOwner`, pattern
                // `^\d{12}$`) that is not the one this emulator's resources belong to.
                "SourceAccount": "210987654321",
            })),
            registered: false,
        },
        Row {
            case: "the documented grant again, after every refused shape",
            grant: Some(json!({
                "Action": INVOKE_ACTION,
                "Principal": SERVICE_PRINCIPAL,
                "SourceArn": group,
            })),
            registered: true,
        },
    ]
}

/// One `RegisterTargets` naming `target` as the single target of `group`.
async fn register(
    router: &smithy_server_runtime::MultiServiceRouter,
    group: &str,
    target: &str,
) -> Reply {
    let mut form = action("RegisterTargets");
    form.push(p("TargetGroupArn", group));
    form.push(p("Targets.member.1.Id", target));
    call(router, &form).await
}

/// One `DeregisterTargets` removing `target` from `group`, so the next row starts from a group
/// holding nothing.
async fn deregister(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    group: &str,
    target: &str,
) {
    let mut form = action("DeregisterTargets");
    form.push(p("TargetGroupArn", group));
    form.push(p("Targets.member.1.Id", target));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected DeregisterTargets to answer 200, got {} body {}",
        reply.status, reply.body
    );
}

/// The targets `group` holds right now, as this service reports them.
async fn registered_targets(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    group: &str,
) -> Vec<String> {
    let mut form = action("DescribeTargetHealth");
    form.push(p("TargetGroupArn", group));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected DescribeTargetHealth to answer 200, got {} body {}",
        reply.status, reply.body
    );
    members(&reply.body, "TargetHealthDescriptions")
}

/// Whether `held` — what [`registered_targets`] reported — holds a registration of exactly
/// `target`, which is what the id element of a description names.
fn holds(held: &[String], target: &str) -> bool {
    let id = format!("<Id>{target}</Id>");
    held.iter().any(|description| description.contains(&id))
}

/// The sentence a refused registration must state, as the emulator and AWS word it: the
/// principal, the function the request named and the target group it was asked of.
fn refusal(function: &str, group: &str) -> String {
    format!("elasticloadbalancing principal does not have permission to invoke {function} from target group {group}")
}

/// Create the function every row registers, and answer its ARN.
async fn create_function(
    router: &smithy_server_runtime::MultiServiceRouter,
    engine: &std::sync::Arc<engine::InMemoryEngine>,
) -> String {
    let (status, created) = lambda(
        router,
        "POST",
        "/2015-03-31/functions",
        json!({
            "FunctionName": FUNCTION,
            "Role": ROLE,
            "Runtime": RUNTIME,
            "Handler": HANDLER,
            "Timeout": 30,
            "Code": { "ZipFile": aws_smithy_types::base64::encode(package()) },
        }),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup CreateFunction: expected 201, got {status} {created}"
    );
    // The activation span Lambda owes a freshly created function, placed rather than slept for.
    activate_functions(engine);
    created["FunctionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup CreateFunction: no FunctionArn in {created}"))
        .to_string()
}

/// RULE: a `lambda` registration is admitted only by the function's own resource policy,
/// allowing `lambda:InvokeFunction` to the load balancer's service principal for the target
/// group the registration is asked of; anything else is refused with HTTP 400 `AccessDenied`
/// and stores nothing.
#[tokio::test]
async fn only_the_functions_own_grant_admits_a_lambda_registration() {
    let (router, engine) = emulator();
    let function_arn = create_function(&router, &engine).await;

    let group = create_target_group(&router, TARGET_GROUP, &[("TargetType", "lambda")]).await;
    let other = create_target_group(&router, OTHER_TARGET_GROUP, &[("TargetType", "lambda")]).await;
    // An ARN pattern over the group, which is the form the documented `StringLike` comparison
    // of `SourceArn` admits: the group's own ARN with its last element replaced by a wildcard.
    let wildcard = group
        .rsplit_once('/')
        .map(|(prefix, _id)| format!("{prefix}/*"))
        .unwrap_or_else(|| panic!("setup: the target group ARN {group:?} names no resource path"));

    for (index, row) in rows(&group, &other, &wildcard).into_iter().enumerate() {
        let statement = format!("grant-{index}");
        if let Some(grant) = &row.grant {
            let mut body = grant.clone();
            body["StatementId"] = Value::from(statement.clone());
            let (status, written) = lambda(
                &router,
                "POST",
                &format!("/2015-03-31/functions/{FUNCTION}/policy"),
                body,
            )
            .await;
            assert_eq!(
                status, 201,
                "case {:?}: expected AddPermission to answer 201, got {status} {written}",
                row.case
            );
        }

        let reply = register(&router, &group, &function_arn).await;
        let expected_status = if row.registered { 200 } else { REFUSED_STATUS };
        assert_eq!(
            reply.status, expected_status,
            "case {:?}: expected HTTP {expected_status}, got {} body {}",
            row.case, reply.status, reply.body
        );
        if !row.registered {
            let code = reply.error_code();
            assert_eq!(
                code, ACCESS_DENIED,
                "case {:?}: expected the error code {ACCESS_DENIED}, got {code:?} in {}",
                row.case, reply.body
            );
            let message = reply.text("Message").unwrap_or_default();
            assert_eq!(
                message,
                refusal(&function_arn, &group),
                "case {:?}: expected the refusal to state the function and the group, got \
                 {message:?}",
                row.case
            );
        }
        // What the call stored: the one registration where the grant admitted it, and nothing
        // at all where it did not.
        let held = registered_targets(&router, row.case, &group).await;
        assert_eq!(
            holds(&held, &function_arn),
            row.registered,
            "case {:?}: expected the function {function_arn:?} to be registered={}, got {held:?}",
            row.case,
            row.registered
        );
        if row.registered {
            deregister(&router, row.case, &group, &function_arn).await;
        }

        if row.grant.is_some() {
            let (status, removed) = lambda(
                &router,
                "DELETE",
                &format!("/2015-03-31/functions/{FUNCTION}/policy/{statement}"),
                Value::Null,
            )
            .await;
            assert_eq!(
                status, 204,
                "case {:?}: expected RemovePermission to answer 204, got {status} {removed}",
                row.case
            );
        }
    }
}

/// RULE again, for the other identity a registration may name: the grant is read for the
/// resource the TARGET ARN names, so a permission written on an ALIAS admits the registration
/// of that alias — and only into the target group it names.
#[tokio::test]
async fn a_grant_on_an_alias_admits_the_registration_of_that_alias() {
    let (router, engine) = emulator();
    let function_arn = create_function(&router, &engine).await;

    // A published version and an alias over it, through Lambda's own API — the identity
    // `TargetDescription$Id` may carry instead of the function itself.
    let (status, published) = lambda(
        &router,
        "POST",
        &format!("/2015-03-31/functions/{FUNCTION}/versions"),
        json!({}),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup PublishVersion: expected 201, got {status} {published}"
    );
    let version = published["Version"]
        .as_str()
        .unwrap_or_else(|| panic!("setup PublishVersion: no Version in {published}"))
        .to_string();
    let (status, aliased) = lambda(
        &router,
        "POST",
        &format!("/2015-03-31/functions/{FUNCTION}/aliases"),
        json!({ "Name": ALIAS, "FunctionVersion": version }),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup CreateAlias: expected 201, got {status} {aliased}"
    );
    let alias_arn = aliased["AliasArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup CreateAlias: no AliasArn in {aliased}"))
        .to_string();
    assert!(
        alias_arn.starts_with(&format!("arn:aws:lambda:{REGION}:")),
        "setup CreateAlias: expected an alias ARN of this Region, got {alias_arn:?}"
    );

    let group = create_target_group(&router, "alias-grant-tg", &[("TargetType", "lambda")]).await;
    let other =
        create_target_group(&router, "alias-grant-other-tg", &[("TargetType", "lambda")]).await;

    // With nothing granted on the alias, the registration of it is refused.
    let reply = register(&router, &group, &alias_arn).await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (REFUSED_STATUS, ACCESS_DENIED),
        "case an alias with no grant: expected ({REFUSED_STATUS}, {ACCESS_DENIED}), got ({}, \
         {:?}) body {}",
        reply.status,
        reply.error_code(),
        reply.body
    );
    let message = reply.text("Message").unwrap_or_default();
    assert_eq!(
        message,
        refusal(&alias_arn, &group),
        "case an alias with no grant: expected the refusal to name the alias and the group, got \
         {message:?}"
    );
    // And the FUNCTION itself is a different identity: a grant on the alias says nothing about
    // registering the unqualified function.
    let (status, written) = lambda(
        &router,
        "POST",
        &format!("/2015-03-31/functions/{FUNCTION}/policy?Qualifier={ALIAS}"),
        json!({
            "StatementId": "alias-grant",
            "Action": INVOKE_ACTION,
            "Principal": SERVICE_PRINCIPAL,
            "SourceArn": group,
        }),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup AddPermission on the alias: expected 201, got {status} {written}"
    );

    // (case, the target the call names, the group it is asked of, whether it is stored)
    //
    // The admitted row comes LAST: a `lambda` target group holds one target, so a stored
    // registration would make the next row's refusal the quota's rather than the grant's.
    let rows: &[(&str, &str, &str, bool)] = &[
        (
            "the unqualified function, which the alias's grant says nothing about",
            &function_arn,
            &group,
            false,
        ),
        (
            "the same alias into the group the grant does not name",
            &alias_arn,
            &other,
            false,
        ),
        ("the alias the grant is written on", &alias_arn, &group, true),
    ];
    for (case, target, into, registered) in rows {
        let reply = register(&router, into, target).await;
        let expected = if *registered { 200 } else { REFUSED_STATUS };
        assert_eq!(
            reply.status, expected,
            "case {case:?}: expected HTTP {expected}, got {} body {}",
            reply.status, reply.body
        );
        let held = registered_targets(&router, case, into).await;
        assert_eq!(
            holds(&held, target),
            *registered,
            "case {case:?}: expected {target:?} to be registered={registered}, got {held:?}"
        );
        if !*registered {
            let message = reply.text("Message").unwrap_or_default();
            assert_eq!(
                message,
                refusal(target, into),
                "case {case:?}: expected the refusal to name the target and the group, got \
                 {message:?}"
            );
        }
    }
}

/// RULE's other side: nothing is refused on evidence this emulator does not have. With no
/// Lambda mounted beside this service, no function can be shown to grant or withhold anything,
/// so the registration is stored exactly as it was before.
#[tokio::test]
async fn a_registration_is_not_refused_where_nothing_answers_for_the_function() {
    let (router, _engine) = crate::provisioning_loop::emulator();
    let group = create_target_group(&router, "ungoverned-tg", &[("TargetType", "lambda")]).await;
    let function_arn = format!(
        "arn:aws:lambda:{REGION}:{}:function:nothing-answers-for-me",
        account()
    );

    let reply = register(&router, &group, &function_arn).await;
    assert_eq!(
        reply.status, 200,
        "case no Lambda mounted at all: expected 200, got {} body {}",
        reply.status, reply.body
    );
    let held = registered_targets(&router, "no Lambda mounted at all", &group).await;
    assert!(
        holds(&held, &function_arn),
        "case no Lambda mounted at all: expected the function {function_arn:?} to be registered, \
         got {held:?}"
    );
}
