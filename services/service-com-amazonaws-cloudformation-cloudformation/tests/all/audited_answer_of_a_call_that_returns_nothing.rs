// SPDX-License-Identifier: CC0-1.0

//! What a record carries as `responseElements`: the data the call ANSWERED, and nothing at
//! all for a call that answered none.
//!
//! RULE: a management event's `responseElements` is filled only from the response data the
//! audited call really returned, so a call that returned none is recorded with the member
//! JSON null — a reporting call, a refusal, and a call whose modelled output declares no
//! member, whose answer is an envelope with nothing in it. An empty document is a present,
//! non-null value, so a consumer that tells "this call answered nothing" from "this call
//! answered data" by the member's presence must see null rather than `{}`.
//!
//! The rows below span what the rule generalises over rather than one operation: the two
//! spellings of an output that declares no member (the modelled `Unit`, and a named output
//! structure with no members), an output that declares members and is answered with them, a
//! reporting call, and a refused mutation. Which operation is in which class is the model's
//! (`smithy_query(query="operation",operation="...")`, whose `output` is `{}` for the first
//! two classes), and each recorded member is compared to the value the CALLER was answered
//! in the very same call.
//!
//! The records are read out of the SHARED management-event log in the engine the services
//! were built from — the one store CloudTrail's `LookupEvents` reads.

use std::sync::Arc;

use serde_json::Value;
use service_com_amazonaws_cloudformation_cloudformation::service::management_events::EVENT_SOURCE;
use service_common::management_events::{ManagementEvent, ManagementEventLog};
use smithy_server_runtime::MultiServiceRouter;

use crate::change_set_lifecycle::settle_the_store;
use crate::harness::{call, member, router_with_engine, xml_text};

/// The stack every call below is about.
const STACK: &str = "audit-answers";

/// The change set the plan rows create and delete.
const PLAN: &str = "audit-answers-plan";

/// The template the stack is created from: one resource of CloudFormation's OWN type, so no
/// other service is called and nothing but this service's own store is written.
const TEMPLATE: &str =
    r#"{"Resources":{"TheHandle":{"Type":"AWS::CloudFormation::WaitConditionHandle"}}}"#;

/// A second template, for the plan and the update that have to change something.
const UPDATED_TEMPLATE: &str =
    r#"{"Resources":{"TheOtherHandle":{"Type":"AWS::CloudFormation::WaitConditionHandle"}}}"#;

/// The form fields of one call, owned so a table row can hold them.
type Form = Vec<(String, String)>;

/// What the record of one call must carry as its `responseElements`.
#[derive(Debug, Clone, Copy)]
enum Answered {
    /// The call returned no response data — a read, a refusal, or an operation whose output
    /// declares no member — so the record carries the member as JSON null.
    Nothing,
    /// The members the call answered: each recorded member name beside the element of the
    /// call's OWN answer it reports, so the record is compared to what the caller saw.
    AsAnswered(&'static [(&'static str, &'static str)]),
}

/// One row: what the call is, the operation it names, its fields, whether the store's owed
/// transitions are settled before it is made, the HTTP status the caller sees, and what the
/// record must carry as `responseElements`.
struct Row {
    case: &'static str,
    action: &'static str,
    members: Form,
    settle_first: bool,
    status: u16,
    answered: Answered,
}

/// The emulator one case drives: the router the calls go through, and the engine whose
/// shared management-event log they are recorded in.
struct Audited {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Audited {
    /// The services this crate's harness mounts over ONE shared engine, as the production
    /// router mounts them.
    fn new() -> Self {
        let (router, engine) = router_with_engine();
        Self { router, engine }
    }

    /// One awsQuery call to CloudFormation.
    async fn call(&self, action: &str, members: &[(String, String)]) -> (u16, String) {
        call(&self.router, action, members).await
    }

    /// The records of THIS service's calls to `event_name`, oldest first, as the CloudTrail
    /// event document a lookup reports — the refused ones when `refused`, the served ones
    /// otherwise.
    ///
    /// Filtered by `eventSource` as well, which is how the log is read: the engine is shared,
    /// so another service's own calls are recorded in it under its own source.
    fn records_of(&self, event_name: &str, refused: bool) -> Vec<Value> {
        let log = self.engine.state::<ManagementEventLog>();
        let held = log.lock();
        held.iter()
            .map(ManagementEvent::to_cloudtrail_event_json)
            .filter(|event| event.get("eventSource") == Some(&Value::String(EVENT_SOURCE.into())))
            .filter(|event| event.get("eventName") == Some(&Value::String(event_name.into())))
            .filter(|event| event.get("errorCode").is_some() == refused)
            .collect()
    }

    /// The one record of the one call to `event_name` with that outcome.
    fn record_of(&self, case: &str, event_name: &str, refused: bool) -> Value {
        let found = self.records_of(event_name, refused);
        assert_eq!(
            found.len(),
            1,
            "case {case:?}: expected exactly one {event_name} record (refused={refused}), got \
             {found:?}"
        );
        found.into_iter().next().expect("checked just above")
    }
}

/// The members of a `CreateStack` for [`STACK`].
fn create_params() -> Form {
    vec![
        member("StackName", STACK),
        member("TemplateBody", TEMPLATE),
    ]
}

/// RULE: a record's `responseElements` carries what the call ANSWERED and is null for a call
/// that answered no response data at all — including a mutating call whose modelled output
/// declares no member, whose record carries null rather than an empty document.
#[tokio::test]
async fn a_call_that_returns_nothing_is_recorded_with_a_null_answer() {
    let audited = Audited::new();

    let rows = vec![
        // An output that declares members (`output: {StackId, OperationId}`), answered with
        // the id the stack is addressable by afterwards.
        Row {
            case: "the create",
            action: "CreateStack",
            members: create_params(),
            settle_first: false,
            status: 200,
            answered: Answered::AsAnswered(&[("stackId", "StackId")]),
        },
        // A reporting call: nothing of a read is response data CloudTrail records.
        Row {
            case: "the read of one stack",
            action: "DescribeStacks",
            members: vec![member("StackName", STACK)],
            settle_first: false,
            status: 200,
            answered: Answered::Nothing,
        },
        // A refused mutation, which minted nothing.
        Row {
            case: "the refused create of a name already taken",
            action: "CreateStack",
            members: create_params(),
            settle_first: false,
            status: 400,
            answered: Answered::Nothing,
        },
        // A served mutation whose output is the modelled `Unit`: no member at all.
        Row {
            case: "the policy write",
            action: "SetStackPolicy",
            members: vec![
                member("StackName", STACK),
                member(
                    "StackPolicyBody",
                    r#"{"Statement":[{"Effect":"Allow","Action":"Update:*","Principal":"*","Resource":"*"}]}"#,
                ),
            ],
            settle_first: true,
            status: 200,
            answered: Answered::Nothing,
        },
        // A served mutation whose output declares one member.
        Row {
            case: "the termination-protection write",
            action: "UpdateTerminationProtection",
            members: vec![
                member("StackName", STACK),
                member("EnableTerminationProtection", "false"),
            ],
            settle_first: false,
            status: 200,
            answered: Answered::AsAnswered(&[("stackId", "StackId")]),
        },
        // A served mutation whose output declares two members.
        Row {
            case: "the plan create",
            action: "CreateChangeSet",
            members: vec![
                member("StackName", STACK),
                member("ChangeSetName", PLAN),
                member("TemplateBody", UPDATED_TEMPLATE),
            ],
            settle_first: false,
            status: 200,
            answered: Answered::AsAnswered(&[("id", "Id"), ("stackId", "StackId")]),
        },
        // A served mutation whose output is a NAMED structure with no members
        // (`DeleteChangeSetOutput`) — the other spelling of an output that declares none.
        Row {
            case: "the plan delete",
            action: "DeleteChangeSet",
            members: vec![member("StackName", STACK), member("ChangeSetName", PLAN)],
            settle_first: true,
            status: 200,
            answered: Answered::Nothing,
        },
        Row {
            case: "the update",
            action: "UpdateStack",
            members: vec![
                member("StackName", STACK),
                member("TemplateBody", UPDATED_TEMPLATE),
            ],
            settle_first: true,
            status: 200,
            answered: Answered::AsAnswered(&[("stackId", "StackId")]),
        },
        // The issue's own call: an output declared `Unit`, so the record answers nothing.
        Row {
            case: "the delete",
            action: "DeleteStack",
            members: vec![member("StackName", STACK)],
            settle_first: true,
            status: 200,
            answered: Answered::Nothing,
        },
    ];

    for row in rows {
        let Row {
            case,
            action,
            members,
            settle_first,
            status: expected_status,
            answered,
        } = row;
        if settle_first {
            // CloudFormation runs one operation at a time against a stack, so each row that
            // follows a stack operation waits for the CONDITION — the store's owed
            // transitions materialised — rather than for any span of the clock.
            settle_the_store(&audited.router, &audited.engine).await;
        }
        let (status, body) = audited.call(action, &members).await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected HTTP {expected_status}, got {status} with {body}"
        );
        let refused = expected_status != 200;
        let record = audited.record_of(case, action, refused);
        let elements = record.get("responseElements").unwrap_or(&Value::Null);
        match answered {
            Answered::Nothing => assert!(
                elements.is_null(),
                "case {case:?}: the call answered no response data, so its record carries a \
                 null responseElements, got {elements} in {record}"
            ),
            Answered::AsAnswered(members) => {
                for (recorded, element) in members {
                    let answered = xml_text(&body, element).unwrap_or_else(|| {
                        panic!("case {case:?}: the answer carries no {element}: {body}")
                    });
                    assert_eq!(
                        elements.get(recorded).and_then(Value::as_str),
                        Some(answered.as_str()),
                        "case {case:?}: expected responseElements.{recorded} to be the \
                         {element} the call answered ({answered:?}), got {record}"
                    );
                }
            }
        }
    }

    // The member of a no-output call's record is ABSENT-as-null and not an empty document:
    // the very distinction a consumer branches on, read off the serialized record.
    let delete = audited.record_of("the delete", "DeleteStack", false);
    assert!(
        !delete
            .get("responseElements")
            .is_some_and(|elements| elements.is_object()),
        "case \"the delete\": expected no responseElements document at all, got {delete}"
    );
    assert_eq!(
        delete.get("readOnly"),
        Some(&Value::Bool(false)),
        "case \"the delete\": a delete is no reporting call, got {delete}"
    );
    assert_eq!(
        delete.get("errorCode"),
        None,
        "case \"the delete\": the delete was served, so its record names no error, got {delete}"
    );
}
