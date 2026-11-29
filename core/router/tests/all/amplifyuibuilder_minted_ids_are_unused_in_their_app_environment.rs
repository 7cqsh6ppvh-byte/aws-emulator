// SPDX-License-Identifier: CC0-1.0

//! The id every Amplify UI Builder create mints, over every kind the service mints one for.
//!
//! The RULE: a resource this service mints an id for is given a version 4 UUID that no
//! record of its kind already holds in the (`appId`, `environmentName`) addressed, so the
//! id reads the resource back in the app environment that minted it and no two live records
//! of one kind in one app environment share an id.
//!
//! The rows span what the rule generalises over: the resource KIND minted (components,
//! forms, themes and codegen jobs — every kind whose create mints an id), the COUNT of
//! resources minted into one app environment, and the app environment minted into (both
//! halves of the key), since the uniqueness the rule states is per app environment while
//! the layout is the same everywhere. Each assertion goes through the router, so a row
//! exercises routing, deserialization, the handler, the persisted state and serialization —
//! the same path a client takes.
//!
//! The suite lives here rather than in the service crate because that crate's single
//! integration-test target is a hand-declared `tests/all.rs`, which a fix may not edit; the
//! router's target picks a new suite up with no declaration, and the service answers here
//! exactly as it does in its own crate — it is registered on one engine the way
//! `core/router/src/lib.rs` registers it.

use std::collections::BTreeSet;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request here is signed for.
const REGION: &str = "eu-west-1";

/// How many resources of one kind each row mints into one app environment: more than one,
/// so the uniqueness the rule states is exercised rather than assumed, and small, so the
/// suite stays quick.
const MINTS_PER_SCOPE: usize = 3;

/// One emulator: a router carrying this service over one shared engine, as
/// `core/router/src/lib.rs` mounts it.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_amplifyuibuilder_amplifyuibuilder::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names this service, which is what
/// routes the request. The signature is never checked: request authentication is off.
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/amplifyuibuilder/\
         aws4_request, SignedHeaders=host, Signature=0000000000000000000000000000000000000000"
    )
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The resource id the answer carries, or the empty string. Every create and read of
    /// this service binds its entity to `@httpPayload`, so the body IS the resource.
    fn id(&self) -> String {
        self.body["id"].as_str().unwrap_or_default().to_string()
    }
}

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("amplifyuibuilder.{REGION}.amazonaws.com"))
        .header("authorization", authorization());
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
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// A resource kind whose create mints an id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Component,
    Form,
    Theme,
    CodegenJob,
}

impl Kind {
    /// Every kind this service mints an id for, from `smithy_query(query="digest")`: the
    /// four creates `CreateComponent`, `CreateForm`, `CreateTheme` and `StartCodegenJob`.
    const ALL: [Self; 4] = [Self::Component, Self::Form, Self::Theme, Self::CodegenJob];

    /// The collection element of this kind's REST URIs
    /// (`/app/{appId}/environment/{environmentName}/<collection>`).
    fn collection(self) -> &'static str {
        match self {
            Self::Component => "components",
            Self::Form => "forms",
            Self::Theme => "themes",
            Self::CodegenJob => "codegen-jobs",
        }
    }

    /// A create payload carrying only the members this kind's create data requires. A
    /// codegen job is started rather than named, so `name` is ignored for it.
    fn create_payload(self, name: &str) -> Value {
        match self {
            Self::Component => json!({
                "name": name,
                "componentType": "View",
                "properties": {},
                "variants": [],
                "overrides": {},
                "bindingProperties": {},
            }),
            Self::Form => json!({
                "name": name,
                "formActionType": "create",
                "dataType": {"dataSourceType": "DataStore", "dataTypeName": "Post"},
                "fields": {},
                "style": {},
                "sectionalElements": {},
                "schemaVersion": "1.0",
            }),
            Self::Theme => json!({
                "name": name,
                "values": [{"key": "tokens.colors.brand", "value": {"value": "#047d95"}}],
            }),
            Self::CodegenJob => json!({"renderConfig": {"react": {}}}),
        }
    }
}

/// `Component$id`, `Form$id`, `Theme$id` and `CodegenJob$id` all target the model's `Uuid`
/// shape. Checked here against the textual form of a version 4 UUID rather than through the
/// crate's own minting code, so an id that is not a UUID cannot make this suite pass.
fn is_uuid_v4(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (index, byte) in bytes.iter().enumerate() {
        let ok = match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase(),
        };
        if !ok {
            return false;
        }
    }
    // Version nibble, then the variant nibble the RFC pins to one of 8, 9, a, b.
    bytes[14] == b'4' && matches!(bytes[19], b'8' | b'9' | b'a' | b'b')
}

fn collection_uri(kind: Kind, app_id: &str, environment: &str) -> String {
    format!(
        "/app/{app_id}/environment/{environment}/{}",
        kind.collection()
    )
}

fn member_uri(kind: Kind, app_id: &str, environment: &str, id: &str) -> String {
    format!("{}/{id}", collection_uri(kind, app_id, environment))
}

/// The app environments a row mints into: both halves of the (appId, environmentName) key
/// differ between them, so neither half alone separates the scopes.
fn scopes() -> [(&'static str, &'static str); 3] {
    [
        ("d1234abcd", "staging"),
        ("d1234abcd", "production"),
        ("d0mf86cg35xrtv", "staging"),
    ]
}

/// Every create of this service mints a version 4 UUID that is unused in the app
/// environment it is minted into: the ids of one kind and scope are distinct, every one of
/// them reads its own resource back there, and the ids stay distinct across the kinds and
/// the scopes that share the store.
#[tokio::test]
async fn every_create_mints_an_unused_version_4_uuid_in_its_app_environment() {
    let router = emulator();
    let mut everything: BTreeSet<String> = BTreeSet::new();

    for kind in Kind::ALL {
        for (app_id, environment) in scopes() {
            let mut in_scope: Vec<String> = Vec::new();

            for index in 0..MINTS_PER_SCOPE {
                let name = format!("Minted{index}");
                let case = format!("{kind:?} {index} in {app_id}/{environment}");

                let created = call(
                    &router,
                    "POST",
                    &collection_uri(kind, app_id, environment),
                    Some(kind.create_payload(&name)),
                )
                .await;
                assert_eq!(
                    created.status, 200,
                    "case {case:?}: the create must succeed, got {} with {:?}",
                    created.status, created.body
                );

                let id = created.id();
                assert!(
                    is_uuid_v4(&id),
                    "case {case:?}: expected a version 4 UUID id, got {id:?}"
                );
                assert!(
                    !in_scope.contains(&id),
                    "case {case:?}: {id:?} is already held by a record of this kind in that \
                     app environment, which the minted ids must avoid: {in_scope:?}"
                );
                assert!(
                    everything.insert(id.clone()),
                    "case {case:?}: {id:?} was already minted elsewhere in this store, but one \
                     counter feeds every kind, so no two resources share an id"
                );
                in_scope.push(id);
            }

            // Every minted id addresses its own resource in the scope that minted it, so
            // the ids were not merely distinct but each stored on the record it names.
            for (index, id) in in_scope.iter().enumerate() {
                let case = format!("{kind:?} {index} in {app_id}/{environment}");
                let uri = member_uri(kind, app_id, environment, id);
                let read = call(&router, "GET", &uri, None).await;
                assert_eq!(
                    read.status, 200,
                    "case {case:?}: {id:?} must read back in the app environment that minted \
                     it, got {} with {:?}",
                    read.status, read.body
                );
                assert_eq!(
                    read.id(),
                    *id,
                    "case {case:?}: the read must report {id:?}, got {:?}",
                    read.id()
                );
            }
        }
    }

    assert_eq!(
        everything.len(),
        Kind::ALL.len() * scopes().len() * MINTS_PER_SCOPE,
        "case the mint census: every create of every kind in every scope must have minted an \
         id of its own, got {everything:?}"
    );
}
