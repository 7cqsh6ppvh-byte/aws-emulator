// SPDX-License-Identifier: CC0-1.0

//! `StartTaskContact`: starting one task contact of an instance, driven over HTTP through
//! the same `MultiServiceRouter` the emulator serves with.
//!
//! RULE under test: a start records a task against ONE flow of the addressed instance and
//! reports the `ContactId` it minted, so the task reads back through `DescribeContact` as a
//! `TASK`-channel contact carrying what the start recorded — and a start the documented
//! rules refuse records nothing: a request that does not identify exactly one flow to run
//! (`ContactFlowId`, `QuickConnectId` or `TaskTemplateId`), a schedule in the past or past
//! the documented horizon, a reference of a type a task cannot be created with, an
//! identifier that names no flow or no instance, and a chain already holding the documented
//! number of linked tasks.
//!
//! The tables span what the rule generalises over: which of the three routing members a
//! request names and how many, where a schedule falls against both ends of its window,
//! which reference type a reference carries, which optional members the start carried, and
//! either side of the contact's own stop.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_connect_amazonconnectservice::state::{
    MAX_LINKED_TASK_CONTACTS, TASK_REFERENCE_TYPES, TASK_SCHEDULE_HORIZON,
};

use super::harness::{connect_managed, Answer, Connect};

/// An identifier of the form this service mints that names nothing, so a row can address a
/// resource that was never stored.
const ABSENT_ID: &str = "11111111-2222-3333-4444-555555555555";

/// The sentence this service states for a resource inside an instance that does not exist,
/// written out here rather than read off the implementation so the suite pins the text.
const RESOURCE_NOT_FOUND: &str = "Resource not found";

/// `Channel$TASK` and `ContactInitiationMethod$API`, the pair a task started through the API
/// reports (`smithy_query(query="shape",shape="Channel,ContactInitiationMethod")`).
const TASK: &str = "TASK";
/// See [`TASK`].
const API: &str = "API";

impl Connect {
    /// `StartTaskContact`: `PUT /contact/task`.
    async fn start_task_contact(&self, body: Value) -> Answer {
        self.send_answer("PUT", "/contact/task", Some(body)).await
    }

    /// `DescribeContact`: `GET /contacts/{InstanceId}/{ContactId}`.
    async fn read_contact(&self, instance_id: &str, contact_id: &str) -> Answer {
        self.send_answer("GET", &format!("/contacts/{instance_id}/{contact_id}"), None)
            .await
    }

    /// The id of one sample `CONTACT_FLOW` flow of the instance — the flow a task is routed
    /// to, discovered the way a client discovers it.
    async fn a_contact_flow_id(&self, instance_id: &str) -> String {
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
            .unwrap_or_else(|| panic!("setup: the instance has a flow, got {}", flows.body))
            .to_string()
    }
}

/// A live instance and one of its sample flows.
async fn live_instance(connect: &Connect, alias: &str) -> (String, String) {
    let (instance_id, _) = connect.create_instance(connect_managed(alias)).await;
    let flow_id = connect.a_contact_flow_id(&instance_id).await;
    (instance_id, flow_id)
}

/// A minimal valid `StartTaskContact` body, with `extra`'s members merged onto it — which is
/// how one row differs from the next.
fn task_body(instance_id: &str, flow_id: Option<&str>, name: &str, extra: &Value) -> Value {
    let mut body = json!({ "InstanceId": instance_id, "Name": name });
    if let Some(flow_id) = flow_id {
        body["ContactFlowId"] = json!(flow_id);
    }
    for (member, value) in extra.as_object().expect("the row's extra members") {
        body[member.as_str()] = value.clone();
    }
    body
}

/// The `ContactId` a served start reports.
fn started_contact_id(case: &str, answer: &Answer) -> String {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: StartTaskContact got {} {} {}",
        answer.status, answer.error_code, answer.body
    );
    answer.body["ContactId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a ContactId, got {}", answer.body))
        .to_string()
}

/// Seconds since the epoch, as the modelled `Timestamp` members travel on the wire.
fn epoch_seconds(at: SystemTime) -> i64 {
    i64::try_from(
        at.duration_since(SystemTime::UNIX_EPOCH)
            .expect("an instant after the epoch")
            .as_secs(),
    )
    .expect("an instant the clock can state")
}

/// One row of the projection table: the case, the members merged onto the minimal start
/// body, and the members the read must report — `None` for a member it must not report at
/// all.
type ProjectionRow = (&'static str, Value, Vec<(&'static str, Option<Value>)>);

/// RULE: a started task reads back as the contact its instance holds — a `TASK`-channel
/// contact of the `API` initiation method, carrying exactly the members the start recorded.
///
/// The rows differ in which optional members the start carried, which is what the projection
/// generalises over: none at all, a description, attributes, a segment attribute, references
/// of every type a task may be created with, a schedule, and a previous contact.
#[tokio::test]
async fn a_started_task_reads_back_as_the_contact_its_instance_holds() {
    let connect = Connect::new();
    let (instance_id, flow_id) = live_instance(&connect, "taskread").await;
    let linked = {
        let answer = connect
            .start_task_contact(task_body(&instance_id, Some(&flow_id), "root task", &json!({})))
            .await;
        started_contact_id("setup: the chain's root", &answer)
    };
    let scheduled = SystemTime::now() + Duration::from_secs(3_600);

    // (case, the extra members, the members the read must report — `None` for a member it
    // must not report at all)
    let rows: Vec<ProjectionRow> = vec![
        (
            "nothing but the required members",
            json!({}),
            vec![
                ("Description", None),
                ("Attributes", None),
                ("PreviousContactId", None),
                ("ScheduledTimestamp", None),
                ("InitialContactId", None),
            ],
        ),
        (
            "a description",
            json!({ "Description": "Call the customer back" }),
            vec![("Description", Some(json!("Call the customer back")))],
        ),
        (
            "contact attributes",
            json!({ "Attributes": { "order": "A-1", "tier": "gold" } }),
            vec![(
                "Attributes",
                Some(json!({ "order": "A-1", "tier": "gold" })),
            )],
        ),
        (
            "a segment attribute",
            json!({ "SegmentAttributes": { "connect:Subtype": { "ValueString": "connect:Guide" } } }),
            vec![(
                "SegmentAttributes",
                Some(json!({ "connect:Subtype": { "ValueString": "connect:Guide" } })),
            )],
        ),
        (
            "a reference of every type a task may carry",
            json!({
                "References": TASK_REFERENCE_TYPES
                    .iter()
                    .map(|kind| ((*kind).to_string(), json!({ "Type": kind, "Value": "1" })))
                    .collect::<serde_json::Map<String, Value>>(),
            }),
            // `Contact` carries no references member, so a task that recorded them reports
            // the same contact as one that did not.
            vec![("Channel", Some(json!(TASK)))],
        ),
        (
            "a schedule inside the documented horizon",
            json!({ "ScheduledTime": epoch_seconds(scheduled) }),
            // The instant itself is asserted where the schedule window is
            // (`a_schedule_is_accepted_only_inside_its_documented_window`), because a
            // timestamp member is compared as a number rather than as a JSON value.
            vec![("Channel", Some(json!(TASK)))],
        ),
        (
            "a previous contact of this instance",
            json!({ "PreviousContactId": linked.clone() }),
            vec![
                ("PreviousContactId", Some(json!(linked.clone()))),
                ("InitialContactId", Some(json!(linked.clone()))),
                ("ContactAssociationId", Some(json!(linked.clone()))),
            ],
        ),
        (
            "a related contact",
            json!({ "RelatedContactId": linked.clone() }),
            vec![("RelatedContactId", Some(json!(linked.clone())))],
        ),
    ];

    for (case, extra, expected) in rows {
        let started = connect
            .start_task_contact(task_body(&instance_id, Some(&flow_id), case, &extra))
            .await;
        let contact_id = started_contact_id(case, &started);

        let read = connect.read_contact(&instance_id, &contact_id).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: DescribeContact got {} {} {}",
            read.status, read.error_code, read.body
        );
        let contact = &read.body["Contact"];
        for (member, value) in [
            ("Id", json!(contact_id.clone())),
            ("Channel", json!(TASK)),
            ("InitiationMethod", json!(API)),
            ("Name", json!(case)),
        ] {
            assert_eq!(
                contact[member], value,
                "case {case:?}: expected {member} {value}, got {}",
                contact[member]
            );
        }
        for (member, wanted) in expected {
            match wanted {
                Some(value) => assert_eq!(
                    contact[member], value,
                    "case {case:?}: expected {member} {value}, got {}",
                    contact[member]
                ),
                None => assert_eq!(
                    contact[member],
                    Value::Null,
                    "case {case:?}: expected no {member} at all, got {}",
                    contact[member]
                ),
            }
        }
        // A task nothing has ended has not disconnected.
        assert_eq!(
            contact["DisconnectTimestamp"],
            Value::Null,
            "case {case:?}: an open task reports no DisconnectTimestamp, got {}",
            read.body
        );

        // A read reports and changes nothing: the second read is the first.
        let reread = connect.read_contact(&instance_id, &contact_id).await;
        assert_eq!(
            reread.body["Contact"], read.body["Contact"],
            "case {case:?}: a read must not change what a later read sees"
        );
    }
}

/// RULE: a related task's attributes are COPIED onto the new task, with the ones the request
/// itself carried written over them, and a later change to one does not reach the other.
#[tokio::test]
async fn a_related_tasks_attributes_are_copied_onto_the_new_task() {
    let connect = Connect::new();
    let (instance_id, flow_id) = live_instance(&connect, "taskrelated").await;
    let related = started_contact_id(
        "the related task",
        &connect
            .start_task_contact(task_body(
                &instance_id,
                Some(&flow_id),
                "related",
                &json!({ "Attributes": { "order": "A-1", "tier": "gold" } }),
            ))
            .await,
    );

    // (case, the new task's own attributes, what the new task must report)
    let rows: Vec<(&str, Value, Value)> = vec![
        (
            "no attributes of its own",
            json!({}),
            json!({ "order": "A-1", "tier": "gold" }),
        ),
        (
            "an attribute of its own",
            json!({ "channel": "task" }),
            json!({ "order": "A-1", "tier": "gold", "channel": "task" }),
        ),
        (
            "an attribute that overrides the related one",
            json!({ "tier": "silver" }),
            json!({ "order": "A-1", "tier": "silver" }),
        ),
    ];

    for (case, attributes, expected) in rows {
        let started = connect
            .start_task_contact(task_body(
                &instance_id,
                Some(&flow_id),
                case,
                &json!({ "RelatedContactId": related.clone(), "Attributes": attributes }),
            ))
            .await;
        let contact_id = started_contact_id(case, &started);
        let read = connect.read_contact(&instance_id, &contact_id).await;
        assert_eq!(
            read.body["Contact"]["Attributes"], expected,
            "case {case:?}: expected {expected}, got {}",
            read.body
        );
        // The related task keeps its own: the copy is taken once, at the start.
        let related_read = connect.read_contact(&instance_id, &related).await;
        assert_eq!(
            related_read.body["Contact"]["Attributes"],
            json!({ "order": "A-1", "tier": "gold" }),
            "case {case:?}: the related task's own attributes must not change, got {}",
            related_read.body
        );
    }
}

/// RULE: a repeat of a start carrying the same `ClientToken` reports the task that request
/// already started rather than starting a second one.
#[tokio::test]
async fn a_repeated_start_reports_the_task_it_already_started() {
    let connect = Connect::new();
    let (instance_id, flow_id) = live_instance(&connect, "tasktoken").await;
    for token in ["t-1", "a-rather-longer-client-token-value"] {
        let body = task_body(
            &instance_id,
            Some(&flow_id),
            "idempotent",
            &json!({ "ClientToken": token }),
        );
        let first = started_contact_id(token, &connect.start_task_contact(body.clone()).await);
        let second = started_contact_id(token, &connect.start_task_contact(body).await);
        assert_eq!(
            first, second,
            "case {token:?}: a repeat must report the first task, got {first} then {second}"
        );
    }
    // Two different tokens are two tasks.
    let one = started_contact_id(
        "the first token",
        &connect
            .start_task_contact(task_body(
                &instance_id,
                Some(&flow_id),
                "one",
                &json!({ "ClientToken": "x-1" }),
            ))
            .await,
    );
    let other = started_contact_id(
        "the second token",
        &connect
            .start_task_contact(task_body(
                &instance_id,
                Some(&flow_id),
                "two",
                &json!({ "ClientToken": "x-2" }),
            ))
            .await,
    );
    assert_ne!(
        one, other,
        "case \"two tokens\": two starts with different tokens are two tasks"
    );
}

/// RULE: a start that does not identify exactly ONE flow to run is refused 400
/// `InvalidRequestException`, whatever combination of the three routing members it names.
#[tokio::test]
async fn a_start_naming_no_single_flow_is_refused() {
    let connect = Connect::new();
    let (instance_id, flow_id) = live_instance(&connect, "taskrouting").await;

    // (case, the routing members the request names, expected status, expected error)
    let rows: Vec<(&str, Value, u16, &str)> = vec![
        (
            "no routing member at all",
            json!({}),
            400,
            "InvalidRequestException",
        ),
        (
            "a flow and a quick connect",
            json!({ "ContactFlowId": flow_id.clone(), "QuickConnectId": ABSENT_ID }),
            400,
            "InvalidRequestException",
        ),
        (
            "a flow and a task template",
            json!({ "ContactFlowId": flow_id.clone(), "TaskTemplateId": ABSENT_ID }),
            400,
            "InvalidRequestException",
        ),
        (
            "all three",
            json!({
                "ContactFlowId": flow_id.clone(),
                "QuickConnectId": ABSENT_ID,
                "TaskTemplateId": ABSENT_ID,
            }),
            400,
            "InvalidRequestException",
        ),
        (
            // One routing member, naming a resource this instance does not hold: the flow
            // it would run resolves to nothing, which is the not-found class.
            "a quick connect alone",
            json!({ "QuickConnectId": ABSENT_ID }),
            404,
            "ResourceNotFoundException",
        ),
        (
            "a task template alone",
            json!({ "TaskTemplateId": ABSENT_ID }),
            404,
            "ResourceNotFoundException",
        ),
        (
            "a flow id that names no flow",
            json!({ "ContactFlowId": ABSENT_ID }),
            404,
            "ResourceNotFoundException",
        ),
    ];

    for (case, routing, status, code) in rows {
        let refused = connect
            .start_task_contact(task_body(&instance_id, None, case, &routing))
            .await;
        assert_eq!(
            (refused.status, refused.error_code.as_str()),
            (status, code),
            "case {case:?}: expected {status} {code}, got {} {} {}",
            refused.status,
            refused.error_code,
            refused.body
        );
        assert!(
            refused.body["Message"].as_str().is_some_and(|it| !it.is_empty()),
            "case {case:?}: a refusal states its reason, got {}",
            refused.body
        );
    }

    // And an instance this account does not hold holds no flow either.
    let absent = connect
        .start_task_contact(task_body(ABSENT_ID, Some(&flow_id), "orphan", &json!({})))
        .await;
    assert_eq!(
        (absent.status, absent.error_code.as_str()),
        (404, "ResourceNotFoundException"),
        "case \"an absent instance\": got {} {} {}",
        absent.status,
        absent.error_code,
        absent.body
    );
    assert_eq!(
        absent.body["Message"],
        json!(RESOURCE_NOT_FOUND),
        "case \"an absent instance\": expected {RESOURCE_NOT_FOUND:?}, got {}",
        absent.body
    );
}

/// RULE: a `ScheduledTime` is accepted exactly inside its documented window — not in the
/// past, and no further ahead than the documented horizon — and refused 400
/// `InvalidParameterException` outside it.
#[tokio::test]
async fn a_schedule_is_accepted_only_inside_its_documented_window() {
    let connect = Connect::new();
    let (instance_id, flow_id) = live_instance(&connect, "taskschedule").await;
    let now = SystemTime::now();
    // Both published bounds, inside them, and one step past each: the horizon is
    // `TASK_SCHEDULE_HORIZON`, and a schedule is never in the past.
    let rows: Vec<(&str, i64, bool)> = vec![
        ("an hour from now", epoch_seconds(now + Duration::from_secs(3_600)), true),
        (
            "one day inside the horizon",
            epoch_seconds(now + TASK_SCHEDULE_HORIZON - Duration::from_secs(86_400)),
            true,
        ),
        (
            "a minute before the horizon",
            epoch_seconds(now + TASK_SCHEDULE_HORIZON - Duration::from_secs(60)),
            true,
        ),
        (
            "an hour past the horizon",
            epoch_seconds(now + TASK_SCHEDULE_HORIZON + Duration::from_secs(3_600)),
            false,
        ),
        (
            "a minute ago",
            epoch_seconds(now - Duration::from_secs(60)),
            false,
        ),
        ("the epoch itself", 0, false),
    ];

    for (case, scheduled_time, served) in rows {
        let answer = connect
            .start_task_contact(task_body(
                &instance_id,
                Some(&flow_id),
                case,
                &json!({ "ScheduledTime": scheduled_time }),
            ))
            .await;
        if served {
            let contact_id = started_contact_id(case, &answer);
            let read = connect.read_contact(&instance_id, &contact_id).await;
            assert_eq!(
                read.body["Contact"]["ScheduledTimestamp"].as_f64(),
                Some(scheduled_time as f64),
                "case {case:?}: expected the scheduled instant to be reported, got {}",
                read.body
            );
        } else {
            assert_eq!(
                (answer.status, answer.error_code.as_str()),
                (400, "InvalidParameterException"),
                "case {case:?}: expected 400 InvalidParameterException, got {} {} {}",
                answer.status,
                answer.error_code,
                answer.body
            );
            assert_eq!(
                answer.body["Message"],
                json!("Invalid parameter: ScheduledTime"),
                "case {case:?}: got {}",
                answer.body
            );
        }
    }
}

/// RULE: a reference carries one of the types a task may be created WITH; one of any other
/// modelled `ReferenceType` is refused 400 `InvalidParameterException`.
#[tokio::test]
async fn a_reference_type_a_task_cannot_carry_is_refused() {
    let connect = Connect::new();
    let (instance_id, flow_id) = live_instance(&connect, "taskreferences").await;

    // Every other member of `com.amazonaws.connect#ReferenceType`
    // (`smithy_query(query="shape",shape="ReferenceType")`), none of which a task may be
    // created with — `ATTACHMENT` is the one the member's own documentation names.
    let refused_types = [
        "ATTACHMENT",
        "CONTACT_ANALYSIS",
        "EMAIL_MESSAGE",
        "VOICEMAIL_RECORDING",
    ];
    for kind in refused_types {
        let refused = connect
            .start_task_contact(task_body(
                &instance_id,
                Some(&flow_id),
                "referenced",
                &json!({ "References": { "r": { "Type": kind, "Value": "1" } } }),
            ))
            .await;
        assert_eq!(
            (refused.status, refused.error_code.as_str()),
            (400, "InvalidParameterException"),
            "case {kind:?}: expected 400 InvalidParameterException, got {} {} {}",
            refused.status,
            refused.error_code,
            refused.body
        );
        let message = refused.body["Message"].as_str().unwrap_or_default();
        assert!(
            message.contains(kind),
            "case {kind:?}: the refusal names the type it refused, got {message:?}"
        );
    }

    // Every type a task MAY carry is served, one row each.
    for kind in TASK_REFERENCE_TYPES {
        let served = connect
            .start_task_contact(task_body(
                &instance_id,
                Some(&flow_id),
                kind,
                &json!({ "References": { "r": { "Type": kind, "Value": "1" } } }),
            ))
            .await;
        assert_eq!(
            served.status, 200,
            "case {kind:?}: a task may be created with this reference type, got {} {} {}",
            served.status, served.error_code, served.body
        );
    }
}

/// RULE: a chain holds up to the documented number of linked task contacts, and the start
/// past it is refused with the quota error the operation documents — while another chain is
/// unaffected.
#[tokio::test]
async fn a_chain_holds_up_to_the_documented_number_of_linked_tasks() {
    let connect = Connect::new();
    let (instance_id, flow_id) = live_instance(&connect, "taskchain").await;
    let root = started_contact_id(
        "the chain's root",
        &connect
            .start_task_contact(task_body(&instance_id, Some(&flow_id), "root", &json!({})))
            .await,
    );

    let mut linked: BTreeMap<usize, String> = BTreeMap::new();
    for index in 0..MAX_LINKED_TASK_CONTACTS {
        let case = format!("link {index}");
        let answer = connect
            .start_task_contact(task_body(
                &instance_id,
                Some(&flow_id),
                &case,
                &json!({ "PreviousContactId": root.clone() }),
            ))
            .await;
        linked.insert(index, started_contact_id(&case, &answer));
    }
    assert_eq!(
        linked.len(),
        MAX_LINKED_TASK_CONTACTS,
        "case \"the whole chain\": every link up to the documented maximum is served"
    );

    let refused = connect
        .start_task_contact(task_body(
            &instance_id,
            Some(&flow_id),
            "one too many",
            &json!({ "PreviousContactId": root.clone() }),
        ))
        .await;
    assert_eq!(
        (refused.status, refused.error_code.as_str()),
        (402, "ServiceQuotaExceededException"),
        "case \"one past the maximum\": expected the documented quota refusal, got {} {} {}",
        refused.status,
        refused.error_code,
        refused.body
    );

    // Another chain is its own: the bound is per previous contact.
    let other_root = started_contact_id(
        "another chain's root",
        &connect
            .start_task_contact(task_body(&instance_id, Some(&flow_id), "other", &json!({})))
            .await,
    );
    let served = connect
        .start_task_contact(task_body(
            &instance_id,
            Some(&flow_id),
            "other link",
            &json!({ "PreviousContactId": other_root }),
        ))
        .await;
    assert_eq!(
        served.status, 200,
        "case \"another chain\": the bound is per chain, got {} {} {}",
        served.status, served.error_code, served.body
    );
}

/// RULE: a task is ended by `StopContact` like any other contact of its instance — the end
/// is reported as the contact's `DisconnectTimestamp` (and the code the stop carried), and a
/// repeated stop leaves that instant where it was.
#[tokio::test]
async fn a_task_is_ended_by_a_stop_of_its_own() {
    let connect = Connect::new();
    let (instance_id, flow_id) = live_instance(&connect, "taskstop").await;

    // (case, the stop's own members)
    let rows: Vec<(&str, Value)> = vec![
        ("a stop naming no reason", json!({})),
        (
            "a stop naming a reason",
            json!({ "DisconnectReason": { "Code": "CUSTOMER_DISCONNECT" } }),
        ),
    ];

    for (case, extra) in rows {
        let contact_id = started_contact_id(
            case,
            &connect
                .start_task_contact(task_body(&instance_id, Some(&flow_id), case, &json!({})))
                .await,
        );
        let mut body = json!({ "InstanceId": instance_id, "ContactId": contact_id });
        for (member, value) in extra.as_object().expect("the row's stop members") {
            body[member.as_str()] = value.clone();
        }
        let stopped = connect.send_answer("POST", "/contact/stop", Some(body.clone())).await;
        assert_eq!(
            stopped.status, 200,
            "case {case:?}: StopContact got {} {} {}",
            stopped.status, stopped.error_code, stopped.body
        );

        let read = connect.read_contact(&instance_id, &contact_id).await;
        let disconnected = read.body["Contact"]["DisconnectTimestamp"].as_f64();
        assert!(
            disconnected.is_some(),
            "case {case:?}: an ended task reports a DisconnectTimestamp, got {}",
            read.body
        );
        let expected_reason = extra["DisconnectReason"]["Code"].clone();
        assert_eq!(
            read.body["Contact"]["DisconnectReason"], expected_reason,
            "case {case:?}: expected DisconnectReason {expected_reason}, got {}",
            read.body
        );

        // A repeated stop is the same state: the instant it disconnected at cannot move.
        let again = connect.send_answer("POST", "/contact/stop", Some(body)).await;
        assert_eq!(
            again.status, 200,
            "case {case:?}: a repeated StopContact got {} {} {}",
            again.status, again.error_code, again.body
        );
        let reread = connect.read_contact(&instance_id, &contact_id).await;
        assert_eq!(
            reread.body["Contact"]["DisconnectTimestamp"].as_f64(),
            disconnected,
            "case {case:?}: a repeated stop must not move the disconnect instant"
        );
    }

    // A contact identifier the instance holds nothing under is this operation's own
    // not-found, whatever kind of contact the caller meant.
    let missing = connect
        .send_answer(
            "POST",
            "/contact/stop",
            Some(json!({ "InstanceId": instance_id, "ContactId": ABSENT_ID })),
        )
        .await;
    assert_eq!(
        (missing.status, missing.error_code.as_str()),
        (410, "ContactNotFoundException"),
        "case \"an absent contact\": got {} {} {}",
        missing.status,
        missing.error_code,
        missing.body
    );
}
