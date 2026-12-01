// SPDX-License-Identifier: CC0-1.0

//! The OPERATION SURFACE the model snapshot binds, end to end over the wire.
//!
//! Every case drives the real request path — `MultiServiceRouter::dispatch` with `POST /`,
//! `X-Amz-Target: RedshiftServerless.<Operation>` and an awsJson1_1 body — so the router,
//! the boundary validator, the protocol codec and the handler all take part, exactly as
//! they do for an SDK client.
//!
//! RULE: every operation the model binds to this service is SERVED by this crate — the
//! request resolves to one of this crate's own operations, which answers it, and the
//! operation's modelled input constraints are enforced before it runs. A target no
//! operation of this crate owns is answered by the FRAMEWORK instead ("operation … is not
//! implemented in this emulator", the routing table matching nothing), which is what a
//! model refresh that adds an operation nobody wired up looks like on the wire; this crate's
//! own not-yet-written operations answer the scaffold channel ("… is scaffolded but not
//! implemented …"), and an implemented one answers its own result. The two are told apart
//! here, so an operation the model adds cannot be silently unrouted.
//!
//! The table is the model's own operation list — read out of the snapshot's service shape
//! rather than written here — so a refreshed model is driven as it stands, every operation
//! it binds included. The second test narrows to the inputs the rule generalises over for
//! the operations that reach a modelled constraint: each `@length` bound of
//! `CreateRoleAssociation`, `DeleteRoleAssociation` and `ListRoleAssociations`, on the bound
//! itself and one past it, and the `@required` members they declare.

use serde_json::{json, Value};

use crate::namespace_workgroup_lifecycle::{call, emulator, error_code};

/// The published model snapshot this crate is generated from, embedded at compile time so
/// the surface under test is the model's own rather than a list copied out of it.
const SNAPSHOT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-redshiftserverless-redshiftserverless.json"
));

/// The clause the boundary validator refuses an absent `@required` member with
/// (`vendor/smithy-schema-server/src/constraints.rs`, one requirement per violation class).
const MUST_NOT_BE_NULL: &str = "failed to satisfy constraint: Member must not be null";

/// The `shapes` object of the snapshot.
fn shapes() -> Value {
    let parsed: Value = serde_json::from_str(SNAPSHOT).expect("the snapshot must be JSON");
    Value::Object(
        parsed["shapes"]
            .as_object()
            .expect("the snapshot must carry a shapes object")
            .clone(),
    )
}

/// The one shape of type `service` in the snapshot, with its id.
fn service_shape(shapes: &Value) -> (String, Value) {
    let mut found: Vec<(String, Value)> = shapes
        .as_object()
        .expect("the snapshot carries a shapes object")
        .iter()
        .filter(|(_, shape)| shape["type"] == json!("service"))
        .map(|(id, shape)| (id.clone(), shape.clone()))
        .collect();
    assert_eq!(
        found.len(),
        1,
        "the snapshot must declare exactly one service shape, found {:?}",
        found.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>()
    );
    found.pop().expect("one service shape")
}

/// The short name a shape id carries (`com.amazonaws.redshiftserverless#GetWorkgroup` ->
/// `GetWorkgroup`).
fn short_name(shape_id: &str) -> String {
    shape_id
        .split('#')
        .next_back()
        .expect("a shape id has a name")
        .to_string()
}

/// The shape ids a binding list (`operations`, `collectionOperations`, `resources`) names.
fn targets(bound: &Value) -> Vec<String> {
    bound
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| {
                    entry["target"]
                        .as_str()
                        .unwrap_or_else(|| panic!("a binding names a target, got {entry}"))
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The lifecycle bindings of a resource shape, each naming one operation.
///
/// Smithy's resource lifecycles, as a model document spells them: the five instance
/// lifecycles plus `list`, which is a collection one.
const LIFECYCLES: [&str; 6] = ["create", "put", "read", "update", "delete", "list"];

/// Every operation the snapshot binds to this service, as the short names a target carries.
///
/// Smithy binds an operation to a service either directly, through the service's own
/// `operations`, or through a resource it binds — that resource's lifecycles, its
/// `operations` and `collectionOperations`, and the resources nested under it, all of which
/// are walked here so the table is the WHOLE surface the model declares.
fn bound_operations() -> Vec<String> {
    let shapes = shapes();
    let (service_id, service) = service_shape(&shapes);
    let mut operations: Vec<String> = targets(&service["operations"])
        .iter()
        .map(|id| short_name(id))
        .collect();

    let mut pending: Vec<String> = targets(&service["resources"]);
    let mut seen: Vec<String> = Vec::new();
    while let Some(resource_id) = pending.pop() {
        if seen.contains(&resource_id) {
            continue;
        }
        seen.push(resource_id.clone());
        let resource = &shapes[&resource_id];
        assert_eq!(
            resource["type"],
            json!("resource"),
            "{service_id} binds {resource_id}, which the snapshot does not declare as a resource"
        );
        for lifecycle in LIFECYCLES {
            if let Some(target) = resource[lifecycle]["target"].as_str() {
                operations.push(short_name(target));
            }
        }
        for list in ["operations", "collectionOperations"] {
            operations.extend(targets(&resource[list]).iter().map(|id| short_name(id)));
        }
        pending.extend(targets(&resource["resources"]));
    }

    operations.sort();
    operations.dedup();
    assert!(
        !operations.is_empty(),
        "{service_id} must bind at least one operation"
    );
    // Every operation the snapshot declares is bound somewhere in that walk: the model is one
    // service's, so an operation shape it declares and nothing binds would be an operation no
    // client can call — and, were the walk above to miss a binding, this is what fails.
    let declared: Vec<String> = shapes
        .as_object()
        .expect("a shapes object")
        .iter()
        .filter(|(_, shape)| shape["type"] == json!("operation"))
        .map(|(id, _)| short_name(id))
        .filter(|name| !operations.contains(name))
        .collect();
    assert!(
        declared.is_empty(),
        "{service_id} must bind every operation the snapshot declares, these are unbound (or \
         bound in a way this walk misses): {declared:?}"
    );
    operations
}

/// The `@required` members of `operation`'s input shape, in the order the model lists them.
fn required_input_members(operation: &str) -> Vec<String> {
    let shapes = shapes();
    let object = shapes.as_object().expect("a shapes object");
    let (_, operation_shape) = object
        .iter()
        .find(|(id, shape)| {
            shape["type"] == json!("operation")
                && id.split('#').next_back() == Some(operation)
        })
        .unwrap_or_else(|| panic!("the snapshot declares the operation {operation}"));
    let Some(input) = operation_shape["input"]["target"].as_str() else {
        return Vec::new();
    };
    shapes[input]["members"]
        .as_object()
        .map(|members| {
            members
                .iter()
                .filter(|(_, member)| !member["traits"]["smithy.api#required"].is_null())
                .map(|(name, _)| name.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// Assert that `status`/`body` is an answer from THIS crate rather than the framework's
/// answer to a target the routing table matched no operation for.
///
/// The framework renders that routing failure as a 501 whose message says the operation "is
/// not implemented in this emulator"; this crate's own scaffold channel renders a 501 whose
/// message says it "is scaffolded but not implemented", and an implemented operation answers
/// its own result or a modelled error. So only the first is a surface hole.
fn assert_answered_by_this_service(case: &str, status: u16, body: &Value) {
    let message = body["message"].as_str().unwrap_or_default();
    assert!(
        status != 501 || message.contains("scaffolded"),
        "case {case}: the model binds this operation, so this service must answer it — the \
         framework answered the target as matching no operation: {status} with {body}"
    );
}

#[tokio::test]
async fn every_operation_the_model_binds_is_served_by_this_service() {
    let router = emulator();
    for operation in bound_operations() {
        // An empty body is the one request that can be built for every operation alike: it
        // names no member, so what comes back is decided by the operation's own modelled
        // input — which is the point of the second assertion below.
        let (status, body) = call(&router, &operation, json!({})).await;
        assert_answered_by_this_service(&operation, status, &body);

        let required = required_input_members(&operation);
        if required.is_empty() {
            continue;
        }
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {operation}: a request naming none of its required members {required:?} is \
             refused at the boundary, got {status} with {body}"
        );
        let message = body["message"].as_str().unwrap_or_default();
        assert!(
            message.contains(MUST_NOT_BE_NULL),
            "case {operation}: the refusal states the absent-member requirement, got {message:?}"
        );
        assert!(
            required
                .iter()
                .any(|member| message.contains(&format!("at '{member}'"))),
            "case {operation}: the refusal names one of the required members {required:?}, got \
             {message:?}"
        );
    }
}

/// One row of the constraint table: what the row is about, the operation it drives, the
/// request body, and either the member whose modelled requirement must refuse it or `None`
/// when the body satisfies every modelled constraint and must reach the operation.
type ConstraintCase = (
    &'static str,
    &'static str,
    Value,
    Option<(&'static str, String)>,
);

/// A `targetArn` of the form `CreateRoleAssociation$targetArn` documents: the default
/// endpoint's workgroup ARN.
fn express_default_arn() -> String {
    format!(
        "arn:aws:redshift-serverless:us-east-1:{}:workgroup/express/express-default",
        crate::namespace_workgroup_lifecycle::ACCOUNT
    )
}

/// One IAM principal, as `PrincipalInput` lays it out: the union's `iam` member carrying the
/// `@required` ARN of an IAM role.
fn iam_principal() -> Value {
    json!({
        "iam": {
            "arn": format!(
                "arn:aws:iam::{}:role/redshift-monitoring",
                crate::namespace_workgroup_lifecycle::ACCOUNT
            )
        }
    })
}

#[tokio::test]
async fn the_role_association_operations_enforce_their_modelled_input_constraints() {
    let router = emulator();
    let target = express_default_arn();

    // The bounds come from the model, not from these rows:
    // `CreateRoleAssociation`/`DeleteRoleAssociation`/`ListRoleAssociations` take `targetArn`
    // (AmazonResourceName, length 1..1011) and `roleType` (RoleTypeName, length 1..128) —
    // `smithy_query(query="operation", operation="CreateRoleAssociation")` and
    // `smithy_query(query="shape", shape="AmazonResourceName,RoleTypeName")`. Each row is a
    // value ON a published bound or one past it, over each operation that declares the member.
    let at_max_role_type = "r".repeat(128);
    let past_max_role_type = "r".repeat(129);
    let past_max_target = format!("arn:aws:redshift-serverless:::{}", "x".repeat(1011));

    let cases: Vec<ConstraintCase> = vec![
        (
            "roleType below its minimum length",
            "CreateRoleAssociation",
            json!({ "targetArn": target, "roleType": "", "principal": iam_principal() }),
            Some((
                "roleType",
                "Member must have length greater than or equal to 1".to_string(),
            )),
        ),
        (
            "roleType on its maximum length",
            "CreateRoleAssociation",
            json!({
                "targetArn": target,
                "roleType": at_max_role_type,
                "principal": iam_principal(),
            }),
            None,
        ),
        (
            "roleType one past its maximum length",
            "CreateRoleAssociation",
            json!({
                "targetArn": target,
                "roleType": past_max_role_type,
                "principal": iam_principal(),
            }),
            Some((
                "roleType",
                "Member must have length less than or equal to 128".to_string(),
            )),
        ),
        (
            "targetArn below its minimum length",
            "CreateRoleAssociation",
            json!({ "targetArn": "", "roleType": "sys:monitor", "principal": iam_principal() }),
            Some((
                "targetArn",
                "Member must have length greater than or equal to 1".to_string(),
            )),
        ),
        (
            "targetArn one past its maximum length",
            "DeleteRoleAssociation",
            json!({
                "targetArn": past_max_target,
                "roleType": "sys:monitor",
                "principal": iam_principal(),
            }),
            Some((
                "targetArn",
                "Member must have length less than or equal to 1011".to_string(),
            )),
        ),
        (
            "the principal a delete must name is absent",
            "DeleteRoleAssociation",
            json!({ "targetArn": target, "roleType": "sys:dba" }),
            Some(("principal", MUST_NOT_BE_NULL.to_string())),
        ),
        (
            "a delete naming every required member",
            "DeleteRoleAssociation",
            json!({ "targetArn": target, "roleType": "sys:dba", "principal": iam_principal() }),
            None,
        ),
        (
            "a listing scoped to one role type",
            "ListRoleAssociations",
            json!({ "targetArn": target, "roleType": "sys:superuser" }),
            None,
        ),
        (
            "a listing over every role type, the optional roleType omitted",
            "ListRoleAssociations",
            json!({ "targetArn": target }),
            None,
        ),
        (
            "a listing whose required targetArn is absent",
            "ListRoleAssociations",
            json!({ "roleType": "sys:operator" }),
            Some(("targetArn", MUST_NOT_BE_NULL.to_string())),
        ),
    ];

    for (case, operation, body, expected) in cases {
        let case = format!("{operation}: {case}");
        let (status, answer) = call(&router, operation, body).await;
        assert_answered_by_this_service(&case, status, &answer);
        match expected {
            Some((member, requirement)) => {
                assert_eq!(
                    (status, error_code(&answer).as_str()),
                    (400, "ValidationException"),
                    "case {case}: the modelled constraint is enforced at the boundary, got \
                     {status} with {answer}"
                );
                let message = answer["message"].as_str().unwrap_or_default();
                assert!(
                    message.contains(&format!("at '{member}'")) && message.contains(&requirement),
                    "case {case}: the refusal names {member} and states {requirement:?}, got \
                     {message:?}"
                );
            }
            None => {
                assert_ne!(
                    (status, error_code(&answer).as_str()),
                    (400, "ValidationException"),
                    "case {case}: every modelled constraint is satisfied, so the boundary must \
                     pass the request to the operation, got {status} with {answer}"
                );
            }
        }
    }
}
