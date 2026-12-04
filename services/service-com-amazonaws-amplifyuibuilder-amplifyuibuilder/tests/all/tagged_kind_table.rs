// SPDX-License-Identifier: CC0-1.0

//! The kind table the tagging surface resolves an ARN's collection element through:
//! `TaggedKind::ALL`, searched by `TaggedKind::from_collection` on every
//! `ListTagsForResource`, `TagResource` and `UntagResource` call.
//!
//! The rule under test: a table a lookup searches BY KEY has to be complete over the keys
//! the service serves and to hold each key exactly once — the order it lists its entries
//! in decides nothing, because the search answers the one entry whose key matches. So the
//! collection elements here are listed in a DIFFERENT order from the constant's (the order
//! this crate's `OPERATIONS.md` lists their collection URIs in), and every case has to
//! hold all the same.
//!
//! The rule is checked at both levels it has to hold at: on the table itself
//! (`TaggedKind::ALL`, `from_collection`, `parse_resource_arn`), and end to end over the
//! router, where a resource of every kind the table names is created, tagged, read back
//! through both of its readers and untagged through `/tags/{resourceArn}` — a kind the
//! table did not carry would resolve to nothing there and answer 404 instead.
//!
//! `resource_tagging.rs` owns the tagging surface's own rules (merging, removal, absent
//! and wrong-scope ARNs); this suite is about the table those rules reach every kind
//! through.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_amplifyuibuilder_amplifyuibuilder::state::{
    parse_resource_arn, TaggedKind,
};
use service_com_amazonaws_amplifyuibuilder_amplifyuibuilder::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service: it is what routes a request here.
const SIGNED_FOR_AMPLIFYUIBUILDER: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/amplifyuibuilder/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The app and backend environment every case addresses.
const APP_ID: &str = "d1234abcd";
const ENVIRONMENT: &str = "staging";

/// The region and account elements the ARNs built here carry: the region the requests are
/// signed for, and the one account id a generated emulator presents
/// (`engine::emulator_account_id`).
const REGION: &str = "eu-west-1";
const ACCOUNT: &str = "000000000000";

/// The collection element of every resource kind this service serves a tagged record
/// under, in the order this crate's `OPERATIONS.md` lists those collection URIs: the
/// `codegen-jobs` URI of `StartCodegenJob` comes first, then `/components`, `/forms` and
/// `/themes`. That is deliberately NOT the order `TaggedKind::ALL` lists its kinds in,
/// because a listing order the search never reads is no rule to hold the table to.
const COLLECTIONS_IN_DOCUMENT_ORDER: [&str; 4] =
    ["codegen-jobs", "components", "forms", "themes"];

/// This suite's own statement of the collection element each kind is addressed by, written
/// out here rather than read off `TaggedKind::collection`, so the two can disagree. The
/// match is exhaustive, so a kind added to the enum does not compile until this suite
/// accounts for it — and the cases below then require the table to carry it.
fn collection_of(kind: TaggedKind) -> &'static str {
    match kind {
        TaggedKind::Component => "components",
        TaggedKind::Form => "forms",
        TaggedKind::Theme => "themes",
        TaggedKind::CodegenJob => "codegen-jobs",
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
    /// The resource id the answer carries, or the empty string. Every create and read of
    /// this service binds its resource to `@httpPayload`, so the body IS the resource.
    fn id(&self) -> String {
        self.body["id"].as_str().unwrap_or_default().to_string()
    }

    /// The `tags` member as the wire carries it.
    fn tags(&self) -> Value {
        self.body.get("tags").cloned().unwrap_or(Value::Null)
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

/// Percent-encode one value the way an SDK encodes a non-greedy `@httpLabel`, so a whole
/// ARN is ONE path segment.
fn encoded(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// The ARN of one resource as the emulator's own account and region name it.
fn arn(collection: &str, app_id: &str, environment: &str, id: &str) -> String {
    format!(
        "arn:aws:amplifyuibuilder:{REGION}:{ACCOUNT}:app/{app_id}/environment/\
         {environment}/{collection}/{id}"
    )
}

/// The collection URI of one resource kind in one app environment.
fn collection_uri(collection: &str, app_id: &str, environment: &str) -> String {
    format!("/app/{app_id}/environment/{environment}/{collection}")
}

/// The create payload of one resource kind, carrying only the members that kind's
/// `Create…Data` requires.
fn create_payload(collection: &str, name: &str) -> Value {
    match collection {
        "components" => json!({
            "name": name,
            "componentType": "View",
            "properties": {},
            "variants": [],
            "overrides": {},
            "bindingProperties": {},
        }),
        "forms" => json!({
            "name": name,
            "formActionType": "create",
            "dataType": {"dataSourceType": "DataStore", "dataTypeName": "Post"},
            "fields": {},
            "style": {},
            "sectionalElements": {},
            "schemaVersion": "1.0",
        }),
        "themes" => json!({"name": name, "values": []}),
        // A codegen job carries no name; `StartCodegenJobData` requires its render config.
        "codegen-jobs" => json!({"renderConfig": {"react": {}}}),
        other => panic!("no create payload is written for {other:?}"),
    }
}

async fn create(router: &MultiServiceRouter, collection: &str, name: &str) -> Answer {
    call(
        router,
        "POST",
        &collection_uri(collection, APP_ID, ENVIRONMENT),
        Some(create_payload(collection, name)),
    )
    .await
}

async fn read_resource(router: &MultiServiceRouter, collection: &str, id: &str) -> Answer {
    call(
        router,
        "GET",
        &format!(
            "{}/{id}",
            collection_uri(collection, APP_ID, ENVIRONMENT)
        ),
        None,
    )
    .await
}

async fn list_tags(router: &MultiServiceRouter, resource_arn: &str) -> Answer {
    call(router, "GET", &format!("/tags/{}", encoded(resource_arn)), None).await
}

async fn tag(router: &MultiServiceRouter, resource_arn: &str, tags: &Value) -> Answer {
    call(
        router,
        "POST",
        &format!("/tags/{}", encoded(resource_arn)),
        Some(json!({ "tags": tags })),
    )
    .await
}

async fn untag(router: &MultiServiceRouter, resource_arn: &str, keys: &[&str]) -> Answer {
    let query = keys
        .iter()
        .map(|key| format!("tagKeys={}", encoded(key)))
        .collect::<Vec<String>>()
        .join("&");
    call(
        router,
        "DELETE",
        &format!("/tags/{}?{query}", encoded(resource_arn)),
        None,
    )
    .await
}

/// The table is complete over the collections this service serves a tagged record under,
/// and holds each of them exactly once — whichever order either list spells them in.
#[test]
fn the_kind_table_holds_every_served_collection_exactly_once() {
    assert_eq!(
        TaggedKind::ALL.len(),
        COLLECTIONS_IN_DOCUMENT_ORDER.len(),
        "the table must list one kind per served collection ({:?}), got {} entries: {:?}",
        COLLECTIONS_IN_DOCUMENT_ORDER,
        TaggedKind::ALL.len(),
        TaggedKind::ALL,
    );

    for collection in COLLECTIONS_IN_DOCUMENT_ORDER {
        let kind = TaggedKind::from_collection(collection).unwrap_or_else(|| {
            panic!("case {collection:?}: the table must resolve the collection, got None")
        });
        assert_eq!(
            collection_of(kind),
            collection,
            "case {collection:?}: the collection must resolve to the kind it addresses, got \
             {kind:?}, which this suite addresses as {:?}",
            collection_of(kind),
        );
        assert_eq!(
            kind.collection(),
            collection,
            "case {collection:?}: the resolved kind must report the collection it was found \
             under, got {:?}",
            kind.collection(),
        );
        let listed = TaggedKind::ALL
            .iter()
            .filter(|entry| **entry == kind)
            .count();
        assert_eq!(
            listed, 1,
            "case {collection:?}: the table must list {kind:?} exactly once, got {listed} \
             entries in {:?}",
            TaggedKind::ALL,
        );
    }

    // No two entries share a key, which is what makes the search order-insensitive: every
    // collection answers the one kind that holds it, wherever the table lists it.
    for kind in TaggedKind::ALL {
        let sharing = TaggedKind::ALL
            .iter()
            .filter(|entry| entry.collection() == kind.collection())
            .count();
        assert_eq!(
            sharing, 1,
            "case {kind:?}: no other kind may be addressed by {:?}, got {sharing} kinds in {:?}",
            kind.collection(),
            TaggedKind::ALL,
        );
        assert!(
            COLLECTIONS_IN_DOCUMENT_ORDER.contains(&kind.collection()),
            "case {kind:?}: the table must name only collections this service serves \
             ({COLLECTIONS_IN_DOCUMENT_ORDER:?}), got {:?}",
            kind.collection(),
        );
    }
}

/// A collection element this service serves no tagged record under resolves to no kind:
/// the table is a lookup, not a default.
#[test]
fn a_collection_no_tagged_kind_is_served_under_resolves_to_nothing() {
    // The rows differ along HOW the element misses: another URI element of this service,
    // the wrong case, a near miss of a served element, and the degenerate strings.
    let misses = [
        "metadata",
        "features",
        "tokens",
        "app",
        "environment",
        "Components",
        "CODEGEN-JOBS",
        "component",
        "codegen-job",
        "components/",
        " components",
        "",
    ];
    for collection in misses {
        let resolved = TaggedKind::from_collection(collection);
        assert!(
            resolved.is_none(),
            "case {collection:?}: the table must resolve no kind, got {resolved:?}"
        );
        let parsed = parse_resource_arn(&arn(collection, APP_ID, ENVIRONMENT, "abc123"));
        assert!(
            parsed.is_none(),
            "case {collection:?}: an ARN naming that collection must name no resource, got \
             {parsed:?}"
        );
    }
}

/// An ARN resolves, through the table, to the kind its own collection element names, plus
/// the (appId, environmentName, id) triple this store keys every resource by.
#[test]
fn an_arn_resolves_to_the_kind_its_collection_element_names() {
    for collection in COLLECTIONS_IN_DOCUMENT_ORDER {
        let id = format!("id-of-{collection}");
        let resource_arn = arn(collection, APP_ID, ENVIRONMENT, &id);
        let resource = parse_resource_arn(&resource_arn).unwrap_or_else(|| {
            panic!("case {collection:?}: {resource_arn:?} must name a resource, got None")
        });
        assert_eq!(
            collection_of(resource.kind),
            collection,
            "case {collection:?}: the ARN must name the kind its collection addresses, got \
             {:?}",
            resource.kind,
        );
        assert_eq!(
            (
                resource.app_id.as_str(),
                resource.environment_name.as_str(),
                resource.id.as_str()
            ),
            (APP_ID, ENVIRONMENT, id.as_str()),
            "case {collection:?}: the ARN must carry the triple it was built from, got {:?}",
            resource,
        );
    }
}

/// End to end: because the table carries every served kind, a resource of each one is
/// tagged, read back by both of its readers and untagged through the tagging surface.
#[tokio::test]
async fn the_tagging_surface_reaches_a_resource_of_every_kind_the_table_names() {
    let router = emulator();

    for collection in COLLECTIONS_IN_DOCUMENT_ORDER {
        let created = create(&router, collection, "KindTable").await;
        assert_eq!(
            created.status, 200,
            "case {collection:?}: the create must succeed, got {} with {:?}",
            created.status, created.body
        );
        let id = created.id();
        let resource_arn = arn(collection, APP_ID, ENVIRONMENT, &id);

        let written = json!({"env": "test", "owner": "studio"});
        let tagged = tag(&router, &resource_arn, &written).await;
        assert_eq!(
            tagged.status, 200,
            "case {collection:?}: TagResource must answer HTTP 200, got {} with {:?}",
            tagged.status, tagged.body
        );

        let listed = list_tags(&router, &resource_arn).await;
        assert_eq!(
            listed.status, 200,
            "case {collection:?}: ListTagsForResource must answer HTTP 200, got {} with {:?}",
            listed.status, listed.body
        );
        assert_eq!(
            listed.tags(),
            written,
            "case {collection:?}: ListTagsForResource must report {written:?}, got {:?}",
            listed.tags()
        );

        let read = read_resource(&router, collection, &id).await;
        assert_eq!(
            read.status, 200,
            "case {collection:?}: the resource's own reader must answer HTTP 200, got {} with \
             {:?}",
            read.status, read.body
        );
        assert_eq!(
            read.tags(),
            written,
            "case {collection:?}: the resource's own reader must report {written:?}, got {:?}",
            read.tags()
        );

        let untagged = untag(&router, &resource_arn, &["env", "owner"]).await;
        assert_eq!(
            untagged.status, 200,
            "case {collection:?}: UntagResource must answer HTTP 200, got {} with {:?}",
            untagged.status, untagged.body
        );
        let emptied = list_tags(&router, &resource_arn).await;
        assert_eq!(
            emptied.tags(),
            json!({}),
            "case {collection:?}: the removal must leave the empty tag set, got {:?}",
            emptied.tags()
        );
    }
}
