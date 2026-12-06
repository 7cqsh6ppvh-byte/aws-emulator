// SPDX-License-Identifier: CC0-1.0

//! The `HandlerErrorCode` a queue-policy resource's failure is reported under, end to end over
//! the awsQuery wire.
//!
//! RULE under test: **a resource provider reports a refusal the owning service answered under an
//! error code that service's model declares for NONE of its operations — an exception the
//! provider's plugin has no mapping for — under the plugin's class for a SERVICE THAT FAILED
//! (`GeneralServiceException`), while a refusal under one of that service's MODELLED error codes
//! keeps the class that code itself falls in.** The class is decided by the CODE the owning
//! service answered and never by the message it worded, so every refusal it answers under one
//! code is reported the same way whichever statement earned it.
//!
//! Why it matters: `HandlerErrorCode` is the machine-readable half of a resource failure. A
//! client that branches on it has to be able to tell a template defect CloudFormation itself
//! found (`InvalidRequest`) from a refusal the owning service answered, and a failure filed
//! under the wrong class sends every retry and triage decision down the wrong branch.
//!
//! The rows differ along what the rule generalises over: WHICH value of the declared document
//! Amazon SQS refused and under WHICH code — a partial wildcard, a batch action, an unknown
//! name, the bare wildcard of IAM's grammar and another service's prefix are each refused as a
//! parameter VALUE by the request-validation layer in front of that service (a class no
//! operation of its model declares), while an `Action` element naming no action at all is
//! refused as the attribute value its model DOES declare — and over both policy types the one
//! provider family serves, `AWS::SQS::QueuePolicy` and `AWS::SQS::QueueInlinePolicy`. The
//! accepted control deploys the same template with the one wildcard a statement may state, so
//! the rows differ from it in the action value alone.
//!
//! Nothing here waits out a span: every case waits for the CONDITION — the stack settled, the
//! resource's event recorded — so what it observes never depends on how fast the host runs.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudformation_cloudformation::ops::types::HANDLER_ERROR_CODE_VALUES;
use service_com_amazonaws_cloudformation_cloudformation::state::status;

use crate::declared_topic_policy_decides_the_alarm_action::sqs;
use crate::harness::{
    assert_sdk_diagnostic_with_attempts, create_stack, failed_resource_reason, quoted_and_class,
    settled_stack, xml_text, REGION,
};

/// The logical id of the queue every template declares and of the policy declared on it.
const QUEUE_ID: &str = "Queue";
const POLICY_ID: &str = "Access";

/// The two resource types one provider family serves: the policy over a LIST of queues, and the
/// one that belongs to a single queue.
const QUEUE_POLICY: &str = "AWS::SQS::QueuePolicy";
const QUEUE_INLINE_POLICY: &str = "AWS::SQS::QueueInlinePolicy";

/// The `Sid` the declared statement carries, which is what says a stored document is the one
/// the stack declared.
const SID: &str = "DeclaredByTheStack";

/// The status a resource whose create its provider could not carry out records.
const CREATE_FAILED: &str = "CREATE_FAILED";

/// The SDK's own name for Amazon SQS, as the exception its SDK raises states it, and the status
/// that service answers a call it will not carry out with.
const SQS_SERVICE: &str = "Sqs";
const REFUSED_STATUS: u16 = 400;

/// The `HandlerErrorCode` class a refusal the owning SERVICE answered under a code its model
/// declares for none of its operations is reported under, and the class a refusal of the
/// REQUEST falls in — both members of the model's own `HandlerErrorCode` enum, which
/// [`every_class_these_rows_expect_is_one_the_model_declares`] holds them to.
const SERVICE_FAILED: &str = "GeneralServiceException";
const INVALID_REQUEST: &str = "InvalidRequest";

/// A router carrying CloudFormation and Amazon SQS on ONE engine — the shape
/// `core/router/src/lib.rs` mounts every service in. Its own router rather than the shared
/// harness's, for the reason
/// [`crate::declared_topic_policy_decides_the_alarm_action`] records: mounting Amazon SQS for
/// every suite of this target would change what the accounts those suites build hold.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router
}

/// The sentence Amazon SQS words for a value that is no action name a queue policy may state:
/// fixed text but for the offending value, which is the `Action` entry copied out of the
/// submitted document.
fn refused_action_name(named: &str) -> String {
    format!(
        "Value {named} for parameter ActionName is invalid. Reason: Please refer to the \
         appropriate WSDL for a list of valid actions."
    )
}

/// The sentence it words for a `Policy` whose value it does not accept at all, which names the
/// attribute and nothing else.
fn refused_attribute_value() -> String {
    "Invalid value for the parameter Policy.".to_string()
}

/// One declaration Amazon SQS refuses: the policy type it is declared as, the `Action` element
/// that earns the refusal, the sentence that service words for it, and the `HandlerErrorCode`
/// class CloudFormation must report the failed resource under.
struct Row {
    case: &'static str,
    stack: &'static str,
    resource_type: &'static str,
    action: Value,
    message: String,
    class: &'static str,
}

/// The refusals the rule spans.
///
/// The values a queue policy's `Action` may state are Amazon SQS's own published policy
/// actions, which that service validates every statement against before storing the document
/// (`services/service-com-amazonaws-sqs-amazonsqs/src/state/authorization.rs`,
/// `names_an_action`): only `sqs:*` and a published action name spelled exactly, compared
/// case-insensitively. Each refused row below is one CLASS of value outside that set, and none
/// of them is a value this suite's rule was first observed on.
fn rows() -> Vec<Row> {
    let refused: Vec<(&'static str, &'static str, &'static str, &'static str)> = vec![
        (
            "a partial wildcard over a group of actions",
            "queuepolicy-action-prefix-wildcard",
            QUEUE_POLICY,
            "sqs:Send*",
        ),
        (
            "a partial wildcard over the tail of an action name",
            "queuepolicy-action-suffix-wildcard",
            QUEUE_POLICY,
            "sqs:*Message",
        ),
        (
            "a batch action, which no statement names",
            "queuepolicy-action-batch",
            QUEUE_POLICY,
            "sqs:SendMessageBatch",
        ),
        (
            "a name no action of the service answers to",
            "queuepolicy-action-unknown",
            QUEUE_POLICY,
            "sqs:Bogus",
        ),
        (
            "the bare wildcard of IAM's grammar",
            "queuepolicy-action-bare-wildcard",
            QUEUE_POLICY,
            "*",
        ),
        (
            "an action under another service's prefix",
            "queuepolicy-action-other-service",
            QUEUE_POLICY,
            "s3:GetObject",
        ),
        (
            "the same refusal through the policy of a single queue",
            "queueinlinepolicy-action-unknown",
            QUEUE_INLINE_POLICY,
            "sqs:Bogus",
        ),
    ];
    let mut rows: Vec<Row> = refused
        .into_iter()
        .map(|(case, stack, resource_type, named)| Row {
            case,
            stack,
            resource_type,
            action: Value::String(named.to_string()),
            message: refused_action_name(named),
            class: SERVICE_FAILED,
        })
        .collect();
    // The control the rule's other half is read from: a refusal the owning service answered
    // under a code its MODEL declares for the call keeps the class that code falls in. An
    // `Action` element that is stated and names nothing is such a refusal — the VALUE supplied
    // for the attribute is not one that service accepts — so the same provider reports it under
    // the invalid-request class.
    rows.push(Row {
        case: "an Action element that states no action at all",
        stack: "queuepolicy-action-empty",
        resource_type: QUEUE_POLICY,
        action: json!([]),
        message: refused_attribute_value(),
        class: INVALID_REQUEST,
    });
    rows
}

/// The document a row declares: one statement granting the row's `Action` to anyone on the
/// queue the same stack declares, which the intrinsic in its `Resource` names.
fn document(action: &Value) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": SID,
            "Effect": "Allow",
            "Principal": {"AWS": "*"},
            "Action": action.clone(),
            "Resource": {"Fn::GetAtt": [QUEUE_ID, "Arn"]},
        }],
    })
}

/// The template a case deploys: one queue, and the row's policy declared on it — the LIST-valued
/// type naming it in `Queues`, the inline one in `Queue`, which is the only difference between
/// the two.
fn policy_template(resource_type: &str, queue: &str, action: &Value) -> String {
    let mut properties = json!({"PolicyDocument": document(action)});
    if resource_type == QUEUE_INLINE_POLICY {
        properties["Queue"] = json!({"Ref": QUEUE_ID});
    } else {
        properties["Queues"] = json!([{"Ref": QUEUE_ID}]);
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            QUEUE_ID: {"Type": "AWS::SQS::Queue", "Properties": {"QueueName": queue}},
            POLICY_ID: {"Type": resource_type, "Properties": properties},
        },
    })
    .to_string()
}

/// The `Policy` attribute Amazon SQS reports for the queue named `queue`, or `None` where that
/// service holds no such queue at all.
async fn stored_policy(router: &MultiServiceRouter, case: &str, queue: &str) -> Option<String> {
    let (code, located) = sqs(router, "GetQueueUrl", &json!({"QueueName": queue})).await;
    if code != 200 {
        return None;
    }
    let url = located
        .get("QueueUrl")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let (code, reported) = sqs(
        router,
        "GetQueueAttributes",
        &json!({"QueueUrl": url, "AttributeNames": ["All"]}),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: GetQueueAttributes must answer 200, got {code} {reported}"
    );
    Some(
        reported
            .pointer("/Attributes/Policy")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    )
}

/// Every class these rows expect is a `HandlerErrorCode` the model declares: the reported class
/// is a mapping onto that enum, so one spelled any other way would put a value on the wire the
/// model does not have.
#[test]
fn every_class_these_rows_expect_is_one_the_model_declares() {
    for class in [SERVICE_FAILED, INVALID_REQUEST] {
        assert!(
            HANDLER_ERROR_CODE_VALUES.contains(&class),
            "case {class:?}: not a HandlerErrorCode the model declares, which are \
             {HANDLER_ERROR_CODE_VALUES:?}"
        );
    }
}

#[tokio::test]
async fn a_refused_queue_policy_is_classified_by_the_code_the_service_answered() {
    for row in rows() {
        let case = row.case;
        let router = router();
        let queue = format!("{}-queue", row.stack);
        let template = policy_template(row.resource_type, &queue, &row.action);

        let (code, created) = create_stack(&router, row.stack, &template, &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must answer 200, got {code} {created}"
        );
        let described = settled_stack(case, &router, REGION, row.stack).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::ROLLBACK_COMPLETE),
            "case {case:?}: expected the refused create to roll back, got {described}"
        );

        let reason =
            failed_resource_reason(case, &router, REGION, row.stack, POLICY_ID, CREATE_FAILED)
                .await;
        let (quoted, class) = quoted_and_class(case, &reason);
        assert_eq!(
            class, row.class,
            "case {case:?}: expected the {} class, got {class:?} in {reason:?}",
            row.class
        );
        // The provider quotes the owning service's own sentence and its SDK's diagnostic of the
        // refused call, whichever class the refusal was filed under.
        assert!(
            quoted.starts_with(&row.message),
            "case {case:?}: expected the quoted message to open with {:?}, got {quoted:?}",
            row.message
        );
        assert_sdk_diagnostic_with_attempts(case, &quoted, SQS_SERVICE, REFUSED_STATUS);

        // ...and the refused document never became the policy in force: the rollback took the
        // queue the create had made with it.
        let held = stored_policy(&router, case, &queue).await;
        assert_eq!(
            held, None,
            "case {case:?}: expected the rolled-back create to leave no queue, got {held:?}"
        );
    }
}

/// The accepted control: the same template with the ONE wildcard a statement may state deploys,
/// and the queue really carries the declared document — so what decides every row above is the
/// action value and not the template around it.
#[tokio::test]
async fn the_one_wildcard_a_statement_may_state_deploys_the_declared_policy() {
    let case = "a statement naming the whole-service wildcard";
    let stack = "queuepolicy-action-service-wildcard";
    let queue = format!("{stack}-queue");
    let router = router();
    let template = policy_template(QUEUE_POLICY, &queue, &json!("sqs:*"));

    let (code, created) = create_stack(&router, stack, &template, &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must answer 200, got {code} {created}"
    );
    let described = settled_stack(case, &router, REGION, stack).await;
    assert_eq!(
        xml_text(&described, "StackStatus").as_deref(),
        Some(status::CREATE_COMPLETE),
        "case {case:?}: expected the stack to deploy, got {described}"
    );

    let held = stored_policy(&router, case, &queue)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: expected the deployed queue to be readable"));
    assert!(
        held.contains(SID),
        "case {case:?}: expected the declared document on the queue, got {held:?}"
    );
}
