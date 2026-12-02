// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the `PermissionStatus` a read reports for ONE version of a
//! managed permission.
//!
//! The rule the rows below pin: the status a read reports for a version of a managed
//! permission says whether that version can be associated with resource shares, and only
//! the permission's DEFAULT version can be — a new version "is automatically set as the
//! default version of the customer managed permission" and from then on "new resource
//! shares automatically use this new default permission" while "existing resource shares
//! continue to use their original permission versions" (`CreatePermissionVersion`). So
//! the default version reports `ATTACHABLE` ("this permission or version can be
//! associated with resource shares") and every version a later default superseded reports
//! `UNATTACHABLE` ("this permission or version can't currently be associated with
//! resource shares", `ResourceSharePermissionDetail$status`) — through `GetPermission` at
//! that version number, through `ListPermissionVersions` and through `ListPermissions`,
//! which reports each permission at its default version.
//!
//! The rows vary along what the rule generalises over: the number of versions the
//! permission carries runs from one up to the published maximum of 5, over three resource
//! types; the reads cover each of the three that project a version's status; and the
//! permission covers both kinds — a customer managed one whose default has moved, and one
//! of the AWS managed permissions the library publishes, which carries a single version.
//!
//! The statuses that outrank the rule get a row each, because they describe the
//! permission rather than one version's place in it: a deprecation covers every version,
//! and a delete — of the whole permission or of that one version — covers the versions it
//! takes away. And the status is pinned against what it MEANS: the one version a read
//! reports attachable is the one `AssociateResourceSharePermission` accepts, and an
//! unattachable one is refused.

use serde_json::{json, Value};
use service_com_amazonaws_ram_amazonresourcesharing::state::{
    aws_managed_permission_arn, not_default_permission_version_message, FIRST_PERMISSION_VERSION,
    MAX_PERMISSION_VERSIONS, PERMISSION_STATUS_ATTACHABLE, PERMISSION_STATUS_DELETED,
    PERMISSION_STATUS_DEPRECATED, PERMISSION_STATUS_UNATTACHABLE,
};
use smithy_server_runtime::MultiServiceRouter;

// Every suite in this crate calls the service the one way: through `tests/all/harness.rs`.
use super::harness::*;

/// One of the AWS managed permissions the library publishes, which carries the single
/// version Amazon Web Services publishes it at.
const PUBLISHED_PERMISSION: &str = "AWSRAMDefaultPermissionGlueDatabase";

/// A policy template allowing `actions`, the shape `CreatePermission$policyTemplate`
/// documents: an `Effect` of `ALLOW` and an `Action` list.
fn policy_template(actions: &[&str]) -> String {
    json!({"Effect": "ALLOW", "Action": actions}).to_string()
}

async fn create_permission(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(router, "POST", "/createpermission", Some(body)).await
}

async fn create_permission_version(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(router, "POST", "/createpermissionversion", Some(body)).await
}

async fn get_permission(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(router, "POST", "/getpermission", Some(body)).await
}

async fn list_permissions(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(router, "POST", "/listpermissions", Some(body)).await
}

async fn list_permission_versions(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(router, "POST", "/listpermissionversions", Some(body)).await
}

async fn update_permission(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(router, "POST", "/updatepermission", Some(body)).await
}

async fn attach_permission(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(
        router,
        "POST",
        "/associateresourcesharepermission",
        Some(body),
    )
    .await
}

/// `DeletePermission`, whose members are query parameters.
async fn delete_permission(router: &MultiServiceRouter, permission_arn: &str) -> (u16, Value) {
    let uri = format!(
        "/deletepermission?permissionArn={}",
        query_escape(permission_arn)
    );
    call(router, "DELETE", &uri, None).await
}

/// `DeletePermissionVersion`, whose members are query parameters too.
async fn delete_permission_version(
    router: &MultiServiceRouter,
    permission_arn: &str,
    permission_version: i32,
) -> (u16, Value) {
    let uri = format!(
        "/deletepermissionversion?permissionArn={}&permissionVersion={permission_version}",
        query_escape(permission_arn)
    );
    call(router, "DELETE", &uri, None).await
}

/// A string member of a reported permission.
fn field(case: &str, value: &Value, member: &str) -> String {
    value
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member} member, got {value:?}"))
        .to_string()
}

/// A boolean member of a reported permission.
fn flag(case: &str, value: &Value, member: &str) -> bool {
    value
        .get(member)
        .and_then(Value::as_bool)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member} member, got {value:?}"))
}

/// The permissions a read reported.
fn permissions_of(case: &str, body: &Value) -> Vec<Value> {
    body.get("permissions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: response carried no permissions, got {body:?}"))
}

/// Mint a customer managed permission named `name` for `resource_type`, write
/// `versions - 1` further versions for it, and answer its ARN. Each version carries one
/// more action than the last, so no two versions hold the same document.
async fn mint(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    resource_type: &str,
    actions: &[&str],
    versions: i32,
) -> String {
    let (status, minted) = create_permission(
        router,
        &json!({
            "name": name,
            "resourceType": resource_type,
            "policyTemplate": policy_template(&actions[..1]),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreatePermission expected 200, got {status} with {minted:?}"
    );
    let arn = field(
        case,
        &minted
            .get("permission")
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the create reported no permission")),
        "arn",
    );

    for version in 2..=versions {
        let count = usize::try_from(version).expect("a small version number");
        let (status, written) = create_permission_version(
            router,
            &json!({
                "permissionArn": arn,
                "policyTemplate": policy_template(&actions[..count.min(actions.len())]),
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreatePermissionVersion expected 200, got {status} with {written:?}"
        );
    }

    arn
}

/// Every `(version, status)` pair the three reads project for `permission_arn`, one entry
/// per read: `GetPermission` at each version number, `GetPermission` naming none,
/// `ListPermissionVersions`, and the `ListPermissions` summary of the permission.
async fn reported_statuses(
    router: &MultiServiceRouter,
    case: &str,
    permission_arn: &str,
    versions: i32,
) -> Vec<(String, String, String)> {
    let mut reported = Vec::new();

    for version in FIRST_PERMISSION_VERSION..=versions {
        let (status, read) = get_permission(
            router,
            &json!({"permissionArn": permission_arn, "permissionVersion": version}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetPermission of version {version} expected 200, got {status} with \
             {read:?}"
        );
        let detail = read
            .get("permission")
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the read reported no permission, got {read:?}"));
        reported.push((
            format!("GetPermission, version {version}"),
            field(case, &detail, "version"),
            field(case, &detail, "status"),
        ));
    }

    let (status, read) = get_permission(router, &json!({"permissionArn": permission_arn})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetPermission expected 200, got {status} with {read:?}"
    );
    let detail = read
        .get("permission")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the read reported no permission, got {read:?}"));
    reported.push((
        "GetPermission, no version named".to_string(),
        field(case, &detail, "version"),
        field(case, &detail, "status"),
    ));

    let (status, listed) =
        list_permission_versions(router, &json!({"permissionArn": permission_arn})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListPermissionVersions expected 200, got {status} with {listed:?}"
    );
    for summary in permissions_of(case, &listed) {
        reported.push((
            "ListPermissionVersions".to_string(),
            field(case, &summary, "version"),
            field(case, &summary, "status"),
        ));
    }

    let (status, listed) = list_permissions(router, &json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListPermissions expected 200, got {status} with {listed:?}"
    );
    for summary in permissions_of(case, &listed)
        .iter()
        .filter(|summary| field(case, summary, "arn") == permission_arn)
    {
        reported.push((
            "ListPermissions".to_string(),
            field(case, summary, "version"),
            field(case, summary, "status"),
        ));
    }

    reported
}

/// One row of the attachability table: a permission of this resource type carrying this
/// many versions.
struct Row {
    case: &'static str,
    name: &'static str,
    resource_type: &'static str,
    actions: &'static [&'static str],
    versions: i32,
}

#[tokio::test]
async fn only_the_default_version_of_a_permission_is_reported_attachable() {
    let router = emulator();

    let rows = [
        Row {
            case: "one version, so the first version is still the default",
            name: "AttachabilityOneVersion",
            resource_type: "glue:Database",
            actions: &["glue:GetDatabase", "glue:GetTable", "glue:GetTables"],
            versions: 1,
        },
        Row {
            case: "two versions, so the first is superseded",
            name: "AttachabilityTwoVersions",
            resource_type: "codebuild:Project",
            actions: &[
                "codebuild:ListProjects",
                "codebuild:BatchGetProjects",
                "codebuild:ListBuildsForProject",
            ],
            versions: 2,
        },
        Row {
            case: "three versions",
            name: "AttachabilityThreeVersions",
            resource_type: "imagebuilder:Component",
            actions: &[
                "imagebuilder:ListComponents",
                "imagebuilder:GetComponent",
                "imagebuilder:ListComponentBuildVersions",
            ],
            versions: 3,
        },
        Row {
            case: "the published maximum of versions",
            name: "AttachabilityEveryVersion",
            resource_type: "glue:Database",
            actions: &[
                "glue:GetDatabase",
                "glue:GetDatabases",
                "glue:GetTable",
                "glue:GetTables",
                "glue:GetPartitions",
            ],
            versions: i32::try_from(MAX_PERMISSION_VERSIONS).expect("a small version limit"),
        },
    ];

    for row in rows {
        let arn = mint(
            &router,
            row.case,
            row.name,
            row.resource_type,
            row.actions,
            row.versions,
        )
        .await;
        let default_version = row.versions.to_string();

        // Read twice: a read reports a version's status, and reporting it moves nothing,
        // so the second round sees exactly what the first did.
        for round in 0..2 {
            for (read, version, status) in
                reported_statuses(&router, row.case, &arn, row.versions).await
            {
                let expected = if version == default_version {
                    PERMISSION_STATUS_ATTACHABLE
                } else {
                    PERMISSION_STATUS_UNATTACHABLE
                };
                assert_eq!(
                    status, expected,
                    "case {:?}: round {round}, {read} of version {version} (the default is \
                     {default_version}) expected {expected}, got {status}",
                    row.case
                );
            }
        }
    }
}

#[tokio::test]
async fn a_permission_the_library_publishes_reports_its_published_version_attachable() {
    // The other kind of managed permission: one Amazon Web Services publishes carries the
    // single version it is published at, which is therefore its default version, so that
    // version is the one a share may attach and is reported attachable.
    let router = emulator();
    let case = "a published permission";
    let arn = aws_managed_permission_arn(PUBLISHED_PERMISSION);

    let (status, read) = get_permission(&router, &json!({"permissionArn": arn})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetPermission expected 200, got {status} with {read:?}"
    );
    let detail = read
        .get("permission")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the read reported no permission, got {read:?}"));
    assert_eq!(
        (
            flag(case, &detail, "defaultVersion"),
            field(case, &detail, "status")
        ),
        (true, PERMISSION_STATUS_ATTACHABLE.to_string()),
        "case {case:?}: the published version is the default one and attachable, got {detail:?}"
    );

    let (status, listed) = list_permission_versions(&router, &json!({"permissionArn": arn})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListPermissionVersions expected 200, got {status} with {listed:?}"
    );
    let statuses: Vec<(bool, String)> = permissions_of(case, &listed)
        .iter()
        .map(|summary| {
            (
                flag(case, summary, "defaultVersion"),
                field(case, summary, "status"),
            )
        })
        .collect();
    assert_eq!(
        statuses,
        vec![(true, PERMISSION_STATUS_ATTACHABLE.to_string())],
        "case {case:?}: the library publishes one version of it, and it is attachable, got \
         {listed:?}"
    );
}

#[tokio::test]
async fn the_version_reported_attachable_is_the_one_a_share_may_be_associated_with() {
    // What the status MEANS, read through the operation it talks about: the version a read
    // reports attachable is the one `AssociateResourceSharePermission` accepts, and the
    // superseded one it reports unattachable is refused — "you can specify only the
    // version that is currently set as the default version for the permission".
    let router = emulator();
    let case = "attach by version";
    let actions = ["glue:GetDatabase", "glue:GetDatabases", "glue:GetTable"];
    let arn = mint(
        &router,
        case,
        "AttachabilityAttachProbe",
        "glue:Database",
        &actions,
        3,
    )
    .await;

    let share = arn_of(
        case,
        &create_ok(&router, case, &json!({"name": "attachability-share"})).await,
    );

    // Every version the permission carries, read for its status and then offered to the
    // attach: the two answers must agree.
    for version in FIRST_PERMISSION_VERSION..=3 {
        let (status, read) = get_permission(
            &router,
            &json!({"permissionArn": arn, "permissionVersion": version}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetPermission of version {version} expected 200, got {status} with \
             {read:?}"
        );
        let detail = read
            .get("permission")
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the read reported no permission"));
        let reported = field(case, &detail, "status");

        let (status, body) = attach_permission(
            &router,
            &json!({
                "resourceShareArn": share,
                "permissionArn": arn,
                "permissionVersion": version,
            }),
        )
        .await;
        if reported == PERMISSION_STATUS_ATTACHABLE {
            assert_eq!(
                status, 200,
                "case {case:?}: version {version} is reported {reported}, so the attach must be \
                 served, got {status} with {body:?}"
            );
        } else {
            assert_eq!(
                (status, error_code(&body), error_message(&body)),
                (
                    400,
                    "InvalidParameterException".to_string(),
                    not_default_permission_version_message(&arn, version, 3)
                ),
                "case {case:?}: version {version} is reported {reported}, so the attach must be \
                 refused as not the default version, got {status} with {body:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_delete_and_a_deprecation_outrank_the_default_version_rule() {
    // The statuses that describe the permission rather than one version's place in it.
    // Each row stands up its own permission, because each of these is terminal for the
    // permission or for the version it takes away.
    let router = emulator();
    let actions = ["glue:GetDatabase", "glue:GetDatabases", "glue:GetTable"];

    // A deprecation covers every version: a deprecated permission "can't be associated
    // with new resource shares" whichever version a caller names.
    let case = "a deprecated permission carrying three versions";
    let deprecated = mint(
        &router,
        case,
        "AttachabilityDeprecated",
        "glue:Database",
        &actions,
        3,
    )
    .await;
    let (status, body) = update_permission(
        &router,
        &json!({"permissionArn": deprecated, "status": PERMISSION_STATUS_DEPRECATED}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: UpdatePermission expected 200, got {status} with {body:?}"
    );
    for (read, version, status) in reported_statuses(&router, case, &deprecated, 3).await {
        assert_eq!(
            status, PERMISSION_STATUS_DEPRECATED,
            "case {case:?}: {read} of version {version} expected {PERMISSION_STATUS_DEPRECATED}, \
             got {status}"
        );
    }

    // The delete of ONE version covers that version only: the rest of the permission is
    // read by the default-version rule as before.
    let case = "one version deleted";
    let partly_deleted = mint(
        &router,
        case,
        "AttachabilityVersionDeleted",
        "glue:Database",
        &actions,
        3,
    )
    .await;
    let (status, body) = delete_permission_version(&router, &partly_deleted, 2).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DeletePermissionVersion expected 200, got {status} with {body:?}"
    );
    for (read, version, status) in reported_statuses(&router, case, &partly_deleted, 3).await {
        let expected = match version.as_str() {
            "2" => PERMISSION_STATUS_DELETED,
            "3" => PERMISSION_STATUS_ATTACHABLE,
            _ => PERMISSION_STATUS_UNATTACHABLE,
        };
        assert_eq!(
            status, expected,
            "case {case:?}: {read} of version {version} expected {expected}, got {status}"
        );
    }

    // The delete of the whole permission covers every version of it.
    let case = "the whole permission deleted";
    let deleted = mint(
        &router,
        case,
        "AttachabilityPermissionDeleted",
        "glue:Database",
        &actions,
        3,
    )
    .await;
    let (status, body) = delete_permission(&router, &deleted).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DeletePermission expected 200, got {status} with {body:?}"
    );
    for (read, version, status) in reported_statuses(&router, case, &deleted, 3).await {
        assert_ne!(
            status, PERMISSION_STATUS_UNATTACHABLE,
            "case {case:?}: {read} of version {version} reports the delete, not the \
             default-version rule, got {status}"
        );
    }
}
