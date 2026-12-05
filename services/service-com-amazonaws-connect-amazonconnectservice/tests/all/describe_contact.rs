// SPDX-License-Identifier: CC0-1.0

//! `DescribeContact`: reading one contact of an instance back, driven over HTTP through
//! the same `MultiServiceRouter` the emulator serves with.
//!
//! RULE: a contact read REPORTS the contact the addressed instance holds, projected from
//! the record that instance stores for it — its identity and the ARN that hangs off the
//! instance, the channel and initiation method it was started through, the instants it
//! was started and last changed at, the end of its own window once the clock has passed
//! it, and the members the start recorded (its attributes, its segment attributes, its
//! customer, the contact it is related to and the chain it continues) — while an
//! identifier that names no contact of that instance is the modelled
//! `ResourceNotFoundException` (HTTP 404) in the one sentence this service states for a
//! resource inside an instance, and a label the service could never have minted is the
//! bad parameter it is (HTTP 400). Never a 501, which is not a response AWS emits for a
//! published operation.
//!
//! The tables span what the rule generalises over: which optional members a start carried
//! (none, attributes, a segment attribute, a customer, a related contact, all of them at
//! once), both rehydration types a persistent chat continues a past chat with, both sides
//! of the chat's own window (running and already ended), and the reasons a request
//! resolves nothing (an absent instance, an absent contact, another instance's contact,
//! and either label in a form no minted identifier takes, at and past the modelled
//! length bound).
//!
//! A read reports and changes nothing: each table describes the same contact twice and
//! compares the stored record either side of the read.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_connect_amazonconnectservice::state::{
    self as connect_state, ChatContactRecord,
};

use super::harness::{connect_managed, Answer, Connect};

/// An identifier of the form this service mints that names nothing, so a row can address
/// a resource that was never stored.
const ABSENT_ID: &str = "11111111-2222-3333-4444-555555555555";

/// A second one, for the row that names a contact no start ever recorded.
const OTHER_ABSENT_ID: &str = "22222222-3333-4444-5555-666666666666";

/// The sentence this service states for a resource inside an instance that does not
/// exist, written out here rather than read off the implementation so the suite pins the
/// text itself.
const RESOURCE_NOT_FOUND: &str = "Resource not found";

/// The modelled `@length` maximum of `com.amazonaws.connect#InstanceId`
/// (`smithy_query(query="operation",operation="DescribeContact")` -> `InstanceId`, len
/// 1..100) and of `com.amazonaws.connect#ContactId` (-> `ContactId`, len 1..256): the
/// bounds a row sits at and past.
const INSTANCE_ID_MAX_LENGTH: usize = 100;
/// See [`INSTANCE_ID_MAX_LENGTH`].
const CONTACT_ID_MAX_LENGTH: usize = 256;

/// `Channel$CHAT` and `ContactInitiationMethod$API`, the two the contacts this service
/// records carry: a chat started by the `StartChatContact` API
/// (`smithy_query(query="shape",shape="Channel,ContactInitiationMethod")`).
const CHAT: &str = "CHAT";
/// See [`CHAT`].
const API: &str = "API";

impl Connect {
    /// `DescribeContact`: `GET /contacts/{InstanceId}/{ContactId}`.
    async fn describe_contact(&self, instance_id: &str, contact_id: &str) -> Answer {
        self.send_answer("GET", &format!("/contacts/{instance_id}/{contact_id}"), None)
            .await
    }

    /// `StartChatContact`: `PUT /contact/chat`.
    async fn start_chat_contact(&self, body: Value) -> Answer {
        self.send_answer("PUT", "/contact/chat", Some(body)).await
    }

    /// The id of the instance's own inbound sample flow — the flow a chat is started
    /// against.
    async fn inbound_contact_flow_id(&self, instance_id: &str) -> String {
        let flows = self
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
        flows.body["ContactFlowSummaryList"][0]["Id"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "setup: the instance has a CONTACT_FLOW flow, got {}",
                    flows.body
                )
            })
            .to_string()
    }
}

/// One row of the projection table: the case, the members merged onto the minimal start
/// body, and the members the read must report — `None` for a member it must not report at
/// all.
type ProjectionRow = (&'static str, Value, Vec<(&'static str, Option<Value>)>);

/// A live instance with its default flows: `(InstanceId, Arn, the inbound flow's id)`.
async fn live_instance(connect: &Connect, alias: &str) -> (String, String, String) {
    let (instance_id, instance_arn) = connect.create_instance(connect_managed(alias)).await;
    let flow_id = connect.inbound_contact_flow_id(&instance_id).await;
    (instance_id, instance_arn, flow_id)
}

/// A minimal valid `StartChatContact` body for `instance_id` / `flow_id`, with `extra`'s
/// members merged onto it — which is how one row differs from the next.
fn start_body(instance_id: &str, flow_id: &str, extra: &Value) -> Value {
    let mut body = json!({
        "InstanceId": instance_id,
        "ContactFlowId": flow_id,
        "ParticipantDetails": { "DisplayName": "Customer Pat" },
    });
    for (member, value) in extra.as_object().expect("the row's extra members") {
        body[member.as_str()] = value.clone();
    }
    body
}

/// The `ContactId` a served start reports.
fn started_contact_id(answer: &Answer) -> String {
    assert_eq!(
        answer.status, 200,
        "setup: StartChatContact got {} {}",
        answer.status, answer.body
    );
    answer.body["ContactId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "setup: StartChatContact answers a ContactId, got {}",
                answer.body
            )
        })
        .to_string()
}

/// The `Contact` of a served read, asserting the read itself succeeded.
async fn contact_of(connect: &Connect, case: &str, instance_id: &str, contact_id: &str) -> Value {
    let answer = connect.describe_contact(instance_id, contact_id).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected HTTP 200, got {} {} {}",
        answer.status, answer.error_code, answer.body
    );
    answer.body["Contact"].clone()
}

/// The identity every contact of this service reports, whatever the start carried: the
/// contact's own id, the ARN that hangs off its instance, the channel and the initiation
/// method of a chat started through the API, and a last-update instant that is the start
/// instant while nothing has changed the contact since.
fn assert_shared_identity(case: &str, contact: &Value, instance_arn: &str, contact_id: &str) {
    let expected_arn = format!("{instance_arn}/contact/{contact_id}");
    for (member, expected) in [
        ("Id", json!(contact_id)),
        ("Arn", json!(expected_arn)),
        ("Channel", json!(CHAT)),
        ("InitiationMethod", json!(API)),
        // A chat that continues none is the first contact of its own tree, so the tree's
        // root is this contact.
        ("ContactAssociationId", json!(contact_id)),
    ] {
        let actual = &contact[member];
        assert_eq!(
            actual, &expected,
            "case {case:?}: expected {member} {expected}, got {actual}"
        );
    }
    let started = contact["InitiationTimestamp"].as_f64();
    let updated = contact["LastUpdateTimestamp"].as_f64();
    assert!(
        started.is_some(),
        "case {case:?}: expected an InitiationTimestamp, got {contact}"
    );
    assert_eq!(
        updated, started,
        "case {case:?}: a contact nothing has changed since its start was last updated \
         when it started; got {updated:?} against {started:?}"
    );
}

/// RULE (the reporting half): a started chat reads back as the contact its instance holds
/// — the shared identity above, plus exactly the members the start recorded.
///
/// The rows differ in which optional members the start carried, which is what the
/// projection generalises over: none at all, contact attributes, a segment attribute, a
/// customer id, a related contact, and every one of them at once. A member no start
/// recorded is reported by no member at all rather than as an empty map or a blank
/// string.
#[tokio::test]
async fn a_started_chat_reads_back_as_the_contact_its_instance_holds() {
    let connect = Connect::new();
    let (instance_id, instance_arn, flow_id) = live_instance(&connect, "contact-reads").await;

    // (case, the members merged onto the minimal start body, the members the read must
    // report — `None` for a member it must not report at all).
    let rows: Vec<ProjectionRow> = vec![
        (
            "a chat started with nothing but its participant",
            json!({}),
            vec![
                ("Attributes", None),
                ("SegmentAttributes", None),
                ("CustomerId", None),
                ("RelatedContactId", None),
                ("InitialContactId", None),
                ("PreviousContactId", None),
                ("DisconnectTimestamp", None),
            ],
        ),
        (
            "a chat carrying contact attributes",
            json!({ "Attributes": { "order": "4711", "tier": "gold" } }),
            vec![
                ("Attributes", Some(json!({ "order": "4711", "tier": "gold" }))),
                ("SegmentAttributes", None),
            ],
        ),
        (
            "a chat carrying one segment attribute",
            json!({
                "SegmentAttributes": {
                    "connect:Subtype": { "ValueString": "connect:Guide" },
                },
            }),
            vec![
                (
                    "SegmentAttributes",
                    Some(json!({ "connect:Subtype": { "ValueString": "connect:Guide" } })),
                ),
                ("Attributes", None),
            ],
        ),
        (
            "a chat carrying a customer id",
            json!({ "CustomerId": "crm-90210" }),
            vec![("CustomerId", Some(json!("crm-90210")))],
        ),
        (
            "a chat related to another contact",
            json!({ "RelatedContactId": ABSENT_ID }),
            vec![
                ("RelatedContactId", Some(json!(ABSENT_ID))),
                // A related contact is a link, not a chain: this chat still continues
                // nothing.
                ("InitialContactId", None),
                ("PreviousContactId", None),
            ],
        ),
        (
            "a chat carrying every optional member at once",
            json!({
                "Attributes": { "campaign": "spring" },
                "SegmentAttributes": { "connect:Subtype": { "ValueString": "connect:SMS" } },
                "CustomerId": "crm-13",
                "RelatedContactId": OTHER_ABSENT_ID,
                "ChatDurationInMinutes": 60,
            }),
            vec![
                ("Attributes", Some(json!({ "campaign": "spring" }))),
                (
                    "SegmentAttributes",
                    Some(json!({ "connect:Subtype": { "ValueString": "connect:SMS" } })),
                ),
                ("CustomerId", Some(json!("crm-13"))),
                ("RelatedContactId", Some(json!(OTHER_ABSENT_ID))),
                // The chat is inside its own window, however short that window is, so
                // nothing has disconnected from it.
                ("DisconnectTimestamp", None),
            ],
        ),
    ];

    for (case, extra, expected) in rows {
        let contact_id = started_contact_id(
            &connect
                .start_chat_contact(start_body(&instance_id, &flow_id, &extra))
                .await,
        );
        let contact = contact_of(&connect, case, &instance_id, &contact_id).await;

        assert_shared_identity(case, &contact, &instance_arn, &contact_id);
        for (member, want) in expected {
            match want {
                Some(expected) => {
                    let actual = &contact[member];
                    assert_eq!(
                        actual, &expected,
                        "case {case:?}: expected {member} {expected}, got {actual}"
                    );
                }
                None => assert!(
                    contact.get(member).is_none(),
                    "case {case:?}: expected no {member} member, got {:?}",
                    contact.get(member)
                ),
            }
        }

        // A read reports: the same read again is the same document.
        let again = contact_of(&connect, case, &instance_id, &contact_id).await;
        assert_eq!(
            again, contact,
            "case {case:?}: reading the contact again reports the same contact"
        );
    }
}

/// RULE (the chain half): a persistent chat reports the chain it continues — the first
/// contact of that chain as its initial contact and the tree's root, and the past contact
/// it was rehydrated from as its previous contact — while the chat that started the chain
/// reports no initial and no previous contact of its own.
///
/// The rows are both members of the modelled `RehydrationType`
/// (`smithy_query(query="shape",shape="RehydrationType")`), which differ in WHICH past
/// contact of the chain the new chat continues: the contact named, or the newest contact
/// of that contact's session.
#[tokio::test]
async fn a_persistent_chat_reports_the_chain_it_continues() {
    let connect = Connect::new();
    let (instance_id, instance_arn, flow_id) = live_instance(&connect, "contact-chains").await;

    // (case, RehydrationType, whether the chat continues the chain's newest contact
    // rather than the one its request names). Each row builds its own two-contact chain,
    // so what the chain's newest contact is does not depend on the row before it.
    let rows: [(&str, &str, bool); 2] = [
        (
            "FROM_SEGMENT continues the contact the request names",
            "FROM_SEGMENT",
            false,
        ),
        (
            "ENTIRE_PAST_SESSION continues the newest contact of that session",
            "ENTIRE_PAST_SESSION",
            true,
        ),
    ];

    for (case, rehydration, continues_the_newest) in rows {
        // The chain: a chat that continues nothing, and a second one continuing it, which
        // is that session's newest contact.
        let head = started_contact_id(
            &connect
                .start_chat_contact(start_body(&instance_id, &flow_id, &json!({})))
                .await,
        );
        let tail = started_contact_id(
            &connect
                .start_chat_contact(start_body(
                    &instance_id,
                    &flow_id,
                    &json!({
                        "PersistentChat": {
                            "RehydrationType": "FROM_SEGMENT",
                            "SourceContactId": head,
                        },
                    }),
                ))
                .await,
        );

        // The chain's first contact continues nothing, and is its own tree's root.
        let first_of_the_chain = contact_of(&connect, case, &instance_id, &head).await;
        assert_shared_identity(case, &first_of_the_chain, &instance_arn, &head);
        for member in ["InitialContactId", "PreviousContactId"] {
            assert!(
                first_of_the_chain.get(member).is_none(),
                "case {case:?}: the chain's first contact reports no {member}, got {:?}",
                first_of_the_chain.get(member)
            );
        }

        let contact_id = started_contact_id(
            &connect
                .start_chat_contact(start_body(
                    &instance_id,
                    &flow_id,
                    &json!({
                        "PersistentChat": {
                            "RehydrationType": rehydration,
                            "SourceContactId": head,
                        },
                    }),
                ))
                .await,
        );
        let contact = contact_of(&connect, case, &instance_id, &contact_id).await;

        let continued_from = if continues_the_newest { &tail } else { &head };
        for (member, expected) in [
            ("Id", json!(contact_id)),
            ("InitialContactId", json!(head)),
            ("PreviousContactId", json!(continued_from)),
            ("ContactAssociationId", json!(head)),
        ] {
            let actual = &contact[member];
            assert_eq!(
                actual, &expected,
                "case {case:?}: expected {member} {expected}, got {actual}"
            );
        }
    }
}

/// One contact the store is seeded with, so a row can sit either side of the chat's own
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
        // A later instant than the start, so a reported last update cannot be passing by
        // reporting the start instant instead of the stored one.
        last_updated_at: started_at + Duration::from_secs(90),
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

/// RULE (the clock half): the instants a contact reports are the ones its record holds —
/// its start, its last change — and the end of its own window is reported as the
/// disconnect only once the clock has passed it.
///
/// The rows are both sides of that window, seeded with instants a request cannot choose
/// (a chat whose window closes in the future, and one whose window closed in the past),
/// so each reported instant is compared against a known value rather than against the
/// wall clock. Reporting a window the clock has closed writes nothing: the record either
/// side of the read is the same record.
#[tokio::test]
async fn the_instants_a_contact_reports_are_the_ones_its_record_holds() {
    let connect = Connect::new();
    let (instance_id, instance_arn, _) = live_instance(&connect, "contact-instants").await;
    let store = connect_state::service_state(connect.engine())
        .expect("the shared in-memory engine carries this service's store");

    let now = whole_second_now();
    let hour = Duration::from_secs(60 * 60);
    // (case, contact id, the start instant, the end of the chat's own window, the
    // disconnect the read must report).
    let running = "aaaaaaaa-1111-4111-8111-aaaaaaaaaaaa";
    let ended = "bbbbbbbb-2222-4222-8222-bbbbbbbbbbbb";
    let rows: Vec<(&str, &str, SystemTime, SystemTime, Option<SystemTime>)> = vec![
        (
            "a chat still inside its own window",
            running,
            now - hour,
            now + hour,
            None,
        ),
        (
            "a chat whose window the clock has closed",
            ended,
            now - (hour * 3),
            now - hour,
            Some(now - hour),
        ),
    ];

    {
        let mut state = store.lock();
        let instance = state
            .instances
            .get_mut(&instance_id)
            .expect("the created instance");
        for (_, id, started_at, ends_at, _) in &rows {
            instance
                .chat_contacts
                .insert((*id).to_string(), seeded_chat(id, *started_at, *ends_at));
        }
    }

    for (case, id, started_at, _, disconnected_at) in rows {
        let before = stored_contact(&store, &instance_id, id);
        let contact = contact_of(&connect, case, &instance_id, id).await;

        assert_shared_identity_of_seeded(case, &contact, &instance_arn, id);
        let reported_start = contact["InitiationTimestamp"].as_f64();
        assert_eq!(
            reported_start,
            Some(epoch_seconds(started_at)),
            "case {case:?}: expected the stored start instant, got {reported_start:?}"
        );
        let reported_update = contact["LastUpdateTimestamp"].as_f64();
        assert_eq!(
            reported_update,
            Some(epoch_seconds(before.last_updated_at)),
            "case {case:?}: expected the stored last-update instant, got {reported_update:?}"
        );
        let reported_disconnect = contact["DisconnectTimestamp"].as_f64();
        assert_eq!(
            reported_disconnect,
            disconnected_at.map(epoch_seconds),
            "case {case:?}: expected the disconnect {:?}, got {reported_disconnect:?}",
            disconnected_at.map(epoch_seconds)
        );

        // The read reported: the record a later caller sees is the one it found.
        let after = stored_contact(&store, &instance_id, id);
        assert_eq!(
            (
                after.started_at,
                after.ends_at,
                after.last_updated_at,
                after.id.clone()
            ),
            (
                before.started_at,
                before.ends_at,
                before.last_updated_at,
                before.id.clone()
            ),
            "case {case:?}: the read changed the stored contact"
        );
    }
}

/// The identity assertions of [`assert_shared_identity`] that hold for a seeded contact
/// too — every one except the last-update instant, which a seeded record holds its own
/// value for.
fn assert_shared_identity_of_seeded(
    case: &str,
    contact: &Value,
    instance_arn: &str,
    contact_id: &str,
) {
    let expected_arn = format!("{instance_arn}/contact/{contact_id}");
    for (member, expected) in [
        ("Id", json!(contact_id)),
        ("Arn", json!(expected_arn)),
        ("Channel", json!(CHAT)),
        ("InitiationMethod", json!(API)),
        ("ContactAssociationId", json!(contact_id)),
    ] {
        let actual = &contact[member];
        assert_eq!(
            actual, &expected,
            "case {case:?}: expected {member} {expected}, got {actual}"
        );
    }
}

/// The record the store holds for `contact_id`, read out of the same shared engine the
/// handlers read.
fn stored_contact(
    store: &engine::ServiceState<connect_state::ComAmazonawsConnectAmazonconnectserviceState>,
    instance_id: &str,
    contact_id: &str,
) -> ChatContactRecord {
    let state = store.lock();
    state
        .instances
        .get(instance_id)
        .and_then(|instance| instance.chat_contacts.get(contact_id))
        .unwrap_or_else(|| panic!("the store holds the contact {contact_id}"))
        .clone()
}

/// RULE (the refusal half): an identifier that names no contact of the addressed instance
/// is the modelled `ResourceNotFoundException` (HTTP 404) in this service's one sentence
/// for a resource inside an instance, and a path label no minted identifier could take is
/// the modelled `InvalidParameterException` (HTTP 400) naming that member — never a 501,
/// and never a sentence quoting what the request carried.
///
/// The rows differ in WHY the request resolves nothing: the instance, the contact, a
/// contact of another instance, and either label in a form the service could not have
/// minted — a name, upper-case hex (a form it mints, so resolved and not refused), and
/// each label at and one past its own modelled `@length` bound.
#[tokio::test]
async fn a_request_that_resolves_no_contact_is_refused_in_this_service_s_own_words() {
    let connect = Connect::new();
    let (instance_id, _, flow_id) = live_instance(&connect, "contact-refusals").await;
    let (other_instance, _, other_flow) = live_instance(&connect, "contact-refusals-other").await;
    let contact_id = started_contact_id(
        &connect
            .start_chat_contact(start_body(&instance_id, &flow_id, &json!({})))
            .await,
    );
    let other_contact = started_contact_id(
        &connect
            .start_chat_contact(start_body(&other_instance, &other_flow, &json!({})))
            .await,
    );

    // (case, the InstanceId label, the ContactId label, expected status, expected error
    // code, expected message).
    let rows: Vec<(&str, String, String, u16, &str, String)> = vec![
        (
            "an instance this account does not hold",
            ABSENT_ID.to_string(),
            contact_id.clone(),
            404,
            "ResourceNotFoundException",
            RESOURCE_NOT_FOUND.to_string(),
        ),
        (
            "a contact the instance does not hold",
            instance_id.clone(),
            OTHER_ABSENT_ID.to_string(),
            404,
            "ResourceNotFoundException",
            RESOURCE_NOT_FOUND.to_string(),
        ),
        (
            "another instance's contact",
            instance_id.clone(),
            other_contact.clone(),
            404,
            "ResourceNotFoundException",
            RESOURCE_NOT_FOUND.to_string(),
        ),
        (
            "a contact id in upper-case hex, a form this service mints",
            instance_id.clone(),
            contact_id.to_ascii_uppercase(),
            404,
            "ResourceNotFoundException",
            RESOURCE_NOT_FOUND.to_string(),
        ),
        (
            "an instance label that is a name, not an identifier",
            "support".to_string(),
            contact_id.clone(),
            400,
            "InvalidParameterException",
            "Invalid parameter: InstanceId".to_string(),
        ),
        (
            "an instance label at the modelled maximum length",
            "i".repeat(INSTANCE_ID_MAX_LENGTH),
            contact_id.clone(),
            400,
            "InvalidParameterException",
            "Invalid parameter: InstanceId".to_string(),
        ),
        (
            "an instance label one past the modelled maximum length",
            "i".repeat(INSTANCE_ID_MAX_LENGTH + 1),
            contact_id.clone(),
            400,
            "InvalidParameterException",
            "Invalid parameter: InstanceId".to_string(),
        ),
        (
            "a contact label that is a word, not an identifier",
            instance_id.clone(),
            "not-a-contact".to_string(),
            400,
            "InvalidParameterException",
            "Invalid parameter: ContactId".to_string(),
        ),
        (
            "a contact label at the modelled maximum length",
            instance_id.clone(),
            "c".repeat(CONTACT_ID_MAX_LENGTH),
            400,
            "InvalidParameterException",
            "Invalid parameter: ContactId".to_string(),
        ),
        (
            "a contact label one past the modelled maximum length",
            instance_id.clone(),
            "c".repeat(CONTACT_ID_MAX_LENGTH + 1),
            400,
            "InvalidParameterException",
            "Invalid parameter: ContactId".to_string(),
        ),
    ];

    for (case, instance_label, contact_label, status, code, message) in rows {
        let answer = connect
            .describe_contact(&instance_label, &contact_label)
            .await;
        let actual = answer.body["Message"].as_str().unwrap_or_default();
        assert_eq!(
            (answer.status, answer.error_code.as_str(), actual),
            (status, code, message.as_str()),
            "case {case:?}: expected HTTP {status} {code} {message:?}, got {} {} {}",
            answer.status,
            answer.error_code,
            answer.body
        );
        // The not-found sentence has no variable part at all, so neither the label that
        // resolved nothing nor the instance the lookup went through is quoted back.
        if status == 404 {
            for quoted in [contact_label.as_str(), instance_label.as_str()] {
                assert!(
                    !answer.body.to_string().contains(quoted),
                    "case {case:?}: this refusal quotes no identifier, got {}",
                    answer.body
                );
            }
        }
    }

    // Every refusal above left both contacts alone: each is still read back.
    for (case, instance, contact) in [
        ("the addressed instance's contact", &instance_id, &contact_id),
        ("the other instance's contact", &other_instance, &other_contact),
    ] {
        let read = contact_of(&connect, case, instance, contact).await;
        assert_eq!(
            read["Id"].as_str(),
            Some(contact.as_str()),
            "case {case:?}: the contact still reads back, got {read}"
        );
    }
}
