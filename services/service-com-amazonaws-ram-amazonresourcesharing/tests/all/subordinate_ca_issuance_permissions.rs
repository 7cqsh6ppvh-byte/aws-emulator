// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the subordinate-CA issuance permissions the RAM permission
//! library publishes for a private certificate authority.
//!
//! The rule the rows below pin: `ListPermissions` is the only enumeration API for managed
//! permissions, and `GetPermission` points a caller at it to discover a permission ARN, so
//! what the enumeration reports is the library's MEMBERSHIP — a permission the library
//! publishes is enumerated, resolves and can govern a resource share, and a name it
//! publishes nothing under is enumerated nowhere and resolves to nothing, so a client can
//! never discover an ARN that resolves to nothing. A plausible name is not a published one:
//! of the subordinate-CA certificate templates a private certificate authority can issue
//! under, the library publishes an issuance permission for the path-length-zero template
//! and for no other path length — which is what the recorded library reports — so no
//! sibling is recorded for the path lengths beside it.
//!
//! The rows vary along what the rule generalises over: the path length names the published
//! template, three unpublished ones (the next two above it and one far beyond), and the
//! root-CA template the library publishes nothing for; and each row is read through the
//! enumeration of the whole library, the enumeration scoped to the resource type, the
//! permission's own read, and — for the published one — a share it governs.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_ram_amazonresourcesharing::state::{
    aws_managed_permission_arn, unknown_permission_message, PERMISSION_TYPE_AWS_MANAGED,
};
use smithy_server_runtime::MultiServiceRouter;

// Every suite in this crate calls the service the one way: through `tests/all/harness.rs`.
use super::harness::*;

/// The resource type of a private certificate authority, spelled as the shareable
/// resource-type catalog publishes it.
const CERTIFICATE_AUTHORITY_TYPE: &str = "acm-pca:CertificateAuthority";

/// The path length of the only subordinate-CA certificate template the library publishes
/// an issuance permission for. Source: the managed permissions the RAM permission library
/// publishes for `acm-pca:CertificateAuthority`.
const PUBLISHED_PATH_LENGTH: u32 = 0;

/// Path lengths the library publishes no issuance permission for: the two next above the
/// published one and one far beyond them.
const UNPUBLISHED_PATH_LENGTHS: [u32; 3] = [1, 2, 9];

/// A certificate template of the same family the library publishes nothing for either.
const UNPUBLISHED_TEMPLATE_PERMISSION: &str = "AWSRAMRootCACertificateIssuanceCertificateAuthority";

/// The name the library publishes the subordinate-CA issuance permission of `path_length`
/// under.
fn subordinate_ca_permission(path_length: u32) -> String {
    format!("AWSRAMSubordinateCACertificatePathLen{path_length}IssuanceCertificateAuthority")
}

async fn get_permission(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(router, "POST", "/getpermission", Some(body)).await
}

async fn list_permissions(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(router, "POST", "/listpermissions", Some(body)).await
}

async fn list_share_permissions(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(router, "POST", "/listresourcesharepermissions", Some(body)).await
}

/// A string member of a reported permission.
fn field(case: &str, value: &Value, member: &str) -> String {
    value
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member} member, got {value:?}"))
        .to_string()
}

/// The permissions a read reported.
fn permissions_of(case: &str, body: &Value) -> Vec<Value> {
    body.get("permissions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: response carried no permissions, got {body:?}"))
}

/// Every permission ARN a `ListPermissions` answered under `request` reports, following the
/// `nextToken` to the end so the whole enumeration is read rather than one page.
async fn enumerated(router: &MultiServiceRouter, case: &str, request: &Value) -> BTreeSet<String> {
    let mut arns = BTreeSet::new();
    let mut token: Option<String> = None;
    loop {
        let mut body = request.clone();
        if let Some(token) = &token {
            body["nextToken"] = json!(token);
        }
        let (status, listed) = list_permissions(router, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListPermissions expected 200, got {status} with {listed:?}"
        );
        for summary in permissions_of(case, &listed) {
            arns.insert(field(case, &summary, "arn"));
        }
        token = listed
            .get("nextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        if token.is_none() {
            break;
        }
    }
    arns
}

#[tokio::test]
async fn the_library_publishes_one_subordinate_ca_issuance_permission_and_no_sibling() {
    let router = emulator();

    // The two enumerations a client discovers a published permission through: the whole
    // library and the library scoped to the resource type.
    let reads = [
        ("the whole library", json!({})),
        (
            "the permissions published for the type",
            json!({"resourceType": CERTIFICATE_AUTHORITY_TYPE}),
        ),
    ];
    let published = aws_managed_permission_arn(&subordinate_ca_permission(PUBLISHED_PATH_LENGTH));
    for (read, request) in &reads {
        let listed = enumerated(&router, read, request).await;
        assert!(
            listed.contains(&published),
            "case {read:?}: the library publishes {published}, so the enumeration must report \
             it, got {} entries",
            listed.len()
        );
        for name in UNPUBLISHED_PATH_LENGTHS
            .iter()
            .map(|path_length| subordinate_ca_permission(*path_length))
            .chain(std::iter::once(UNPUBLISHED_TEMPLATE_PERMISSION.to_string()))
        {
            let arn = aws_managed_permission_arn(&name);
            assert!(
                !listed.contains(&arn),
                "case {read:?}: the library publishes nothing under {name}, so the enumeration \
                 must not report {arn}"
            );
        }
    }

    // The published one resolves to the permission the enumeration advertised; a name the
    // library publishes nothing under resolves to nothing, worded as RAM words a permission
    // it cannot find.
    let case = "the published subordinate-CA issuance permission";
    let read = get_permission(&router, &json!({"permissionArn": published})).await;
    assert_eq!(
        read.0, 200,
        "case {case:?}: GetPermission expected 200, got {} with {:?}",
        read.0, read.1
    );
    let detail = read
        .1
        .get("permission")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the read reported no permission, got {:?}", read.1));
    assert_eq!(
        (
            field(case, &detail, "arn"),
            field(case, &detail, "resourceType"),
            field(case, &detail, "permissionType"),
        ),
        (
            published.clone(),
            CERTIFICATE_AUTHORITY_TYPE.to_string(),
            PERMISSION_TYPE_AWS_MANAGED.to_string(),
        ),
        "case {case:?}: expected the permission the library publishes, got {detail:?}"
    );

    for name in UNPUBLISHED_PATH_LENGTHS
        .iter()
        .map(|path_length| subordinate_ca_permission(*path_length))
        .chain(std::iter::once(UNPUBLISHED_TEMPLATE_PERMISSION.to_string()))
    {
        let arn = aws_managed_permission_arn(&name);
        let (status, refused) = get_permission(&router, &json!({"permissionArn": arn})).await;
        assert_eq!(
            (status, error_code(&refused), error_message(&refused)),
            (
                400,
                "UnknownResourceException".to_string(),
                unknown_permission_message(&arn)
            ),
            "case {name:?}: a name the library publishes nothing under resolves nowhere, got \
             {refused:?}"
        );
    }
}

#[tokio::test]
async fn a_share_of_a_certificate_authority_is_governed_by_the_published_issuance_permission() {
    // What discovering the permission is FOR: the ARN read off the enumeration governs a
    // share of a private certificate authority.
    let router = emulator();
    let case = "a share governed by the published issuance permission";
    let arn = aws_managed_permission_arn(&subordinate_ca_permission(PUBLISHED_PATH_LENGTH));
    let certificate_authority = format!(
        "arn:aws:acm-pca:{REGION}:{ACCOUNT}:certificate-authority/\
         1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d"
    );

    let share = arn_of(
        case,
        &create_ok(
            &router,
            case,
            &json!({
                "name": "subordinate-ca-issuance-share",
                "resourceArns": [certificate_authority],
                "permissionArns": [arn.clone()],
            }),
        )
        .await,
    );

    let (status, listed) = list_share_permissions(&router, &json!({"resourceShareArn": share})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: reading the share's permissions expected 200, got {status} with {listed:?}"
    );
    let governing: Vec<String> = permissions_of(case, &listed)
        .iter()
        .map(|permission| field(case, permission, "arn"))
        .collect();
    assert_eq!(
        governing,
        vec![arn],
        "case {case:?}: the share must be governed by the permission it named, got {listed:?}"
    );
}
