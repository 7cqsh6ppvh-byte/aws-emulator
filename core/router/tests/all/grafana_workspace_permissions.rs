// SPDX-License-Identifier: CC0-1.0

//! A workspace's Grafana permissions on the ASSEMBLED emulator — every service mounted on
//! one engine, as `aws_emulator_router::build_router` assembles the one the binary serves.
//!
//! RULE: the permission records a workspace holds are reached through the router that
//! claims a request by its credential scope and endpoint host, so `UpdatePermissions` and
//! `ListPermissions` are served there exactly as they are when this service is mounted
//! alone: a role granted to an IAM Identity Center identity is what the listing reports
//! back, and a `workspaceId` naming no workspace is refused with the modelled
//! `ResourceNotFoundException`.
//!
//! The tables behind that rule — every role, both identity kinds, every form of id, the
//! filters, the page sizes and the bound — are this service's own, in
//! `services/service-com-amazonaws-grafana-awsgrafanacontrolplane/tests/all/state_roundtrip/permissions.rs`.
//! What this suite adds is the assembled surface: the same two operations reached through
//! the router the emulator really serves, where one signing name among many has to claim
//! the request.

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The endpoint host every request here names; its first label is the route key the
/// grafana service claims among every other mounted service.
const HOST: &str = "grafana.eu-west-1.amazonaws.com";

/// A SigV4 credential scope naming this service, so the request is claimed by its
/// credential as well as by its host.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/grafana/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The emulator as it is ASSEMBLED: every service on one engine.
fn assembled_emulator() -> MultiServiceRouter {
    let mut router = aws_emulator_router::build_router(aws_emulator_router::new_engine());
    // This suite exercises the assembled surface, not SigV4: the requests are not signed.
    router.set_request_authentication(false);
    router
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    fn error_code(&self) -> &str {
        self.body["__type"].as_str().unwrap_or_default()
    }

    /// The `(userType, id, role)` triples a `ListPermissions` answer reports.
    fn entries(&self) -> Vec<(String, String, String)> {
        self.body["permissions"]
            .as_array()
            .map(|entries| {
                entries
                    .iter()
                    .map(|entry| {
                        (
                            entry["user"]["type"].as_str().unwrap_or_default().to_string(),
                            entry["user"]["id"].as_str().unwrap_or_default().to_string(),
                            entry["role"].as_str().unwrap_or_default().to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

async fn call(router: &MultiServiceRouter, method: &str, path: &str, body: Option<Value>) -> Answer {
    let payload = body
        .map(|document| serde_json::to_vec(&document).expect("serialize the request body"))
        .unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(format!("https://{HOST}{path}"))
        .header("host", HOST)
        .header("authorization", SIGNED_FOR_EU_WEST_1);
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {path} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// RULE: on the assembled emulator, a role granted through `UpdatePermissions` is what
/// `ListPermissions` reports back for that workspace.
///
/// The rows differ along the identity kind and the role, so the surface is pinned for both
/// values of `UserType` rather than for one.
#[tokio::test]
async fn the_permissions_surface_is_served_on_the_assembled_router() {
    let router = assembled_emulator();
    let created = call(
        &router,
        "POST",
        "/workspaces",
        Some(json!({
            "accountAccessType": "CURRENT_ACCOUNT",
            "permissionType": "SERVICE_MANAGED",
            "authenticationProviders": ["AWS_SSO"],
        })),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "the assembled router must serve CreateWorkspace, got {} with {:?}",
        created.status, created.body
    );
    let workspace_id = created.body["workspace"]["id"]
        .as_str()
        .expect("CreateWorkspace answers an id")
        .to_string();

    // (case, userType, id, role)
    let rows: [(&str, &str, &str, &str); 2] = [
        ("a user", "SSO_USER", "6f7e8d9c-0a1b-4c2d-3e4f-5a6b7c8d9e0f", "ADMIN"),
        ("a group", "SSO_GROUP", "1a2b3c4d-5e6f-4071-8293-a4b5c6d7e8f9", "EDITOR"),
    ];
    for (case, user_type, id, role) in rows {
        let applied = call(
            &router,
            "PATCH",
            &format!("/workspaces/{workspace_id}/permissions"),
            Some(json!({
                "updateInstructionBatch": [{
                    "action": "ADD",
                    "role": role,
                    "users": [{"id": id, "type": user_type}],
                }],
            })),
        )
        .await;
        assert_eq!(
            applied.status, 200,
            "case {case:?}: UpdatePermissions expected HTTP 200, got {} with {:?}",
            applied.status, applied.body
        );
    }

    let listed = call(
        &router,
        "GET",
        &format!("/workspaces/{workspace_id}/permissions"),
        None,
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "ListPermissions expected HTTP 200, got {} with {:?}",
        listed.status, listed.body
    );
    let reported = listed.entries();
    assert_eq!(
        reported.len(),
        rows.len(),
        "the listing reports one entry per granted identity, got {reported:?}"
    );
    for (case, user_type, id, role) in rows {
        assert!(
            reported.contains(&(user_type.to_string(), id.to_string(), role.to_string())),
            "case {case:?}: expected ({user_type}, {id}, {role}) in the listing, got {reported:?}"
        );
    }
}

/// RULE: on the assembled emulator, a `workspaceId` naming no workspace is refused with
/// the modelled `ResourceNotFoundException` — the grafana service's own answer, not another
/// mounted service's envelope and not the router's unknown-service refusal.
#[tokio::test]
async fn an_unknown_workspace_is_refused_by_the_grafana_service() {
    let router = assembled_emulator();
    let unknown = "g-00112233aa";

    // (case, method, body) — the reporting operation and the mutating one.
    let rows: [(&str, &str, Option<Value>); 2] = [
        ("ListPermissions", "GET", None),
        (
            "UpdatePermissions",
            "PATCH",
            Some(json!({
                "updateInstructionBatch": [{
                    "action": "ADD",
                    "role": "ADMIN",
                    "users": [{"id": "0a1b2c3d-4e5f-4061-8273-849506a7b8c9", "type": "SSO_USER"}],
                }],
            })),
        ),
    ];
    for (case, method, body) in rows {
        let answer = call(
            &router,
            method,
            &format!("/workspaces/{unknown}/permissions"),
            body,
        )
        .await;
        assert_eq!(
            answer.status, 404,
            "case {case:?}: expected HTTP 404, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {:?}",
            answer.body
        );
        assert_eq!(
            answer.body["resourceId"].as_str().unwrap_or_default(),
            unknown,
            "case {case:?}: the refusal names the workspace the request addressed, got {:?}",
            answer.body
        );
        assert_eq!(
            answer.body["resourceType"].as_str().unwrap_or_default(),
            "Workspace",
            "case {case:?}: the refusal is about a workspace, got {:?}",
            answer.body
        );
    }
}
