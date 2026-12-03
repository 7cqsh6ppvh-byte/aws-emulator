// SPDX-License-Identifier: CC0-1.0

//! What ONE message's own processing came to, for a chat whose contact runs in-flight message
//! processing with a processor that answers the chat's messages differently.
//!
//! RULE: **the processing status a chat message carries is read from that message's OWN
//! processor invocation, and the contact's failure mode is consulted only where that invocation
//! could not be completed** — so a message the processor processed carries no
//! `MessageProcessingStatus` under either failure mode, one the processor's own answer rejected
//! carries `REJECTED` under either mode, and only a message whose invocation failed carries
//! `FAILED`, and only where the processing was started with
//! `DO_NOT_DELIVER_UNPROCESSED_MESSAGE`.
//!
//! The processor is handed the message under the member names the processor contract publishes
//! (`chatContent`, `chatContentType` and the chat's own identifiers), which is what lets a
//! function written for AWS read the message it is asked about at all: the handler below reads
//! its content from that document, so a message it answers for is one the document carried.
//!
//! The rows span what the rule generalises over: both members of the failure-mode enum, and,
//! within one chat and ONE processor, the three things an invocation can come to.
//!
//! Nothing below reads an emulator internal: the processor is deployed the way a client deploys
//! one and what was delivered is read back through `GetTranscript`, as a chat client reads it.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_apigatewayv2_resources::cloudformation;
use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::router as emulator;
use crate::connect_chat_message_processing::{
    instance_with_a_flow, send_message, start_chat, start_processing, transcript_messages,
    DELIVER_UNPROCESSED, DO_NOT_DELIVER_UNPROCESSED, FAILED,
};
use crate::query_wire::{elements, outputs_of};

/// The `StackStatus` a completed create reports, from the model's own enum.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The member of `com.amazonaws.connectparticipant#MessageProcessingStatus`
/// (`smithy_query(query="shape",shape="MessageProcessingStatus")` -> `PROCESSING`, `FAILED`,
/// `REJECTED`) a message the processor's own answer turned away is reported under.
const REJECTED: &str = "REJECTED";

/// The content prefix the processor cannot process: a message whose content starts with it is
/// the invocation that raises.
const UNPROCESSABLE: &str = "unprocessable";

/// The content prefix the processor turns away: a message whose content starts with it is the
/// invocation that returns the rejecting verdict.
const BLOCKED: &str = "blocked";

/// ONE processor that answers three kinds of message differently: it raises on a message it
/// cannot process (which Lambda answers under the `FunctionError` signal rather than as a fault
/// of its own), returns the rejecting verdict for a message it turns away, and returns the
/// approving one for everything else.
///
/// It reads the message out of the event document it is handed — the `chatContent` document's
/// own `content` and `contentType`, beside the chat's identifiers — so a document that did not
/// carry the message under those names would make every invocation of it raise, whichever kind
/// of message it was handed. The prefixes below are the PYTHON spellings of the two Rust
/// constants above.
const SELECTIVE_PROCESSOR: &str = r#"def handler(event, context):
    message = event["chatContent"]
    content = message["content"]
    kind = message["contentType"]
    if content.startswith("unprocessable"):
        raise RuntimeError("this processor cannot process " + kind)
    if content.startswith("blocked"):
        return {"status": "REJECTED", "onContact": event["contactId"]}
    return {"status": "APPROVED", "onContact": event["contactId"], "asRole": event["participantRole"]}
"#;

/// The stack the processor is deployed from: `Code.ZipFile` in a template is the function's
/// source, which CloudFormation archives into the deployment package Lambda runs.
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
            "SelectiveProcessor": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Role": {"Fn::GetAtt": ["ProcessorRole", "Arn"]},
                    "Code": {"ZipFile": SELECTIVE_PROCESSOR},
                },
            },
        },
        "Outputs": {
            "Selective": {"Value": {"Fn::GetAtt": ["SelectiveProcessor", "Arn"]}},
        },
    })
    .to_string()
}

/// Deploy the processor and answer its ARN.
///
/// A stack that reports `CREATE_COMPLETE` is one whose function the owning service reports
/// ready, so the CONDITION this waits on is the stack's own completion.
async fn deploy_processor(router: &MultiServiceRouter, stack: &str) -> String {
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
    outputs_of(&described)
        .get("Selective")
        .cloned()
        .unwrap_or_else(|| panic!("setup: the stack publishes the processor ARN, got {described}"))
}

/// What one invocation of the processor above comes to, and so what the message it was handed
/// carries afterwards.
#[derive(Debug, Clone, Copy)]
enum Outcome {
    /// The processor returned the approving verdict.
    Processed,
    /// The processor returned the rejecting verdict.
    Rejected,
    /// The processor raised, so this message's processing could not be completed.
    Failed,
}

impl Outcome {
    /// The `MessageProcessingStatus` a message that came to this carries, for a chat whose
    /// processing was started with `delivers_unprocessed` as its failure mode's behaviour.
    fn status(self, delivers_unprocessed: bool) -> Option<&'static str> {
        match self {
            Self::Processed => None,
            Self::Rejected => Some(REJECTED),
            Self::Failed => (!delivers_unprocessed).then_some(FAILED),
        }
    }
}

/// RULE: within one chat, one processor and one failure mode, each message carries the status
/// ITS OWN invocation came to — so a processor that approves one message, rejects another and
/// raises on a third marks each of them for what it did with that one.
#[tokio::test]
async fn each_messages_own_processor_invocation_decides_its_status() {
    let router = emulator();
    let processor = deploy_processor(&router, "chat-selective-message-processor").await;
    let (instance_id, flow_id) = instance_with_a_flow(&router, "selective-processing").await;

    // (the message's content, what this processor's invocation for it comes to)
    let messages: [(String, Outcome); 5] = [
        (
            "routine question about my order".to_string(),
            Outcome::Processed,
        ),
        (
            format!("{UNPROCESSABLE} request on this chat"),
            Outcome::Failed,
        ),
        (
            "another routine question, after one that failed".to_string(),
            Outcome::Processed,
        ),
        (
            format!("{BLOCKED} content this processor turns away"),
            Outcome::Rejected,
        ),
        (
            format!("{UNPROCESSABLE} again, right after a processed one"),
            Outcome::Failed,
        ),
    ];
    // (case, the failure mode the processing was started with, whether that mode delivers a
    // message whose processing could not be completed)
    let modes: [(&str, &str, bool); 2] = [
        (
            "an unprocessed message is delivered as it was sent",
            DELIVER_UNPROCESSED,
            true,
        ),
        (
            "an unprocessed message is withheld",
            DO_NOT_DELIVER_UNPROCESSED,
            false,
        ),
    ];

    for (case, failure_mode, delivers_unprocessed) in modes {
        // One chat per mode, so what each chat's transcript holds is that mode's own doing.
        let (contact_id, connection_token) = start_chat(&router, &instance_id, &flow_id).await;
        let started =
            start_processing(&router, &instance_id, &contact_id, &processor, failure_mode).await;
        assert_eq!(
            started.status, 200,
            "case {case:?}: StartContactMediaProcessing got {} {}",
            started.status, started.body
        );

        let mut expected: Vec<(String, Option<String>)> = Vec::new();
        for (content, outcome) in &messages {
            let status = outcome.status(delivers_unprocessed);
            let sent = send_message(&router, &connection_token, content).await;
            assert_eq!(
                sent.status, 200,
                "case {case:?} / {content:?}: SendMessage got {} {}",
                sent.status, sent.body
            );
            let reported = sent.body["MessageMetadata"]["MessageProcessingStatus"]
                .as_str()
                .map(str::to_string);
            assert_eq!(
                reported.as_deref(),
                status,
                "case {case:?} / {content:?} ({outcome:?}): expected the processing status \
                 {status:?}, got {reported:?} in {}",
                sent.body
            );
            expected.push((content.clone(), status.map(str::to_string)));
        }

        // The same per-message status travels with each message: a chat client reading the
        // conversation back sees what became of that message's own processing.
        let mut held = transcript_messages(&router, &connection_token).await;
        held.sort();
        expected.sort();
        assert_eq!(
            held, expected,
            "case {case:?}: expected the transcript to hold {expected:?}, got {held:?}"
        );
    }
}

/// RULE (the reporting half): reading the transcript again reports the same per-message status,
/// because that status is what each message's own invocation came to and not a reading
/// recomputed from the contact's failure mode.
#[tokio::test]
async fn a_second_read_reports_the_same_per_message_status() {
    let router = emulator();
    let processor = deploy_processor(&router, "chat-selective-message-processor-reread").await;
    let (instance_id, flow_id) = instance_with_a_flow(&router, "selective-processing-reread").await;
    let (contact_id, connection_token) = start_chat(&router, &instance_id, &flow_id).await;
    let started = start_processing(
        &router,
        &instance_id,
        &contact_id,
        &processor,
        DO_NOT_DELIVER_UNPROCESSED,
    )
    .await;
    assert_eq!(
        started.status, 200,
        "setup: StartContactMediaProcessing got {} {}",
        started.status, started.body
    );
    let sent: [(String, Option<String>); 3] = [
        ("a question the processor answers".to_string(), None),
        (
            format!("{UNPROCESSABLE} payload"),
            Some(FAILED.to_string()),
        ),
        (
            format!("{BLOCKED} payload"),
            Some(REJECTED.to_string()),
        ),
    ];
    for (content, _) in &sent {
        let answered = send_message(&router, &connection_token, content).await;
        assert_eq!(
            answered.status, 200,
            "setup: SendMessage {content:?} got {} {}",
            answered.status, answered.body
        );
    }

    let mut expected = sent.to_vec();
    expected.sort();
    for read in 1..=4 {
        let mut held = transcript_messages(&router, &connection_token).await;
        held.sort();
        assert_eq!(
            held, expected,
            "read {read} of 4: expected the transcript to hold {expected:?}, got {held:?}"
        );
    }
}
