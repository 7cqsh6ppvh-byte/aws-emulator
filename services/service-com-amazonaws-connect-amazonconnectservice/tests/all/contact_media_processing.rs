// SPDX-License-Identifier: CC0-1.0

//! The in-flight MESSAGE PROCESSING `StartContactMediaProcessing` starts on one chat contact,
//! and `StopContactMediaProcessing` stops again.
//!
//! RULE: a start RECORDS the processor and the failure mode it was called with on the contact
//! its members resolve to, and PUBLISHES them onto the chat session the Connect Participant
//! Service serves for that contact — which is where the call that SENDS a message of that chat
//! reads them — while a stop withdraws them again; a request whose contact cannot be resolved
//! records nothing and reports the TYPE it could not resolve, and a request that omits a
//! parameter the operation cannot act without names that parameter.
//!
//! The rows span what the rule generalises over: both members of the modelled failure-mode
//! enum, four forms of processor ARN (a function, a published version of one, a function of
//! another Region, a function whose ARN names no Region), each of the four parameters a
//! request can omit, and the identifier forms that resolve to nothing.
//!
//! What a chat's processor then DOES with a message belongs to the service that sends one, so
//! it is proved where both services are mounted together
//! (`core/router/tests/all/connect_chat_message_processing.rs`).

use serde_json::{json, Value};
use service_com_amazonaws_connect_amazonconnectservice::state as connect_state;

use super::harness::{connect_managed, Answer, Connect};

/// The Region every request of this suite is signed for, as [`Connect::new`] signs them.
const REGION: &str = "us-east-1";

/// The account id every emulated ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// An identifier of the form this service mints that names nothing, so a row can address a
/// resource that was never stored.
const ABSENT_ID: &str = "11111111-2222-3333-4444-555555555555";

/// The modelled `@length` maximum of `com.amazonaws.connect#ContactId`
/// (`smithy_query(query="shape",shape="ContactId")` -> length min 1 max 256) and of
/// `com.amazonaws.connect#InstanceId` (-> min 1 max 100): the bounds a row sits past.
const CONTACT_ID_MAX_LENGTH: usize = 256;
/// See [`CONTACT_ID_MAX_LENGTH`].
const INSTANCE_ID_MAX_LENGTH: usize = 100;

/// The two members of `com.amazonaws.connect#ContactMediaProcessingFailureMode`
/// (`smithy_query(query="shape",shape="ContactMediaProcessingFailureMode")`).
const DELIVER_UNPROCESSED: &str = "DELIVER_UNPROCESSED_MESSAGE";
/// See [`DELIVER_UNPROCESSED`].
const DO_NOT_DELIVER_UNPROCESSED: &str = "DO_NOT_DELIVER_UNPROCESSED_MESSAGE";

impl Connect {
    /// `StartContactMediaProcessing`: `POST /contact/start-contact-media-processing`.
    async fn start_media_processing(&self, body: Value) -> Answer {
        self.send_answer(
            "POST",
            "/contact/start-contact-media-processing",
            Some(body),
        )
        .await
    }

    /// `StopContactMediaProcessing`: `POST /contact/stop-contact-media-processing`.
    async fn stop_media_processing(&self, instance_id: &str, contact_id: &str) -> Answer {
        self.send_answer(
            "POST",
            "/contact/stop-contact-media-processing",
            Some(json!({ "InstanceId": instance_id, "ContactId": contact_id })),
        )
        .await
    }
}

/// A live instance with its default flows, and one chat started in it: `(InstanceId,
/// ContactId)`.
pub(crate) async fn instance_with_a_chat(connect: &Connect, alias: &str) -> (String, String) {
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
        .unwrap_or_else(|| panic!("setup: the instance has a CONTACT_FLOW flow, got {}", flows.body))
        .to_string();
    let started = connect
        .send_answer(
            "PUT",
            "/contact/chat",
            Some(json!({
                "InstanceId": instance_id,
                "ContactFlowId": flow_id,
                "ParticipantDetails": { "DisplayName": "Customer Pat" },
            })),
        )
        .await;
    assert_eq!(
        started.status, 200,
        "setup: StartChatContact got {} {}",
        started.status, started.body
    );
    let contact_id = started.body["ContactId"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: StartChatContact answers a ContactId, got {}", started.body))
        .to_string();
    (instance_id, contact_id)
}

/// What the Amazon Connect store records as `contact_id`'s in-flight message processing, as
/// `(ProcessorArn, FailureMode, the Region the processor is reached in)` — read out of the same
/// shared engine the handlers write.
fn recorded_processing(
    connect: &Connect,
    instance_id: &str,
    contact_id: &str,
) -> Option<(String, String, String)> {
    let state = connect_state::service_state(connect.engine())
        .expect("the shared in-memory engine carries this service's store");
    let store = state.lock();
    let contact = store
        .instances
        .get(instance_id)
        .and_then(|instance| instance.chat_contacts.get(contact_id))
        .unwrap_or_else(|| panic!("the store holds the contact {contact_id}"));
    contact.message_processing().map(|processing| {
        (
            processing.processor_arn.clone(),
            processing.failure_mode.clone(),
            processing.region.clone(),
        )
    })
}

/// The processor PUBLISHED onto the chat session the Connect Participant Service serves for
/// `contact_id`, as the same triple — which is what the operation that sends a message reads.
fn published_processor(connect: &Connect, contact_id: &str) -> Option<(String, String, String)> {
    let sessions = connect_state::chat_session_state(connect.engine())
        .expect("the shared in-memory engine carries the chat-session store");
    let store = sessions.lock();
    let session = store
        .sessions
        .get(contact_id)
        .unwrap_or_else(|| panic!("the chat-session store holds the session of {contact_id}"));
    session.message_processor.as_ref().map(|processor| {
        (
            processor.processor_arn.clone(),
            processor.failure_mode.clone(),
            processor.region.clone(),
        )
    })
}

/// RULE: a served start records what it was called with on the contact and publishes it onto
/// the session the participant service serves, whichever failure mode it asked for and whatever
/// form the processor's ARN takes — and the Region the processor is reached in is the Region its
/// own ARN names, or the request's own where the ARN names none.
#[tokio::test]
async fn a_start_records_its_processor_and_publishes_it_to_the_chat_session() {
    let connect = Connect::new();
    let (instance_id, contact_id) = instance_with_a_chat(&connect, "media-processing").await;

    assert_eq!(
        recorded_processing(&connect, &instance_id, &contact_id),
        None,
        "a chat nobody started processing for processes no messages"
    );
    assert_eq!(
        published_processor(&connect, &contact_id),
        None,
        "and its session is handed no processor"
    );

    // (case, FailureMode, ProcessorArn, the Region that processor is reached in)
    let rows = [
        (
            "a function of the request's own Region",
            DO_NOT_DELIVER_UNPROCESSED,
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:message-processor"),
            REGION.to_string(),
        ),
        (
            "the other failure mode",
            DELIVER_UNPROCESSED,
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:message-processor"),
            REGION.to_string(),
        ),
        (
            "a published version of a function",
            DELIVER_UNPROCESSED,
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:message-processor:7"),
            REGION.to_string(),
        ),
        (
            "a function of another Region",
            DO_NOT_DELIVER_UNPROCESSED,
            format!("arn:aws:lambda:eu-west-2:{ACCOUNT}:function:scanner"),
            "eu-west-2".to_string(),
        ),
        (
            "a function whose ARN names no Region",
            DO_NOT_DELIVER_UNPROCESSED,
            format!("arn:aws:lambda::{ACCOUNT}:function:scanner"),
            REGION.to_string(),
        ),
    ];
    for (case, failure_mode, processor_arn, region) in rows {
        let answer = connect
            .start_media_processing(json!({
                "InstanceId": instance_id,
                "ContactId": contact_id,
                "ProcessorArn": processor_arn,
                "FailureMode": failure_mode,
            }))
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} {}",
            answer.status, answer.body
        );
        let expected = Some((
            processor_arn.clone(),
            failure_mode.to_string(),
            region.clone(),
        ));
        let recorded = recorded_processing(&connect, &instance_id, &contact_id);
        assert_eq!(
            recorded, expected,
            "case {case:?}: expected the contact to record {expected:?}, got {recorded:?}"
        );
        let published = published_processor(&connect, &contact_id);
        assert_eq!(
            published, expected,
            "case {case:?}: expected the chat session to be handed {expected:?}, got \
             {published:?}"
        );
    }

    // A second chat of the same instance is a chat of its own: starting processing on one
    // leaves the other processing nothing.
    let (_, other_contact) = instance_with_a_chat(&connect, "media-processing-other").await;
    assert_eq!(
        published_processor(&connect, &other_contact),
        None,
        "another chat's session is handed no processor"
    );
}

/// RULE: a stop withdraws the processor from the session the participant service serves — a
/// stopped chat hands nothing over — and a later start arms it again, with whatever it names
/// then.
#[tokio::test]
async fn a_stop_withdraws_the_published_processor_and_a_start_arms_it_again() {
    let connect = Connect::new();
    let (instance_id, contact_id) = instance_with_a_chat(&connect, "media-processing-cycle").await;
    let first = format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:first-processor");
    let second = format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:second-processor");

    let started = connect
        .start_media_processing(json!({
            "InstanceId": instance_id,
            "ContactId": contact_id,
            "ProcessorArn": first,
            "FailureMode": DO_NOT_DELIVER_UNPROCESSED,
        }))
        .await;
    assert_eq!(
        started.status, 200,
        "the start is served, got {} {}",
        started.status, started.body
    );

    let stopped = connect.stop_media_processing(&instance_id, &contact_id).await;
    assert_eq!(
        stopped.status, 200,
        "the stop is served, got {} {}",
        stopped.status, stopped.body
    );
    let recorded = recorded_processing(&connect, &instance_id, &contact_id);
    assert_eq!(
        recorded, None,
        "a stopped chat runs no processing, got {recorded:?}"
    );
    let published = published_processor(&connect, &contact_id);
    assert_eq!(
        published, None,
        "and its session is handed none, got {published:?}"
    );

    // Starting again is this contact's processing from now on, under the processor and mode
    // this call names rather than the earlier one's.
    let restarted = connect
        .start_media_processing(json!({
            "InstanceId": instance_id,
            "ContactId": contact_id,
            "ProcessorArn": second,
            "FailureMode": DELIVER_UNPROCESSED,
        }))
        .await;
    assert_eq!(
        restarted.status, 200,
        "the restart is served, got {} {}",
        restarted.status, restarted.body
    );
    let expected = Some((
        second.clone(),
        DELIVER_UNPROCESSED.to_string(),
        REGION.to_string(),
    ));
    let published = published_processor(&connect, &contact_id);
    assert_eq!(
        published, expected,
        "expected the session to be handed {expected:?}, got {published:?}"
    );
}

/// RULE: a request this operation cannot act on starts nothing. A parameter it cannot act
/// without is named in the refusal; a contact that cannot be resolved is the missing resource
/// it is, reported by TYPE and never by quoting the identifier the caller sent; a processor ARN
/// that names no Lambda function names no processor, and the refusal names that member.
#[tokio::test]
async fn a_request_that_breaks_a_rule_starts_no_processing() {
    let connect = Connect::new();
    let (instance_id, contact_id) = instance_with_a_chat(&connect, "media-processing-refusals").await;
    let processor = format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:message-processor");
    let complete = json!({
        "InstanceId": instance_id,
        "ContactId": contact_id,
        "ProcessorArn": processor,
        "FailureMode": DO_NOT_DELIVER_UNPROCESSED,
    });

    // (case, the body, expected status, expected error code, expected sentence). Every member
    // this operation requires is omitted in turn, in the input's own member order, and then
    // each identifier form that resolves to nothing.
    let rows: Vec<(&str, Value, u16, &str, String)> = vec![
        (
            "no instance",
            json!({
                "ContactId": contact_id,
                "ProcessorArn": processor,
                "FailureMode": DO_NOT_DELIVER_UNPROCESSED,
            }),
            400,
            "InvalidRequestException",
            "Missing mandatory parameter InstanceId".to_string(),
        ),
        (
            "an instance of whitespace",
            json!({
                "InstanceId": "   ",
                "ContactId": contact_id,
                "ProcessorArn": processor,
                "FailureMode": DO_NOT_DELIVER_UNPROCESSED,
            }),
            400,
            "InvalidRequestException",
            "Missing mandatory parameter InstanceId".to_string(),
        ),
        (
            "no contact",
            json!({
                "InstanceId": instance_id,
                "ProcessorArn": processor,
                "FailureMode": DO_NOT_DELIVER_UNPROCESSED,
            }),
            400,
            "InvalidRequestException",
            "Missing mandatory parameter ContactId".to_string(),
        ),
        (
            "no processor",
            json!({
                "InstanceId": instance_id,
                "ContactId": contact_id,
                "FailureMode": DO_NOT_DELIVER_UNPROCESSED,
            }),
            400,
            "InvalidRequestException",
            "Missing mandatory parameter ProcessorArn".to_string(),
        ),
        (
            "no failure mode",
            json!({
                "InstanceId": instance_id,
                "ContactId": contact_id,
                "ProcessorArn": processor,
            }),
            400,
            "InvalidRequestException",
            "Missing mandatory parameter ProcessorFailureMode".to_string(),
        ),
        (
            "a processor that is not an ARN at all",
            json!({
                "InstanceId": instance_id,
                "ContactId": contact_id,
                "ProcessorArn": "message-processor",
                "FailureMode": DO_NOT_DELIVER_UNPROCESSED,
            }),
            400,
            "InvalidParameterException",
            "Invalid parameter: ProcessorArn".to_string(),
        ),
        (
            "a processor that names another service's resource",
            json!({
                "InstanceId": instance_id,
                "ContactId": contact_id,
                "ProcessorArn": format!("arn:aws:voiceid:{REGION}:{ACCOUNT}:domain/EXAMPLE1234567890"),
                "FailureMode": DO_NOT_DELIVER_UNPROCESSED,
            }),
            400,
            "InvalidParameterException",
            "Invalid parameter: ProcessorArn".to_string(),
        ),
        (
            "a processor that names a Lambda layer rather than a function",
            json!({
                "InstanceId": instance_id,
                "ContactId": contact_id,
                "ProcessorArn": format!("arn:aws:lambda:{REGION}:{ACCOUNT}:layer:shared:1"),
                "FailureMode": DO_NOT_DELIVER_UNPROCESSED,
            }),
            400,
            "InvalidParameterException",
            "Invalid parameter: ProcessorArn".to_string(),
        ),
        (
            "an instance past the bound its member admits",
            json!({
                "InstanceId": "k".repeat(INSTANCE_ID_MAX_LENGTH + 1),
                "ContactId": contact_id,
                "ProcessorArn": processor,
                "FailureMode": DO_NOT_DELIVER_UNPROCESSED,
            }),
            400,
            "InvalidRequestException",
            "Invalid request body".to_string(),
        ),
        (
            "an instance that is not an identifier this service mints",
            json!({
                "InstanceId": "not-an-instance",
                "ContactId": contact_id,
                "ProcessorArn": processor,
                "FailureMode": DO_NOT_DELIVER_UNPROCESSED,
            }),
            404,
            "ResourceNotFoundException",
            "Resource not found of Type: InstanceId".to_string(),
        ),
        (
            "a contact past the bound its member admits",
            json!({
                "InstanceId": instance_id,
                "ContactId": "k".repeat(CONTACT_ID_MAX_LENGTH + 1),
                "ProcessorArn": processor,
                "FailureMode": DO_NOT_DELIVER_UNPROCESSED,
            }),
            404,
            "ResourceNotFoundException",
            "Resource not found of Type: ContactId".to_string(),
        ),
        (
            "a contact this instance does not hold",
            json!({
                "InstanceId": instance_id,
                "ContactId": ABSENT_ID,
                "ProcessorArn": processor,
                "FailureMode": DO_NOT_DELIVER_UNPROCESSED,
            }),
            404,
            "ResourceNotFoundException",
            "Resource not found of Type: CONTACT".to_string(),
        ),
        (
            "a contact of an instance this account does not hold",
            json!({
                "InstanceId": ABSENT_ID,
                "ContactId": contact_id,
                "ProcessorArn": processor,
                "FailureMode": DO_NOT_DELIVER_UNPROCESSED,
            }),
            404,
            "ResourceNotFoundException",
            "Resource not found of Type: CONTACT".to_string(),
        ),
        (
            "a failure mode the enum does not carry",
            json!({
                "InstanceId": instance_id,
                "ContactId": contact_id,
                "ProcessorArn": processor,
                "FailureMode": "DELIVER_EVERYTHING",
            }),
            400,
            "BadRequestException",
            "Invalid request body".to_string(),
        ),
    ];
    for (case, body, status, error_code, sentence) in rows {
        let answer = connect.start_media_processing(body).await;
        assert_eq!(
            answer.status, status,
            "case {case:?}: expected HTTP {status}, got {} {}",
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
                .unwrap_or_default()
                .to_string();
            assert_eq!(
                actual, sentence,
                "case {case:?}: expected {sentence:?}, got {actual:?}"
            );
        }
        // Nothing a refused request named is processing anything afterwards.
        let recorded = recorded_processing(&connect, &instance_id, &contact_id);
        assert_eq!(
            recorded, None,
            "case {case:?}: a refused start records nothing, got {recorded:?}"
        );
        let published = published_processor(&connect, &contact_id);
        assert_eq!(
            published, None,
            "case {case:?}: and hands the session nothing, got {published:?}"
        );
    }

    // The same request with every parameter in place is served: what the rows above were
    // refused for is each one's own broken rule, not the shape of the request.
    let served = connect.start_media_processing(complete).await;
    assert_eq!(
        served.status, 200,
        "the complete request is served, got {} {}",
        served.status, served.body
    );
    assert!(
        published_processor(&connect, &contact_id).is_some(),
        "and the served start hands the session its processor"
    );
}
