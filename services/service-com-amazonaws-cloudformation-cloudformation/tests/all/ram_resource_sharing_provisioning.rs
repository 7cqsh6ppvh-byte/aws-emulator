// SPDX-License-Identifier: CC0-1.0

//! The AWS Resource Access Manager estate a stack declares, end to end: the resource share, the
//! customer managed permission and the attachment of one to the other exist in RAM itself, under
//! the identities it minted; a changed declaration reaches them; deleting the stack takes them
//! away — and a declaration that service REFUSES fails the resource with its own refusal and
//! rolls the stack back.
//!
//! RULE: a resource type AWS publishes is one a template may declare, and a declaration of it is
//! DEPLOYED by calling the service that owns the type — so the handle the stack publishes
//! (`Ref`) resolves in that service, the values the type publishes are the ones that service
//! reported, and what that service refuses is a FAILED RESOURCE rather than a template-format
//! error.
//!
//! The rows of the deploy table differ along what the rule generalises over: which of the three
//! RAM types the template declares (a permission on its own; a share, a permission and the
//! attachment of one to the other; a share open to external principals with a permission of
//! another resource type), which resource type the permission applies to (two of the types RAM's
//! own catalogue reports customer managed permissions can be created for), the FORM the policy
//! template's `Action` element takes (one action as a string, several as a list), whether the
//! share admits principals outside the organization, and whether the declaration carries the
//! types' own `Tags`.
//!
//! Everything goes over the wire each service speaks through the one router `harness.rs` builds —
//! the CloudFormation calls over its awsQuery wire, the RAM calls over that service's own
//! `restJson1` wire — so what is asserted is what a client that deploys the template and then
//! calls RAM observes.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, create_stack, member, router, settled_stack_status, stack_event_reasons, REGION,
    SETTLE_DEADLINE, SETTLE_POLL_INTERVAL,
};
use crate::stack_lifecycle::{describe_stack, output_value};

/// The three resource types under test.
const SHARE: &str = "AWS::RAM::ResourceShare";
const PERMISSION: &str = "AWS::RAM::Permission";
const PERMISSION_ASSOCIATION: &str = "AWS::RAM::PermissionAssociation";

/// The fixed text CloudFormation refuses a template declaring a type it does NOT know with,
/// which no row of either table may ever see.
const UNRECOGNIZED_TYPES: &str = "Unrecognized resource types";

/// Two of the resource types RAM's own `ListResourceTypes` reports a CUSTOMER MANAGED permission
/// can be created for, with one action each that type's service publishes — read from that
/// service's own catalogue (`service-com-amazonaws-ram-amazonresourcesharing`'s
/// `state::RESOURCE_TYPES`), neither of them the type the issue cited.
const SSM_DOCUMENT: &str = "ssm:Document";
const GLUE_DATABASE: &str = "glue:Database";

/// A resource type that catalogue reports NO customer managed permission can be created for,
/// which is the class of declaration RAM refuses.
const EC2_PREFIX_LIST: &str = "ec2:PrefixList";

/// The values RAM reports for a freshly minted customer managed permission.
const CUSTOMER_MANAGED: &str = "CUSTOMER_MANAGED";
const ATTACHABLE: &str = "ATTACHABLE";
const FIRST_VERSION: &str = "1";

/// The status a resource share reaches once RAM is sharing through it, and the status an
/// attachment of a permission to one reaches once it is in force.
const SHARE_ACTIVE: &str = "ACTIVE";
const ASSOCIATED: &str = "ASSOCIATED";

/// The statuses a share and a permission a stack deleted are reported under afterwards.
const DELETED: &str = "DELETED";

/// The key a stack of this suite carries its own tag under, which CloudFormation propagates to
/// every resource it creates.
const STACK_TAG_KEY: &str = "sim2real";

/// One RAM call over the `restJson1` wire its model declares, on the URI that operation's own
/// `@http` binding names, signed for `ram` — that model's own `sigv4Name` — in the Region the
/// stack's resources live in.
async fn ram(router: &MultiServiceRouter, uri: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://ram.{REGION}.amazonaws.com{uri}"))
        .header("host", format!("ram.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/ram/\
                 aws4_request, SignedHeaders=host, Signature=0123456789abcdef"
            ),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed Resource Access Manager request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// That service's own read of one managed permission, by the ARN it built for it.
async fn get_permission(router: &MultiServiceRouter, arn: &str) -> (u16, Value) {
    let (status, answered) = ram(router, "/getpermission", &json!({ "permissionArn": arn })).await;
    (
        status,
        answered.get("permission").cloned().unwrap_or(Value::Null),
    )
}

/// Every managed permission that service lists for one resource type.
async fn list_permissions(router: &MultiServiceRouter, resource_type: &str) -> Vec<Value> {
    let (_, answered) = ram(
        router,
        "/listpermissions",
        &json!({ "resourceType": resource_type }),
    )
    .await;
    answered
        .get("permissions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// That service's own read of one resource share, by the ARN it minted for it.
async fn get_resource_share(router: &MultiServiceRouter, arn: &str) -> (u16, Value) {
    let (status, answered) = ram(
        router,
        "/getresourceshares",
        &json!({ "resourceOwner": "SELF", "resourceShareArns": [arn] }),
    )
    .await;
    let share = answered
        .get("resourceShares")
        .and_then(Value::as_array)
        .and_then(|shares| shares.first())
        .cloned()
        .unwrap_or(Value::Null);
    (status, share)
}

/// Every attachment that service reports for one managed permission.
async fn list_permission_associations(router: &MultiServiceRouter, arn: &str) -> Vec<Value> {
    let (_, answered) = ram(
        router,
        "/listpermissionassociations",
        &json!({ "permissionArn": arn }),
    )
    .await;
    answered
        .get("permissions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The tags one reported share or permission carries, as the `(key, value)` pairs RAM's own
/// `TagList` reports.
fn reported_tags(reported: &Value) -> Vec<(String, String)> {
    reported
        .get("tags")
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter()
                .filter_map(|tag| {
                    Some((
                        tag.get("key").and_then(Value::as_str)?.to_string(),
                        tag.get("value")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Deploy `template` as `stack_name` under the stack's own tag, and answer the `DescribeStacks`
/// body of the COMPLETED stack, quoting the stack's own failure reasons when the create did not
/// complete.
async fn deployed(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    template: &str,
) -> String {
    submitted(router, case, stack_name, template).await;
    let reached = settled_stack_status(case, router, REGION, stack_name).await;
    assert_eq!(
        reached, "CREATE_COMPLETE",
        "case {case:?}: expected the create to complete, got {reached} with failure reasons {:?}",
        stack_event_reasons(router, REGION, stack_name).await
    );
    let (status, described) = describe_stack(router, stack_name).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with {described}"
    );
    described
}

/// Submit `template` as `stack_name`, carrying the stack's own tag, and answer the `CreateStack`
/// body: a type AWS publishes is ADMITTED, so this never sees the template-format refusal.
async fn submitted(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    template: &str,
) -> String {
    let (status, body) = create_stack(
        router,
        stack_name,
        template,
        &[
            member("Tags.member.1.Key", STACK_TAG_KEY),
            member("Tags.member.1.Value", stack_name),
        ],
    )
    .await;
    assert!(
        !body.contains(UNRECOGNIZED_TYPES),
        "case {case:?}: expected a type Amazon Web Services publishes to be recognised, got {body}"
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack — each of {SHARE}, {PERMISSION} and \
         {PERMISSION_ASSOCIATION} is a type a template may declare — got {status} with body {body}"
    );
    body
}

/// Read one output the stack published, or fail naming the body it was looked for in.
fn published(case: &str, described: &str, key: &str) -> String {
    output_value(described, key)
        .unwrap_or_else(|| panic!("case {case:?}: no {key} output in {described}"))
}

/// Whether `arn` has the form RAM builds a CUSTOMER MANAGED permission's ARN in: the Region the
/// permission was created in and `permission/<name>` as its resource path.
fn is_a_permission_arn(arn: &str, name: &str) -> bool {
    arn.starts_with("arn:")
        && arn.contains(&format!(":ram:{REGION}:"))
        && arn.ends_with(&format!(":permission/{name}"))
}

/// Whether `arn` has the form RAM builds a resource share's ARN in: the Region it lives in and
/// `resource-share/<id>` as its resource path, where the id is the one that service minted.
fn is_a_share_arn(arn: &str) -> bool {
    let Some((prefix, id)) = arn.rsplit_once(":resource-share/") else {
        return false;
    };
    prefix.starts_with("arn:")
        && prefix.contains(&format!(":ram:{REGION}:"))
        && !id.is_empty()
        && id
            .chars()
            .all(|held| held.is_ascii_hexdigit() || held == '-')
}

/// What one row declares and expects.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    /// The permission's declared name and the resource type it applies to.
    permission_name: &'static str,
    resource_type: &'static str,
    /// The `Action` element of the declared policy template, in the form this row states it.
    actions: Value,
    /// The share the row declares beside the permission, where it declares one.
    share: Option<ShareRow>,
    /// The types' own `Tags` the row declares, which every created resource must carry.
    tags: &'static [(&'static str, &'static str)],
}

/// The share half of one row.
struct ShareRow {
    name: &'static str,
    allow_external_principals: bool,
    /// Whether the row also declares the ATTACHMENT of the permission to the share.
    attach: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a managed permission on its own, several actions, the type's own tags declared",
            stack_name: "ram-permission-alone",
            permission_name: "sim2real-doc-read",
            resource_type: SSM_DOCUMENT,
            actions: json!(["ssm:DescribeDocument", "ssm:GetDocument"]),
            share: None,
            tags: &[("surface", "permission-only")],
        },
        Row {
            case: "a share, a managed permission and the attachment of one to the other",
            stack_name: "ram-share-permission-attached",
            permission_name: "sim2real-doc-share",
            resource_type: SSM_DOCUMENT,
            actions: json!(["ssm:DescribeDocument", "ssm:GetDocument"]),
            share: Some(ShareRow {
                name: "sim2real-doc-share",
                allow_external_principals: false,
                attach: true,
            }),
            tags: &[("surface", "share-and-permission")],
        },
        Row {
            case: "a permission of another resource type with one action, on a share open to \
                   external principals, no declared tags",
            stack_name: "ram-open-share-glue",
            permission_name: "sim2real-glue-read",
            resource_type: GLUE_DATABASE,
            actions: json!("glue:GetDatabase"),
            share: Some(ShareRow {
                name: "sim2real-glue-share",
                allow_external_principals: true,
                attach: true,
            }),
            tags: &[],
        },
    ]
}

/// The template one row declares, with every published return value read back as an output.
fn template_of(row: &Row) -> String {
    let mut resources = serde_json::Map::new();
    let mut outputs = serde_json::Map::new();
    let mut permission_properties = json!({
        "Name": row.permission_name,
        "ResourceType": row.resource_type,
        "PolicyTemplate": {"Effect": "Allow", "Action": row.actions},
    });
    if !row.tags.is_empty() {
        permission_properties["Tags"] = tag_list(row.tags);
    }
    resources.insert(
        "Permission".to_string(),
        json!({"Type": PERMISSION, "Properties": permission_properties}),
    );
    outputs.insert(
        "PermissionRef".to_string(),
        json!({"Value": {"Ref": "Permission"}}),
    );
    for (key, attribute) in [
        ("PermissionArn", "Arn"),
        ("PermissionVersion", "Version"),
        ("PermissionKind", "PermissionType"),
        ("PermissionDefault", "IsResourceTypeDefault"),
    ] {
        outputs.insert(
            key.to_string(),
            json!({"Value": {"Fn::GetAtt": ["Permission", attribute]}}),
        );
    }
    if let Some(share) = &row.share {
        let mut share_properties = json!({
            "Name": share.name,
            "AllowExternalPrincipals": share.allow_external_principals,
        });
        if !row.tags.is_empty() {
            share_properties["Tags"] = tag_list(row.tags);
        }
        resources.insert(
            "Share".to_string(),
            json!({"Type": SHARE, "Properties": share_properties}),
        );
        outputs.insert("ShareRef".to_string(), json!({"Value": {"Ref": "Share"}}));
        outputs.insert(
            "ShareArn".to_string(),
            json!({"Value": {"Fn::GetAtt": ["Share", "Arn"]}}),
        );
        if share.attach {
            resources.insert(
                "Attachment".to_string(),
                json!({
                    "Type": PERMISSION_ASSOCIATION,
                    "Properties": {
                        "ResourceShareArn": {"Ref": "Share"},
                        "PermissionArn": {"Fn::GetAtt": ["Permission", "Arn"]},
                    }
                }),
            );
        }
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": Value::Object(resources),
        "Outputs": Value::Object(outputs),
    })
    .to_string()
}

/// One declared tag set as the `[{Key, Value}]` list a type's `Tags` property is written as.
fn tag_list(tags: &[(&str, &str)]) -> Value {
    Value::Array(
        tags.iter()
            .map(|(key, value)| json!({"Key": key, "Value": value}))
            .collect(),
    )
}

/// Read the attachments of one permission until RAM reports the one for `share_arn` in force, or
/// answer what it last reported once the deadline passes: the status is one the CLOCK makes due,
/// so what is waited for is the CONDITION rather than a span of wall clock.
async fn attachment_in_force(
    router: &MultiServiceRouter,
    permission_arn: &str,
    share_arn: &str,
) -> Option<Value> {
    let deadline = tokio::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let rows = list_permission_associations(router, permission_arn).await;
        let found = rows.iter().find(|row| {
            row.get("resourceShareArn").and_then(Value::as_str) == Some(share_arn)
        });
        let settled = found
            .and_then(|row| row.get("status"))
            .and_then(Value::as_str)
            == Some(ASSOCIATED);
        if settled || tokio::time::Instant::now() >= deadline {
            return found.cloned();
        }
        tokio::time::sleep(SETTLE_POLL_INTERVAL).await;
    }
}

#[tokio::test]
async fn a_declared_resource_sharing_estate_is_created_in_resource_access_manager() {
    for row in rows() {
        let router = router();
        let case = row.case;
        let described = deployed(&router, case, row.stack_name, &template_of(&row)).await;

        // The handle the stack publishes is the one RAM minted, and the type's `Arn` attribute
        // agrees with it.
        let permission_ref = published(case, &described, "PermissionRef");
        let permission_arn = published(case, &described, "PermissionArn");
        assert_eq!(
            permission_ref, permission_arn,
            "case {case:?}: expected Ref and Fn::GetAtt Arn to be the one permission ARN, got \
             {permission_ref:?} and {permission_arn:?}"
        );
        assert!(
            is_a_permission_arn(&permission_arn, row.permission_name),
            "case {case:?}: expected the ARN form RAM builds for a managed permission, got \
             {permission_arn:?}"
        );

        // The permission really exists in the service that owns it, carrying the policy and the
        // resource type the template declared.
        let (status, permission) = get_permission(&router, &permission_arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected RAM to report the permission the stack created, got {status} \
             with {permission}"
        );
        assert_eq!(
            (
                permission.get("resourceType").and_then(Value::as_str),
                permission.get("permissionType").and_then(Value::as_str),
                permission.get("status").and_then(Value::as_str),
                permission.get("version").and_then(Value::as_str),
                permission.get("name").and_then(Value::as_str),
            ),
            (
                Some(row.resource_type),
                Some(CUSTOMER_MANAGED),
                Some(ATTACHABLE),
                Some(FIRST_VERSION),
                Some(row.permission_name),
            ),
            "case {case:?}: expected the declared permission as RAM reports one it minted, got \
             {permission}"
        );
        let stored_policy: Value = permission
            .get("permission")
            .and_then(Value::as_str)
            .map(|document| serde_json::from_str(document).unwrap_or(Value::Null))
            .unwrap_or(Value::Null);
        assert_eq!(
            stored_policy.get("Action"),
            Some(&row.actions),
            "case {case:?}: expected the declared policy template's actions, got {stored_policy}"
        );

        // The attributes the type publishes are the ones that service reported.
        assert_eq!(
            (
                published(case, &described, "PermissionVersion"),
                published(case, &described, "PermissionKind"),
                published(case, &described, "PermissionDefault"),
            ),
            (
                FIRST_VERSION.to_string(),
                CUSTOMER_MANAGED.to_string(),
                "false".to_string(),
            ),
            "case {case:?}: expected the version, the kind and the resource-type-default flag of \
             a freshly minted customer managed permission, got {described}"
        );

        // ...and that service's own listing reports it for its resource type.
        let listed = list_permissions(&router, row.resource_type).await;
        assert!(
            listed.iter().any(|entry| {
                entry.get("arn").and_then(Value::as_str) == Some(permission_arn.as_str())
                    && entry.get("status").and_then(Value::as_str) == Some(ATTACHABLE)
                    && entry.get("resourceType").and_then(Value::as_str)
                        == Some(row.resource_type)
                    && entry.get("permissionType").and_then(Value::as_str)
                        == Some(CUSTOMER_MANAGED)
            }),
            "case {case:?}: expected RAM to list the permission the stack created as \
             ({ATTACHABLE}, {:?}, {CUSTOMER_MANAGED}), got {listed:?}",
            row.resource_type
        );

        // The declaration's own tags reached the permission, beside the stack's own propagated
        // tag.
        for (key, value) in row.tags {
            assert!(
                reported_tags(&permission)
                    .iter()
                    .any(|(held, held_value)| held == key && held_value == value),
                "case {case:?}: expected the declared tag ({key}, {value}) on the permission, \
                 got {:?}",
                reported_tags(&permission)
            );
        }
        // ...and the stack's own tag reached it too, whether or not the declaration stated any
        // tags of its own: CloudFormation propagates a stack's tags to every resource it
        // creates.
        assert!(
            reported_tags(&permission)
                .iter()
                .any(|(key, value)| key == STACK_TAG_KEY && value == row.stack_name),
            "case {case:?}: expected the stack's own tag to be propagated to the permission, got \
             {:?}",
            reported_tags(&permission)
        );

        let Some(declared_share) = &row.share else {
            continue;
        };
        let share_ref = published(case, &described, "ShareRef");
        let share_arn = published(case, &described, "ShareArn");
        assert_eq!(
            share_ref, share_arn,
            "case {case:?}: expected Ref and Fn::GetAtt Arn to be the one share ARN, got \
             {share_ref:?} and {share_arn:?}"
        );
        assert!(
            is_a_share_arn(&share_arn),
            "case {case:?}: expected the ARN form RAM mints for a resource share, got \
             {share_arn:?}"
        );
        let (status, share) = get_resource_share(&router, &share_arn).await;
        assert_eq!(
            (
                status,
                share.get("name").and_then(Value::as_str),
                share.get("status").and_then(Value::as_str),
                share.get("allowExternalPrincipals").and_then(Value::as_bool),
            ),
            (
                200,
                Some(declared_share.name),
                Some(SHARE_ACTIVE),
                Some(declared_share.allow_external_principals),
            ),
            "case {case:?}: expected the declared share as RAM reports one it minted, got {share}"
        );

        if !declared_share.attach {
            continue;
        }
        let attachment = attachment_in_force(&router, &permission_arn, &share_arn).await;
        assert_eq!(
            attachment
                .as_ref()
                .and_then(|row| row.get("status"))
                .and_then(Value::as_str),
            Some(ASSOCIATED),
            "case {case:?}: expected RAM to report the permission attached to {share_arn:?}, got \
             {attachment:?}"
        );
    }
}

#[tokio::test]
async fn a_changed_declaration_reaches_the_share_and_the_permission() {
    let router = router();
    let case = "AllowExternalPrincipals flipped and the policy template re-declared";
    let stack_name = "ram-estate-updated";
    let template_of = |allow_external: bool, actions: Value| {
        json!({
            "Resources": {
                "Share": {
                    "Type": SHARE,
                    "Properties": {
                        "Name": "sim2real-updated-share",
                        "AllowExternalPrincipals": allow_external,
                    }
                },
                "Permission": {
                    "Type": PERMISSION,
                    "Properties": {
                        "Name": "sim2real-updated-permission",
                        "ResourceType": SSM_DOCUMENT,
                        "PolicyTemplate": {"Effect": "Allow", "Action": actions},
                    }
                }
            },
            "Outputs": {
                "ShareRef": {"Value": {"Ref": "Share"}},
                "PermissionRef": {"Value": {"Ref": "Permission"}}
            }
        })
        .to_string()
    };

    let described = deployed(
        &router,
        case,
        stack_name,
        &template_of(false, json!(["ssm:DescribeDocument"])),
    )
    .await;
    let share_arn = published(case, &described, "ShareRef");
    let permission_arn = published(case, &described, "PermissionRef");
    let (_, before) = get_resource_share(&router, &share_arn).await;
    let creation_time = before.get("creationTime").cloned();

    let (status, updated) = call(
        &router,
        "UpdateStack",
        &[
            member("StackName", stack_name),
            member(
                "TemplateBody",
                &template_of(true, json!(["ssm:DescribeDocument", "ssm:GetDocument"])),
            ),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from UpdateStack, got {status} with body {updated}"
    );
    let reached = settled_stack_status(case, &router, REGION, stack_name).await;
    assert_eq!(
        reached, "UPDATE_COMPLETE",
        "case {case:?}: expected the update to complete, got {reached} with failure reasons {:?}",
        stack_event_reasons(&router, REGION, stack_name).await
    );

    // The share keeps the identity RAM minted and the instant it recorded it at, and carries the
    // re-declared setting.
    let (_, described) = describe_stack(&router, stack_name).await;
    assert_eq!(
        output_value(&described, "ShareRef"),
        Some(share_arn.clone()),
        "case {case:?}: expected the share to keep the ARN RAM minted, got {described}"
    );
    let (_, after) = get_resource_share(&router, &share_arn).await;
    assert_eq!(
        (
            after.get("allowExternalPrincipals").and_then(Value::as_bool),
            after.get("creationTime").cloned(),
        ),
        (Some(true), creation_time),
        "case {case:?}: expected the re-declared setting on the one share RAM already held, got \
         {after}"
    );

    // The permission keeps its ARN and carries the re-declared policy as its new DEFAULT version.
    assert_eq!(
        output_value(&described, "PermissionRef"),
        Some(permission_arn.clone()),
        "case {case:?}: expected the permission to keep the ARN RAM built, got {described}"
    );
    let (_, permission) = get_permission(&router, &permission_arn).await;
    let stored_policy: Value = permission
        .get("permission")
        .and_then(Value::as_str)
        .map(|document| serde_json::from_str(document).unwrap_or(Value::Null))
        .unwrap_or(Value::Null);
    assert_eq!(
        (
            permission.get("version").and_then(Value::as_str),
            stored_policy.get("Action").cloned(),
        ),
        (
            Some("2"),
            Some(json!(["ssm:DescribeDocument", "ssm:GetDocument"])),
        ),
        "case {case:?}: expected the re-declared policy as the permission's new default version, \
         got {permission}"
    );
}

#[tokio::test]
async fn deleting_the_stack_deletes_the_share_and_the_permission_it_created() {
    let router = router();
    let case = "a share, a permission and their attachment deleted with their stack";
    let stack_name = "ram-estate-deleted";
    let template = json!({
        "Resources": {
            "Share": {
                "Type": SHARE,
                "Properties": {"Name": "sim2real-deleted-share"}
            },
            "Permission": {
                "Type": PERMISSION,
                "Properties": {
                    "Name": "sim2real-deleted-permission",
                    "ResourceType": SSM_DOCUMENT,
                    "PolicyTemplate": {"Effect": "Allow", "Action": ["ssm:GetDocument"]},
                }
            },
            "Attachment": {
                "Type": PERMISSION_ASSOCIATION,
                "Properties": {
                    "ResourceShareArn": {"Ref": "Share"},
                    "PermissionArn": {"Fn::GetAtt": ["Permission", "Arn"]},
                }
            }
        },
        "Outputs": {
            "ShareRef": {"Value": {"Ref": "Share"}},
            "PermissionRef": {"Value": {"Ref": "Permission"}}
        }
    })
    .to_string();

    let described = deployed(&router, case, stack_name, &template).await;
    let share_arn = published(case, &described, "ShareRef");
    let permission_arn = published(case, &described, "PermissionRef");
    attachment_in_force(&router, &permission_arn, &share_arn).await;

    let (status, deleted) = call(&router, "DeleteStack", &[member("StackName", stack_name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {deleted}"
    );

    // Both resources reach the tombstone RAM reports for one it has deleted — the status is one
    // the CLOCK makes due, so what is waited for is that CONDITION.
    let deadline = tokio::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let (_, share) = get_resource_share(&router, &share_arn).await;
        let (_, permission) = get_permission(&router, &permission_arn).await;
        let reported = (
            share
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            permission
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        );
        if reported == (DELETED.to_string(), DELETED.to_string()) {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!(
                "case {case:?}: expected RAM to report the share and the permission as {DELETED}, \
                 got {reported:?} with stack reasons {:?}",
                stack_event_reasons(&router, REGION, stack_name).await
            );
        }
        tokio::time::sleep(SETTLE_POLL_INTERVAL).await;
    }
}

#[tokio::test]
async fn a_resource_type_resource_access_manager_refuses_rolls_the_stack_back() {
    let router = router();
    let case = "a resource type no customer managed permission can be created for";
    let stack_name = "ram-permission-refused";
    let permission_name = "sim2real-refused-permission";
    let actions = json!(["ec2:DescribeManagedPrefixLists"]);
    let template = json!({
        "Resources": {
            "Permission": {
                "Type": PERMISSION,
                "Properties": {
                    "Name": permission_name,
                    "ResourceType": EC2_PREFIX_LIST,
                    "PolicyTemplate": {"Effect": "Allow", "Action": actions},
                }
            }
        },
        "Outputs": {"PermissionRef": {"Value": {"Ref": "Permission"}}}
    })
    .to_string();

    // What the OWNING service answers for exactly that create is what the failed resource has to
    // quote, so it is read from that service itself rather than written out here.
    let (status, refusal) = ram(
        &router,
        "/createpermission",
        &json!({
            "name": "sim2real-refused-directly",
            "resourceType": EC2_PREFIX_LIST,
            "policyTemplate": json!({"Effect": "Allow", "Action": actions}).to_string(),
        }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected RAM to refuse the resource type itself, got {status} with \
         {refusal}"
    );
    let sentence = refusal
        .get("message")
        .or_else(|| refusal.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: no message in {refusal}"))
        .to_string();

    submitted(&router, case, stack_name, &template).await;
    let reached = settled_stack_status(case, &router, REGION, stack_name).await;
    assert_eq!(
        reached, "ROLLBACK_COMPLETE",
        "case {case:?}: expected the failed create to be rolled back rather than publish an \
         identity RAM never minted, got {reached} with failure reasons {:?}",
        stack_event_reasons(&router, REGION, stack_name).await
    );
    let (_, described) = describe_stack(&router, stack_name).await;
    assert_eq!(
        output_value(&described, "PermissionRef"),
        None,
        "case {case:?}: expected no output for a resource nothing created, got {described}"
    );

    // The failure is the OWNING service's own refusal, on the resource that failed, inside the
    // envelope a resource provider reports one in — and never a refusal of the template.
    let (_, events) = call(
        &router,
        "DescribeStackEvents",
        &[member("StackName", stack_name)],
    )
    .await;
    assert!(
        !events.contains(UNRECOGNIZED_TYPES) && !events.contains("VALIDATION_ERROR"),
        "case {case:?}: expected no template-format error for a type AWS publishes, got {events}"
    );
    let reasons = stack_event_reasons(&router, REGION, stack_name).await;
    let expected_envelope = "(Service: Ram, Status Code: 400,";
    let expected_suffix = "HandlerErrorCode: InvalidRequest";
    assert!(
        reasons.iter().any(|reason| reason.contains(&sentence)
            && reason.contains(expected_envelope)
            && reason.contains("SDK Attempt Count:")
            && reason.contains(expected_suffix)),
        "case {case:?}: expected a failure reason carrying {sentence:?}, {expected_envelope:?} \
         and {expected_suffix:?}, got {reasons:?}"
    );

    // And nothing was left behind: RAM holds no permission of the declared name.
    let listed = list_permissions(&router, EC2_PREFIX_LIST).await;
    assert!(
        listed
            .iter()
            .all(|entry| entry.get("name").and_then(Value::as_str) != Some(permission_name)),
        "case {case:?}: expected RAM to hold no permission named {permission_name:?}, got \
         {listed:?}"
    );
}
