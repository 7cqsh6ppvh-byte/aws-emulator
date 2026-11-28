// SPDX-License-Identifier: CC0-1.0

//! What an assertion event SAYS: `CreateAssertion` / `UpdateAssertion` /
//! `DeleteAssertion` -> `ListServiceEvents`.
//!
//! The rule under test: the `description` of a service event is the state the change left
//! behind, read from the record the change was made to, not a sentence generated about it —
//! so an assertion event's description is the assertion's own TEXT as it stood at that
//! moment (the text the create supplied, then the text each update supplied), and the delete,
//! which leaves no text to read, states the change itself in fixed text. Which assertion the
//! event is about is already carried by the one `eventMetadata` member the modelled union
//! holds for that event type, so the description does not repeat the id.
//!
//! The suite is a TABLE over the texts an assertion can hold — short, long, punctuated,
//! carrying the id of the assertion itself — and over the three events of one assertion's
//! life, so what is asserted is the relation "description = the text at that moment" rather
//! than any one string.

use serde_json::{json, Value};
use service_com_amazonaws_resiliencehubv2_ngrhservicecore::state::{
    ASSERTION_DELETED_DESCRIPTION, MAX_RESULTS_MAX, SERVICE_EVENT_ASSERTION_CREATED,
    SERVICE_EVENT_ASSERTION_DELETED, SERVICE_EVENT_ASSERTION_UPDATED,
};

use crate::test_configuration::{call, create_service, emulator};

/// The modelled routes this suite drives.
const CREATE_ASSERTION: &str = "/v2/create-assertion";
const UPDATE_ASSERTION: &str = "/v2/update-assertion";
const DELETE_ASSERTION: &str = "/v2/delete-assertion";
const LIST_SERVICE_EVENTS: &str = "/v2/list-service-events";

/// `AssertionText`'s modelled ceiling.
///
/// SOURCE: `smithy_query(query="operation", operation="CreateAssertion")` reports `text`
/// targeting `AssertionText` with `length {min: 1, max: 1000}`.
const ASSERTION_TEXT_MAX_LENGTH: usize = 1000;

/// Every event of `service_arn`'s log whose type is `event_type`.
async fn events_of_type(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    service_arn: &str,
    event_type: &str,
) -> Vec<Value> {
    let (status, body) = call(
        router,
        "GET",
        &format!(
            "{LIST_SERVICE_EVENTS}?serviceArn={service_arn}&maxResults={MAX_RESULTS_MAX}\
             &eventTypes={event_type}"
        ),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: listing the {event_type} events expected HTTP 200, got {status} {body:?}"
    );
    body["events"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no events list in {body:?}"))
        .clone()
}

/// The one event of `event_type` in `service_arn`'s log, with the metadata member
/// `metadata_member` naming `assertion_id`.
async fn single_event(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    service_arn: &str,
    event_type: &str,
    metadata_member: &str,
    assertion_id: &str,
) -> Value {
    let events = events_of_type(router, case, service_arn, event_type).await;
    assert_eq!(
        events.len(),
        1,
        "case {case:?}: expected exactly one {event_type} event, got {events:?}"
    );
    let event = events[0].clone();
    assert_eq!(
        event["eventDetails"]["eventMetadata"][metadata_member]["assertionId"].as_str(),
        Some(assertion_id),
        "case {case:?}: the {event_type} metadata names the assertion it is about, got {event:?}"
    );
    event
}

/// The `description` an event carries.
fn description(case: &str, event: &Value) -> String {
    event["eventDetails"]["description"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: description is @required on ServiceEventDetails, got {event:?}")
        })
        .to_string()
}

/// RULE: an assertion event's description is the assertion's text at the moment of the
/// change, and the delete's is the fixed statement that the assertion is gone.
#[tokio::test]
async fn an_assertion_event_describes_the_assertion_by_its_text() {
    let router = emulator();

    // Rows differ along the TEXT the assertion carries — the two texts of one assertion's
    // life per row — spanning the shortest text the member admits, its modelled ceiling,
    // punctuation and newlines, and a text that itself looks like a generated sentence about
    // an assertion (which a description read from the record cannot be confused with).
    let longest = "t".repeat(ASSERTION_TEXT_MAX_LENGTH);
    let rows: Vec<(&str, String, String)> = vec![
        (
            "a sentence, then another",
            "The checkout path survives the loss of one Availability Zone.".to_string(),
            "The checkout path survives the loss of one Region.".to_string(),
        ),
        (
            "the shortest text the member admits",
            "a".to_string(),
            "b".to_string(),
        ),
        (
            "a text at AssertionText's ceiling, then a short one",
            longest.clone(),
            "shortened".to_string(),
        ),
        (
            "punctuation and newlines",
            "Recovers in <= 15 min;\nno data loss.".to_string(),
            "Recovers in <= 5 min;\tno data loss.".to_string(),
        ),
        (
            "a text shaped like a generated sentence",
            "Assertion 00000000-0000-4000-8000-000000000000 was created.".to_string(),
            "Assertion 00000000-0000-4000-8000-000000000000 was updated.".to_string(),
        ),
    ];

    for (index, (case, created_text, updated_text)) in rows.into_iter().enumerate() {
        // One service per row, so each log holds exactly one assertion's events.
        let service_arn = create_service(&router, case, &format!("EventService-{index}"), None).await;

        let (status, body) = call(
            &router,
            "POST",
            CREATE_ASSERTION,
            Some(json!({"serviceArn": service_arn, "text": created_text})),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: creating the assertion expected HTTP 200, got {status} {body:?}"
        );
        let assertion_id = body["assertion"]["assertionId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no assertion.assertionId in {body:?}"))
            .to_string();

        let created = single_event(
            &router,
            case,
            &service_arn,
            SERVICE_EVENT_ASSERTION_CREATED,
            "assertionCreated",
            &assertion_id,
        )
        .await;
        assert_eq!(
            description(case, &created),
            created_text,
            "case {case:?}: expected the created event to carry the assertion's text, got \
             {created:?}"
        );

        let (status, body) = call(
            &router,
            "POST",
            UPDATE_ASSERTION,
            Some(json!({
                "serviceArn": service_arn,
                "assertionId": assertion_id,
                "text": updated_text,
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: updating the assertion expected HTTP 200, got {status} {body:?}"
        );
        let updated = single_event(
            &router,
            case,
            &service_arn,
            SERVICE_EVENT_ASSERTION_UPDATED,
            "assertionUpdated",
            &assertion_id,
        )
        .await;
        assert_eq!(
            description(case, &updated),
            updated_text,
            "case {case:?}: expected the updated event to carry the text the update supplied, \
             got {updated:?}"
        );
        // The created event still says what the assertion said when it was created: an event
        // is a record of that moment, not a view of the current record.
        let created_again = single_event(
            &router,
            case,
            &service_arn,
            SERVICE_EVENT_ASSERTION_CREATED,
            "assertionCreated",
            &assertion_id,
        )
        .await;
        assert_eq!(
            description(case, &created_again),
            created_text,
            "case {case:?}: the created event must not be rewritten by a later update, got \
             {created_again:?}"
        );

        let (status, body) = call(
            &router,
            "POST",
            DELETE_ASSERTION,
            Some(json!({"serviceArn": service_arn, "assertionId": assertion_id})),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: deleting the assertion expected HTTP 200, got {status} {body:?}"
        );
        let deleted = single_event(
            &router,
            case,
            &service_arn,
            SERVICE_EVENT_ASSERTION_DELETED,
            "assertionDeleted",
            &assertion_id,
        )
        .await;
        assert_eq!(
            description(case, &deleted),
            ASSERTION_DELETED_DESCRIPTION,
            "case {case:?}: expected the deleted event's fixed description, got {deleted:?}"
        );
    }
}
