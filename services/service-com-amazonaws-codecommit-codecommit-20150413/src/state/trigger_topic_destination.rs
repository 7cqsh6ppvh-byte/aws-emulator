// SPDX-License-Identifier: CC0-1.0

//! What a trigger's delivery to an Amazon SNS TOPIC destination establishes before anything is
//! published to it: what the topic IS, and whether the documents in force admit the record.
//!
//! # The rule this module implements
//!
//! A destination is read ONCE, off the topic itself, and two questions
//! are answered from that one reading, in this order.
//!
//! The first is what KIND of topic the destination is. CodeCommit delivers a trigger's record
//! only to a STANDARD topic: a destination naming a FIFO topic is a destination type the
//! service does not deliver to at all, so its trigger is reported as one that did not run,
//! with the fixed sentence CodeCommit states that condition in
//! ([`FIFO_TOPIC_UNSUPPORTED_MESSAGE`]) — which names the remedy rather than anything of the
//! request — and NOTHING is published to it. The question is settled before any publish is
//! attempted, because the answer a publish to such a topic would give is about the parameters
//! of that publish (a FIFO topic takes no message without a message group), which is neither
//! what the operator has to act on nor something a caller of a trigger operation can supply.
//!
//! The second is whether this service may publish to it at all, which is the one reading of
//! the CodeCommit -> destination authorization boundary ([`super::trigger_destination_access`])
//! and is answered from the same attributes: the topic's own access policy, and the policy of
//! the key it seals its messages under.
//!
//! What a read establishes is one of four things ([`TopicDelivery`]). Nothing is established at
//! all for a topic this call could not read — a destination no account holds, or a service that
//! did not answer — and then the publish itself is what reports how it went.
//!
//! Every hop travels the in-process callback into this same emulator, on the client this
//! workspace holds one construction of ([`::service_common::sns_client`]): it opens no socket
//! and cannot leave this process, and the ARN it carries is a request member of a call this
//! emulator serves itself rather than a destination anything dials. The Region the read is
//! addressed in is the LABEL read out of the destination's own ARN, so no part of a request can
//! be an authority.

use super::trigger_destination_access::{topic_publish_grant, InvocationGrant};

/// The topic attribute naming the KIND of topic, as `GetTopicAttributes` reports it: "FifoTopic
/// — When this is set to true, a FIFO topic is created" (`CreateTopicInput$Attributes` doc), so
/// a topic reporting that value is one, and a topic reporting anything else is standard.
const FIFO_TOPIC_ATTRIBUTE: &str = "FifoTopic";

/// The value that attribute carries for a FIFO topic. Amazon SNS carries every attribute value
/// as a string, so the flag is a word.
const FIFO_TOPIC_VALUE: &str = "true";

/// The `failureMessage` of a trigger whose destination is a topic of a type CodeCommit does not
/// deliver to.
///
/// Entirely FIXED text, naming nothing of the request: it states the condition — an Amazon SNS
/// FIFO topic is not a CodeCommit trigger destination — and the two things an operator can do
/// instead, which is what the sentence is for.
pub const FIFO_TOPIC_UNSUPPORTED_MESSAGE: &str = "The SNS topic type is not valid. Amazon SNS \
     FIFO (first in, first out) topics are not supported for CodeCommit triggers. Either choose \
     an SNS topic that has its type set to Standard, or configure an Amazon EventBridge rule \
     for CodeCommit events that has the SNS FIFO topic configured as its target.";

/// What reading a trigger's TOPIC destination established.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopicDelivery {
    /// The topic is one CodeCommit delivers to, and every document in force admits the record:
    /// it is published.
    Admitted,
    /// The destination is a topic of a type CodeCommit does not deliver to, so nothing is
    /// published to it ([`FIFO_TOPIC_UNSUPPORTED_MESSAGE`]).
    UnsupportedTopicType,
    /// A document in force over the publish admits this service nothing, so nothing is
    /// published to it
    /// ([`super::trigger_destination_access::DESTINATION_INACCESSIBLE_MESSAGE`]).
    Withheld,
    /// Nothing was established: the read failed in a way nothing can be concluded from, so the
    /// publish itself reports how it went.
    Unanswered,
}

/// What the delivery of one record to the topic at `topic_arn`, made for the repository whose
/// ARN is `repository_arn`, establishes before the publish.
///
/// `region` is the Region the topic's own ARN names, which is the one the delivery is addressed
/// in and the endpoint the topic and its key are asked of.
///
/// Call it with this service's store guard RELEASED: the reads reach other services' handlers,
/// which take those services' own locks.
pub async fn topic_delivery(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    topic_arn: &str,
    repository_arn: &str,
) -> TopicDelivery {
    let Some(attributes) = topic_attributes(callback, region, topic_arn).await else {
        return TopicDelivery::Unanswered;
    };
    if is_fifo_topic(&attributes) {
        return TopicDelivery::UnsupportedTopicType;
    }
    match topic_publish_grant(callback, region, topic_arn, &attributes, repository_arn).await {
        InvocationGrant::Admitted => TopicDelivery::Admitted,
        InvocationGrant::Withheld => TopicDelivery::Withheld,
        InvocationGrant::Unanswered => TopicDelivery::Unanswered,
    }
}

/// Whether the topic those `attributes` describe is a FIFO one.
fn is_fifo_topic(attributes: &::std::collections::HashMap<String, String>) -> bool {
    attributes
        .get(FIFO_TOPIC_ATTRIBUTE)
        .is_some_and(|value| value.trim().eq_ignore_ascii_case(FIFO_TOPIC_VALUE))
}

/// The attributes the topic `topic_arn` reports, or `None` when this call could not read them
/// — where there is nothing to decide and the delivery itself answers.
async fn topic_attributes(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    topic_arn: &str,
) -> Option<::std::collections::HashMap<String, String>> {
    let answered = ::service_common::sns_client::sns_client(callback, region)
        .get_topic_attributes()
        .topic_arn(topic_arn)
        .send()
        .await;
    match answered {
        Ok(answer) => Some(answer.attributes.unwrap_or_default()),
        Err(error) => {
            // The destination's own ARN is rendered in its escaped `Debug` form, so a trigger
            // naming one that carries a newline cannot forge a log line.
            ::tracing::debug!(
                destination = ?topic_arn,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "a repository trigger's topic destination could not be read, so neither its \
                 type nor the documents in force on it are read here and the delivery answers \
                 for it"
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A topic's reported attributes, from `(name, value)` pairs.
    fn attributes(pairs: &[(&str, &str)]) -> ::std::collections::HashMap<String, String> {
        pairs
            .iter()
            .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
            .collect()
    }

    /// One row of the table below: the attributes a topic reports, and whether that topic is a
    /// FIFO one.
    struct Row {
        /// What the row is a case of.
        case: &'static str,
        /// The `(name, value)` attribute pairs the topic reports.
        reported: Vec<(&'static str, &'static str)>,
        /// Whether those attributes describe a FIFO topic.
        fifo: bool,
    }

    /// A destination is a FIFO topic exactly when the topic REPORTS that it is one: the rows
    /// differ along whether the attribute is reported at all, the value it carries, and the
    /// spelling of that value, since Amazon SNS carries every attribute value as a string.
    #[test]
    fn a_fifo_destination_is_the_one_the_topic_reports_as_one() {
        let rows = vec![
            Row {
                case: "a topic reporting no FifoTopic at all",
                reported: vec![],
                fifo: false,
            },
            Row {
                case: "a standard topic, which reports no such attribute beside its policy",
                reported: vec![("Policy", "{}")],
                fifo: false,
            },
            Row {
                case: "a FIFO topic",
                reported: vec![("FifoTopic", "true"), ("ContentBasedDeduplication", "false")],
                fifo: true,
            },
            Row {
                case: "a FIFO topic whose flag is spelled in another case",
                reported: vec![("FifoTopic", "True")],
                fifo: true,
            },
            Row {
                case: "a flag carrying surrounding space",
                reported: vec![("FifoTopic", " true ")],
                fifo: true,
            },
            Row {
                case: "a topic reporting the flag as false",
                reported: vec![("FifoTopic", "false")],
                fifo: false,
            },
            Row {
                case: "a topic reporting an empty flag",
                reported: vec![("FifoTopic", "")],
                fifo: false,
            },
        ];
        for row in rows {
            let read = is_fifo_topic(&attributes(&row.reported));
            assert_eq!(
                read, row.fifo,
                "case {:?}: expected {}, got {read} for {:?}",
                row.case, row.fifo, row.reported
            );
        }
    }
}
