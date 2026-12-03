// SPDX-License-Identifier: CC0-1.0

//! The IN-FLIGHT MESSAGE PROCESSING of an Amazon Connect chat, across the services that own
//! its three halves: Amazon Connect starts the processing on the contact, AWS Lambda owns the
//! processor and runs it, and the Connect Participant Service owns the call that sends a chat
//! message.
//!
//! RULE: **a chat whose contact is running in-flight message processing has every message
//! handed to its Lambda processor BEFORE the message is delivered; a message the processor
//! could not process — because the function raised, or because Lambda states there is no such
//! function — is delivered unprocessed where the processing was started with
//! `DELIVER_UNPROCESSED_MESSAGE`, and WITHHELD otherwise, where it is reported under the
//! `FAILED` member of `MessageProcessingStatus` by the send and by its own transcript item.**
//! A message the processor processed carries no processing metadata at all, and so does every
//! message of a chat running no processing — one that never started it, and one whose
//! processing was stopped again.
//!
//! The rows span what the rule generalises over: a processor that returns and one that raises,
//! both members of the failure-mode enum, a processor ARN Lambda holds no function for, and a
//! chat running no processing at either end of its lifecycle.
//!
//! Several crates have to agree for that to hold, so the suite drives the WHOLE assembled
//! emulator rather than any one of them, and nothing below reads an emulator internal: the
//! processors are deployed the way a client deploys one (a CloudFormation stack, which is what
//! archives the inline source into a deployment package), and what was delivered is read back
//! through `GetTranscript`, as a chat client reads it.

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_apigatewayv2_resources::{cloudformation, REGION};
use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::router as emulator;
use crate::query_wire::{elements, outputs_of};

/// The account id every emulated ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// The endpoint host the participant service's own calls address: its published host, whose
/// path space (`/participant/…`) is what that service claims.
const PARTICIPANT_HOST: &str = "participant.connect.us-east-1.amazonaws.com";

/// The signing name an Amazon Connect participant endpoint is reached under — that endpoint is
/// served through API Gateway — which is what the router resolves the target service from.
const PARTICIPANT_SIGNING_NAME: &str = "execute-api";

/// The `StackStatus` a completed create reports, from the model's own enum.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The processor that PROCESSES a message: it reads the message out of the event document it
/// is handed and returns the approving verdict, so every invocation of it succeeds — and a
/// document that did not carry the message under the names this reads would make it raise.
const RETURNING_PROCESSOR: &str = r#"def handler(event, context):
    message = event["chatContent"]
    return {
        "status": "APPROVED",
        "echo": message["content"] + " " + message["contentType"],
        "onContact": event["contactId"],
        "fromRole": event["participantRole"],
    }
"#;

/// The processor that cannot process a message: every invocation of it raises, which Lambda
/// answers under the `FunctionError` signal rather than as a fault of its own.
const RAISING_PROCESSOR: &str = r#"def handler(event, context):
    raise RuntimeError("this processor cannot process " + event["chatContent"]["contentType"])
"#;

/// The two members of `com.amazonaws.connect#ContactMediaProcessingFailureMode`
/// (`smithy_query(query="shape",shape="ContactMediaProcessingFailureMode")`).
pub(crate) const DELIVER_UNPROCESSED: &str = "DELIVER_UNPROCESSED_MESSAGE";
/// See [`DELIVER_UNPROCESSED`].
pub(crate) const DO_NOT_DELIVER_UNPROCESSED: &str = "DO_NOT_DELIVER_UNPROCESSED_MESSAGE";

/// The member of `com.amazonaws.connectparticipant#MessageProcessingStatus`
/// (`smithy_query(query="shape",shape="MessageProcessingStatus")` -> `PROCESSING`, `FAILED`,
/// `REJECTED`) a message whose processing could not be completed is reported under.
pub(crate) const FAILED: &str = "FAILED";

/// One answered request: its status and the parsed JSON body.
pub(crate) struct Answered {
    pub(crate) status: u16,
    pub(crate) body: Value,
}

/// One call to the service whose SigV4 signing name is `signing_name`, at `uri`, carrying
/// `bearer` as the `X-Amz-Bearer` token the participant service authenticates with.
async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    host: &str,
    method: &str,
    uri: &str,
    bearer: Option<&str>,
    body: Option<Value>,
) -> Answered {
    let payload = body.map_or_else(Bytes::new, |body| Bytes::from(body.to_string()));
    let mut request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{uri}"))
        .header("host", host)
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/\
                 aws4_request, SignedHeaders=host, Signature=abc"
            ),
        );
    if let Some(bearer) = bearer {
        request = request.header("x-amz-bearer", bearer);
    }
    let request = request.body(payload).expect("a well-formed test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    Answered { status, body }
}

/// One call to Amazon Connect.
pub(crate) async fn connect(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> Answered {
    let host = format!("connect.{REGION}.amazonaws.com");
    call(router, "connect", &host, method, uri, None, body).await
}

/// One call of the Connect Participant Service, authenticated by `bearer`.
pub(crate) async fn participant(router: &MultiServiceRouter, uri: &str, bearer: &str, body: Value) -> Answered {
    call(
        router,
        PARTICIPANT_SIGNING_NAME,
        PARTICIPANT_HOST,
        "POST",
        uri,
        Some(bearer),
        Some(body),
    )
    .await
}

/// The stack the two processors are deployed from: one function per source, plus the execution
/// role they run as. `Code.ZipFile` in a template is the function's source, which CloudFormation
/// archives into the deployment package Lambda runs.
fn template() -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "ProcessorRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": {"Service": "lambda.amazonaws.com"},
                            "Action": "sts:AssumeRole",
                        }],
                    },
                },
            },
            "ReturningProcessor": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Role": {"Fn::GetAtt": ["ProcessorRole", "Arn"]},
                    "Code": {"ZipFile": RETURNING_PROCESSOR},
                },
            },
            "RaisingProcessor": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Role": {"Fn::GetAtt": ["ProcessorRole", "Arn"]},
                    "Code": {"ZipFile": RAISING_PROCESSOR},
                },
            },
        },
        "Outputs": {
            "Returning": {"Value": {"Fn::GetAtt": ["ReturningProcessor", "Arn"]}},
            "Raising": {"Value": {"Fn::GetAtt": ["RaisingProcessor", "Arn"]}},
        },
    })
    .to_string()
}

/// Deploy the processors and answer `(the returning processor's ARN, the raising one's)`.
///
/// A stack that reports `CREATE_COMPLETE` is one whose functions the owning service reports
/// ready, so no further wait is needed before one is invoked: the CONDITION this waits on is
/// the stack's own completion.
async fn deploy_processors(router: &MultiServiceRouter, stack: &str) -> (String, String) {
    let body = template();
    let (status, answered) = cloudformation(
        router,
        "CreateStack",
        &[
            ("StackName", stack),
            ("TemplateBody", &body),
            // The template declares a role of its own, which is what this acknowledges.
            ("Capabilities.member.1", "CAPABILITY_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateStack got {status} with {answered}"
    );
    let (reached, described) = wait_for_stack_status(router, stack, CREATE_COMPLETE).await;
    let (_, events) = cloudformation(router, "DescribeStackEvents", &[("StackName", stack)]).await;
    assert_eq!(
        reached, CREATE_COMPLETE,
        "setup: expected the processor stack to reach {CREATE_COMPLETE}, got {reached} with \
         resource failures {:?} in {described}",
        elements(&events, "ResourceStatusReason")
    );
    let outputs = outputs_of(&described);
    let arn_of = |key: &str| {
        outputs
            .get(key)
            .cloned()
            .unwrap_or_else(|| panic!("setup: the stack publishes {key}, got {outputs:?}"))
    };
    (arn_of("Returning"), arn_of("Raising"))
}

/// A live Amazon Connect instance and the inbound flow a chat of it is started on.
pub(crate) async fn instance_with_a_flow(router: &MultiServiceRouter, alias: &str) -> (String, String) {
    let created = connect(
        router,
        "PUT",
        "/instance",
        Some(json!({
            "IdentityManagementType": "CONNECT_MANAGED",
            "InstanceAlias": alias,
            "InboundCallsEnabled": true,
            "OutboundCallsEnabled": true,
        })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "setup: CreateInstance got {} {}",
        created.status, created.body
    );
    let instance_id = created.body["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: CreateInstance answers an Id, got {}", created.body))
        .to_string();
    let flows = connect(
        router,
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
        .unwrap_or_else(|| panic!("setup: the instance has a flow, got {}", flows.body))
        .to_string();
    (instance_id, flow_id)
}

/// A chat of `instance_id`, as `(ContactId, the ConnectionToken its participant calls with)`.
pub(crate) async fn start_chat(
    router: &MultiServiceRouter,
    instance_id: &str,
    flow_id: &str,
) -> (String, String) {
    let started = connect(
        router,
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
        .unwrap_or_else(|| {
            panic!(
                "setup: StartChatContact answers a ContactId, got {}",
                started.body
            )
        })
        .to_string();
    let participant_token = started.body["ParticipantToken"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "setup: StartChatContact answers a ParticipantToken, got {}",
                started.body
            )
        })
        .to_string();
    let connected = participant(
        router,
        "/participant/connection",
        &participant_token,
        json!({ "Type": ["CONNECTION_CREDENTIALS"] }),
    )
    .await;
    assert_eq!(
        connected.status, 200,
        "setup: CreateParticipantConnection got {} {}",
        connected.status, connected.body
    );
    let connection_token = connected.body["ConnectionCredentials"]["ConnectionToken"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: no ConnectionToken, got {}", connected.body))
        .to_string();
    (contact_id, connection_token)
}

/// `StartContactMediaProcessing` on one contact.
pub(crate) async fn start_processing(
    router: &MultiServiceRouter,
    instance_id: &str,
    contact_id: &str,
    processor_arn: &str,
    failure_mode: &str,
) -> Answered {
    connect(
        router,
        "POST",
        "/contact/start-contact-media-processing",
        Some(json!({
            "InstanceId": instance_id,
            "ContactId": contact_id,
            "ProcessorArn": processor_arn,
            "FailureMode": failure_mode,
        })),
    )
    .await
}

/// `SendMessage` as the participant `connection_token` authenticates.
pub(crate) async fn send_message(
    router: &MultiServiceRouter,
    connection_token: &str,
    content: &str,
) -> Answered {
    participant(
        router,
        "/participant/message",
        connection_token,
        json!({ "ContentType": "text/plain", "Content": content }),
    )
    .await
}

/// Every `MESSAGE` item the chat's transcript holds, as `(Content, the processing status its
/// `MessageMetadata` carries)` — read back the way a chat client reads it.
pub(crate) async fn transcript_messages(
    router: &MultiServiceRouter,
    connection_token: &str,
) -> Vec<(String, Option<String>)> {
    let read = participant(
        router,
        "/participant/transcript",
        connection_token,
        json!({ "MaxResults": 100 }),
    )
    .await;
    assert_eq!(
        read.status, 200,
        "GetTranscript got {} {}",
        read.status, read.body
    );
    read.body["Transcript"]
        .as_array()
        .unwrap_or_else(|| panic!("GetTranscript answers a Transcript, got {}", read.body))
        .iter()
        .filter(|item| item["Type"] == json!("MESSAGE"))
        .filter_map(|item| {
            let content = item["Content"].as_str()?.to_string();
            let status = item["MessageMetadata"]["MessageProcessingStatus"]
                .as_str()
                .map(str::to_string);
            Some((content, status))
        })
        .collect()
}

/// RULE: every message of a chat running message processing is handed to its processor, and what
/// the processing came to decides both the status the send reports and whether the message is
/// delivered.
#[tokio::test]
async fn a_chats_message_processor_decides_what_is_delivered() {
    let router = emulator();
    let (returning, raising) = deploy_processors(&router, "chat-message-processors").await;
    let (instance_id, flow_id) = instance_with_a_flow(&router, "message-processing").await;
    // An ARN of the form a processor takes that Lambda holds no function for: the processor
    // cannot be invoked at all, which is a message that was not processed.
    let absent = format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:never-created");

    // (case, the processor, the failure mode, the processing status the send and the message's
    // own transcript item report)
    let rows: [(&str, &str, &str, Option<&str>); 5] = [
        (
            "a processor that processes the message",
            &returning,
            DO_NOT_DELIVER_UNPROCESSED,
            None,
        ),
        (
            "a processor that raises, with the message withheld",
            &raising,
            DO_NOT_DELIVER_UNPROCESSED,
            Some(FAILED),
        ),
        (
            "a processor that raises, with the unprocessed message delivered",
            &raising,
            DELIVER_UNPROCESSED,
            None,
        ),
        (
            "a processor Lambda holds no function for, with the message withheld",
            &absent,
            DO_NOT_DELIVER_UNPROCESSED,
            Some(FAILED),
        ),
        (
            "a processor Lambda holds no function for, with the message delivered",
            &absent,
            DELIVER_UNPROCESSED,
            None,
        ),
    ];
    for (case, processor_arn, failure_mode, status) in rows {
        // One chat per row, so what each row's transcript holds is that row's own doing.
        let (contact_id, connection_token) = start_chat(&router, &instance_id, &flow_id).await;
        let started =
            start_processing(&router, &instance_id, &contact_id, processor_arn, failure_mode).await;
        assert_eq!(
            started.status, 200,
            "case {case:?}: StartContactMediaProcessing got {} {}",
            started.status, started.body
        );

        let content = format!("hello from {case}");
        let sent = send_message(&router, &connection_token, &content).await;
        assert_eq!(
            sent.status, 200,
            "case {case:?}: SendMessage got {} {}",
            sent.status, sent.body
        );
        assert!(
            sent.body["Id"].as_str().is_some_and(|id| !id.is_empty()),
            "case {case:?}: a sent message is answered with its own Id, got {}",
            sent.body
        );
        let reported = sent.body["MessageMetadata"]["MessageProcessingStatus"]
            .as_str()
            .map(str::to_string);
        assert_eq!(
            reported.as_deref(),
            status,
            "case {case:?}: expected the processing status {status:?}, got {reported:?} in {}",
            sent.body
        );

        // The same status travels with the message: a chat client reading the conversation
        // back sees what became of each message's processing on the item itself.
        let held = transcript_messages(&router, &connection_token).await;
        let expected = vec![(content.clone(), status.map(str::to_string))];
        assert_eq!(
            held, expected,
            "case {case:?}: expected the transcript to hold {expected:?}, got {held:?}"
        );
    }
}

/// RULE: a chat running NO processing delivers its messages as they were sent, carrying no
/// processing metadata — before any processing was started, and again once a
/// `StopContactMediaProcessing` stopped it. The processor here is the one that raises under the
/// withholding mode, so a message that carries no status is one that was never handed to it.
#[tokio::test]
async fn a_chat_running_no_processing_delivers_every_message() {
    let router = emulator();
    let (_, raising) = deploy_processors(&router, "chat-message-processors-stopped").await;
    let (instance_id, flow_id) = instance_with_a_flow(&router, "message-processing-stopped").await;
    let (contact_id, connection_token) = start_chat(&router, &instance_id, &flow_id).await;

    let before = send_message(&router, &connection_token, "before any processing").await;
    assert_eq!(
        before.status, 200,
        "SendMessage before any processing got {} {}",
        before.status, before.body
    );
    assert_eq!(
        before.body["MessageMetadata"],
        Value::Null,
        "a chat running no processing reports no processing metadata, got {}",
        before.body
    );

    let started = start_processing(
        &router,
        &instance_id,
        &contact_id,
        &raising,
        DO_NOT_DELIVER_UNPROCESSED,
    )
    .await;
    assert_eq!(
        started.status, 200,
        "StartContactMediaProcessing got {} {}",
        started.status, started.body
    );
    let withheld = send_message(&router, &connection_token, "while processing is running").await;
    assert_eq!(
        withheld.body["MessageMetadata"]["MessageProcessingStatus"],
        json!(FAILED),
        "the processor raises, so this message's processing failed, got {}",
        withheld.body
    );

    let stopped = connect(
        &router,
        "POST",
        "/contact/stop-contact-media-processing",
        Some(json!({ "InstanceId": instance_id, "ContactId": contact_id })),
    )
    .await;
    assert_eq!(
        stopped.status, 200,
        "StopContactMediaProcessing got {} {}",
        stopped.status, stopped.body
    );
    let after = send_message(&router, &connection_token, "after the stop").await;
    assert_eq!(
        after.status, 200,
        "SendMessage after the stop got {} {}",
        after.status, after.body
    );
    assert_eq!(
        after.body["MessageMetadata"],
        Value::Null,
        "a stopped chat hands nothing over, so this message carries no metadata, got {}",
        after.body
    );

    // The order a transcript is paged in is its own rule, asserted elsewhere, so what this
    // compares is which messages the chat holds and what each one's processing came to: only
    // the message sent while the processing was running is marked, and it is the only one the
    // chat did not deliver.
    let mut held = transcript_messages(&router, &connection_token).await;
    held.sort();
    assert_eq!(
        held,
        vec![
            ("after the stop".to_string(), None),
            ("before any processing".to_string(), None),
            (
                "while processing is running".to_string(),
                Some(FAILED.to_string())
            ),
        ],
        "expected the two unprocessed spans' messages to carry no status, got {held:?}"
    );
}
