// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for WHEN the delete of ONE version of a customer managed
//! permission is observable as complete.
//!
//! The rule these rows pin: a `DeletePermissionVersion` this service ACCEPTS waits for
//! nothing — the version it names is neither the permission's default nor attached to
//! any resource share, the two preconditions the operation documents, so there is
//! nothing left to tear down — and the version is therefore reported in the TERMINAL
//! `DELETED` status by every read from the very next request on, with no poll and no
//! wait in between. The version's record survives in that status, so the deleted
//! version is still listed with the policy document and version number that were
//! stored, and every other version of the permission is left exactly as it was.
//!
//! So the rows vary along what the rule generalises over:
//!
//! * HOW MANY versions the permission carries: two, three and the maximum one may hold
//!   — and WHICH resource type it is for, so the rule is not read off one type's
//!   spelling;
//! * WHICH version is deleted: the first of several, and one in the middle;
//! * HOW that version came to be deletable: never attached to a share at all, and
//!   attached to one until `ReplacePermissionAssociations` migrated the share onto the
//!   permission's new default version — the sequence the operation's own preconditions
//!   lead a client through;
//! * WHICH read is issued as the very next request: `ListPermissionVersions` and a
//!   `GetPermission` naming that version number;
//! * WHAT a `clientToken` answers for: a request that carries one and a request that
//!   does not.
//!
//! The `permissionStatus` the delete's OWN response carries is only asserted to be a
//! status a delete puts a version in: the model says of it that "this operation is
//! performed asynchronously, and this response parameter indicates the current status"
//! (`DeletePermissionVersionResponse$permissionStatus`) and publishes nothing further,
//! so what this file pins is what the NEXT request reports.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_ram_amazonresourcesharing::state::{
    FIRST_PERMISSION_VERSION, MAX_PERMISSION_VERSIONS, PERMISSION_STATUS_ATTACHABLE,
    PERMISSION_STATUS_DELETED, PERMISSION_STATUS_DELETING, PERMISSION_STATUS_UNATTACHABLE,
    REPLACE_PERMISSION_ASSOCIATIONS_COMPLETED_AFTER_MILLIS, REPLACE_WORK_STATUS_COMPLETED,
    REPLACE_WORK_STATUS_IN_PROGRESS,
};
use smithy_server_runtime::MultiServiceRouter;

// Every suite in this crate calls the service the one way: through `tests/all/harness.rs`.
use super::harness::*;

/// How long a poll for the share migration to complete keeps looking. Nothing sleeps
/// server-side: the move is materialised by the first call at or after it falls due, so
/// the loop waits for the CONDITION and this is only the point at which it gives up —
/// deliberately far beyond the span itself, so a loaded host still passes.
const WORK_POLL_DEADLINE: Duration =
    Duration::from_millis((REPLACE_PERMISSION_ASSOCIATIONS_COMPLETED_AFTER_MILLIS as u64) * 20);

/// How long the poll loop waits between looks.
const WORK_POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Actions of the Image Builder namespace, one more of which each successive version of
/// a permission for an `imagebuilder:Component` allows.
const IMAGEBUILDER_ACTIONS: &[&str] = &["imagebuilder:ListComponents", "imagebuilder:GetComponent"];

/// The same for the CodeBuild namespace.
const CODEBUILD_ACTIONS: &[&str] = &[
    "codebuild:ListProjects",
    "codebuild:BatchGetProjects",
    "codebuild:ListBuildsForProject",
];

/// The same for the AWS Glue namespace, of which there are as many as the most versions
/// one permission may carry.
const GLUE_ACTIONS: &[&str] = &[
    "glue:GetDatabase",
    "glue:GetDatabases",
    "glue:GetTable",
    "glue:GetTables",
    "glue:GetPartitions",
];

/// A policy template allowing `actions`, the shape `CreatePermission$policyTemplate`
/// documents: an `Effect` of `ALLOW` and an `Action` list.
fn policy_template(actions: &[&str]) -> String {
    json!({"Effect": "ALLOW", "Action": actions}).to_string()
}

/// The ARN a customer managed permission of this name is minted under.
fn customer(name: &str) -> String {
    format!("arn:aws:ram:{REGION}:{ACCOUNT}:permission/{name}")
}

/// A string member of a reported permission or background task.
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

/// Whether a reported `PermissionStatus` is one a delete puts a version in: the
/// non-terminal `DELETING` or the terminal `DELETED`
/// (`smithy_query(query="shape",shape="PermissionStatus")`).
fn on_the_delete_path(status: &str) -> bool {
    status == PERMISSION_STATUS_DELETING || status == PERMISSION_STATUS_DELETED
}

/// `DeletePermissionVersion`, whose members are query parameters
/// (`smithy_query(query="operation",operation="DeletePermissionVersion")`).
async fn delete_permission_version(
    router: &MultiServiceRouter,
    permission_arn: &str,
    permission_version: i32,
    client_token: Option<&str>,
) -> (u16, Value) {
    let mut uri = format!(
        "/deletepermissionversion?permissionArn={}&permissionVersion={permission_version}",
        query_escape(permission_arn)
    );
    if let Some(token) = client_token {
        uri.push_str(&format!("&clientToken={}", query_escape(token)));
    }
    call(router, "DELETE", &uri, None).await
}

/// Delete one version, assert the delete was served, and answer the `permissionStatus`
/// it reported.
async fn delete_version_ok(
    router: &MultiServiceRouter,
    case: &str,
    permission_arn: &str,
    permission_version: i32,
    client_token: Option<&str>,
) -> String {
    let (status, answered) =
        delete_permission_version(router, permission_arn, permission_version, client_token).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 deleting version {permission_version} of \
         {permission_arn}, got {status} with {answered:?}"
    );
    assert_eq!(
        answered.get("returnValue").and_then(Value::as_bool),
        Some(true),
        "case {case:?}: a served version delete reports returnValue true, got {answered:?}"
    );
    let reported = field(case, &answered, "permissionStatus");
    assert!(
        on_the_delete_path(&reported),
        "case {case:?}: a served version delete reports a status a delete puts a version in, got \
         {reported:?}"
    );
    reported
}

/// The `(version, status)` pair of every version `ListPermissionVersions` reports for
/// the permission.
async fn version_statuses(
    router: &MultiServiceRouter,
    case: &str,
    permission_arn: &str,
) -> Vec<(String, String)> {
    let (status, body) = call(
        router,
        "POST",
        "/listpermissionversions",
        Some(&json!({"permissionArn": permission_arn})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 listing the versions of {permission_arn}, got {status} \
         with {body:?}"
    );
    body.get("permissions")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: the list reported no permissions, got {body:?}"))
        .iter()
        .map(|permission| {
            (
                field(case, permission, "version"),
                field(case, permission, "status"),
            )
        })
        .collect()
}

/// The status `ListPermissionVersions` reports for one version of the permission.
async fn listed_status(
    router: &MultiServiceRouter,
    case: &str,
    permission_arn: &str,
    version: i32,
) -> String {
    let listed = version_statuses(router, case, permission_arn).await;
    listed
        .iter()
        .find(|(number, _)| *number == version.to_string())
        .map(|(_, status)| status.clone())
        .unwrap_or_else(|| {
            panic!("case {case:?}: version {version} is not reported at all, got {listed:?}")
        })
}

/// Read the permission at `version`, asserting HTTP 200, and answer the
/// `ResourceSharePermissionDetail` it reported. `None` reads its default version.
async fn read(
    router: &MultiServiceRouter,
    case: &str,
    permission_arn: &str,
    version: Option<i32>,
) -> Value {
    let mut request = json!({"permissionArn": permission_arn});
    if let Some(version) = version {
        request["permissionVersion"] = json!(version);
    }
    let (status, body) = call(router, "POST", "/getpermission", Some(&request)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 reading {permission_arn} version {version:?}, got \
         {status} with {body:?}"
    );
    body.get("permission")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the read reported no permission, got {body:?}"))
}

/// The status a `GetPermission` naming that version number reports for it.
async fn read_status(
    router: &MultiServiceRouter,
    case: &str,
    permission_arn: &str,
    version: i32,
) -> String {
    let detail = read(router, case, permission_arn, Some(version)).await;
    field(case, &detail, "status")
}

/// Which read a row issues as the VERY NEXT request after the delete — the one the rule
/// is about.
#[derive(Clone, Copy, Debug)]
enum NextRead {
    /// `ListPermissionVersions`, which reports every version of the permission.
    List,
    /// `GetPermission` naming the deleted version number.
    Get,
}

/// One row of the version-delete-completion table: a permission for `resource_type`
/// carrying `versions` versions, one of which the row deletes.
#[derive(Debug)]
struct Row {
    case: &'static str,
    name: &'static str,
    resource_type: &'static str,
    /// One more of these actions is allowed by each successive version, so no two
    /// versions of the row's permission carry the same template.
    actions: &'static [&'static str],
    versions: i32,
    /// The version this row deletes. Never the last one written, which is the
    /// permission's default version.
    delete: i32,
    /// Whether a live resource share is created while the version this row deletes is
    /// the permission's default — so that share is governed by it — and then migrated
    /// onto the permission's new default version by `ReplacePermissionAssociations`
    /// before the delete.
    migrate_share_off_it: bool,
    client_token: Option<&'static str>,
    next_read: NextRead,
}

/// The template version `version` of a row's permission carries: one more allowed action
/// per version.
fn template_of(row: &Row, version: i32) -> String {
    let allowed = usize::try_from(version - FIRST_PERMISSION_VERSION + 1)
        .expect("a version at or above the first one");
    policy_template(&row.actions[..allowed])
}

/// Write every version of the row's permission, creating the row's share — when it has
/// one — while the version it must be governed by is still the permission's default, and
/// answer the permission's ARN and that share's ARN.
async fn stand_up(router: &MultiServiceRouter, row: &Row) -> (String, Option<String>) {
    let case = row.case;
    let arn = customer(row.name);
    let mut share_arn = None;
    for version in FIRST_PERMISSION_VERSION..FIRST_PERMISSION_VERSION + row.versions {
        let template = template_of(row, version);
        if version == FIRST_PERMISSION_VERSION {
            let (status, minted) = call(
                router,
                "POST",
                "/createpermission",
                Some(&json!({
                    "name": row.name,
                    "resourceType": row.resource_type,
                    "policyTemplate": template,
                })),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 minting {}, got {status} with {minted:?}",
                row.name
            );
        } else {
            let (status, written) = call(
                router,
                "POST",
                "/createpermissionversion",
                Some(&json!({"permissionArn": arn, "policyTemplate": template})),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 writing version {version}, got {status} with \
                 {written:?}"
            );
        }
        // "Existing resource shares continue to use their original permission versions":
        // a share created now is governed by the version that is the default now.
        if row.migrate_share_off_it && version == row.delete {
            let share = create_ok(
                router,
                case,
                &json!({
                    "name": format!("{}-share", row.name),
                    "resourceArns": [LOCAL_RESOURCE],
                    "permissionArns": [arn],
                }),
            )
            .await;
            share_arn = Some(arn_of(case, &share));
        }
    }
    (arn, share_arn)
}

/// Migrate every share governed by `version` of the permission onto the permission's own
/// default version and wait for that background task to complete, which is what takes
/// the attachment off the version the row then deletes.
async fn migrate_shares_off(router: &MultiServiceRouter, case: &str, arn: &str, version: i32) {
    let (status, started) = call(
        router,
        "POST",
        "/replacepermissionassociations",
        Some(&json!({
            "fromPermissionArn": arn,
            "fromPermissionVersion": version,
            "toPermissionArn": arn,
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 starting the migration off version {version}, got \
         {status} with {started:?}"
    );
    let work = started
        .get("replacePermissionAssociationsWork")
        .cloned()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the migration reported no background task, got {started:?}")
        });
    let work_id = field(case, &work, "id");

    // Wait for the CONDITION — the task reporting itself complete — rather than for a
    // span; nothing sleeps server-side.
    let give_up_at = Instant::now() + WORK_POLL_DEADLINE;
    loop {
        let (status, listed) = call(
            router,
            "POST",
            "/listreplacepermissionassociationswork",
            Some(&json!({"workIds": [work_id]})),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 reading task {work_id}, got {status} with {listed:?}"
        );
        let reported = listed
            .get("replacePermissionAssociationsWorks")
            .and_then(Value::as_array)
            .and_then(|works| works.first().cloned())
            .unwrap_or_else(|| {
                panic!("case {case:?}: task {work_id} is not reported at all, got {listed:?}")
            });
        let work_status = field(case, &reported, "status");
        if work_status == REPLACE_WORK_STATUS_COMPLETED {
            return;
        }
        assert_eq!(
            work_status, REPLACE_WORK_STATUS_IN_PROGRESS,
            "case {case:?}: a task that has not completed is in flight, got {reported:?}"
        );
        assert!(
            Instant::now() < give_up_at,
            "case {case:?}: expected task {work_id} to report {REPLACE_WORK_STATUS_COMPLETED}, \
             still {work_status:?} after {WORK_POLL_DEADLINE:?}"
        );
        std::thread::sleep(WORK_POLL_INTERVAL);
    }
}

#[tokio::test]
async fn an_accepted_version_delete_is_reported_complete_by_the_next_request() {
    // Each resource type below is one `ListResourceTypes` reports as taking a customer
    // managed permission, and each row's actions are of that type's own service
    // namespace.
    let rows = [
        Row {
            case: "the first of two versions, migrated off a share, listed back",
            name: "MigratedComponentReader",
            resource_type: "imagebuilder:Component",
            actions: IMAGEBUILDER_ACTIONS,
            versions: 2,
            delete: FIRST_PERMISSION_VERSION,
            migrate_share_off_it: true,
            client_token: None,
            next_read: NextRead::List,
        },
        Row {
            case: "the middle of three versions, never attached, read back by number",
            name: "MiddleProjectReader",
            resource_type: "codebuild:Project",
            actions: CODEBUILD_ACTIONS,
            versions: 3,
            delete: FIRST_PERMISSION_VERSION + 1,
            migrate_share_off_it: false,
            client_token: Some("delete-the-middle-version-completely"),
            next_read: NextRead::Get,
        },
        Row {
            case: "the first of the maximum versions a permission may carry, listed back",
            name: "MaximalDatabaseReader",
            resource_type: "glue:Database",
            actions: GLUE_ACTIONS,
            versions: i32::try_from(MAX_PERMISSION_VERSIONS).expect("a small version limit"),
            delete: FIRST_PERMISSION_VERSION,
            migrate_share_off_it: false,
            client_token: Some("delete-one-of-the-maximum-versions-completely"),
            next_read: NextRead::List,
        },
        Row {
            case: "the first of two versions, never attached, read back by number",
            name: "PlainDatabaseReader",
            resource_type: "glue:Database",
            actions: GLUE_ACTIONS,
            versions: 2,
            delete: FIRST_PERMISSION_VERSION,
            migrate_share_off_it: false,
            client_token: None,
            next_read: NextRead::Get,
        },
    ];

    for row in &rows {
        let case = row.case;
        let (router, _engine) = emulator_with_engine();
        let (arn, share_arn) = stand_up(&router, row).await;
        let latest = FIRST_PERMISSION_VERSION + row.versions - 1;

        if row.migrate_share_off_it {
            assert!(
                share_arn.is_some(),
                "case {case:?}: a row that migrates a share off the version creates one"
            );
            migrate_shares_off(&router, case, &arn, row.delete).await;
        }

        // Before the delete that version is one the permission carries, in no delete
        // status.
        let before = listed_status(&router, case, &arn, row.delete).await;
        assert!(
            !on_the_delete_path(&before),
            "case {case:?}: version {} is not on the delete path before the delete, got \
             {before:?}",
            row.delete
        );

        let answered =
            delete_version_ok(&router, case, &arn, row.delete, row.client_token).await;

        // The VERY NEXT request — no poll, no wait — reports that version in the
        // terminal status.
        let next = match row.next_read {
            NextRead::List => listed_status(&router, case, &arn, row.delete).await,
            NextRead::Get => read_status(&router, case, &arn, row.delete).await,
        };
        assert_eq!(
            next,
            PERMISSION_STATUS_DELETED,
            "case {case:?}: the request right after the delete of version {} ({:?}) reports it \
             complete, got {next:?} (the delete itself answered {answered:?})",
            row.delete,
            row.next_read
        );

        // Both reads agree, and the deleted version's record survives: it is still
        // listed, with the version number and policy document that were stored, and it
        // is not the permission's default version.
        let detail = read(&router, case, &arn, Some(row.delete)).await;
        assert_eq!(
            (
                field(case, &detail, "status"),
                field(case, &detail, "version"),
                field(case, &detail, "permission"),
                flag(case, &detail, "defaultVersion")
            ),
            (
                PERMISSION_STATUS_DELETED.to_string(),
                row.delete.to_string(),
                template_of(row, row.delete),
                false
            ),
            "case {case:?}: the deleted version is retained in the terminal status with what was \
             stored, got {detail:?}"
        );

        // Every OTHER version is exactly as it was — the default version still reports
        // itself attachable and the versions it supersedes still report themselves
        // unattachable: the delete took away one version, not the permission.
        let listed = version_statuses(&router, case, &arn).await;
        assert_eq!(
            listed
                .iter()
                .map(|(version, _)| version.clone())
                .collect::<Vec<_>>(),
            (FIRST_PERMISSION_VERSION..=latest)
                .map(|version| version.to_string())
                .collect::<Vec<_>>(),
            "case {case:?}: the delete leaves every version written listed, got {listed:?}"
        );
        for (version, status) in &listed {
            if *version == row.delete.to_string() {
                continue;
            }
            let expected = if *version == latest.to_string() {
                PERMISSION_STATUS_ATTACHABLE
            } else {
                PERMISSION_STATUS_UNATTACHABLE
            };
            assert_eq!(
                status, expected,
                "case {case:?}: version {version} is untouched by the delete of version {}, got \
                 {listed:?}",
                row.delete
            );
        }

        // And a repeat of the delete reports the delete that happened, which is complete.
        let repeated = delete_version_ok(&router, case, &arn, row.delete, None).await;
        assert_eq!(
            repeated, PERMISSION_STATUS_DELETED,
            "case {case:?}: a repeat of a completed version delete reports it complete, got \
             {repeated:?}"
        );

        // The share the row migrated is untouched by the delete: it is governed by the
        // permission's new default version.
        if let Some(share_arn) = &share_arn {
            let (status, body) = call(
                &router,
                "POST",
                "/listresourcesharepermissions",
                Some(&json!({"resourceShareArn": share_arn})),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 listing the permissions of {share_arn}, got \
                 {status} with {body:?}"
            );
            // A share also carries the default permission of every resource type among
            // its resources, so the entry to read is the one for the permission this row
            // migrated.
            let governed: Vec<String> = body
                .get("permissions")
                .and_then(Value::as_array)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the share reported no permissions, got {body:?}")
                })
                .iter()
                .filter(|permission| field(case, permission, "arn") == arn)
                .map(|permission| field(case, permission, "version"))
                .collect();
            assert_eq!(
                governed,
                vec![latest.to_string()],
                "case {case:?}: the migrated share is governed by the permission's new default \
                 version, got {governed:?}"
            );
        }
    }
}

#[tokio::test]
async fn deleting_several_versions_in_turn_reports_each_one_complete_at_once() {
    // One permission, every version of which but the default is deleted one after the
    // other: each delete is complete by the next request, and no earlier delete is
    // undone by a later one.
    let case = "three deletes in turn";
    let (router, _engine) = emulator_with_engine();
    let row = Row {
        case,
        name: "SerialDatabaseReader",
        resource_type: "glue:Database",
        actions: GLUE_ACTIONS,
        versions: i32::try_from(MAX_PERMISSION_VERSIONS).expect("a small version limit"),
        delete: FIRST_PERMISSION_VERSION,
        migrate_share_off_it: false,
        client_token: None,
        next_read: NextRead::List,
    };
    let (arn, _) = stand_up(&router, &row).await;
    let latest = FIRST_PERMISSION_VERSION + row.versions - 1;

    let mut deleted_so_far: Vec<i32> = Vec::new();
    for version in FIRST_PERMISSION_VERSION..latest {
        delete_version_ok(&router, case, &arn, version, None).await;
        deleted_so_far.push(version);

        let listed = version_statuses(&router, case, &arn).await;
        for (number, status) in &listed {
            let deleted = deleted_so_far
                .iter()
                .any(|version| number == &version.to_string());
            let expected = if deleted {
                PERMISSION_STATUS_DELETED
            } else if *number == latest.to_string() {
                PERMISSION_STATUS_ATTACHABLE
            } else {
                PERMISSION_STATUS_UNATTACHABLE
            };
            assert_eq!(
                status, expected,
                "case {case:?}: after deleting {deleted_so_far:?} version {number} reports the \
                 wrong status, got {listed:?}"
            );
        }
    }

    // The default version is the one version left, still attachable, and the permission
    // now has room for another version: "if a customer managed permission has the
    // maximum of 5 versions, then you must delete at least one version before you can
    // create another".
    let default = read(&router, case, &arn, None).await;
    assert_eq!(
        (
            field(case, &default, "version"),
            field(case, &default, "status")
        ),
        (latest.to_string(), PERMISSION_STATUS_ATTACHABLE.to_string()),
        "case {case:?}: the default version is untouched by the deletes, got {default:?}"
    );
    let (status, written) = call(
        &router,
        "POST",
        "/createpermissionversion",
        Some(&json!({
            "permissionArn": arn,
            "policyTemplate": policy_template(&GLUE_ACTIONS[..1]),
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: a version written after the deletes is served, got {status} with \
         {written:?}"
    );
}
