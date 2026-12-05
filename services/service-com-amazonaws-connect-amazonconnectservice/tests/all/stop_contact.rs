// SPDX-License-Identifier: CC0-1.0

//! `StopContact`: ending one contact of an instance, driven over HTTP through the same
//! `MultiServiceRouter` the emulator serves with.
//!
//! RULE: a stop ENDS the contact its members resolve to — the contact disconnected at the
//! instant of the call, which is what a contact read then reports as its
//! `DisconnectTimestamp` beside the `DisconnectReason$Code` the call carried, and the chat
//! session the Connect Participant Service serves for it is disconnected and its
//! connection tokens released, so no later data-plane call of that chat is served — while a
//! contact that has ALREADY disconnected is left exactly as it disconnected, and a request
//! that resolves no contact ends nothing and is refused in the words of the resource it
//! could not resolve. Never a 501, which is not a response AWS emits for a published
//! operation.
//!
//! The tables span what the rule generalises over: which `DisconnectReason` the stop
//! carried (none at all, a reason carrying no code, and three codes), which optional
//! members the chat was started with, both sides of the chat's own window, and each reason a
//! request resolves nothing (an absent contact, another instance's contact, an absent
//! instance, an identifier no minted id takes, each member omitted, and each member past
//! its own modelled `@length` bound).

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_connect_amazonconnectservice::state::{
    self as connect_state, ChatContactRecord,
};

use super::harness::{connect_managed, Answer, Connect};

/// An identifier of the form this service mints that names nothing, so a row can address a
/// resource that was never stored.
const ABSENT_ID: &str = "11111111-2222-3333-4444-555555555555";

/// The sentence this operation's `ContactNotFoundException` carries — the error shape's own
/// documented sentence (`smithy_query(query="shape",shape="ContactNotFoundException")`) —
/// written out here rather than read off the implementation so the suite pins the text.
const CONTACT_NOT_FOUND: &str = "The contact with the specified ID does not exist.";

/// The sentence this service states for a resource it never held, which is what an instance
/// this account does not hold is refused with.
const RESOURCE_NOT_FOUND: &str = "Resource not found";

/// The modelled `@length` maxima of the two members this operation takes
/// (`smithy_query(query="operation",operation="StopContact")` -> `ContactId` len 1..256,
/// `InstanceId` len 1..100): the bounds a row sits past.
const CONTACT_ID_MAX_LENGTH: usize = 256;
/// See [`CONTACT_ID_MAX_LENGTH`].
const INSTANCE_ID_MAX_LENGTH: usize = 100;

impl Connect {
    /// `StopContact`: `POST /contact/stop`.
    async fn stop_contact(&self, body: Value) -> Answer {
        self.send_answer("POST", "/contact/stop", Some(body)).await
    }

    /// `DescribeContact`: `GET /contacts/{InstanceId}/{ContactId}`, asserting the read
    /// itself succeeded and handing back the `Contact` it reports.
    async fn contact(&self, case: &str, instance_id: &str, contact_id: &str) -> Value {
        let answer = self
            .send_answer("GET", &format!("/contacts/{instance_id}/{contact_id}"), None)
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: DescribeContact expected HTTP 200, got {} {} {}",
            answer.status, answer.error_code, answer.body
        );
        answer.body["Contact"].clone()
    }

    /// `StartChatContact`: `PUT /contact/chat`, with `extra`'s members merged onto a
    /// minimal body that asks for a connection, handing back the contact it started.
    async fn start_chat_to_stop(&self, instance_id: &str, flow_id: &str, extra: &Value) -> String {
        let mut body = json!({
            "InstanceId": instance_id,
            "ContactFlowId": flow_id,
            "ParticipantDetails": { "DisplayName": "Customer Pat" },
            // A chat with a connection open on it, so a stop has a data plane to end.
            "ConnectionTypes": ["CONNECTION_CREDENTIALS"],
        });
        for (member, value) in extra.as_object().expect("the row's extra members") {
            body[member.as_str()] = value.clone();
        }
        let started = self.send_answer("PUT", "/contact/chat", Some(body)).await;
        assert_eq!(
            started.status, 200,
            "setup: StartChatContact got {} {}",
            started.status, started.body
        );
        started.body["ContactId"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "setup: StartChatContact answers a ContactId, got {}",
                    started.body
                )
            })
            .to_string()
    }
}

/// A live instance with its default flows: `(InstanceId, the inbound flow's id)` — the flow
/// a chat is started against.
async fn live_instance(connect: &Connect, alias: &str) -> (String, String) {
    let (instance_id, _) = connect.create_instance(connect_managed(alias)).await;
    let flows = connect
        .send_answer(
            "GET",
            &format!("/contact-flows-summary/{instance_id}?contactFlowTypes=CONTACT_FLOW"),
            None,
        )
        .await;
    assert_eq!(
        flows.status, 200,
        "setup: ListContactFlows got {} {}",
        flows.status, flows.body
    );
    let flow_id = flows.body["ContactFlowSummaryList"][0]["Id"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "setup: the instance has a CONTACT_FLOW flow, got {}",
                flows.body
            )
        })
        .to_string();
    (instance_id, flow_id)
}

/// The chat session the Connect Participant Service serves for `contact_id`, as
/// `(whether its participant is still connected, how many connection tokens reach it)` —
/// read out of the same shared engine both services' handlers use, which is where the
/// operations that send a message or open a connection read it.
fn served_session(connect: &Connect, contact_id: &str) -> Option<(bool, usize)> {
    let sessions = connect_state::chat_session_state(connect.engine())
        .expect("the shared in-memory engine carries the chat-session store");
    let store = sessions.lock();
    let session = store.sessions.get(contact_id)?;
    Some((session.connected, store.connection_count(contact_id)))
}

/// The `DisconnectTimestamp` and `DisconnectReason` a contact reports, as the pair the rule
/// is about.
fn disconnect_of(contact: &Value) -> (Option<f64>, Option<String>) {
    (
        contact["DisconnectTimestamp"].as_f64(),
        contact
            .get("DisconnectReason")
            .and_then(Value::as_str)
            .map(str::to_string),
    )
}

/// RULE: a stop ends the contact it names — the contact disconnects at the instant of the
/// call, reports the code that call carried, and its chat session is disconnected with its
/// connection tokens released — and a repeat of that stop is the same answer and the same
/// state.
///
/// The rows differ in what the stop carried and what the chat was started with, which is
/// what the rule generalises over: no `DisconnectReason` at all, a reason carrying no code,
/// three codes, the shortest chat window the model admits, and a chat carrying optional
/// members of its own.
#[tokio::test]
async fn a_stop_ends_the_contact_and_the_chat_session_it_holds() {
    let connect = Connect::new();
    let (instance_id, flow_id) = live_instance(&connect, "contact-stops").await;

    // (case, the members merged onto the minimal start body, the members merged onto the
    // minimal stop body, the DisconnectReason the read must report afterwards).
    let rows: Vec<(&str, Value, Value, Option<&str>)> = vec![
        (
            "a stop carrying no disconnect reason at all",
            json!({}),
            json!({}),
            None,
        ),
        (
            "a stop whose disconnect reason carries no code",
            json!({}),
            json!({ "DisconnectReason": {} }),
            None,
        ),
        (
            "a stop naming a code",
            json!({}),
            json!({ "DisconnectReason": { "Code": "CUSTOMER_DISCONNECT" } }),
            Some("CUSTOMER_DISCONNECT"),
        ),
        (
            "a stop naming another code",
            json!({}),
            json!({ "DisconnectReason": { "Code": "AGENT_DISCONNECT" } }),
            Some("AGENT_DISCONNECT"),
        ),
        (
            "a chat started with the shortest window the model admits",
            json!({ "ChatDurationInMinutes": 60 }),
            json!({ "DisconnectReason": { "Code": "CONTACT_FLOW_DISCONNECT" } }),
            Some("CONTACT_FLOW_DISCONNECT"),
        ),
        (
            "a chat carrying attributes and a customer of its own",
            json!({ "Attributes": { "order": "4711" }, "CustomerId": "crm-90210" }),
            json!({ "DisconnectReason": { "Code": "THIRD_PARTY_DISCONNECT" } }),
            Some("THIRD_PARTY_DISCONNECT"),
        ),
    ];

    for (case, start_extra, stop_extra, expected_reason) in rows {
        let contact_id = connect
            .start_chat_to_stop(&instance_id, &flow_id, &start_extra)
            .await;

        // Before the stop the chat is running: nothing has disconnected from it, and its
        // session is connected with the connection the start opened on it.
        let before = connect.contact(case, &instance_id, &contact_id).await;
        assert_eq!(
            disconnect_of(&before),
            (None, None),
            "case {case:?}: a running chat has not disconnected, got {before}"
        );
        assert_eq!(
            served_session(&connect, &contact_id),
            Some((true, 1)),
            "case {case:?}: expected a connected session holding its one connection, got {:?}",
            served_session(&connect, &contact_id)
        );

        let mut body = json!({ "InstanceId": instance_id, "ContactId": contact_id });
        for (member, value) in stop_extra.as_object().expect("the row's stop members") {
            body[member.as_str()] = value.clone();
        }
        let stopped = connect.stop_contact(body.clone()).await;
        assert_eq!(
            stopped.status, 200,
            "case {case:?} ({body}): expected HTTP 200, got {} {} {}",
            stopped.status, stopped.error_code, stopped.body
        );

        let after = connect.contact(case, &instance_id, &contact_id).await;
        let (disconnected_at, reason) = disconnect_of(&after);
        let started_at = after["InitiationTimestamp"].as_f64();
        let updated_at = after["LastUpdateTimestamp"].as_f64();
        assert!(
            disconnected_at.is_some(),
            "case {case:?}: expected a DisconnectTimestamp once the contact is ended, got {after}"
        );
        assert_eq!(
            reason.as_deref(),
            expected_reason,
            "case {case:?}: expected DisconnectReason {expected_reason:?}, got {reason:?}"
        );
        assert_eq!(
            updated_at, disconnected_at,
            "case {case:?}: the end changed the contact, so its last update is the instant it \
             disconnected; got {updated_at:?} against {disconnected_at:?}"
        );
        assert!(
            disconnected_at >= started_at,
            "case {case:?}: expected a disconnect at or after the start {started_at:?}, got \
             {disconnected_at:?}"
        );
        // The data plane ended with the contact: its participant is disconnected and no
        // connection token reaches the session any more.
        assert_eq!(
            served_session(&connect, &contact_id),
            Some((false, 0)),
            "case {case:?}: expected a disconnected session holding no connection, got {:?}",
            served_session(&connect, &contact_id)
        );

        // Stopping an ended contact is served — a chat contact may be terminated in any
        // state — and leaves it exactly as it disconnected.
        let again = connect.stop_contact(body.clone()).await;
        assert_eq!(
            again.status, 200,
            "case {case:?}: expected a repeated stop to be served, got {} {} {}",
            again.status, again.error_code, again.body
        );
        let repeated = connect.contact(case, &instance_id, &contact_id).await;
        assert_eq!(
            repeated, after,
            "case {case:?}: a repeated stop left the contact as it disconnected; got {repeated} \
             against {after}"
        );
    }
}

/// RULE (the already-disconnected half): a contact whose own window the clock has closed is
/// ended already, so a stop of it is served and changes nothing — the instant it
/// disconnected at is the close of that window and cannot be moved by a later call.
///
/// The record is seeded so the row sits on the far side of a window a request cannot choose,
/// with instants compared against known values rather than against the wall clock.
#[tokio::test]
async fn a_stop_of_a_contact_that_has_already_disconnected_changes_nothing() {
    let connect = Connect::new();
    let (instance_id, _) = live_instance(&connect, "contact-stop-ended").await;
    let store = connect_state::service_state(connect.engine())
        .expect("the shared in-memory engine carries this service's store");

    let now = whole_second_now();
    let hour = Duration::from_secs(60 * 60);
    let ended = "bbbbbbbb-2222-4222-8222-bbbbbbbbbbbb";
    {
        let mut state = store.lock();
        let instance = state
            .instances
            .get_mut(&instance_id)
            .expect("the created instance");
        instance.chat_contacts.insert(
            ended.to_string(),
            seeded_chat(ended, now - (hour * 3), now - hour),
        );
    }

    let case = "a chat whose own window the clock has closed";
    let before = connect.contact(case, &instance_id, ended).await;
    let stopped = connect
        .stop_contact(json!({
            "InstanceId": instance_id,
            "ContactId": ended,
            "DisconnectReason": { "Code": "CUSTOMER_DISCONNECT" },
        }))
        .await;
    assert_eq!(
        stopped.status, 200,
        "case {case:?}: expected HTTP 200, got {} {} {}",
        stopped.status, stopped.error_code, stopped.body
    );

    let after = connect.contact(case, &instance_id, ended).await;
    assert_eq!(
        disconnect_of(&after),
        (Some(epoch_seconds(now - hour)), None),
        "case {case:?}: expected the close of its own window and no reason, got {after}"
    );
    assert_eq!(
        after, before,
        "case {case:?}: the contact was already ended, so nothing about it changed; got {after} \
         against {before}"
    );
}

/// RULE (the refusal half): a request that resolves no contact ends nothing. A contact the
/// addressed instance does not hold is this operation's own modelled
/// `ContactNotFoundException` (HTTP 410) in that shape's own sentence; an instance this
/// account does not hold is the one sentence this service states for a resource it never
/// held (HTTP 404); and a member the request did not carry, or carried outside the bound its
/// own model declares, is refused by the boundary validator before the handler runs.
///
/// The rows differ in WHY the request resolves nothing, and every one of them leaves the
/// live contact beside it still running.
#[tokio::test]
async fn a_request_that_resolves_no_contact_ends_nothing() {
    let connect = Connect::new();
    let (instance_id, flow_id) = live_instance(&connect, "contact-stop-refusals").await;
    let (other_instance, other_flow) = live_instance(&connect, "contact-stop-refusals-other").await;
    let contact_id = connect
        .start_chat_to_stop(&instance_id, &flow_id, &json!({}))
        .await;
    let other_contact = connect
        .start_chat_to_stop(&other_instance, &other_flow, &json!({}))
        .await;

    // (case, the body, expected status, expected error code, the sentence it carries —
    // empty where the refusal is the boundary validator's envelope, whose text names the
    // member path rather than a resource).
    let rows: Vec<(&str, Value, u16, &str, &str)> = vec![
        (
            "a contact this instance does not hold",
            json!({ "InstanceId": instance_id, "ContactId": ABSENT_ID }),
            410,
            "ContactNotFoundException",
            CONTACT_NOT_FOUND,
        ),
        (
            "another instance's contact",
            json!({ "InstanceId": instance_id, "ContactId": other_contact }),
            410,
            "ContactNotFoundException",
            CONTACT_NOT_FOUND,
        ),
        (
            "a contact of an instance this account does not hold",
            json!({ "InstanceId": ABSENT_ID, "ContactId": contact_id }),
            404,
            "ResourceNotFoundException",
            RESOURCE_NOT_FOUND,
        ),
        (
            "an instance in a form no minted identifier takes",
            json!({ "InstanceId": "not-an-instance", "ContactId": contact_id }),
            404,
            "ResourceNotFoundException",
            RESOURCE_NOT_FOUND,
        ),
        (
            "no contact at all",
            json!({ "InstanceId": instance_id }),
            400,
            "ValidationException",
            "",
        ),
        (
            "no instance at all",
            json!({ "ContactId": contact_id }),
            400,
            "ValidationException",
            "",
        ),
        (
            "a contact past the bound its member admits",
            json!({
                "InstanceId": instance_id,
                "ContactId": "k".repeat(CONTACT_ID_MAX_LENGTH + 1),
            }),
            400,
            "ValidationException",
            "",
        ),
        (
            "an instance past the bound its member admits",
            json!({
                "InstanceId": "k".repeat(INSTANCE_ID_MAX_LENGTH + 1),
                "ContactId": contact_id,
            }),
            400,
            "ValidationException",
            "",
        ),
    ];

    for (case, body, status, error_code, sentence) in rows {
        let answer = connect.stop_contact(body.clone()).await;
        assert_eq!(
            answer.status, status,
            "case {case:?} ({body}): expected HTTP {status}, got {} {}",
            answer.status, answer.body
        );
        assert!(
            answer.error_code.starts_with(error_code),
            "case {case:?}: expected {error_code:?}, got {:?} {}",
            answer.error_code,
            answer.body
        );
        if !sentence.is_empty() {
            let actual = answer
                .body
                .get("Message")
                .or_else(|| answer.body.get("message"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert_eq!(
                actual, sentence,
                "case {case:?}: expected {sentence:?}, got {actual:?}"
            );
        }
        // A refused request ends nothing: the live contact is still running, and so is its
        // session.
        let contact = connect.contact(case, &instance_id, &contact_id).await;
        assert_eq!(
            disconnect_of(&contact),
            (None, None),
            "case {case:?}: a refused stop ends no contact, got {contact}"
        );
        assert_eq!(
            served_session(&connect, &contact_id),
            Some((true, 1)),
            "case {case:?}: and leaves its session connected, got {:?}",
            served_session(&connect, &contact_id)
        );
    }

    // The same request naming the contact that IS there is served: what the rows above were
    // refused for is each one's own broken rule, not the shape of the request.
    let served = connect
        .stop_contact(json!({ "InstanceId": instance_id, "ContactId": contact_id }))
        .await;
    assert_eq!(
        served.status, 200,
        "the resolvable request is served, got {} {}",
        served.status, served.body
    );
}

/// One contact the store is seeded with, so a row can sit on the far side of the chat's own
/// window and carry instants a request cannot choose.
fn seeded_chat(id: &str, started_at: SystemTime, ends_at: SystemTime) -> ChatContactRecord {
    ChatContactRecord {
        id: id.to_string(),
        initial_contact_id: id.to_string(),
        continued_from_contact_id: None,
        related_contact_id: None,
        participant_id: format!("{id}-participant"),
        participant_token: format!("{id}-token"),
        display_name: "Seeded Customer".to_string(),
        attributes: BTreeMap::new(),
        segment_attributes: BTreeMap::new(),
        customer_id: None,
        disconnect_on_customer_exit: Vec::new(),
        participant_response_mode: None,
        supported_messaging_content_types: vec!["text/plain".to_string()],
        streaming: None,
        client_token: None,
        started_at,
        last_updated_at: started_at,
        ends_at,
        stopped: None,
        media_processing_stopped: false,
        media_processing: None,
    }
}

/// The epoch seconds of `at`, as the wire reports an instant.
fn epoch_seconds(at: SystemTime) -> f64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .expect("an instant after the epoch")
        .as_secs_f64()
}

/// Now, truncated to a whole second, so a seeded instant and the instant the wire reports
/// for it are the same number however the timestamp is rendered.
fn whole_second_now() -> SystemTime {
    let since_epoch = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .expect("an instant after the epoch");
    SystemTime::UNIX_EPOCH + Duration::from_secs(since_epoch.as_secs())
}
