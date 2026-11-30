// SPDX-License-Identifier: CC0-1.0

//! The system EVENT LOG, end to end over HTTP: what every mutation of a system appends to
//! it, and what `ListSystemEvents` reports from it.
//!
//! The rule under test: a system's event log holds one entry per change made to that system,
//! to a user journey inside it, or to which services reference it, typed by what changed and
//! timestamped when it happened, and `ListSystemEvents` reports that log in recording order,
//! keeping only the entries whose type the request's `eventTypes` names and whose timestamp
//! falls in the `startTime`/`endTime` window, cut into pages of `maxResults` with a
//! `nextToken` that names where the next page resumes. A READ never changes the log, a
//! `systemArn` naming no stored system is refused `ResourceNotFoundException`, and a
//! `nextToken` this service did not issue is refused `ValidationException`.
//!
//! Every suite drives the real wire path (`MultiServiceRouter::dispatch`), so the modelled
//! constraints, the restJson1 (de)serializers and the HTTP status codes are exercised exactly
//! as a client would exercise them.
//!
//! The suites are TABLES over the class each rule generalises over — one row per mutation
//! kind, per filter set, per page size, per window — rather than one recorded request.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_resiliencehubv2_ngrhservicecore::state::{
    ACTOR_TYPE_USER, MAX_RESULTS_MAX, MAX_RESULTS_MIN, SYSTEM_EVENT_CREATED,
    SYSTEM_EVENT_POLICY_ASSOCIATED, SYSTEM_EVENT_POLICY_DISASSOCIATED,
    SYSTEM_EVENT_SERVICE_ASSOCIATED, SYSTEM_EVENT_SERVICE_DISASSOCIATED,
    SYSTEM_EVENT_USER_JOURNEY_CREATED, SYSTEM_EVENT_USER_JOURNEY_DELETED,
    SYSTEM_EVENT_USER_JOURNEY_UPDATED,
};
use service_com_amazonaws_resiliencehubv2_ngrhservicecore::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The modelled routes these suites drive, from the crate's `OPERATIONS.md`.
const CREATE_SYSTEM: &str = "/v2/create-system";
const UPDATE_SYSTEM: &str = "/v2/update-system";
const DELETE_SYSTEM: &str = "/v2/delete-system";
const GET_SYSTEM: &str = "/v2/get-system";
const CREATE_USER_JOURNEY: &str = "/v2/create-user-journey";
const UPDATE_USER_JOURNEY: &str = "/v2/update-user-journey";
const DELETE_USER_JOURNEY: &str = "/v2/delete-user-journey";
const LIST_USER_JOURNEYS: &str = "/v2/list-user-journeys";
const CREATE_SERVICE: &str = "/v2/create-service";
const CREATE_POLICY: &str = "/v2/create-policy";
const UPDATE_SERVICE: &str = "/v2/update-service";
const DELETE_SERVICE: &str = "/v2/delete-service";
const LIST_SYSTEM_EVENTS: &str = "/v2/list-system-events";

/// A SigV4 `Authorization` header whose credential scope names this service's signing name
/// (`resiliencehub`) and the Region ARNs are minted in. Signature verification is off for
/// these tests, so the value only has to parse.
const SIGNED: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDTESTONLY00000000/20260101/us-east-1/resiliencehub/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0123456789abcdef";

/// A `SystemEventType` value this crate's implemented mutations never cause, so no stored
/// event carries it.
///
/// SOURCE: `smithy_query(query="shape", shape="SystemEventType")` publishes `SYSTEM_DELETED`
/// among its values; the log lives inside the system's own record, so a delete leaves no log
/// for its own event to sit in.
const UNCAUSED_EVENT_TYPE: &str = "SYSTEM_DELETED";

/// An emulator holding only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body
        .map(|value| serde_json::to_vec(&value).expect("a JSON body serializes"))
        .unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", SIGNED)
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(payload))
        .expect("a well-formed request");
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

/// The modelled error code of a refusal, from the restJson1 `__type` discriminator.
fn error_code(body: &Value) -> String {
    body["__type"]
        .as_str()
        .unwrap_or("<no __type>")
        .rsplit(['#', ':'])
        .next()
        .unwrap_or("<no __type>")
        .to_string()
}

async fn list_events(router: &MultiServiceRouter, query: &str) -> (u16, Value) {
    call(router, "GET", &format!("{LIST_SYSTEM_EVENTS}?{query}"), None).await
}

/// Every event of `system_arn`'s log, read in one page.
async fn whole_log(router: &MultiServiceRouter, system_arn: &str) -> Vec<Value> {
    let (status, body) = list_events(
        router,
        &format!("systemArn={system_arn}&maxResults={MAX_RESULTS_MAX}"),
    )
    .await;
    assert_eq!(status, 200, "reading the whole log: got {body:?}");
    assert!(
        body.get("nextToken").is_none(),
        "reading the whole log: a page holding every event carries no token, got {body:?}"
    );
    events_of(&body)
}

/// The `events` member of a listing, as a list.
fn events_of(body: &Value) -> Vec<Value> {
    body["events"]
        .as_array()
        .unwrap_or_else(|| panic!("no events list in {body:?}"))
        .clone()
}

/// The `eventType` of each event, in the order reported.
fn types_of(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .map(|event| event["eventType"].as_str().unwrap_or("<none>").to_string())
        .collect()
}

/// What each event STATES: its `eventType` and the `description` it words the change with, in
/// the order reported.
fn stated_changes(events: &[Value]) -> Vec<(String, String)> {
    events
        .iter()
        .map(|event| {
            (
                event["eventType"].as_str().unwrap_or("<none>").to_string(),
                event["eventDetails"]["description"]
                    .as_str()
                    .unwrap_or("<none>")
                    .to_string(),
            )
        })
        .collect()
}

/// The `eventId` of each event, in the order reported.
fn ids_of(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .map(|event| event["eventId"].as_str().unwrap_or("<none>").to_string())
        .collect()
}

/// The instant an event reports, in milliseconds since the epoch.
///
/// restJson1 renders a `Timestamp` as epoch seconds, so the member is a number; a string
/// rendering is read too, so the helper states the instant rather than the encoding.
fn millis_of(event: &Value) -> i64 {
    let at = &event["timestamp"];
    let seconds = at
        .as_f64()
        .or_else(|| at.as_str().and_then(|text| text.parse::<f64>().ok()))
        .unwrap_or_else(|| panic!("no numeric timestamp in {event:?}"));
    (seconds * 1000.0).round() as i64
}

/// `millis` as the ISO-8601 instant a `@httpQuery` timestamp is carried as.
///
/// SOURCE: Smithy binds a `@httpQuery` timestamp with the `date-time` format by default, so
/// the window bounds go on the query string in that form.
fn as_query_instant(millis: i64) -> String {
    ::aws_smithy_types::DateTime::from_millis(millis)
        .fmt(::aws_smithy_types::date_time::Format::DateTime)
        .expect("a representable instant")
}

/// Whether `value` has the modelled `Uuid` form: 36 characters, 8-4-4-4-12 lower-case hex.
///
/// SOURCE: `smithy_query(query="shape", shape="SystemEvent")` types `eventId` as `Uuid` with
/// `length {min: 36, max: 36}` and the 8-4-4-4-12 pattern.
fn is_uuid(value: &str) -> bool {
    let groups: Vec<&str> = value.split('-').collect();
    groups.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&groups)
            .all(|(width, group)| group.len() == *width)
        && groups
            .iter()
            .all(|group| group.chars().all(|c| c.is_ascii_hexdigit() && !c.is_uppercase()))
}

/// Create a system named `name` and answer its ARN.
async fn create_system(router: &MultiServiceRouter, name: &str) -> String {
    let (status, body) = call(router, "POST", CREATE_SYSTEM, Some(json!({"name": name}))).await;
    assert_eq!(status, 200, "creating system {name}: got {body:?}");
    body["system"]["systemArn"]
        .as_str()
        .unwrap_or_else(|| panic!("no system.systemArn in {body:?}"))
        .to_string()
}

/// Create a user journey on `system_arn` and answer its id.
async fn create_journey(
    router: &MultiServiceRouter,
    system_arn: &str,
    body: Value,
) -> (String, Value) {
    let mut request = body;
    request["systemArn"] = json!(system_arn);
    let (status, body) = call(router, "POST", CREATE_USER_JOURNEY, Some(request)).await;
    assert_eq!(status, 200, "creating a user journey: got {body:?}");
    let id = body["userJourney"]["userJourneyId"]
        .as_str()
        .unwrap_or_else(|| panic!("no userJourney.userJourneyId in {body:?}"))
        .to_string();
    (id, body)
}

/// Create a service associating `association`, and answer its ARN.
async fn create_service(
    router: &MultiServiceRouter,
    name: &str,
    associated: Value,
) -> String {
    let (status, body) = call(
        router,
        "POST",
        CREATE_SERVICE,
        Some(json!({
            "name": name,
            "regions": ["us-east-1"],
            "permissionModel": {"invokerRoleName": "ResilienceHubRole"},
            "associatedSystems": associated,
        })),
    )
    .await;
    assert_eq!(status, 200, "creating service {name}: got {body:?}");
    body["service"]["serviceArn"]
        .as_str()
        .unwrap_or_else(|| panic!("no service.serviceArn in {body:?}"))
        .to_string()
}

/// What each event STATES, read back from `system_arn`'s whole log.
async fn stated_log(router: &MultiServiceRouter, system_arn: &str) -> Vec<(String, String)> {
    stated_changes(&whole_log(router, system_arn).await)
}

/// Create a resilience policy named `name` and answer its ARN.
async fn create_policy(router: &MultiServiceRouter, name: &str) -> String {
    let (status, body) = call(
        router,
        "POST",
        CREATE_POLICY,
        Some(json!({"name": name, "availabilitySlo": {"target": 99.9}})),
    )
    .await;
    assert_eq!(status, 200, "creating policy {name}: got {body:?}");
    body["policy"]["policyArn"]
        .as_str()
        .unwrap_or_else(|| panic!("no policy.policyArn in {body:?}"))
        .to_string()
}

/// One step of the mutation table: a call, and the events it must append to the log — each as
/// the `eventType` it carries and the `description` it states the change with.
struct Step {
    case: &'static str,
    appended: Vec<(&'static str, String)>,
}

/// What a seeded system's log holds: its ARN, the events in recording order, and the resources
/// the steps created (so a metadata assertion can be backed by them).
struct Seeded {
    system_arn: String,
    /// One `(eventType, description)` per entry, in recording order.
    expected: Vec<(String, String)>,
    /// The journey that lives through the whole seeding, and its name.
    journey_id: String,
    journey_name: String,
    /// The journey the seeding created and then deleted, with its name.
    deleted_journey_id: String,
    deleted_journey_name: String,
    service_arn: String,
    service_name: String,
    /// The policy the journeys were first held to.
    first_policy_arn: String,
}

impl Seeded {
    /// The `eventType` of each expected entry, in recording order.
    fn expected_types(&self) -> Vec<String> {
        self.expected.iter().map(|(kind, _)| kind.clone()).collect()
    }
}

/// Drive one mutation of every kind this crate implements against one system, asserting after
/// each that the log grew by exactly the events that mutation causes, in order, each stating
/// the change in the service's own wording.
///
/// This is the TABLE over the mutation class: one row per kind of change (the system itself,
/// its user journeys as they are created, updated and deleted, the policies those journeys
/// name, and the services that reference it as they associate and disassociate), each asserted
/// against the log the previous rows left behind.
async fn seed_log(router: &MultiServiceRouter) -> Seeded {
    let mut expected: Vec<(String, String)> = Vec::new();
    let assert_step =
        |step: Step, reported: Vec<(String, String)>, expected: &mut Vec<(String, String)>| {
            for (kind, description) in &step.appended {
                expected.push(((*kind).to_string(), description.clone()));
            }
            assert_eq!(
                &reported, expected,
                "case {:?}: the log must hold exactly the events the mutations so far caused, \
                 in recording order, each stating its change",
                step.case
            );
        };

    let first_policy = "event-log-first-policy".to_string();
    let second_policy = "event-log-second-policy".to_string();
    let first_policy_arn = create_policy(router, &first_policy).await;
    let second_policy_arn = create_policy(router, &second_policy).await;

    let system_name = "event-log-system";
    let system_arn = create_system(router, system_name).await;
    assert_step(
        Step {
            case: "CreateSystem",
            appended: vec![(SYSTEM_EVENT_CREATED, format!("{system_name} system created"))],
        },
        stated_log(router, &system_arn).await,
        &mut expected,
    );

    // A journey created naming a policy: the journey's own creation, and the policy it put in
    // reach of the system.
    let journey_name = "checkout-journey".to_string();
    let (journey_id, _) = create_journey(
        router,
        &system_arn,
        json!({
            "name": journey_name.clone(),
            "description": "paying for a basket",
            "policyArn": first_policy_arn,
        }),
    )
    .await;
    assert_step(
        Step {
            case: "CreateUserJourney naming a policy",
            appended: vec![
                (
                    SYSTEM_EVENT_USER_JOURNEY_CREATED,
                    format!("{journey_name} user journey created"),
                ),
                (
                    SYSTEM_EVENT_POLICY_ASSOCIATED,
                    format!("{first_policy} policy associated"),
                ),
            ],
        },
        stated_log(router, &system_arn).await,
        &mut expected,
    );

    let (status, body) = call(
        router,
        "POST",
        UPDATE_USER_JOURNEY,
        Some(json!({
            "systemArn": system_arn,
            "userJourneyId": journey_id,
            "description": "paying for a basket, end to end",
        })),
    )
    .await;
    assert_eq!(status, 200, "updating a user journey: got {body:?}");
    assert_step(
        Step {
            case: "UpdateUserJourney changing the description",
            appended: vec![(
                SYSTEM_EVENT_USER_JOURNEY_UPDATED,
                format!("{journey_name} user journey updated"),
            )],
        },
        stated_log(router, &system_arn).await,
        &mut expected,
    );

    // The same journey held to ANOTHER policy: the one it dropped and the one it took on are
    // each a change to which policies reach the system.
    let (status, body) = call(
        router,
        "POST",
        UPDATE_USER_JOURNEY,
        Some(json!({
            "systemArn": system_arn,
            "userJourneyId": journey_id,
            "policyArn": second_policy_arn,
        })),
    )
    .await;
    assert_eq!(status, 200, "changing the journey's policy: got {body:?}");
    assert_step(
        Step {
            case: "UpdateUserJourney changing the policy",
            appended: vec![
                (
                    SYSTEM_EVENT_USER_JOURNEY_UPDATED,
                    format!("{journey_name} user journey updated"),
                ),
                (
                    SYSTEM_EVENT_POLICY_DISASSOCIATED,
                    format!("{first_policy} policy disassociated"),
                ),
                (
                    SYSTEM_EVENT_POLICY_ASSOCIATED,
                    format!("{second_policy} policy associated"),
                ),
            ],
        },
        stated_log(router, &system_arn).await,
        &mut expected,
    );

    // The same policy restated is no change to the references, so only the update itself is
    // recorded.
    let (status, body) = call(
        router,
        "POST",
        UPDATE_USER_JOURNEY,
        Some(json!({
            "systemArn": system_arn,
            "userJourneyId": journey_id,
            "policyArn": second_policy_arn,
        })),
    )
    .await;
    assert_eq!(status, 200, "restating the journey's policy: got {body:?}");
    assert_step(
        Step {
            case: "UpdateUserJourney restating the same policy",
            appended: vec![(
                SYSTEM_EVENT_USER_JOURNEY_UPDATED,
                format!("{journey_name} user journey updated"),
            )],
        },
        stated_log(router, &system_arn).await,
        &mut expected,
    );

    // A service that references the system through that journey: the association is a change
    // to the system too, so the system's log records it.
    let service_name = "event-log-service".to_string();
    let service_arn = create_service(
        router,
        &service_name,
        json!([{"systemArn": system_arn, "userJourneyIds": [journey_id]}]),
    )
    .await;
    assert_step(
        Step {
            case: "CreateService associating the system",
            appended: vec![(
                SYSTEM_EVENT_SERVICE_ASSOCIATED,
                format!("{service_name} service associated"),
            )],
        },
        stated_log(router, &system_arn).await,
        &mut expected,
    );

    // The same service dropping the association: a disassociation of the system.
    let (status, body) = call(
        router,
        "POST",
        UPDATE_SERVICE,
        Some(json!({"serviceArn": service_arn, "associatedSystems": []})),
    )
    .await;
    assert_eq!(status, 200, "dropping the association: got {body:?}");
    assert_step(
        Step {
            case: "UpdateService dropping the association",
            appended: vec![(
                SYSTEM_EVENT_SERVICE_DISASSOCIATED,
                format!("{service_name} service disassociated"),
            )],
        },
        stated_log(router, &system_arn).await,
        &mut expected,
    );

    // And establishing it again, this time naming no journey.
    let (status, body) = call(
        router,
        "POST",
        UPDATE_SERVICE,
        Some(json!({
            "serviceArn": service_arn,
            "associatedSystems": [{"systemArn": system_arn}],
        })),
    )
    .await;
    assert_eq!(status, 200, "re-establishing the association: got {body:?}");
    assert_step(
        Step {
            case: "UpdateService re-establishing the association",
            appended: vec![(
                SYSTEM_EVENT_SERVICE_ASSOCIATED,
                format!("{service_name} service associated"),
            )],
        },
        stated_log(router, &system_arn).await,
        &mut expected,
    );

    // A second journey, created naming a policy and then deleted, so the log holds a delete
    // and the policy reference it took with it.
    let deleted_journey_name = "retired-journey".to_string();
    let (deleted_journey_id, _) = create_journey(
        router,
        &system_arn,
        json!({"name": deleted_journey_name.clone(), "policyArn": first_policy_arn}),
    )
    .await;
    assert_step(
        Step {
            case: "CreateUserJourney for the journey that is deleted",
            appended: vec![
                (
                    SYSTEM_EVENT_USER_JOURNEY_CREATED,
                    format!("{deleted_journey_name} user journey created"),
                ),
                (
                    SYSTEM_EVENT_POLICY_ASSOCIATED,
                    format!("{first_policy} policy associated"),
                ),
            ],
        },
        stated_log(router, &system_arn).await,
        &mut expected,
    );

    let (status, body) = call(
        router,
        "POST",
        DELETE_USER_JOURNEY,
        Some(json!({"systemArn": system_arn, "userJourneyId": deleted_journey_id})),
    )
    .await;
    assert_eq!(status, 200, "deleting a user journey: got {body:?}");
    assert_step(
        Step {
            case: "DeleteUserJourney",
            appended: vec![
                (
                    SYSTEM_EVENT_USER_JOURNEY_DELETED,
                    format!("{deleted_journey_name} user journey deleted"),
                ),
                (
                    SYSTEM_EVENT_POLICY_DISASSOCIATED,
                    format!("{first_policy} policy disassociated"),
                ),
            ],
        },
        stated_log(router, &system_arn).await,
        &mut expected,
    );

    // An update of the system itself changes none of the resources the modelled
    // `SystemEventType` values name, so it appends nothing — stated here as a row of the same
    // table, so a mutation that quietly started logging would be caught.
    let (status, body) = call(
        router,
        "POST",
        UPDATE_SYSTEM,
        Some(json!({"systemArn": system_arn, "description": "the checkout system"})),
    )
    .await;
    assert_eq!(status, 200, "updating the system: got {body:?}");
    assert_step(
        Step {
            case: "UpdateSystem",
            appended: vec![],
        },
        stated_log(router, &system_arn).await,
        &mut expected,
    );

    Seeded {
        system_arn,
        expected,
        journey_id,
        journey_name,
        deleted_journey_id,
        deleted_journey_name,
        service_arn,
        service_name,
        first_policy_arn,
    }
}

/// RULE: every mutation of a system, of a user journey inside it, or of which services
/// reference it appends one entry per change it made, typed by what it changed, and every
/// member of each entry is read back from what was stored.
#[tokio::test]
async fn every_mutation_of_a_system_is_recorded_in_its_event_log() {
    let router = emulator();
    let seeded = seed_log(&router).await;
    let events = whole_log(&router, &seeded.system_arn).await;

    assert_eq!(
        stated_changes(&events),
        seeded.expected,
        "case the whole log: expected one entry per change made, in recording order, each \
         stating its change, got {events:?}"
    );

    let ids: BTreeSet<String> = ids_of(&events).into_iter().collect();
    assert_eq!(
        ids.len(),
        events.len(),
        "case the whole log: every event carries its own eventId, got {events:?}"
    );

    for event in &events {
        let case = event["eventType"].as_str().unwrap_or("<none>").to_string();
        let event_id = event["eventId"].as_str().unwrap_or_default();
        assert!(
            is_uuid(event_id),
            "case {case}: eventId must have the modelled Uuid form, got {event_id:?}"
        );
        assert_eq!(
            event["systemArn"].as_str(),
            Some(seeded.system_arn.as_str()),
            "case {case}: an event names the system whose log it is, got {event:?}"
        );
        assert_eq!(
            event["actor"]["type"].as_str(),
            Some(ACTOR_TYPE_USER),
            "case {case}: a change a request made carries a USER actor, got {event:?}"
        );
        assert!(
            event["actor"]["principalId"]
                .as_str()
                .is_some_and(|id| !id.is_empty()),
            "case {case}: the actor names the principal that caused the change, got {event:?}"
        );
        assert_eq!(
            event["actor"]["accountId"].as_str(),
            Some(::engine::emulator_account_id()),
            "case {case}: the actor names the account the system belongs to, got {event:?}"
        );
        assert!(
            event["eventDetails"]["title"]
                .as_str()
                .is_some_and(|title| !title.is_empty()),
            "case {case}: an event carries its title, got {event:?}"
        );
        assert!(
            event["eventDetails"]["description"]
                .as_str()
                .is_some_and(|text| !text.is_empty()),
            "case {case}: an event carries its description, got {event:?}"
        );
    }

    // The metadata of an event is BACKED by the resource the change was made to: the journey
    // events name the journey that was created, updated and deleted, and the service events
    // name the service and the journeys the association linked them through.
    let created = events
        .iter()
        .find(|event| event["eventType"] == json!(SYSTEM_EVENT_USER_JOURNEY_CREATED))
        .unwrap_or_else(|| panic!("no {SYSTEM_EVENT_USER_JOURNEY_CREATED} event in {events:?}"));
    assert_eq!(
        created["eventDetails"]["eventMetadata"]["systemUserJourneyCreated"]["userJourneyName"],
        json!(seeded.journey_name),
        "case {SYSTEM_EVENT_USER_JOURNEY_CREATED}: the metadata names the journey that was \
         created, got {created:?}"
    );

    let updated = events
        .iter()
        .find(|event| event["eventType"] == json!(SYSTEM_EVENT_USER_JOURNEY_UPDATED))
        .unwrap_or_else(|| panic!("no {SYSTEM_EVENT_USER_JOURNEY_UPDATED} event in {events:?}"));
    assert_eq!(
        updated["eventDetails"]["eventMetadata"]["systemUserJourneyUpdated"],
        json!({
            "userJourneyName": seeded.journey_name,
            "changes": {
                "journeyDescription": {
                    "oldValue": "paying for a basket",
                    "newValue": "paying for a basket, end to end",
                },
            },
        }),
        "case {SYSTEM_EVENT_USER_JOURNEY_UPDATED}: the metadata reports the journey and what \
         the update changed, got {updated:?}"
    );

    let deleted = events
        .iter()
        .find(|event| event["eventType"] == json!(SYSTEM_EVENT_USER_JOURNEY_DELETED))
        .unwrap_or_else(|| panic!("no {SYSTEM_EVENT_USER_JOURNEY_DELETED} event in {events:?}"));
    assert_eq!(
        deleted["eventDetails"]["eventMetadata"]["systemUserJourneyDeleted"]["userJourneyName"],
        json!(seeded.deleted_journey_name),
        "case {SYSTEM_EVENT_USER_JOURNEY_DELETED}: the metadata names the journey that was \
         deleted, got {deleted:?}"
    );
    assert_ne!(
        seeded.deleted_journey_id, seeded.journey_id,
        "case the seeded journeys: each create mints its own identifier"
    );

    // An update that changed no description reports no description change: `changes` is what
    // the update DID, not a restatement of the journey.
    let policy_change = events
        .iter()
        .filter(|event| event["eventType"] == json!(SYSTEM_EVENT_USER_JOURNEY_UPDATED))
        .nth(1)
        .unwrap_or_else(|| panic!("no second {SYSTEM_EVENT_USER_JOURNEY_UPDATED} in {events:?}"));
    assert_eq!(
        policy_change["eventDetails"]["eventMetadata"]["systemUserJourneyUpdated"]["changes"],
        json!({}),
        "case {SYSTEM_EVENT_USER_JOURNEY_UPDATED} without a description change: the change set \
         reports nothing the update did not do, got {policy_change:?}"
    );

    // A policy event names the policy the journey took on, by name and ARN.
    let policy_associated = events
        .iter()
        .find(|event| event["eventType"] == json!(SYSTEM_EVENT_POLICY_ASSOCIATED))
        .unwrap_or_else(|| panic!("no {SYSTEM_EVENT_POLICY_ASSOCIATED} event in {events:?}"));
    assert_eq!(
        policy_associated["eventDetails"]["eventMetadata"]["systemPolicyAssociated"],
        json!({
            "policyName": "event-log-first-policy",
            "policyArn": seeded.first_policy_arn,
        }),
        "case {SYSTEM_EVENT_POLICY_ASSOCIATED}: the metadata is read from the policy the \
         journey named, got {policy_associated:?}"
    );

    let associated = events
        .iter()
        .find(|event| event["eventType"] == json!(SYSTEM_EVENT_SERVICE_ASSOCIATED))
        .unwrap_or_else(|| panic!("no {SYSTEM_EVENT_SERVICE_ASSOCIATED} event in {events:?}"));
    let metadata = &associated["eventDetails"]["eventMetadata"]["systemServiceAssociated"];
    assert_eq!(
        metadata["serviceArn"],
        json!(seeded.service_arn),
        "case {SYSTEM_EVENT_SERVICE_ASSOCIATED}: the metadata names the service that was \
         associated, got {associated:?}"
    );
    assert_eq!(
        metadata["serviceName"],
        json!(seeded.service_name),
        "case {SYSTEM_EVENT_SERVICE_ASSOCIATED}: the metadata names the service that was \
         associated, got {associated:?}"
    );
    assert_eq!(
        metadata["userJourneys"],
        json!([seeded.journey_name]),
        "case {SYSTEM_EVENT_SERVICE_ASSOCIATED}: the metadata names the journeys the \
         association linked, got {associated:?}"
    );

    // The journey's own created event reports the services associated with it: none when it
    // was created, since the service that references it came later.
    assert!(
        created["eventDetails"]["eventMetadata"]["systemUserJourneyCreated"]
            .get("associatedServices")
            .is_none(),
        "case {SYSTEM_EVENT_USER_JOURNEY_CREATED}: no service referenced the journey when it \
         was created, got {created:?}"
    );
}

/// RULE: `eventTypes` keeps the entries whose type the request names and nothing else; a
/// request naming none reports every type.
#[tokio::test]
async fn the_event_type_filter_keeps_exactly_the_types_it_names() {
    let router = emulator();
    let seeded = seed_log(&router).await;
    let whole = whole_log(&router, &seeded.system_arn).await;

    // Each row is a filter set, differing in how many types it names, whether a named type has
    // entries, and whether one type is named twice.
    let kinds = |named: &[&str]| -> Vec<String> { named.iter().map(|k| k.to_string()).collect() };
    let rows: Vec<(&str, Vec<String>)> = vec![
        ("no filter", kinds(&[])),
        ("one type with one entry", kinds(&[SYSTEM_EVENT_CREATED])),
        (
            "one type with several entries",
            kinds(&[SYSTEM_EVENT_USER_JOURNEY_CREATED]),
        ),
        (
            "two types",
            kinds(&[
                SYSTEM_EVENT_USER_JOURNEY_UPDATED,
                SYSTEM_EVENT_USER_JOURNEY_DELETED,
            ]),
        ),
        (
            "a type with entries and one without",
            kinds(&[SYSTEM_EVENT_SERVICE_ASSOCIATED, UNCAUSED_EVENT_TYPE]),
        ),
        ("a type with no entries", kinds(&[UNCAUSED_EVENT_TYPE])),
        (
            "the same type named twice",
            kinds(&[
                SYSTEM_EVENT_SERVICE_DISASSOCIATED,
                SYSTEM_EVENT_SERVICE_DISASSOCIATED,
            ]),
        ),
        (
            "every type the log holds",
            seeded
                .expected_types()
                .into_iter()
                .collect::<BTreeSet<String>>()
                .into_iter()
                .collect(),
        ),
    ];

    for (case, wanted) in rows {
        let mut query = format!(
            "systemArn={}&maxResults={MAX_RESULTS_MAX}",
            seeded.system_arn
        );
        for kind in &wanted {
            query.push_str(&format!("&eventTypes={kind}"));
        }
        let (status, body) = list_events(&router, &query).await;
        assert_eq!(status, 200, "case {case:?}: got {body:?}");
        let reported = events_of(&body);
        let expected: Vec<Value> = whole
            .iter()
            .filter(|event| {
                wanted.is_empty()
                    || wanted
                        .iter()
                        .any(|kind| event["eventType"] == json!(kind.as_str()))
            })
            .cloned()
            .collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: the listing must report exactly the log's entries of the named \
             types, in log order"
        );
    }
}

/// RULE: pages partition the log — walking `nextToken` at any page size reports every entry
/// the same filter reports unpaged, exactly once, in the same order, and the last page carries
/// no token. A request carrying no `maxResults` is served at the modelled default, which is
/// wider than the seeded log, so it reports the whole log in one page.
#[tokio::test]
async fn the_pages_partition_the_log_at_every_page_size() {
    let router = emulator();
    let seeded = seed_log(&router).await;
    let whole = whole_log(&router, &seeded.system_arn).await;
    assert!(
        whole.len() > 3,
        "the seeded log must be long enough to page, got {} entries",
        whole.len()
    );

    let (status, body) =
        list_events(&router, &format!("systemArn={}", seeded.system_arn)).await;
    assert_eq!(status, 200, "case no maxResults: got {body:?}");
    assert_eq!(
        events_of(&body),
        whole,
        "case no maxResults: the modelled default page size reports the whole log"
    );

    // Each row is a page size: the smallest page, one that divides the log, one that does not,
    // one exactly the log's length, and the modelled maximum.
    let page_sizes = [
        MAX_RESULTS_MIN,
        2,
        3,
        i32::try_from(whole.len()).unwrap_or(MAX_RESULTS_MAX),
        MAX_RESULTS_MAX,
    ];
    let filters: [(&str, &[&str]); 2] = [
        ("unfiltered", &[]),
        (
            "filtered to two types",
            &[
                SYSTEM_EVENT_USER_JOURNEY_CREATED,
                SYSTEM_EVENT_SERVICE_ASSOCIATED,
            ],
        ),
    ];

    for (filter_case, wanted) in filters {
        let expected: Vec<Value> = whole
            .iter()
            .filter(|event| {
                wanted.is_empty() || wanted.iter().any(|kind| event["eventType"] == json!(*kind))
            })
            .cloned()
            .collect();
        for page_size in page_sizes {
            let case = format!("{filter_case} at maxResults={page_size}");
            let mut walked: Vec<Value> = Vec::new();
            let mut token: Option<String> = None;
            // One more round than pages are needed, so a token that never clears is caught
            // instead of looping forever.
            for _ in 0..=expected.len() + 1 {
                let mut query =
                    format!("systemArn={}&maxResults={page_size}", seeded.system_arn);
                for kind in wanted {
                    query.push_str(&format!("&eventTypes={kind}"));
                }
                if let Some(carried) = token.as_deref() {
                    query.push_str(&format!("&nextToken={carried}"));
                }
                let (status, body) = list_events(&router, &query).await;
                assert_eq!(status, 200, "case {case:?}: got {body:?}");
                let page = events_of(&body);
                assert!(
                    page.len() <= page_size as usize,
                    "case {case:?}: a page holds at most maxResults entries, got {page:?}"
                );
                walked.extend(page);
                token = body["nextToken"].as_str().map(str::to_string);
                if token.is_none() {
                    break;
                }
            }
            assert!(
                token.is_none(),
                "case {case:?}: the last page must carry no nextToken, got {token:?}"
            );
            assert_eq!(
                walked, expected,
                "case {case:?}: the pages together must be exactly the unpaged listing, each \
                 entry once, in log order"
            );
        }
    }
}

/// RULE: `startTime` and `endTime` keep the entries whose instant falls in the window, both
/// bounds included; a window the log falls outside of reports nothing.
#[tokio::test]
async fn the_time_window_keeps_the_entries_inside_it() {
    let router = emulator();
    let seeded = seed_log(&router).await;
    let whole = whole_log(&router, &seeded.system_arn).await;
    let instants: Vec<i64> = whole.iter().map(millis_of).collect();
    let first = *instants.iter().min().expect("a seeded log");
    let last = *instants.iter().max().expect("a seeded log");
    let hour: i64 = 60 * 60 * 1000;

    // Each row is a window: unbounded on each side, the whole span, a single instant, and
    // windows wholly before and wholly after the log.
    let rows: Vec<(&str, Option<i64>, Option<i64>)> = vec![
        ("no bound", None, None),
        ("from the first instant", Some(first), None),
        ("until the last instant", None, Some(last)),
        ("the whole span", Some(first), Some(last)),
        ("the first instant alone", Some(first), Some(first)),
        ("the last instant alone", Some(last), Some(last)),
        (
            "an hour before the log",
            Some(first - 2 * hour),
            Some(first - hour),
        ),
        (
            "an hour after the log",
            Some(last + hour),
            Some(last + 2 * hour),
        ),
        (
            "a window that closes before it opens",
            Some(last),
            Some(first - hour),
        ),
    ];

    for (case, from, until) in rows {
        let mut query = format!(
            "systemArn={}&maxResults={MAX_RESULTS_MAX}",
            seeded.system_arn
        );
        if let Some(from) = from {
            query.push_str(&format!("&startTime={}", as_query_instant(from)));
        }
        if let Some(until) = until {
            query.push_str(&format!("&endTime={}", as_query_instant(until)));
        }
        let (status, body) = list_events(&router, &query).await;
        assert_eq!(status, 200, "case {case:?}: got {body:?}");
        let reported = events_of(&body);
        let expected: Vec<Value> = whole
            .iter()
            .filter(|event| {
                let at = millis_of(event);
                from.is_none_or(|from| at >= from) && until.is_none_or(|until| at <= until)
            })
            .cloned()
            .collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: the listing must report exactly the entries inside the window"
        );
    }
}

/// RULE: reading the log, the system or its journeys leaves the log exactly as it was — a
/// report is not a change.
#[tokio::test]
async fn reading_the_log_changes_nothing_a_later_caller_sees() {
    let router = emulator();
    let seeded = seed_log(&router).await;
    let before = whole_log(&router, &seeded.system_arn).await;

    for (case, uri) in [
        (
            "ListSystemEvents",
            format!(
                "{LIST_SYSTEM_EVENTS}?systemArn={}&maxResults={MAX_RESULTS_MIN}",
                seeded.system_arn
            ),
        ),
        (
            "GetSystem",
            format!("{GET_SYSTEM}?systemArn={}", seeded.system_arn),
        ),
        (
            "ListUserJourneys",
            format!("{LIST_USER_JOURNEYS}?systemArn={}", seeded.system_arn),
        ),
    ] {
        let (status, body) = call(&router, "GET", &uri, None).await;
        assert_eq!(status, 200, "case {case:?}: got {body:?}");
        let after = whole_log(&router, &seeded.system_arn).await;
        assert_eq!(
            after, before,
            "case {case:?}: a read must leave the log as it was"
        );
    }
}

/// RULE: the log is the log OF one system, so a `systemArn` naming no stored system is refused
/// `ResourceNotFoundException` — including the ARN of a system that was deleted, whose log went
/// with it — and one system's mutations are no part of another's log.
#[tokio::test]
async fn an_arn_naming_no_system_is_refused_rather_than_answered_with_an_empty_log() {
    let router = emulator();
    let seeded = seed_log(&router).await;
    let other = create_system(&router, "event-log-other-system").await;

    // The system is deletable once nothing references it, so the service that holds it goes
    // first.
    let (status, body) = call(
        &router,
        "POST",
        DELETE_SERVICE,
        Some(json!({"serviceArn": seeded.service_arn})),
    )
    .await;
    assert_eq!(status, 200, "deleting the service: got {body:?}");
    // That delete is itself a change to the system: it lost a service.
    let types = types_of(&whole_log(&router, &seeded.system_arn).await);
    assert_eq!(
        types.last().map(String::as_str),
        Some(SYSTEM_EVENT_SERVICE_DISASSOCIATED),
        "case DeleteService: the system records that it lost a service, got {types:?}"
    );

    let (status, body) = call(
        &router,
        "POST",
        DELETE_SYSTEM,
        Some(json!({"systemArn": seeded.system_arn})),
    )
    .await;
    assert_eq!(status, 200, "deleting the system: got {body:?}");

    // Each row is an ARN that names no stored system: the deleted one, and a well-formed ARN
    // of this service's own form that was never minted.
    let never_minted = format!(
        "arn:aws:resiliencehub:us-east-1:{}:system/00000000-0000-4000-8000-000000000000",
        ::engine::emulator_account_id()
    );
    for (case, arn) in [
        ("the ARN of a deleted system", seeded.system_arn.clone()),
        ("an ARN this service never minted", never_minted),
    ] {
        let (status, body) = list_events(&router, &format!("systemArn={arn}&maxResults=10")).await;
        assert_eq!(status, 404, "case {case:?}: got {body:?}");
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: got {body:?}"
        );
    }

    // The other system's log is untouched by any of it: it holds its own create.
    let events = whole_log(&router, &other).await;
    assert_eq!(
        types_of(&events),
        vec![SYSTEM_EVENT_CREATED.to_string()],
        "case a system beside the deleted one: its own log is untouched, got {events:?}"
    );
}

/// RULE: a `nextToken` this service did not issue, and a `maxResults` outside the modelled
/// range, are bad requests — refused `ValidationException` rather than answered with a page.
#[tokio::test]
async fn a_token_this_service_did_not_issue_is_refused() {
    let router = emulator();
    let seeded = seed_log(&router).await;

    // Each row is a token of a different shape: not hex at all, hex of something that is not a
    // position, and hex of a position past every one this store handed out.
    for (case, token) in [
        (
            "a token that is not this service's encoding",
            "not-a-token".to_string(),
        ),
        ("hex of a value that is no position", ::hex::encode("elsewhere")),
        ("hex of a position never handed out", ::hex::encode("999999")),
        ("hex of the zeroth position", ::hex::encode("0")),
    ] {
        let (status, body) = list_events(
            &router,
            &format!("systemArn={}&nextToken={token}", seeded.system_arn),
        )
        .await;
        assert_eq!(status, 400, "case {case:?}: got {body:?}");
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: got {body:?}"
        );
    }

    // `maxResults` is modelled `range 1..100`: each bound is served and each value one past it
    // is refused.
    for (case, max_results, expected) in [
        ("the lowest page size", MAX_RESULTS_MIN, 200),
        ("the highest page size", MAX_RESULTS_MAX, 200),
        ("one below the lowest", MAX_RESULTS_MIN - 1, 400),
        ("one above the highest", MAX_RESULTS_MAX + 1, 400),
    ] {
        let (status, body) = list_events(
            &router,
            &format!("systemArn={}&maxResults={max_results}", seeded.system_arn),
        )
        .await;
        assert_eq!(status, expected, "case {case:?}: got {body:?}");
        if expected == 400 {
            assert_eq!(
                error_code(&body),
                "ValidationException",
                "case {case:?}: got {body:?}"
            );
        }
    }
}
