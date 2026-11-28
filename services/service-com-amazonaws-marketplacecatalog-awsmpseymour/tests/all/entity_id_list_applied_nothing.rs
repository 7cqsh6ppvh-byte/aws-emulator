// SPDX-License-Identifier: CC0-1.0

//! What `ListChangeSets` reports in `ChangeSetSummaryListItem$EntityIdList`, and selects on
//! the `EntityId` filter, for a change set whose run applied NOTHING — end to end over
//! HTTP.
//!
//! RULE: the entity ids a change set is reported as a part of are the ids entities actually
//! carry — `EntityIdList` is "a list of entity IDs (string) that are a part of a change
//! set" (`smithy_query(query="doc", shape="ChangeSetSummaryListItem",
//! member="EntityIdList")`) — so a change that named no existing entity contributes the id
//! reserved for the entity it creates only while that entity may still be written. A run
//! that applies nothing never writes it: a validation ("To test your request before
//! applying changes to your entities, use VALIDATE"), a run cancelled while the request was
//! still open, and a run that ended FAILED all leave the reservation unwritten, so the
//! summary names only the entities the change set's changes NAMED, and the `EntityId` filter
//! — which selects on the very same ids — selects such a change set only on one of those.
//!
//! The rows differ along what the rule generalises over: how the run came to apply nothing
//! (the submitted intent, a cancel inside the open window, a failure on details the catalog
//! cannot read), how many changes the change set carries and how many of them create an
//! entity (one, two, and the twenty its request list's maximum allows), whether a change
//! names an entity the catalog already holds beside them, and the entity and change types
//! involved. The contrast row is the one run that DOES apply: an `APPLY` change set that
//! succeeds names the id it wrote.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes. Nothing here waits a fixed span: each wait polls the service until the
//! condition it waits for holds, under a generous deadline.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_marketplacecatalog_awsmpseymour::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The catalog every operation's `Catalog` member documents as its fixed value.
const CATALOG: &str = "AWSMarketplace";

/// A SigV4 credential scope naming this service's signing name (`aws-marketplace`), which
/// is what routes a request here.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/aws-marketplace/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The maximum number of changes `RequestedChangeList` accepts (`@length(min: 1, max: 20)`),
/// which is also the maximum number of entities `EntityIdList` publishes.
const MAX_CHANGES: usize = 20;

/// How long a poll may keep looking before the test gives up. Generous on purpose: it
/// bounds a condition the clock owes within a few hundred milliseconds, so a loaded or slow
/// machine has room without the outcome depending on how fast the host runs.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits between two looks. Only ever slept INSIDE a poll loop.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// The terminal values of `ChangeStatus` (`smithy_query(query="shape",
/// shape="ChangeStatus")`): the statuses the clock owes a change set nothing after.
const TERMINAL_STATUSES: &[&str] = &["SUCCEEDED", "CANCELLED", "FAILED"];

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

    /// The string at `pointer`, or the empty string.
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

/// `POST /StartChangeSet` with `changes` as the whole `ChangeSet`, under `intent`, and the
/// change set id it answers.
async fn start(router: &MultiServiceRouter, case: &str, intent: &str, changes: Value) -> String {
    let started = call(
        router,
        "POST",
        "/StartChangeSet",
        Some(json!({"Catalog": CATALOG, "Intent": intent, "ChangeSet": changes})),
    )
    .await;
    assert_eq!(
        started.status, 200,
        "case {case:?}: StartChangeSet must answer 200, got {} with {:?}",
        started.status, started.body
    );
    started.text("/ChangeSetId")
}

async fn describe_entity(router: &MultiServiceRouter, entity_id: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/DescribeEntity?catalog={CATALOG}&entityId={entity_id}"),
        None,
    )
    .await
}

/// Every entity of `entity_type` the catalog holds — the owning read, which is what says
/// whether a run WROTE anything.
async fn entities_of_type(router: &MultiServiceRouter, case: &str, entity_type: &str) -> usize {
    let listed = call(
        router,
        "POST",
        "/ListEntities",
        Some(json!({"Catalog": CATALOG, "EntityType": entity_type})),
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "case {case:?}: ListEntities must answer 200, got {} with {:?}",
        listed.status, listed.body
    );
    listed.list("/EntitySummaryList").len()
}

/// The `Status` change set `id` reports right now.
async fn status_of(router: &MultiServiceRouter, id: &str) -> String {
    call(
        router,
        "GET",
        &format!("/DescribeChangeSet?catalog={CATALOG}&changeSetId={id}"),
        None,
    )
    .await
    .text("/Status")
}

/// `POST /ListChangeSets`, optionally under one `EntityId` filter value, and the change set
/// ids it selected.
async fn listed_ids(
    router: &MultiServiceRouter,
    case: &str,
    entity_id: Option<&str>,
) -> Vec<String> {
    let mut request = json!({"Catalog": CATALOG});
    if let Some(entity_id) = entity_id {
        request["FilterList"] = json!([{"Name": "EntityId", "ValueList": [entity_id]}]);
    }
    let listed = call(router, "POST", "/ListChangeSets", Some(request)).await;
    assert_eq!(
        listed.status, 200,
        "case {case:?}: ListChangeSets must answer 200, got {} with {:?}",
        listed.status, listed.body
    );
    listed
        .list("/ChangeSetSummaryList")
        .iter()
        .map(|item| item["ChangeSetId"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The `ChangeSetSummaryListItem` the store serves for the change set `id`.
async fn summary_of(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let listed = call(
        router,
        "POST",
        "/ListChangeSets",
        Some(json!({"Catalog": CATALOG})),
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "case {case:?}: ListChangeSets must answer 200, got {} with {:?}",
        listed.status, listed.body
    );
    let all = listed.list("/ChangeSetSummaryList");
    all.iter()
        .find(|item| item["ChangeSetId"] == json!(id))
        .cloned()
        .unwrap_or_else(|| {
            panic!("case {case:?}: ListChangeSets must report the change set {id:?}: {all:?}")
        })
}

/// The entity ids the summary of change set `id` names, and whether it carries the member at
/// all.
async fn entity_id_list(router: &MultiServiceRouter, case: &str, id: &str) -> Option<Vec<String>> {
    let summary = summary_of(router, case, id).await;
    let held = summary.get("EntityIdList")?;
    let ids = held.as_array().unwrap_or_else(|| {
        panic!("case {case:?}: EntityIdList must be reported as an array, got {summary:?}")
    });
    assert!(
        !ids.is_empty() && ids.len() <= MAX_CHANGES,
        "case {case:?}: EntityIdList names between 1 and {MAX_CHANGES} entities, got {ids:?}"
    );
    Some(
        ids.iter()
            .map(|value| value.as_str().unwrap_or_default().to_string())
            .collect(),
    )
}

/// Read change set `id` until the clock has carried it to a terminal status, and answer the
/// status it reached. The wait is for the CONDITION, bounded by a deadline generous enough
/// for a loaded machine.
async fn poll_until_terminal(router: &MultiServiceRouter, case: &str, id: &str) -> String {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let described = call(
            router,
            "GET",
            &format!("/DescribeChangeSet?catalog={CATALOG}&changeSetId={id}"),
            None,
        )
        .await;
        let status = described.text("/Status");
        if TERMINAL_STATUSES.contains(&status.as_str()) {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: change set {id} must reach a terminal status, last reported \
             {status:?}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// One change: a change type, the entity type it acts under, the identifier it names (none
/// for a change that creates an entity of its own) and the details it carries.
fn change(change_type: &str, entity_type: &str, identifier: Option<&str>, details: Value) -> Value {
    let mut entity = json!({"Type": format!("{entity_type}@1.0")});
    if let Some(identifier) = identifier {
        entity["Identifier"] = json!(identifier);
    }
    json!({
        "ChangeType": change_type,
        "Entity": entity,
        "DetailsDocument": details,
    })
}

/// Create `count` entities in ONE applied change set and answer their ids, read back out of
/// the summary that change set reports — each checked to be an entity the catalog holds.
async fn fixture_entities(router: &MultiServiceRouter, case: &str, count: usize) -> Vec<String> {
    if count == 0 {
        return Vec::new();
    }
    let changes: Vec<Value> = (0..count)
        .map(|at| {
            change(
                "CreateProduct",
                "AmiProduct",
                None,
                json!({"ProductTitle": format!("fixture-{at}")}),
            )
        })
        .collect();
    let id = start(router, case, "APPLY", json!(changes)).await;
    let status = poll_until_terminal(router, case, &id).await;
    assert_eq!(
        status, "SUCCEEDED",
        "case {case:?}: the fixture change set must succeed, got {status:?}"
    );

    let ids = entity_id_list(router, case, &id).await.unwrap_or_default();
    assert_eq!(
        ids.len(),
        count,
        "case {case:?}: the fixture change set must name the {count} entities it created, \
         got {ids:?}"
    );
    for entity_id in &ids {
        let read = describe_entity(router, entity_id).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the fixture entity {entity_id} must exist, got {} with {:?}",
            read.status, read.body
        );
    }
    ids
}

/// How a row's run ends, which is what decides whether it applied anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// A cancel sent while the request is still open stops the run before the stage that
    /// applies the changes.
    Cancelled,
    /// Details the catalog cannot read end the run `FAILED`, having applied nothing.
    Failed,
    /// The run reaches `SUCCEEDED` — and applies its changes when its intent is `APPLY`.
    Succeeded,
}

/// One row: how the run ends and what it carries.
struct Row {
    case: &'static str,
    intent: &'static str,
    ending: Ending,
    /// The (change type, entity type) of each change that creates an entity of its own.
    creates: &'static [(&'static str, &'static str)],
    /// The change types of the changes that name an entity the catalog already holds — one
    /// fixture entity each.
    names: &'static [&'static str],
}

impl Row {
    /// Whether this row's run applies what its changes describe: only a run of `APPLY`
    /// intent that reaches `SUCCEEDED` does.
    fn applies(&self) -> bool {
        self.intent == "APPLY" && self.ending == Ending::Succeeded
    }
}

/// The details a row's changes carry: a value the catalog cannot read for a row whose run
/// must end `FAILED` (`ProductTitle` is a product's title, so a LIST is not a value it can
/// hold), and a readable one otherwise.
fn row_details(ending: Ending, title: &str) -> Value {
    if ending == Ending::Failed {
        json!({"ProductTitle": [title]})
    } else {
        json!({"ProductTitle": title})
    }
}

/// RULE: a change set that applied nothing — a validation, a cancelled run or a failed run
/// — reports in `EntityIdList`, and is selected by the `EntityId` filter on, only the
/// entities its changes NAMED: the id reserved for an entity it never wrote is carried by no
/// entity, so it is named by neither. The run that does apply its changes names the ids it
/// wrote.
#[tokio::test]
async fn a_run_that_applied_nothing_names_no_entity_id_it_never_wrote() {
    let rows: &[Row] = &[
        Row {
            case: "CANCELLED, one change creating an entity",
            intent: "APPLY",
            ending: Ending::Cancelled,
            creates: &[("CreateProduct", "AmiProduct")],
            names: &[],
        },
        Row {
            case: "CANCELLED, two creates beside a change naming an existing entity",
            intent: "APPLY",
            ending: Ending::Cancelled,
            creates: &[
                ("CreateProduct", "SaaSProduct"),
                ("CreateProduct", "DataProduct"),
            ],
            names: &["AddRevisions"],
        },
        Row {
            case: "CANCELLED, the twenty changes its request list's maximum allows",
            intent: "APPLY",
            ending: Ending::Cancelled,
            creates: &[("CreateProduct", "ContainerProduct"); MAX_CHANGES],
            names: &[],
        },
        Row {
            case: "FAILED, one change creating an entity",
            intent: "APPLY",
            ending: Ending::Failed,
            creates: &[("CreateProduct", "ContainerProduct")],
            names: &[],
        },
        Row {
            case: "FAILED, a create beside a change naming an existing entity",
            intent: "APPLY",
            ending: Ending::Failed,
            creates: &[("CreateProduct", "MachineLearningProduct")],
            names: &["UpdateInformation"],
        },
        Row {
            case: "VALIDATE that FAILED on what its changes carried",
            intent: "VALIDATE",
            ending: Ending::Failed,
            creates: &[("CreateProduct", "AmiProduct")],
            names: &[],
        },
        Row {
            case: "VALIDATE that SUCCEEDED, a create beside a change naming an existing entity",
            intent: "VALIDATE",
            ending: Ending::Succeeded,
            creates: &[("CreateProduct", "DataProduct")],
            names: &["AddRevisions"],
        },
        Row {
            case: "APPLY that SUCCEEDED, a create beside a change naming an existing entity",
            intent: "APPLY",
            ending: Ending::Succeeded,
            creates: &[("CreateProduct", "SaaSProduct")],
            names: &["UpdateInformation"],
        },
    ];

    for row in rows {
        let case = row.case;
        // One emulator per row, so the ids and the pages a row reads are its own.
        let router = emulator();
        let fixtures = fixture_entities(&router, case, row.names.len()).await;

        let mut changes: Vec<Value> = row
            .creates
            .iter()
            .enumerate()
            .map(|(at, (change_type, entity_type))| {
                change(
                    change_type,
                    entity_type,
                    None,
                    row_details(row.ending, &format!("created-{at}")),
                )
            })
            .collect();
        for (change_type, entity_id) in row.names.iter().zip(&fixtures) {
            changes.push(change(
                change_type,
                "AmiProduct",
                Some(entity_id),
                row_details(row.ending, "named"),
            ));
        }
        let id = start(&router, case, row.intent, json!(changes)).await;

        // While the run is still open the change set holds the ids its creating changes
        // reserved, under every intent that will write them — which is how the ids those
        // changes reserved are known to this test without assuming how they are minted.
        // The capture is only EXTRA evidence, so it is held to the reserved count only when
        // the run was in fact still open when it was read: every assertion the rule rests
        // on below is made on the terminal record instead, and so cannot turn on how fast
        // the host ran.
        let in_flight = entity_id_list(&router, case, &id).await.unwrap_or_default();
        let still_open = !TERMINAL_STATUSES.contains(&status_of(&router, &id).await.as_str());
        let reserved: Vec<String> = in_flight
            .iter()
            .filter(|held| !fixtures.contains(held))
            .cloned()
            .collect();
        if still_open {
            let expected_reserved = if row.intent == "APPLY" {
                row.creates.len()
            } else {
                0
            };
            assert_eq!(
                reserved.len(),
                expected_reserved,
                "case {case:?}: a running change set of intent {:?} holds \
                 {expected_reserved} reserved entity id(s), got {reserved:?} among \
                 {in_flight:?}",
                row.intent
            );
        }

        if row.ending == Ending::Cancelled {
            let cancelled = call(
                &router,
                "PATCH",
                &format!("/CancelChangeSet?catalog={CATALOG}&changeSetId={id}"),
                None,
            )
            .await;
            assert_eq!(
                cancelled.status, 200,
                "case {case:?}: a cancel sent while the request is open must answer 200, \
                 got {} with {:?}",
                cancelled.status, cancelled.body
            );
        }

        let status = poll_until_terminal(&router, case, &id).await;
        let expected_status = match row.ending {
            Ending::Cancelled => "CANCELLED",
            Ending::Failed => "FAILED",
            Ending::Succeeded => "SUCCEEDED",
        };
        assert_eq!(
            status, expected_status,
            "case {case:?}: the run must end {expected_status}, got {status:?}"
        );

        // What the summary then names: the entities the changes named, plus the ids the run
        // WROTE — none, unless it applied its changes.
        let mut expected: Vec<String> = Vec::new();
        if row.applies() {
            expected.extend(reserved.iter().cloned());
        }
        expected.extend(fixtures.iter().cloned());
        let held = entity_id_list(&router, case, &id).await;
        if expected.is_empty() {
            assert_eq!(
                held, None,
                "case {case:?}: a change set that is a part of no entity reports no \
                 EntityIdList member, got {held:?}"
            );
        } else {
            let names = held.clone().unwrap_or_default();
            assert_eq!(
                names.len(),
                expected.len(),
                "case {case:?}: expected {} entity id(s) {expected:?}, got {names:?}",
                expected.len()
            );
            for entity_id in &expected {
                assert!(
                    names.contains(entity_id),
                    "case {case:?}: the entity {entity_id:?} must be named, got {names:?}"
                );
            }
        }

        // Every id the summary names is carried by an entity, and is what the `EntityId`
        // filter selects this change set on.
        for entity_id in held.unwrap_or_default() {
            let read = describe_entity(&router, &entity_id).await;
            assert_eq!(
                read.status, 200,
                "case {case:?}: every entity id a summary names must be carried by an \
                 entity, but {entity_id} answered {} with {:?}",
                read.status, read.body
            );
            let selected = listed_ids(&router, case, Some(&entity_id)).await;
            assert!(
                selected.contains(&id),
                "case {case:?}: the EntityId filter {entity_id:?} must select the change \
                 set naming it, got {selected:?}"
            );
        }

        // What the catalog HOLDS once the run is over, read through the operation that owns
        // the entities: the fixture entities, plus the entities the run wrote — none, unless
        // it applied its changes. This says the reservations were left unwritten whatever
        // the summary named.
        let mut expected_entities: Vec<(&str, usize)> = vec![("AmiProduct", fixtures.len())];
        for (_, entity_type) in row.creates {
            let written = usize::from(row.applies());
            match expected_entities
                .iter_mut()
                .find(|(held, _)| held == entity_type)
            {
                Some((_, count)) => *count += written,
                None => expected_entities.push((entity_type, written)),
            }
        }
        for (entity_type, expected) in expected_entities {
            let held = entities_of_type(&router, case, entity_type).await;
            assert_eq!(
                held, expected,
                "case {case:?}: the catalog must hold {expected} entity/entities of type \
                 {entity_type:?}, got {held}"
            );
        }

        // And the reservations a run that applied nothing left unwritten are named by
        // neither the summary nor the filter: no entity carries them, and none ever will.
        if !row.applies() {
            for entity_id in &reserved {
                let absent = describe_entity(&router, entity_id).await;
                assert_eq!(
                    (absent.status, absent.error_code()),
                    (404, "ResourceNotFoundException"),
                    "case {case:?}: a run that applied nothing wrote no entity, but \
                     {entity_id} answered {} with {:?}",
                    absent.status,
                    absent.body
                );
                let selected = listed_ids(&router, case, Some(entity_id)).await;
                assert!(
                    !selected.contains(&id),
                    "case {case:?}: no change set is selected on the unwritten reservation \
                     {entity_id:?}, got {selected:?}"
                );
            }
        }
    }
}
