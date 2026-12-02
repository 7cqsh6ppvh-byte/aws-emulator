// SPDX-License-Identifier: CC0-1.0

//! `Action$sns`, "Publish to an Amazon SNS topic": the notification one selected message is
//! published as, and the hop the rules engine publishes it over.
//!
//! The notification's MESSAGE is the message the rule's statement selected — the projection,
//! not the published payload — and the topic is the one the action names
//! (`SnsAction$targetArn`), resolved per message like every other action parameter, so a target
//! carrying `${…}` is computed from the message ([`super::substitution_template`]). Amazon SNS
//! then fans the notification out to that topic's own subscribers, which is where a client
//! observes the action.
//!
//! "(Optional) The message format of the message to publish. Accepted values are \"JSON\" and
//! \"RAW\". The default value of the attribute is \"RAW\". SNS uses this setting to determine if
//! the payload should be parsed and relevant platform-specific bits of the payload should be
//! extracted" (`SnsAction$messageFormat`): that setting IS Amazon SNS's own `MessageStructure`,
//! so a [`JSON_MESSAGE_FORMAT`] action publishes the body for SNS to read one message per
//! delivery protocol out of, and every other action — the default among them — publishes it as
//! the one message every protocol receives ([`message_structure`]).
//!
//! What decides whether the publish is made at all is the action's role: `sns` names "the ARN of
//! the IAM role that grants access", AWS IoT acts AS that role, and the call it makes is
//! [`PUBLISH_ACTION`] on the topic the action names
//! ([`super::super::rule_action_role`]). A role that does not admit this service principal or
//! does not grant that call is a notification NOT published, which is the only observable the
//! permission boundary has, and which the rule's `errorAction` reports.
//!
//! Amazon SNS's own refusal of the publish — a topic the account does not hold, a body no
//! structured message can be read out of — is the action FAILING, reported in Amazon SNS's own
//! words ([`super::refusal_of`]) rather than in a sentence worded here.
//!
//! The call goes over the emulator's own IN-PROCESS transport, through the one construction of
//! the notification client this tree has ([`::service_common::sns_client`]), so the topic a rule
//! names reaches only what this emulator serves itself: no socket is opened and no host name is
//! resolved.

use crate::ops::types::SnsAction;

/// The IAM action an `sns` rule action performs on the topic it names: publishing to a topic
/// "requires permission for the `sns:Publish` action".
pub const PUBLISH_ACTION: &str = "sns:Publish";

/// The name the rule-failure report names this action by.
///
/// AWS IoT's own report spells the SNS action `SNSAction` — the capitalisation the service uses
/// for Amazon SNS, not the one the model's shape id carries (`SnsAction`) — so the report a
/// client reads carries the name AWS puts in it rather than the shape's.
pub const FAILED_ACTION: &str = "SNSAction";

/// The one `messageFormat` under which the published body is READ by Amazon SNS rather than
/// carried as it stands — one of the two values `MessageFormat` accepts
/// ([`crate::ops::types::MESSAGE_FORMAT_VALUES`]), the other being the default.
pub const JSON_MESSAGE_FORMAT: &str = "JSON";

/// The `MessageStructure` Amazon SNS reads such a body under: "Set `MessageStructure` to `json`
/// if you want to send a different message for each protocol" (`PublishInput$MessageStructure`).
const JSON_MESSAGE_STRUCTURE: &str = "json";

/// The `MessageStructure` the publish carries for `message_format`, and `None` for a format that
/// publishes the body as the one message every protocol receives.
///
/// Only the modelled [`JSON_MESSAGE_FORMAT`] structures the body; the default `RAW` and an
/// action naming no format at all leave it unstructured, because "the default value of the
/// attribute is \"RAW\"" (`SnsAction$messageFormat`).
#[must_use]
pub fn message_structure(message_format: Option<&str>) -> Option<&'static str> {
    (message_format == Some(JSON_MESSAGE_FORMAT)).then_some(JSON_MESSAGE_STRUCTURE)
}

/// Publish one notification carrying the selected message `message` to the topic `target_arn`.
///
/// `Err` is why nothing was published, worded by whatever refused it — Amazon SNS's own message,
/// which is what the rule's `errorAction` reports.
pub async fn publish(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    target_arn: &str,
    action: &SnsAction,
    message: &[u8],
) -> Result<(), String> {
    let published = ::service_common::sns_client::sns_client(ctx.callback(), region)
        .publish()
        .topic_arn(target_arn)
        .message(String::from_utf8_lossy(message).into_owned())
        .set_message_structure(
            message_structure(action.message_format.as_deref()).map(str::to_string),
        )
        .send()
        .await;
    published
        .map(|_| ())
        .map_err(|error| super::refusal_of(&error))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a publish structures its body by delivery protocol only under the modelled `JSON`
    /// message format; every other format — the documented `RAW` default and an action naming
    /// none — publishes the body as the one message every protocol receives.
    ///
    /// The rows are the values `MessageFormat` accepts
    /// (`smithy_query(query="shape", shape="MessageFormat")`: `RAW`, `JSON`), the member left
    /// out, and values outside that set, including `JSON` in another case.
    #[test]
    fn only_the_json_message_format_structures_the_body_by_protocol() {
        let rows: &[(&str, Option<&str>, Option<&str>)] = &[
            ("the modelled JSON format", Some("JSON"), Some("json")),
            ("the modelled RAW format", Some("RAW"), None),
            ("an action naming no format", None, None),
            ("JSON in another case, which names no modelled format", Some("json"), None),
            ("a format outside the modelled set", Some("TEXT"), None),
            ("an empty format", Some(""), None),
        ];
        for (case, format, expected) in rows {
            let actual = message_structure(*format);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?} for {format:?}, got {actual:?}"
            );
        }
    }
}
