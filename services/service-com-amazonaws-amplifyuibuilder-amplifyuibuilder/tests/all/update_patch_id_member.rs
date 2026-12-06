// SPDX-License-Identifier: CC0-1.0

//! The `id` an update's patch payload may carry, end to end over HTTP.
//!
//! The rule under test: where an update's patch shape declares an `id` member, that member
//! names the SAME resource the operation's `@httpLabel` `id` names — so a payload id that
//! disagrees with the label is a contradictory request, refused with
//! `InvalidParameterException` (HTTP 400) before any member of that patch is merged, and a
//! payload id that agrees is accepted and renumbers nothing. The stored id therefore never
//! moves, and not because the member is absent from the patch: it is the cross-check that
//! holds it still. A patch shape that declares no `id` member is the other case: an `id` in
//! that payload is a member the shape does not declare, so it is ignored, the rest of the
//! patch is merged, and the stored id does not move there either.
//!
//! Which patch shapes declare the member comes from the model, not from this crate:
//! `smithy_query(query="shape",shape="UpdateThemeData,UpdateComponentData,UpdateFormData")`
//! reports `UpdateThemeData$id` and `UpdateComponentData$id` targeting `Uuid` ("The unique
//! ID of the theme/component to update") and `UpdateFormData` declaring no `id` at all.
//!
//! Every assertion here goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization. Each suite in this
//! crate carries its own request harness, so this one does too.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_amplifyuibuilder_amplifyuibuilder::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service: it is what routes a request here.
const SIGNED_FOR_AMPLIFYUIBUILDER: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/amplifyuibuilder/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The app and backend environment the cases address, and a second one a sibling resource
/// is created in so a row can carry an id that exists but elsewhere.
const APP_ID: &str = "d1234abcd";
const ENVIRONMENT: &str = "staging";
const OTHER_ENVIRONMENT: &str = "prod";

/// A well-formed `Uuid` nothing created.
const NEVER_CREATED_ID: &str = "11111111-2222-4333-8444-555555555555";

/// The response header restJson1 resolves an error shape from. This service names no
/// exception on the wire, so a refusal must carry neither it nor a body discriminator.
const ERROR_TYPE_HEADER: &str = "x-amzn-errortype";

/// One of the three entity kinds this service updates with a patch payload.
struct Kind {
    /// The update operation, for the case label.
    operation: &'static str,
    /// The collection segment of the resource path.
    collection: &'static str,
    /// How the input member carrying the patch is spelled, as a refusal naming the
    /// offending member spells it.
    payload: &'static str,
    /// Whether this kind's patch shape declares an `id` member (see the module doc for the
    /// `smithy_query` that reports it).
    declares_id: bool,
}

const KINDS: [Kind; 3] = [
    Kind {
        operation: "UpdateTheme",
        collection: "themes",
        payload: "updatedTheme",
        declares_id: true,
    },
    Kind {
        operation: "UpdateComponent",
        collection: "components",
        payload: "updatedComponent",
        declares_id: true,
    },
    Kind {
        operation: "UpdateForm",
        collection: "forms",
        payload: "updatedForm",
        declares_id: false,
    },
];

/// One emulator: a router carrying only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What the emulator answered: the HTTP status, the JSON body and the error-type header.
struct Answer {
    status: u16,
    body: Value,
    error_type_header: Option<String>,
}

impl Answer {
    /// The resource id the answer carries, or the empty string.
    fn id(&self) -> String {
        self.body["id"].as_str().unwrap_or_default().to_string()
    }

    /// The `message` the answer carries, in either spelling a JSON error body uses, or the
    /// empty string when it carries none.
    fn message(&self) -> &str {
        ["message", "Message"]
            .iter()
            .find_map(|member| self.body[*member].as_str())
            .unwrap_or_default()
    }

    /// Whether the answer names an error type anywhere a client would read one.
    fn names_an_error_type(&self) -> bool {
        self.error_type_header.is_some()
            || ["__type", "code", "Code"]
                .iter()
                .any(|member| self.body[*member].is_string())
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
    let error_type_header = response
        .headers()
        .get(ERROR_TYPE_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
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
    Answer {
        status,
        body,
        error_type_header,
    }
}

fn collection_uri(kind: &Kind, app_id: &str, environment: &str) -> String {
    format!(
        "/app/{app_id}/environment/{environment}/{}",
        kind.collection
    )
}

async fn create_in(
    router: &MultiServiceRouter,
    kind: &Kind,
    app_id: &str,
    environment: &str,
    name: &str,
) -> Answer {
    call(
        router,
        "POST",
        &collection_uri(kind, app_id, environment),
        Some(create_data(kind, name)),
    )
    .await
}

async fn create(router: &MultiServiceRouter, kind: &Kind, name: &str) -> Answer {
    create_in(router, kind, APP_ID, ENVIRONMENT, name).await
}

async fn update(router: &MultiServiceRouter, kind: &Kind, id: &str, patch: Value) -> Answer {
    let uri = format!("{}/{id}", collection_uri(kind, APP_ID, ENVIRONMENT));
    call(router, "PATCH", &uri, Some(patch)).await
}

async fn get(router: &MultiServiceRouter, kind: &Kind, id: &str) -> Answer {
    let uri = format!("{}/{id}", collection_uri(kind, APP_ID, ENVIRONMENT));
    call(router, "GET", &uri, None).await
}

/// The create payload for one kind, carrying every member that kind's create requires
/// (`smithy_query(query="shape",shape="CreateThemeData,CreateComponentData,CreateFormData")`).
/// An entity name begins with an upper-case letter, so every name a case passes does.
fn create_data(kind: &Kind, name: &str) -> Value {
    match kind.collection {
        "themes" => json!({
            "name": name,
            "values": [{"key": "primaryColor", "value": {"value": "#047d95"}}],
        }),
        "components" => json!({
            "name": name,
            "componentType": "View",
            "properties": {},
            "variants": [],
            "overrides": {},
            "bindingProperties": {},
        }),
        _ => json!({
            "name": name,
            "formActionType": "create",
            "dataType": {"dataSourceType": "DataStore", "dataTypeName": "Order"},
            "fields": {},
            "style": {"horizontalGap": {"value": "16px"}},
            "sectionalElements": {},
            "schemaVersion": "1.0",
        }),
    }
}

/// A patch for one kind that renames the resource, so a merge that happened is visible in
/// `name` and one that did not is visible too. A theme patch also carries the `@required`
/// `UpdateThemeData$values`.
fn renaming_patch(kind: &Kind, name: &str) -> Value {
    match kind.collection {
        "themes" => json!({
            "name": name,
            "values": [{"key": "primaryColor", "value": {"value": "#101010"}}],
        }),
        _ => json!({"name": name}),
    }
}

/// The ways a payload `id` can DISAGREE with the `@httpLabel` id: the rows differ along how
/// the two ids differ — another live resource of the same kind here, one of the same kind
/// in another app environment, a well-formed id nothing created, a longer string, a shorter
/// one, the same characters without the UUID's hyphens, and no characters at all.
fn disagreeing_ids(
    addressed: &str,
    sibling_here: &str,
    sibling_elsewhere: &str,
) -> Vec<(String, String)> {
    vec![
        (
            "another live resource of the same kind".to_string(),
            sibling_here.to_string(),
        ),
        (
            "a resource of the same kind in another app environment".to_string(),
            sibling_elsewhere.to_string(),
        ),
        (
            "a well-formed id nothing created".to_string(),
            NEVER_CREATED_ID.to_string(),
        ),
        (
            "the addressed id with one more character".to_string(),
            format!("{addressed}0"),
        ),
        (
            "the addressed id with its last character dropped".to_string(),
            addressed[..addressed.len() - 1].to_string(),
        ),
        (
            "the addressed id without its hyphens".to_string(),
            addressed.replace('-', ""),
        ),
        ("no characters at all".to_string(), String::new()),
    ]
}

/// A payload `id` that restates the id the `@httpLabel` names is accepted, the rest of the
/// patch is merged, and the stored id stays what it was — the member renumbers nothing.
#[tokio::test]
async fn a_payload_id_that_restates_the_addressed_id_is_accepted_and_moves_nothing() {
    for kind in &KINDS {
        let router = emulator();
        let before = create(&router, kind, "Base").await;
        assert_eq!(
            before.status, 200,
            "case {:?}: expected HTTP 200 from the create, got {} with {:?}",
            kind.operation, before.status, before.body
        );
        let id = before.id();

        let mut patch = renaming_patch(kind, "Restated");
        patch["id"] = json!(id);
        let updated = update(&router, kind, &id, patch).await;
        assert_eq!(
            updated.status, 200,
            "case {:?}: a payload id equal to the addressed id must be accepted, got {} with \
             {:?}",
            kind.operation, updated.status, updated.body
        );
        assert_eq!(
            updated.id(),
            id,
            "case {:?}: the stored id must stay {id:?}, got {:?}",
            kind.operation,
            updated.id()
        );
        assert_eq!(
            updated.body["name"],
            json!("Restated"),
            "case {:?}: the rest of the patch must still be merged, got {:?}",
            kind.operation,
            updated.body
        );

        let read = get(&router, kind, &id).await;
        assert_eq!(
            read.status, 200,
            "case {:?}: expected HTTP 200 reading the updated resource back, got {} with {:?}",
            kind.operation, read.status, read.body
        );
        assert_eq!(
            read.body, updated.body,
            "case {:?}: the read must report the record the update stored, got {:?}",
            kind.operation, read.body
        );
        // The resource is still reachable under the id it was created with, and under no
        // other: nothing was renumbered.
        assert_eq!(
            get(&router, kind, NEVER_CREATED_ID).await.status,
            404,
            "case {:?}: an update must not file the resource under another id",
            kind.operation
        );
    }
}

/// A payload `id` that disagrees with the `@httpLabel` is refused with HTTP 400, naming no
/// error type, and nothing of that patch is merged.
#[tokio::test]
async fn a_payload_id_that_disagrees_with_the_label_is_refused_and_merges_nothing() {
    for kind in KINDS.iter().filter(|kind| kind.declares_id) {
        let router = emulator();
        let target = create(&router, kind, "Target").await;
        let here = create(&router, kind, "Sibling").await;
        let elsewhere = create_in(&router, kind, APP_ID, OTHER_ENVIRONMENT, "Elsewhere").await;
        for (label, answer) in [
            ("the target", &target),
            ("the sibling here", &here),
            ("the sibling elsewhere", &elsewhere),
        ] {
            assert_eq!(
                answer.status, 200,
                "case {:?}: expected HTTP 200 creating {label}, got {} with {:?}",
                kind.operation, answer.status, answer.body
            );
        }
        let id = target.id();

        for (case, named) in disagreeing_ids(&id, &here.id(), &elsewhere.id()) {
            let case = format!("{} with {case}", kind.operation);
            let mut patch = renaming_patch(kind, "Renamed");
            patch["id"] = json!(named);
            let refused = update(&router, kind, &id, patch).await;
            assert_eq!(
                refused.status, 400,
                "case {case:?}: a payload id naming another resource must be refused with HTTP \
                 400, got {} with {:?}",
                refused.status, refused.body
            );
            assert!(
                !refused.names_an_error_type(),
                "case {case:?}: a refusal of this service must name no error type, got {:?} \
                 and the header {:?}",
                refused.body,
                refused.error_type_header
            );
            assert!(
                refused.message().contains(&format!("{}.id", kind.payload)),
                "case {case:?}: the refusal must say which member contradicted the request, \
                 got {:?}",
                refused.message()
            );

            let read = get(&router, kind, &id).await;
            assert_eq!(
                read.body, target.body,
                "case {case:?}: a refused update must merge nothing, got {:?}",
                read.body
            );
            // The resource the payload named is untouched as well: a contradictory request
            // updates neither of the two it names.
            if named == here.id() {
                assert_eq!(
                    get(&router, kind, &named).await.body,
                    here.body,
                    "case {case:?}: a refused update must not touch the resource the payload \
                     named"
                );
            }
        }
    }
}

/// A patch shape that declares no `id` member ignores an `id` in the payload — the rest of
/// the patch is merged and the stored id does not move — which is why the same sentence
/// about a stored id staying put means something different for those operations.
#[tokio::test]
async fn a_patch_shape_with_no_id_member_ignores_an_id_in_the_payload() {
    for kind in KINDS.iter().filter(|kind| !kind.declares_id) {
        let router = emulator();
        let target = create(&router, kind, "Target").await;
        let sibling = create(&router, kind, "Sibling").await;
        let elsewhere = create_in(&router, kind, APP_ID, OTHER_ENVIRONMENT, "Elsewhere").await;
        let id = target.id();

        for (case, named) in disagreeing_ids(&id, &sibling.id(), &elsewhere.id()) {
            let case = format!("{} with {case}", kind.operation);
            let mut patch = renaming_patch(kind, "Renamed");
            patch["id"] = json!(named);
            let answered = update(&router, kind, &id, patch).await;
            assert_eq!(
                answered.status, 200,
                "case {case:?}: an id the patch shape does not declare must be ignored, got {} \
                 with {:?}",
                answered.status, answered.body
            );
            assert_eq!(
                answered.id(),
                id,
                "case {case:?}: the stored id must stay {id:?}, got {:?}",
                answered.id()
            );
            assert_eq!(
                answered.body["name"],
                json!("Renamed"),
                "case {case:?}: the rest of the patch must still be merged, got {:?}",
                answered.body
            );
            assert_eq!(
                get(&router, kind, &sibling.id()).await.body,
                sibling.body,
                "case {case:?}: the resource the payload named must be untouched"
            );
            // Rename it back, so the next row starts from the same stored name.
            let restored = update(&router, kind, &id, renaming_patch(kind, "Target")).await;
            assert_eq!(
                restored.status, 200,
                "case {case:?}: expected HTTP 200 restoring the name, got {} with {:?}",
                restored.status, restored.body
            );
        }
    }
}
