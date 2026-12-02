// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the service-linked-share restriction a managed-permission
//! read reports beside each permission.
//!
//! The rule the rows below pin: every read that projects a managed-permission summary
//! reports, beside the members this service's model declares, whether resources of the
//! resource type the permission governs can be shared ONLY through the resource shares an
//! Amazon Web Services service creates on an account's behalf — the
//! `restrictToServiceLinkedShares` boolean the endpoint carries on every summary. It is
//! reported as an explicit boolean rather than by omission, so a client that branches on it
//! is never handed an absent member, and its value is the one published for the resource
//! type, which is the same flag `ListResourceTypes` reports beside that type: the two reads
//! agree about one type.
//!
//! The rows vary along what the rule generalises over: the permission covers both
//! populations the store holds — the permissions Amazon Web Services publishes, over
//! several resource types and both halves of the published restriction column, and a
//! customer managed permission an account created, at one version and at a second — and
//! every operation that projects a summary is read: `ListPermissions` unfiltered, filtered
//! by permission type and scoped to a resource type, `ListPermissionVersions`,
//! `ListResourceSharePermissions` for a share the permission governs, and the summary
//! `CreatePermission` answers with.

use serde_json::{json, Value};
use service_com_amazonaws_ram_amazonresourcesharing::state::{
    aws_managed_permission_arn, resource_type_entry_of, AWS_MANAGED_PERMISSIONS, RESOURCE_TYPES,
};
use smithy_server_runtime::MultiServiceRouter;

// Every suite in this crate calls the service the one way: through `tests/all/harness.rs`.
use super::harness::*;

/// The member the endpoint carries on every permission summary beside the modelled ones.
const RESTRICTION_MEMBER: &str = "restrictToServiceLinkedShares";

/// The resource type the customer managed permission below governs, and the resource the
/// share that reads it back shares.
const CUSTOMER_RESOURCE_TYPE: &str = "codebuild:Project";

/// A policy template allowing `actions`, the shape `CreatePermission$policyTemplate`
/// documents.
fn policy_template(actions: &[&str]) -> String {
    json!({"Effect": "ALLOW", "Action": actions}).to_string()
}

async fn create_permission(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(router, "POST", "/createpermission", Some(body)).await
}

async fn create_permission_version(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(router, "POST", "/createpermissionversion", Some(body)).await
}

async fn list_permissions(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(router, "POST", "/listpermissions", Some(body)).await
}

async fn list_permission_versions(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(router, "POST", "/listpermissionversions", Some(body)).await
}

async fn list_share_permissions(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(router, "POST", "/listresourcesharepermissions", Some(body)).await
}

async fn list_resource_types(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(router, "POST", "/listresourcetypes", Some(body)).await
}

/// A string member of a reported entry.
fn field(case: &str, value: &Value, member: &str) -> String {
    value
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member} member, got {value:?}"))
        .to_string()
}

/// The summaries a response carries: the `permissions` list of a read, or the single
/// `permission` a create answered with.
fn summaries_of(case: &str, body: &Value) -> Vec<Value> {
    if let Some(list) = body.get("permissions").and_then(Value::as_array) {
        return list.clone();
    }
    body.get("permission")
        .cloned()
        .map(|permission| vec![permission])
        .unwrap_or_else(|| panic!("case {case:?}: response carried no permission, got {body:?}"))
}

/// The restriction one reported summary carries. A summary that carries no such member, or
/// carries something that is not a boolean, fails the case: the endpoint sends a boolean on
/// every summary.
fn restriction_of(case: &str, summary: &Value) -> bool {
    let reported = summary.get(RESTRICTION_MEMBER).unwrap_or_else(|| {
        panic!("case {case:?}: expected a {RESTRICTION_MEMBER} member, got {summary:?}")
    });
    reported.as_bool().unwrap_or_else(|| {
        panic!(
            "case {case:?}: {RESTRICTION_MEMBER} must be a boolean, got {reported:?} in \
             {summary:?}"
        )
    })
}

/// A call that must answer 200, with the body it answered.
fn ok(case: &str, (status, body): (u16, Value)) -> Value {
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {body:?}"
    );
    body
}

/// Assert every summary `body` carries reports the restriction published for the resource
/// type it names, and answer how many summaries were checked.
fn assert_restrictions(case: &str, body: &Value) -> usize {
    let summaries = summaries_of(case, body);
    assert!(
        !summaries.is_empty(),
        "case {case:?}: expected at least one reported permission, got {body:?}"
    );
    for summary in &summaries {
        let resource_type = field(case, summary, "resourceType");
        let published = resource_type_entry_of(&resource_type)
            .is_some_and(|entry| entry.restrict_to_service_linked_shares);
        assert_eq!(
            restriction_of(case, summary),
            published,
            "case {case:?}: the restriction published for {resource_type} is {published}, got \
             {summary:?}"
        );
    }
    summaries.len()
}

#[tokio::test]
async fn every_read_of_a_published_permission_reports_the_restriction_of_its_resource_type() {
    let router = emulator();

    // The whole library, and the library filtered to the permissions Amazon Web Services
    // manages: every entry of either carries the member.
    let listed = ok("the whole library", list_permissions(&router, &json!({})).await);
    let whole = assert_restrictions("the whole library", &listed);
    assert_eq!(
        whole,
        AWS_MANAGED_PERMISSIONS.len(),
        "case \"the whole library\": a fresh store holds the published library alone, got \
         {whole} summaries"
    );
    assert_restrictions(
        "the permissions Amazon Web Services manages",
        &ok(
            "the permissions Amazon Web Services manages",
            list_permissions(&router, &json!({"permissionType": "AWS_MANAGED"})).await,
        ),
    );

    // One row per resource type the library publishes a permission for, so the rows span
    // every published value of the restriction column rather than one type's: the read
    // scoped to the type, and the versions of the first permission published for it.
    let mut types: Vec<&str> = AWS_MANAGED_PERMISSIONS
        .iter()
        .map(|entry| entry.resource_type)
        .collect();
    types.sort_unstable();
    types.dedup();
    for resource_type in types {
        let case = format!("the permissions published for {resource_type}");
        assert_restrictions(
            &case,
            &ok(
                &case,
                list_permissions(&router, &json!({"resourceType": resource_type})).await,
            ),
        );

        let permission = AWS_MANAGED_PERMISSIONS
            .iter()
            .find(|entry| entry.resource_type == resource_type)
            .expect("the type came from the catalog");
        let arn = aws_managed_permission_arn(permission.name);
        let case = format!("the versions of {}", permission.name);
        assert_restrictions(
            &case,
            &ok(
                &case,
                list_permission_versions(&router, &json!({"permissionArn": arn})).await,
            ),
        );
    }

    // And the flag a permission reports is the one `ListResourceTypes` reports beside the
    // type it governs, so the two reads agree about one type.
    let case = "the published resource-type catalog";
    let published = ok(case, list_resource_types(&router, &json!({})).await);
    let entries = published
        .get("resourceTypes")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: the read reported no resourceTypes"));
    assert_eq!(
        entries.len(),
        RESOURCE_TYPES.len(),
        "case {case:?}: one page holds the whole catalog, got {} entries",
        entries.len()
    );
    for entry in entries {
        let resource_type = field(case, entry, "resourceType");
        let case = format!("{case}: {resource_type}");
        let reported = entry
            .get(RESTRICTION_MEMBER)
            .and_then(Value::as_bool)
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected a {RESTRICTION_MEMBER} boolean, got {entry:?}")
            });
        for summary in summaries_of(
            &case,
            &ok(
                &case,
                list_permissions(&router, &json!({"resourceType": resource_type})).await,
            ),
        ) {
            assert_eq!(
                restriction_of(&case, &summary),
                reported,
                "case {case:?}: the permission read and the resource-type read must report the \
                 same restriction, got {summary:?}"
            );
        }
    }
}

#[tokio::test]
async fn every_read_of_a_created_permission_reports_the_restriction_too() {
    // The other population: a permission an account created. The create's own answer, the
    // answer of the create of a second version, every read of it and the share-scoped read
    // of the share it governs all carry the member.
    let router = emulator();
    let case = "a customer managed permission";

    let minted = ok(
        case,
        create_permission(
            &router,
            &json!({
                "name": "RestrictionReportProbe",
                "resourceType": CUSTOMER_RESOURCE_TYPE,
                "policyTemplate": policy_template(&["codebuild:BatchGetProjects"]),
            }),
        )
        .await,
    );
    assert_restrictions(case, &minted);
    let arn = field(case, &summaries_of(case, &minted)[0], "arn");

    let case = "a second version of it";
    // `CreatePermissionVersion` answers with a permission DETAIL, whose members are the
    // ones the model declares, so the version it wrote is read back through the summary
    // the per-version listing projects.
    ok(
        case,
        create_permission_version(
            &router,
            &json!({
                "permissionArn": arn,
                "policyTemplate": policy_template(&[
                    "codebuild:BatchGetProjects",
                    "codebuild:ListBuildsForProject",
                ]),
            }),
        )
        .await,
    );

    for (case, body) in [
        (
            "the versions of a created permission",
            json!({"permissionArn": arn.clone()}),
        ),
        (
            "the created permissions of the store",
            json!({"permissionType": "CUSTOMER_MANAGED"}),
        ),
    ] {
        let listed = if case.starts_with("the versions") {
            ok(case, list_permission_versions(&router, &body).await)
        } else {
            ok(case, list_permissions(&router, &body).await)
        };
        assert_restrictions(case, &listed);
    }

    // A share the permission governs reports it through the share-scoped read as well.
    let case = "the permissions attached to a share";
    let share = arn_of(
        case,
        &create_ok(
            &router,
            case,
            &json!({"name": "restriction-report-share", "permissionArns": [arn]}),
        )
        .await,
    );
    assert_restrictions(
        case,
        &ok(
            case,
            list_share_permissions(&router, &json!({"resourceShareArn": share})).await,
        ),
    );
}
