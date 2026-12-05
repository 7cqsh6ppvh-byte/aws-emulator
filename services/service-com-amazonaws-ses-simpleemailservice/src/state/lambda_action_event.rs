// SPDX-License-Identifier: CC0-1.0

//! The event document Amazon SES hands the Amazon Web Services Lambda function a receipt
//! rule's `LambdaAction` names — what the handler of such a function parses.
//!
//! `LambdaAction` says what the action does: "this action calls an Amazon Web Services Lambda
//! function", and `LambdaAction$InvocationType` says how — "a value of `Event` means that the
//! function is invoked asynchronously", "`RequestResponse` means that the execution of the
//! function immediately results in a response". What the function is called WITH is the
//! received message: one record per received message, under the event source Amazon SES's own
//! events carry, holding the `mail` and `receipt` objects every Amazon SES receipt event is
//! made of ([`super::receipt_event`]), the receipt's `action` naming the function and the
//! invocation type this action carries.
//!
//! Every value in it is READ off the message, off the rule that matched it and off the checks
//! made on it; nothing is asserted. The document is built once per invocation and handed to
//! Lambda as the invocation's payload ([`super::inbound_delivery`]), so a handler reading it
//! back reads what this account really received.

use ::serde_json::{json, Map, Value};

pub use super::receipt_event::ReceivedMessage;

/// The `eventSource` of an event Amazon SES's email receiving produces, which is how a handler
/// reading a record tells what produced it.
pub const EVENT_SOURCE: &str = "aws:ses";

/// The `eventVersion` of that record: the version of the event STRUCTURE, which is what a
/// handler written against this schema reads.
pub const EVENT_VERSION: &str = "1.0";

/// The `type` the receipt's action object carries for a `LambdaAction` — the action that
/// "calls an Amazon Web Services Lambda function" — which is how a handler tells which action
/// of the rule invoked it.
pub const LAMBDA_ACTION_TYPE: &str = "Lambda";

/// The `InvocationType` whose "execution of the function immediately results in a response"
/// (`LambdaAction$InvocationType`), which is the one value of that member that is not the
/// asynchronous invocation ([`crate::state::DEFAULT_LAMBDA_ACTION_INVOCATION_TYPE`]).
pub const INVOCATION_TYPE_REQUEST_RESPONSE: &str = "RequestResponse";

/// The `LambdaAction` this invocation is, as the receipt's action object reports it.
#[derive(Debug, Clone, Copy)]
pub struct InvokedAction<'a> {
    /// `LambdaAction$FunctionArn`.
    pub function_arn: &'a str,
    /// `LambdaAction$InvocationType`, as the stored rule carries it.
    pub invocation_type: &'a str,
    /// `LambdaAction$TopicArn`, when the action names a topic to notify.
    pub topic_arn: Option<&'a str>,
}

/// The event document one invocation of `action` for `message` carries.
#[must_use]
pub fn event(message: &ReceivedMessage<'_>, action: &InvokedAction<'_>) -> Value {
    json!({
        "Records": [ record(message, action) ],
    })
}

/// The ONE record that event carries: Amazon SES invokes the function once per received
/// message, so a handler reading the envelope finds exactly one.
fn record(message: &ReceivedMessage<'_>, action: &InvokedAction<'_>) -> Value {
    json!({
        "eventVersion": EVENT_VERSION,
        "ses": {
            "mail": super::receipt_event::mail(message),
            "receipt": super::receipt_event::receipt(message, taken(action)),
        },
        "eventSource": EVENT_SOURCE,
    })
}

/// The receipt's `action` object for a `LambdaAction`: what the action IS, and the members of
/// the action the rule carries — the function it calls, the invocation type it calls it with,
/// and the topic it notifies when the action names one.
fn taken(action: &InvokedAction<'_>) -> Value {
    let mut taken = Map::new();
    taken.insert("type".to_string(), json!(LAMBDA_ACTION_TYPE));
    if let Some(topic_arn) = action.topic_arn {
        taken.insert("topicArn".to_string(), json!(topic_arn));
    }
    taken.insert("functionArn".to_string(), json!(action.function_arn));
    taken.insert("invocationType".to_string(), json!(action.invocation_type));
    Value::Object(taken)
}
