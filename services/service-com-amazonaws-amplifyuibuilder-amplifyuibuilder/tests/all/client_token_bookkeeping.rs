// SPDX-License-Identifier: CC0-1.0

//! The ONE `clientToken` rule of this service, driven end to end over HTTP through a
//! create of EVERY stored kind that carries such a token.
//!
//! `clientToken` is an `@idempotencyToken` on `CreateComponent`, `CreateForm`,
//! `CreateTheme` and `StartCodegenJob` alike (`smithy_query(query="operation",
//! operation="CreateComponent,CreateForm,CreateTheme,StartCodegenJob")` — bound
//! `@httpQuery("clientToken")` on each), and the store writes the same bookkeeping for all
//! four:
//!
//! 1. A token names the record it created, scoped to the (appId, environmentName) the
//!    create addressed: repeating that create with the same token reports the first record
//!    and mints no second one.
//! 2. The scope is part of the key: the same token used against another app or another
//!    backend environment creates that app environment's own record.
//! 3. Distinct tokens name distinct records, and the maps are per kind: one token value
//!    used across the four kinds names one record of each.
//! 4. The mapping is released with the record: once the record a token named is deleted,
//!    that token mints a NEW record — and deleting one record releases only its own
//!    token, not a sibling's.
//!
//! Each case goes through the router, so it exercises routing, deserialization, the
//! handler, the persisted state and serialization — the same path a client takes. Each
//! suite in this crate carries its own request harness (see `form_lifecycle.rs`), so this
//! one does too.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_amplifyuibuilder_amplifyuibuilder::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service: it is what routes a request to the
/// amplifyuibuilder service.
const SIGNED_FOR_AMPLIFYUIBUILDER: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/amplifyuibuilder/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The app environment a case addresses unless it is about addressing another one. The
/// app id is spelled for `AppId`'s `^d[a-z0-9]+$` pattern, which `StartCodegenJob`
/// constrains its `appId` by.
const APP_ID: &str = "d1234abcd";
const ENVIRONMENT: &str = "staging";

/// Another app, and another backend environment of the FIRST app: the two ways a create
/// can address an app environment other than the one above.
const OTHER_APP_ID: &str = "d9999zzzz";
const OTHER_ENVIRONMENT: &str = "production";

/// A stored kind of this service whose create carries a `clientToken`: the four kinds the
/// store keeps such a map for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Component,
    Form,
    Theme,
    CodegenJob,
}

impl Kind {
    /// Every kind whose create is modelled with an `@idempotencyToken`, from
    /// `smithy_query(query="digest")`: the component, form and theme creates and the
    /// codegen-job start.
    const ALL: [Self; 4] = [Self::Component, Self::Form, Self::Theme, Self::CodegenJob];

    /// The collection segment of the kind's URIs, as the model's `@http` uri spells it.
    fn collection(self) -> &'static str {
        match self {
            Self::Component => "components",
            Self::Form => "forms",
            Self::Theme => "themes",
            Self::CodegenJob => "codegen-jobs",
        }
    }

    /// Whether this service models a DELETE of the kind: `DeleteComponent`, `DeleteForm`
    /// and `DeleteTheme` exist, and no operation deletes a codegen job, so the release
    /// side of the rule is observable on the first three.
    fn deletable(self) -> bool {
        !matches!(self, Self::CodegenJob)
    }

    /// A create payload the kind's create accepts: every member its `...ToCreate` shape
    /// requires, and nothing a case is not about. A codegen job carries no name.
    fn payload(self, name: &str) -> Value {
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
            Self::Theme => json!({"name": name, "values": []}),
            Self::CodegenJob => json!({"renderConfig": {"react": {}}}),
        }
    }
}

/// One emulator: a router carrying only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The record id the answer carries, or the empty string. Every create and every read
    /// of these kinds binds its record to `@httpPayload`, so the body IS the record.
    fn id(&self) -> String {
        self.body["id"].as_str().unwrap_or_default().to_string()
    }
}

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "amplifyuibuilder.eu-west-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_AMPLIFYUIBUILDER);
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

fn collection_uri(kind: Kind, app_id: &str, environment: &str) -> String {
    format!(
        "/app/{app_id}/environment/{environment}/{}",
        kind.collection()
    )
}

fn record_uri(kind: Kind, app_id: &str, environment: &str, id: &str) -> String {
    format!("{}/{id}", collection_uri(kind, app_id, environment))
}

/// Create (or start) one record of `kind`, carrying `token` as the `clientToken` query
/// parameter when the case names one.
async fn create(
    router: &MultiServiceRouter,
    kind: Kind,
    app_id: &str,
    environment: &str,
    name: &str,
    token: Option<&str>,
) -> Answer {
    let uri = match token {
        Some(token) => format!(
            "{}?clientToken={token}",
            collection_uri(kind, app_id, environment)
        ),
        None => collection_uri(kind, app_id, environment),
    };
    call(router, "POST", &uri, Some(kind.payload(name))).await
}

/// Create one record and assert the create succeeded, reporting the id it minted.
async fn create_ok(
    router: &MultiServiceRouter,
    case: &str,
    kind: Kind,
    app_id: &str,
    environment: &str,
    name: &str,
    token: Option<&str>,
) -> String {
    let answer = create(router, kind, app_id, environment, name, token).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: a create of {kind:?} under {app_id:?}/{environment:?} must answer \
         HTTP 200, got {} with {:?}",
        answer.status, answer.body
    );
    let id = answer.id();
    assert!(
        !id.is_empty(),
        "case {case:?}: a create of {kind:?} must report the id it minted, got {:?}",
        answer.body
    );
    id
}

async fn read(
    router: &MultiServiceRouter,
    kind: Kind,
    app_id: &str,
    environment: &str,
    id: &str,
) -> Answer {
    call(
        router,
        "GET",
        &record_uri(kind, app_id, environment, id),
        None,
    )
    .await
}

async fn delete(
    router: &MultiServiceRouter,
    kind: Kind,
    app_id: &str,
    environment: &str,
    id: &str,
) -> Answer {
    call(
        router,
        "DELETE",
        &record_uri(kind, app_id, environment, id),
        None,
    )
    .await
}

/// The ids one app environment holds of `kind`, read off the kind's list.
async fn listed_ids(
    router: &MultiServiceRouter,
    kind: Kind,
    app_id: &str,
    environment: &str,
) -> Vec<String> {
    let answer = call(
        router,
        "GET",
        &collection_uri(kind, app_id, environment),
        None,
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "a list of {kind:?} under {app_id:?}/{environment:?} must answer HTTP 200, got {} \
         with {:?}",
        answer.status, answer.body
    );
    answer.body["entities"]
        .as_array()
        .map(|entities| {
            entities
                .iter()
                .map(|entity| entity["id"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// Assert the record `id` names reads back in the app environment the create addressed.
async fn assert_reads_back(
    router: &MultiServiceRouter,
    case: &str,
    kind: Kind,
    app_id: &str,
    environment: &str,
    id: &str,
) {
    let answer = read(router, kind, app_id, environment, id).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the {kind:?} {id:?} must read back under \
         {app_id:?}/{environment:?}, got {} with {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.id(),
        id,
        "case {case:?}: the read of {kind:?} must report the id addressed, got {:?}",
        answer.body
    );
}

/// Rule 1: a repeated create carrying one token reports the record that token first
/// created and mints no second one — on every kind, for token spellings that differ in
/// length and in character class, and for retry counts that differ.
#[tokio::test]
async fn a_repeated_create_with_one_token_names_one_record_of_every_kind() {
    // Rows differ in the token's spelling and in how often the create is retried.
    let tokens: Vec<(&str, String, usize)> = vec![
        ("a plain token, retried once", "token-a".to_string(), 2),
        ("the same token, retried four times", "token-b".to_string(), 4),
        ("a one-character token", "x".to_string(), 3),
        ("a 64-character token", "t".repeat(64), 2),
        ("a token of punctuation only", "~!-_.".to_string(), 2),
    ];

    for kind in Kind::ALL {
        let router = emulator();
        let mut minted: Vec<String> = Vec::new();
        for (row, (case, token, attempts)) in tokens.iter().enumerate() {
            let case = format!("{kind:?}: {case}");
            // A name identifies a record of its kind within its app environment, so each
            // row carries its own; the retries within a row replay the token.
            let name = format!("Replayed{row}");
            let mut ids: Vec<String> = Vec::new();
            for attempt in 0..*attempts {
                let attempted = format!("{case} (attempt {attempt})");
                ids.push(
                    create_ok(
                        &router,
                        &attempted,
                        kind,
                        APP_ID,
                        ENVIRONMENT,
                        &name,
                        Some(token),
                    )
                    .await,
                );
            }
            assert!(
                ids.windows(2).all(|pair| pair[0] == pair[1]),
                "case {case:?}: every create carrying one token must report one record, \
                 got {ids:?}"
            );
            assert_reads_back(&router, &case, kind, APP_ID, ENVIRONMENT, &ids[0]).await;
            minted.push(ids[0].clone());
        }

        let listed = listed_ids(&router, kind, APP_ID, ENVIRONMENT).await;
        assert_eq!(
            listed.len(),
            minted.len(),
            "case {kind:?}: the store must hold one record per token, not one per \
             attempt: minted {minted:?}, listed {listed:?}"
        );
        for id in &minted {
            assert!(
                listed.contains(id),
                "case {kind:?}: the record {id:?} a token named must be listed, got \
                 {listed:?}"
            );
        }
    }
}

/// Rule 2: the token key carries the app environment, so one token used against another
/// app, or another backend environment of the same app, creates that app environment's
/// own record rather than reporting one the request does not address.
#[tokio::test]
async fn one_token_in_another_app_environment_names_another_record() {
    // Rows differ in HOW the second create addresses a different app environment.
    let scopes: [(&str, &str, &str); 2] = [
        ("another app", OTHER_APP_ID, ENVIRONMENT),
        ("another backend environment", APP_ID, OTHER_ENVIRONMENT),
    ];

    for kind in Kind::ALL {
        for (scope, app_id, environment) in scopes {
            let case = format!("{kind:?}: one token in {scope}");
            let router = emulator();
            let token = "shared-across-scopes";
            let first =
                create_ok(&router, &case, kind, APP_ID, ENVIRONMENT, "Scoped", Some(token)).await;
            let second =
                create_ok(&router, &case, kind, app_id, environment, "Scoped", Some(token)).await;
            assert_ne!(
                first, second,
                "case {case:?}: a token is scoped to the app environment it was used in, \
                 so the second create must mint its own record, got {second:?}"
            );
            assert_reads_back(&router, &case, kind, APP_ID, ENVIRONMENT, &first).await;
            assert_reads_back(&router, &case, kind, app_id, environment, &second).await;

            // Neither record is reported under the other's app environment.
            let listed = listed_ids(&router, kind, app_id, environment).await;
            assert_eq!(
                listed,
                vec![second.clone()],
                "case {case:?}: {app_id:?}/{environment:?} must hold only its own record \
                 {second:?}, got {listed:?}"
            );
        }
    }
}

/// Rule 3: distinct tokens name distinct records, and the token maps are per kind — one
/// token value used for a component, a form, a theme and a codegen job of the same app
/// environment names one record of each.
#[tokio::test]
async fn distinct_tokens_and_distinct_kinds_name_distinct_records() {
    let router = emulator();
    let shared = "one-token-every-kind";
    let mut across_kinds: Vec<(Kind, String)> = Vec::new();

    for kind in Kind::ALL {
        let case = format!("{kind:?}: two tokens");
        let first = create_ok(
            &router,
            &case,
            kind,
            APP_ID,
            ENVIRONMENT,
            "FirstToken",
            Some("token-one"),
        )
        .await;
        let second = create_ok(
            &router,
            &case,
            kind,
            APP_ID,
            ENVIRONMENT,
            "SecondToken",
            Some("token-two"),
        )
        .await;
        assert_ne!(
            first, second,
            "case {case:?}: two different tokens must name two different records"
        );

        let case = format!("{kind:?}: the token shared with every other kind");
        let shared_id = create_ok(
            &router,
            &case,
            kind,
            APP_ID,
            ENVIRONMENT,
            "SharedToken",
            Some(shared),
        )
        .await;
        assert_reads_back(&router, &case, kind, APP_ID, ENVIRONMENT, &shared_id).await;
        across_kinds.push((kind, shared_id));
    }

    for (index, (kind, id)) in across_kinds.iter().enumerate() {
        for (other_kind, other_id) in &across_kinds[index + 1..] {
            assert_ne!(
                id, other_id,
                "case {kind:?} vs {other_kind:?}: one token value names one record of \
                 each kind, so the two ids must differ"
            );
        }
    }
}

/// Rule 4: the mapping is released with the record. Once the record a token named is
/// deleted, that token mints a NEW record; a sibling's token, whose record survives, is
/// released by nothing.
#[tokio::test]
async fn deleting_a_record_releases_only_its_own_token() {
    for kind in Kind::ALL.into_iter().filter(|kind| kind.deletable()) {
        let case = format!("{kind:?}: a delete releases its own token");
        let router = emulator();

        let deleted = create_ok(
            &router,
            &case,
            kind,
            APP_ID,
            ENVIRONMENT,
            "Released",
            Some("token-released"),
        )
        .await;
        let kept = create_ok(
            &router,
            &case,
            kind,
            APP_ID,
            ENVIRONMENT,
            "Kept",
            Some("token-kept"),
        )
        .await;

        let answer = delete(&router, kind, APP_ID, ENVIRONMENT, &deleted).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: the delete of {deleted:?} must answer HTTP 200, got {} with \
             {:?}",
            answer.status, answer.body
        );

        let minted = create_ok(
            &router,
            &case,
            kind,
            APP_ID,
            ENVIRONMENT,
            "Released",
            Some("token-released"),
        )
        .await;
        assert_ne!(
            minted, deleted,
            "case {case:?}: the token of a deleted record is released with it, so using \
             it again must mint a new record rather than report {deleted:?}"
        );
        assert_reads_back(&router, &case, kind, APP_ID, ENVIRONMENT, &minted).await;

        let replayed = create_ok(
            &router,
            &case,
            kind,
            APP_ID,
            ENVIRONMENT,
            "Kept",
            Some("token-kept"),
        )
        .await;
        assert_eq!(
            replayed, kept,
            "case {case:?}: a delete releases only the token of the record it removed, so \
             the surviving record's token must still name {kept:?}"
        );

        let listed = listed_ids(&router, kind, APP_ID, ENVIRONMENT).await;
        assert_eq!(
            listed.len(),
            2,
            "case {case:?}: the store must hold the surviving record and the re-minted \
             one, got {listed:?}"
        );
        assert!(
            !listed.contains(&deleted),
            "case {case:?}: the deleted record {deleted:?} must not be listed, got \
             {listed:?}"
        );
    }
}
