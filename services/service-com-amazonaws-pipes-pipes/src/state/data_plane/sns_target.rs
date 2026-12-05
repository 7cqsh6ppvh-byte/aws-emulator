// SPDX-License-Identifier: CC0-1.0

//! The AMAZON SNS TOPIC target stage: what a pipe does with the events it is delivering when
//! its `Target` names an Amazon SNS topic.
//!
//! `PipeTargetParameters` carries no SNS parameters shape at all
//! (`smithy_query(query="shape", shape="PipeTargetParameters")`), so everything a topic
//! target is configured by is the payload the stage was handed: a topic target takes each
//! event as ONE message published to the topic, whose `Message` is that payload — the record
//! envelope, or what the pipe's `InputTemplate` rendered from it ([`super::input_template`]).
//! What becomes of each published message after that is the TOPIC's own business: its
//! subscriptions carry it, each under its own `RawMessageDelivery` and filter policy, so a
//! subscriber reads exactly what the pipe published and a subscription filtering on the
//! message body matches against that payload.
//!
//! How many CALLS a batch comes to is this target's own, as it is for every other kind
//! ([`super::deliver_batch`]): `Publish` takes ONE `Message` per call
//! (`PublishInput$Message`, `@required`) and there is no batch member among a pipe's target
//! parameters, so a batch of N events becomes N publications of one event each, never one
//! message holding an array.
//!
//! A message the topic did not take is the target stage FAILING, exactly as a refused
//! `SendMessage` is: the records stay on their source and the pipe hands them over again. A
//! batch is published event by event, so a publication the topic refused leaves the ones
//! before it published and their source records where they were — delivery is at-least-once,
//! as it is for every other target, and never atomic per batch.
//!
//! A FIFO topic is NOT a destination this stage publishes to ([`resolve`]): "for FIFO topics:
//! … Every message must include a `MessageGroupId`" (`PublishInput$MessageGroupId`), and a
//! pipe has no target parameter to carry one, so there is no group a pipe could publish such a
//! topic's messages under. Such a `Target` is refused by the writes that configure a pipe
//! (`crate::state::cross_resource_violation`), so no stored pipe carries one; a pipe that
//! somehow names one polls nothing rather than publishing messages the topic cannot order.
//!
//! The publication is made over the in-process callback into THIS emulator
//! ([`super::Clients`]), so the only topic a pipe can reach is one this emulator itself holds:
//! no socket is opened and no name is resolved for the ARN a pipe carries.

use super::{CallFailure, Clients, Delivery};

/// The IAM action the delivery to a topic is authorized under: the API call that PUBLISHES
/// the message on it, in Amazon SNS' own namespace.
///
/// The one naming of that action in this tree: a dead letter written to a topic is authorized
/// under the same call ([`super::dead_letter`]).
pub(super) const PUBLISH_ACTION: &str = "sns:Publish";

/// The suffix the name of an Amazon SNS FIFO topic carries, read off
/// [`crate::state::FIFO_SUFFIX`] — the one reading of a FIFO resource's name in this crate,
/// shared with the write-time refusal of such a `Target`.
const FIFO_TOPIC_SUFFIX: &str = crate::state::FIFO_SUFFIX;

/// The topic a pipe's events are published to.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Topic {
    /// The topic's ARN as the pipe configured it, which is both what `Publish` addresses and
    /// the resource the publication is authorized on.
    arn: String,
    /// The Region the ARN names — a message is published on the topic in its own Region.
    region: String,
}

impl Topic {
    /// The ARN the pipe named this topic by: the resource the publication is authorized on,
    /// and what the publications address.
    pub(super) fn arn(&self) -> &str {
        &self.arn
    }
}

/// The topic the `Target` ARN `arn` names, whose resource field is `resource`, or why this
/// data plane does not publish to it.
///
/// A topic's ARN carries its NAME and nothing else, so a value whose resource field is
/// compound names something else of Amazon SNS' — a subscription of the topic, a platform
/// endpoint — and not the topic itself. A name carrying [`FIFO_TOPIC_SUFFIX`] names a FIFO
/// topic, whose every message must carry a message group a pipe has no parameter to configure
/// (see the module docs), so neither is a topic this stage publishes to.
pub(super) fn resolve(arn: &str, region: &str, resource: &str) -> Result<Topic, String> {
    if resource.contains('/') || resource.contains(':') {
        return Err(format!("its Target {arn} names no topic"));
    }
    if resource.ends_with(FIFO_TOPIC_SUFFIX) {
        return Err(format!(
            "its Target {arn} names an Amazon SNS FIFO topic, whose every message carries a \
             message group, and a pipe's target parameters configure none"
        ));
    }
    Ok(Topic {
        arn: arn.to_string(),
        region: region.to_string(),
    })
}

/// Publish every event of the batch on the topic, or why the topic did not take them.
///
/// Each publication carries ONE event's payload as its `Message`, as the BODY it is — an event
/// rendered through the target's `InputTemplate` publishes the bytes that render produced, so
/// every subscriber of the topic reads the payload the template's author spelled out.
pub(super) async fn publish(
    callback: &smithy_server_runtime::EmbeddedEmulator,
    clients: &mut Clients,
    topic: &Topic,
    payloads: &[Delivery<'_>],
) -> Result<(), CallFailure> {
    // Cloned once: the client is reached through the store of clients, and one publication is
    // built per event while that store is borrowed.
    let client = clients.sns(callback, &topic.region).clone();
    for delivery in payloads {
        client
            .publish()
            .topic_arn(topic.arn())
            .message(delivery.payload().body().into_owned())
            .send()
            .await
            .map_err(|error| {
                super::called_service::call_failure(
                    format!(
                        "the target topic {} did not take the event ({})",
                        topic.arn,
                        ::aws_smithy_types::error::display::DisplayErrorContext(&error)
                    ),
                    super::called_service::SNS,
                    topic.arn(),
                    &error,
                )
            })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{resolve, PUBLISH_ACTION};

    /// RULE: a topic target is the topic an ARN of the Amazon SNS namespace NAMES — its
    /// resource field carrying the topic's name and nothing else — and neither a value
    /// addressing something else of that service's nor a FIFO topic is published to.
    ///
    /// The rows differ along what the ARN's resource field names and along the partition it is
    /// in, which is what the rule generalises over.
    #[test]
    fn only_a_standard_topic_is_published_to() {
        // (case, the configured Target, whether this stage publishes to it)
        let rows: [(&str, &str, bool); 6] = [
            (
                "a standard topic",
                "arn:aws:sns:us-east-1:000000000000:orders",
                true,
            ),
            (
                "a standard topic in another partition and account",
                "arn:aws-us-gov:sns:us-gov-west-1:111111111111:orders",
                true,
            ),
            (
                "a topic whose name merely carries a period",
                "arn:aws:sns:us-east-1:000000000000:orders.v2",
                true,
            ),
            (
                "a FIFO topic",
                "arn:aws:sns:us-east-1:000000000000:orders.fifo",
                false,
            ),
            (
                "a subscription of the topic rather than the topic",
                "arn:aws:sns:us-east-1:000000000000:orders:8f3a1c0e",
                false,
            ),
            (
                "a path under the topic namespace, which addresses no topic",
                "arn:aws:sns:us-east-1:000000000000:orders/inner",
                false,
            ),
        ];
        for (case, arn, served) in rows {
            let parsed = ::service_common::arn::parse(arn)
                .unwrap_or_else(|| panic!("case {case:?}: the row's Target is an ARN"));
            let resolved = resolve(arn, parsed.region, parsed.resource);
            assert_eq!(
                resolved.is_ok(),
                served,
                "case {case:?}: expected served={served}, got {resolved:?}"
            );
            match resolved {
                Ok(topic) => assert_eq!(
                    topic.arn(),
                    arn,
                    "case {case:?}: a topic is named by the ARN the pipe configured"
                ),
                Err(reason) => assert!(
                    reason.contains(arn),
                    "case {case:?}: the reason names the configured Target, got {reason:?}"
                ),
            }
        }
    }

    /// RULE: the publication is authorized under the Amazon SNS API call that makes it, in
    /// that service's own namespace — the one action a pipe's role needs to reach a topic
    /// target.
    #[test]
    fn the_delivery_is_authorized_under_the_publish_action() {
        assert_eq!(
            PUBLISH_ACTION, "sns:Publish",
            "expected the action of the call that publishes the event, got {PUBLISH_ACTION:?}"
        );
    }
}
