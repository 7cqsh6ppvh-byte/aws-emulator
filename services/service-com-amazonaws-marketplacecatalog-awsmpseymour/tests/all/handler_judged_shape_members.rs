// SPDX-License-Identifier: CC0-1.0

//! The members of `Entity` and `Sort` this service judges in a HANDLER rather than at the
//! request boundary, end to end over HTTP.
//!
//! THE RULE: a member this service judges against a rule of its OWN — a syntax or a set it
//! publishes in words — is held to THAT rule and to nothing else. So a value the rule
//! admits is served even where the member's modelled `@pattern` does not admit it, and a
//! value outside the rule carries the service's own modelled `ValidationException` with
//! its `@httpError(422)` and its bracketed `Message` — never the request boundary's
//! pre-dispatch refusal, which takes the protocol's 400 and words the fault its own way.
//!
//! Three members are such members, and all three are outside what their modelled
//! `@pattern` admits:
//!
//! * `Entity$Type` names a type at a SCHEMA VERSION, where `EntityType`'s `@pattern`
//!   (`^[a-zA-Z]+$`, `smithy_query(query="shape", shape="Entity")`) admits no separator;
//! * `Entity$Identifier` names an entity id, optionally at a revision, or the
//!   `$<ChangeName>.Entity.Identifier` reference by which one change names the entity
//!   another change of the same change set creates — where `Identifier`'s `@pattern`
//!   (`^[\w\-@]+$`) admits neither `.`, `/` nor `$`;
//! * `Sort$SortBy` names an attribute the list being called orders by, where `SortBy`'s
//!   `@pattern` (`^[a-zA-Z]+$`, `smithy_query(query="shape", shape="Sort")`) admits any
//!   letters-only word and no digit.
//!
//! WHICH members those are is a fact about this service, not about the model snapshot, so
//! it is recorded in the crate's own source (`src/ops/types/boundary_judged_shapes.rs`,
//! declared from `src/ops/types_local/mod.rs`) rather than in a file a model update
//! renders afresh. The last test below pins that arrangement: the crate holds ONE `Entity`
//! and ONE `Sort` type, whichever module path reaches it.
//!
//! Every assertion is made over a TABLE spanning the class — the shape, the member, the
//! operation carrying it, and the way a value leaves (or stays inside) the published rule
//! — rather than over one request.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_marketplacecatalog_awsmpseymour::ops::types::{
    Entity as ThroughTypes, Sort as SortThroughTypes,
};
use service_com_amazonaws_marketplacecatalog_awsmpseymour::service::types_local::boundary_judged_shapes::{
    Entity as ThroughLocalDeclaration, Sort as SortThroughLocalDeclaration,
};
use service_com_amazonaws_marketplacecatalog_awsmpseymour::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The catalog every operation's `Catalog` member documents as its fixed value.
const CATALOG: &str = "AWSMarketplace";

/// A SigV4 credential scope naming this service's signing name (`aws-marketplace`), which
/// is what routes a request here.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/aws-marketplace/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The syntax the service publishes for a `Change$Entity$Type`, written out here rather
/// than taken from the crate.
const ENTITY_TYPE_REFERENCE_PATTERN: &str = "^(.*)@(.*)$";

/// The syntax the service publishes for an `Entity$Identifier`, written out here rather
/// than taken from the crate.
const ENTITY_IDENTIFIER_PATTERN: &str =
    r"(^[a-zA-Z0-9][.a-zA-Z0-9/-]+[a-zA-Z0-9](@\d+)?$)|(^\$[a-zA-Z]{1,72}\.Entity\.Identifier$)";

/// The `ChangeStatus` values a change set's run has ENDED in: of the five the model
/// publishes (`smithy_query(query="shape", shape="ChangeStatus")` reports `APPLYING`,
/// `CANCELLED`, `FAILED`, `PREPARING`, `SUCCEEDED`), the three that are not a run still
/// under way.
const ENDED: &[&str] = &["CANCELLED", "FAILED", "SUCCEEDED"];

/// How long [`await_the_end_of_the_run`] keeps looking before it calls a run stuck:
/// generous room over the spans the implementation publishes, so a loaded or slow machine
/// still reaches the end of a run that is progressing.
const END_OF_RUN_DEADLINE: Duration = Duration::from_secs(60);

/// How long to wait between two looks at a change set that is still running.
const BETWEEN_LOOKS: Duration = Duration::from_millis(25);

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
    /// The wire error code (`__type`), or the empty string on a success.
    fn error_code(&self) -> &str {
        let raw = self.body["__type"].as_str().unwrap_or_default();
        raw.rsplit('#').next().unwrap_or(raw)
    }

    /// The string at `pointer`, or the empty string when the member is absent.
    fn text(&self, pointer: &str) -> String {
        self.body
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The array at `pointer`, or an empty one.
    fn list(&self, pointer: &str) -> Vec<Value> {
        self.body
            .pointer(pointer)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }
}

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "catalog.marketplace.eu-west-1.amazonaws.com")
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
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// `POST /StartChangeSet` with `changes` as the whole change set.
async fn start(router: &MultiServiceRouter, changes: Value) -> Answer {
    call(
        router,
        "POST",
        "/StartChangeSet",
        Some(json!({"Catalog": CATALOG, "ChangeSet": changes})),
    )
    .await
}

/// Look again at change set `id` until its run has ENDED, which is the condition a case
/// reading an applied entity waits on — never for a fixed span.
async fn await_the_end_of_the_run(router: &MultiServiceRouter, id: &str) {
    let deadline = std::time::Instant::now() + END_OF_RUN_DEADLINE;
    loop {
        let described = call(
            router,
            "GET",
            &format!("/DescribeChangeSet?catalog={CATALOG}&changeSetId={id}"),
            None,
        )
        .await;
        let status = described.text("/Status");
        if ENDED.contains(&status.as_str()) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "change set {id:?} never ended its run: last status {status:?} with {:?}",
            described.body
        );
        tokio::time::sleep(BETWEEN_LOOKS).await;
    }
}

/// Create one AMI product through a change set of its own and answer the entity id the
/// catalog minted for it, read back out of what `ListChangeSets` serves.
async fn created_entity(router: &MultiServiceRouter, title: &str) -> String {
    let started = start(
        router,
        json!([{
            "ChangeType": "CreateProduct",
            "Entity": {"Type": "AmiProduct@1.0"},
            "DetailsDocument": {"ProductTitle": title},
        }]),
    )
    .await;
    assert_eq!(
        started.status, 200,
        "the fixture's create must answer 200, got {} with {:?}",
        started.status, started.body
    );
    let change_set_id = started.text("/ChangeSetId");
    await_the_end_of_the_run(router, &change_set_id).await;
    let listed = call(
        router,
        "POST",
        "/ListChangeSets",
        Some(json!({"Catalog": CATALOG})),
    )
    .await;
    let ids: Vec<String> = listed
        .list("/ChangeSetSummaryList")
        .into_iter()
        .find(|item| item["ChangeSetId"] == json!(change_set_id))
        .map(|item| {
            item["EntityIdList"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|id| id.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default();
    ids.first()
        .cloned()
        .unwrap_or_else(|| panic!("the fixture's change set must report its entity, got {ids:?}"))
}

/// Assert that the emulator did not refuse `answer` at the request BOUNDARY: a member a
/// handler judges never fails the pre-dispatch walk, whose aggregate arrives as the
/// protocol's 400 under a lowercase `message`.
fn assert_not_a_boundary_refusal(case: &str, answer: &Answer) {
    assert_ne!(
        answer.status, 400,
        "case {case:?}: a member this service judges itself must reach the handler, not the \
         boundary's 400, got {:?}",
        answer.body
    );
    assert_eq!(
        answer.body.pointer("/message"),
        None,
        "case {case:?}: the boundary's own wording must not reach the caller, got {:?}",
        answer.body
    );
}

/// RULE, served half: a value the service's published rule for one of these members admits
/// is SERVED, even though its modelled `@pattern` admits no such value.
///
/// The rows cross the member (`Entity$Type`, `Entity$Identifier`, `Sort$SortBy`), the
/// operation carrying it (`StartChangeSet`, both lists that sort), and the way the value
/// leaves the modelled pattern (the `@` of a schema version or a revision, the `.`, `/` and
/// `-` of an entity id, the `$` of a change reference).
#[tokio::test]
async fn every_value_a_published_rule_admits_is_served() {
    let router = emulator();

    // `Entity$Type`: one of the catalog's types at a schema version. The rows cross the
    // type (a product, a SaaS product, a type with no per-type summary) and the shape of
    // the version (`1.0`, a bare major, a three-part version).
    for reference in [
        "AmiProduct@1.0",
        "SaaSProduct@2",
        "OfferSet@1.0.1",
        "DataProduct@1",
    ] {
        let case = format!("StartChangeSet / Entity.Type {reference}");
        let answer = start(
            &router,
            json!([{
                "ChangeType": "CreateProduct",
                "Entity": {"Type": reference},
                "DetailsDocument": {"ProductTitle": format!("served-{reference}")},
            }]),
        )
        .await;
        assert_not_a_boundary_refusal(&case, &answer);
        assert_eq!(
            answer.status, 200,
            "case {case:?}: a type at a schema version must start a change set, got {:?}",
            answer.body
        );
    }

    // `Entity$Identifier`: the id of an entity the catalog holds, that id at a revision,
    // and the reference form naming the entity another change of the SAME change set
    // creates. The first two carry the `.`, `/` or `-` of an id and the `@` of a revision;
    // the third begins with `$`.
    let entity_id = created_entity(&router, "the-entity-an-identifier-names").await;
    let identifiers = [
        entity_id.clone(),
        format!("{entity_id}@1"),
        "$created.Entity.Identifier".to_string(),
    ];
    for identifier in identifiers {
        let case = format!("StartChangeSet / Entity.Identifier {identifier}");
        let mut changes = vec![json!({
            "ChangeType": "UpdateInformation",
            "Entity": {"Type": "AmiProduct@1.0", "Identifier": identifier},
            "DetailsDocument": {"ProductTitle": format!("updated-{identifier}")},
        })];
        if identifier.starts_with('$') {
            // The reference names a change of this same change set, so that change is
            // what the set carries beside it.
            changes.insert(
                0,
                json!({
                    "ChangeType": "CreateProduct",
                    "ChangeName": "created",
                    "Entity": {"Type": "AmiProduct@1.0"},
                    "DetailsDocument": {"ProductTitle": "the-referenced-entity"},
                }),
            );
        }
        let answer = start(&router, Value::Array(changes)).await;
        assert_not_a_boundary_refusal(&case, &answer);
        assert_eq!(
            answer.status, 200,
            "case {case:?}: an identifier of a published form must start a change set, got {:?}",
            answer.body
        );
        // The next row acts on the same entity, which a change set still running holds, so
        // wait for this run to END before starting it.
        await_the_end_of_the_run(&router, &answer.text("/ChangeSetId")).await;
    }

    // `Sort$SortBy`: every attribute each list publishes for the member
    // (`Sort$SortBy`'s own doc: `StartTime` and `EndTime` for `ListChangeSets`,
    // `LastModifiedDate` (default) and `EntityId` for `ListEntities`).
    let lists: [(&str, Value, &[&str]); 2] = [
        (
            "ListChangeSets",
            json!({"Catalog": CATALOG}),
            &["StartTime", "EndTime"],
        ),
        (
            "ListEntities",
            json!({"Catalog": CATALOG, "EntityType": "AmiProduct"}),
            &["LastModifiedDate", "EntityId"],
        ),
    ];
    for (operation, request, attributes) in lists {
        for sort_by in attributes {
            let case = format!("{operation} / Sort.SortBy {sort_by}");
            let mut body = request.clone();
            body["Sort"] = json!({"SortBy": sort_by});
            let answer = call(&router, "POST", &format!("/{operation}"), Some(body)).await;
            assert_not_a_boundary_refusal(&case, &answer);
            assert_eq!(
                answer.status, 200,
                "case {case:?}: an attribute the list orders by must answer a page, got {:?}",
                answer.body
            );
        }
    }
}

/// RULE, refused half: a value OUTSIDE the published rule for one of these members carries
/// the service's own modelled `ValidationException` and its 422 — including a value the
/// modelled `@pattern` would have refused at the boundary, because the published rule is
/// what the member is judged by.
///
/// Each row's value is outside BOTH the service's rule and the member's modelled
/// `@pattern`, which is where the two refusals differ: the boundary's would be a 400.
#[tokio::test]
async fn a_value_outside_a_published_rule_is_the_services_own_422() {
    let router = emulator();

    // (case, uri, body, the sentence the rule requires)
    let mut rows: Vec<(String, String, Value, String)> = Vec::new();

    // `Entity$Type` carrying the separator but naming no type, and carrying characters
    // `EntityType`'s pattern does not admit.
    for reference in ["Frobnicator@1.0", "Ami-Product@1.0", "AmiProduct@1 0"] {
        rows.push((
            format!("StartChangeSet / Entity.Type {reference}"),
            "/StartChangeSet".to_string(),
            json!({
                "Catalog": CATALOG,
                "ChangeSet": [{
                    "ChangeType": "CreateProduct",
                    "Entity": {"Type": reference},
                    "DetailsDocument": {"ProductTitle": "outside"},
                }],
            }),
            format!("[Requested entity type '{reference}' is invalid.]"),
        ));
    }
    // An `Entity$Type` of no published FORM states that form instead.
    rows.push((
        "StartChangeSet / Entity.Type AmiProduct".to_string(),
        "/StartChangeSet".to_string(),
        json!({
            "Catalog": CATALOG,
            "ChangeSet": [{
                "ChangeType": "CreateProduct",
                "Entity": {"Type": "AmiProduct"},
                "DetailsDocument": {"ProductTitle": "outside"},
            }],
        }),
        format!(
            "[Requested entity type 'AmiProduct' is invalid. It should match with \
             {ENTITY_TYPE_REFERENCE_PATTERN}.]"
        ),
    ));
    // `Entity$Identifier` of neither published alternative: a revision that is not digits,
    // a change reference whose name is not letters, and a leading character no id admits.
    for identifier in [
        "ent-00001111@x",
        "$1.Entity.Identifier",
        "$created.Entity.Id",
        ".ent-000011112222",
    ] {
        rows.push((
            format!("StartChangeSet / Entity.Identifier {identifier}"),
            "/StartChangeSet".to_string(),
            json!({
                "Catalog": CATALOG,
                "ChangeSet": [{
                    "ChangeType": "UpdateInformation",
                    "Entity": {"Type": "AmiProduct@1.0", "Identifier": identifier},
                    "DetailsDocument": {"ProductTitle": "outside"},
                }],
            }),
            format!(
                "[Requested entity identifier '{identifier}' is invalid. It should match \
                 with {ENTITY_IDENTIFIER_PATTERN}.]"
            ),
        ));
    }
    // `Sort$SortBy` the list does not order by, including values outside the characters
    // `SortBy`'s modelled `@pattern` admits (a digit, a line break).
    for (operation, request) in [
        ("ListChangeSets", json!({"Catalog": CATALOG})),
        (
            "ListEntities",
            json!({"Catalog": CATALOG, "EntityType": "AmiProduct"}),
        ),
    ] {
        for sort_by in ["Not1Real", "start_time", "Start Time"] {
            let mut body = request.clone();
            body["Sort"] = json!({"SortBy": sort_by});
            rows.push((
                format!("{operation} / Sort.SortBy {sort_by}"),
                format!("/{operation}"),
                body,
                format!("[Requested sort by '{sort_by}' is invalid. It should be one of '[]'.]"),
            ));
        }
    }

    for (case, uri, body, message) in &rows {
        let answer = call(&router, "POST", uri, Some(body.clone())).await;
        assert_eq!(
            (answer.status, answer.error_code()),
            (422, "ValidationException"),
            "case {case:?}: a value outside the published rule must carry the modelled \
             ValidationException and its 422, got {} {:?} with {:?}",
            answer.status,
            answer.error_code(),
            answer.body
        );
        assert_eq!(
            &answer.text("/Message"),
            message,
            "case {case:?}: expected the service's own sentence, got {:?}",
            answer.body
        );
        assert_eq!(
            answer.body.pointer("/message"),
            None,
            "case {case:?}: the refusal must be the service's, not the boundary's, got {:?}",
            answer.body
        );
    }
}

/// The arrangement itself: the crate holds ONE `Entity` and ONE `Sort` type, whichever
/// module path reaches it — the hand-written declaration that records which members a
/// handler judges, re-exported by the generated `shared_types.rs`.
///
/// Each assignment below is between the two module paths, so it compiles only while both
/// resolve to the same type: a model update that renders a second declaration into the
/// generated module breaks this test rather than silently putting every member back on the
/// boundary walk.
#[test]
fn the_crate_holds_one_entity_and_one_sort_type_whichever_path_reaches_them() {
    let declared = ThroughLocalDeclaration {
        r#type: "AmiProduct@1.0".to_string(),
        identifier: Some("$created.Entity.Identifier".to_string()),
    };
    let through_types: ThroughTypes = declared;
    assert_eq!(
        (
            through_types.r#type.as_str(),
            through_types.identifier.as_deref()
        ),
        ("AmiProduct@1.0", Some("$created.Entity.Identifier")),
        "the one Entity type must carry what the published rule admits, got {through_types:?}"
    );

    let sorted = SortThroughLocalDeclaration {
        sort_by: Some("StartTime".to_string()),
        sort_order: Some("ASCENDING".to_string()),
    };
    let through_types: SortThroughTypes = sorted;
    assert_eq!(
        (
            through_types.sort_by.as_deref(),
            through_types.sort_order.as_deref()
        ),
        (Some("StartTime"), Some("ASCENDING")),
        "the one Sort type must carry the attribute and order asked for, got {through_types:?}"
    );
}
