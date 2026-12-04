// SPDX-License-Identifier: CC0-1.0

//! Which dead-letter target a function's configuration may name: of what KIND, and whether
//! the function's EXECUTION ROLE may write it.
//!
//! "The dead-letter queue for failed asynchronous invocations" (`DeadLetterConfig`) names
//! "an Amazon SQS queue or Amazon SNS topic" (`DeadLetterConfig$TargetArn`), and the event
//! of an invocation Lambda gave up on is written there by Lambda ACTING AS the function's
//! own execution role — the role every such delivery is signed as
//! ([`super::async_completion_delivery`]). So two things make a target one no event could
//! ever reach, and each is settled by the call that WRITES the configuration, before
//! anything is persisted, rather than by asynchronous invocations whose events are silently
//! lost:
//!
//! * the KIND of resource it is ([`invalid_dead_letter_config`]) — that write is ONE record
//!   per event, with no ordering and no deduplication to honour, so the target is the
//!   STANDARD resource of each service the member enumerates and a FIFO queue or FIFO topic
//!   is refused;
//! * and whether the policies in force on the role let that write be made
//!   ([`unwritable_dead_letter_target`]) — a customer learns the role is short of a grant
//!   from the refusal.
//!
//! A dead-letter target is a destination of the very kind an asynchronous-invocation
//! configuration names, so neither WHICH kinds can be written nor what a write to one takes
//! is restated here: this module names the target the configuration asks for and hands it to
//! the readings this crate already states for such a destination
//! ([`super::event_invoke_config::names_fifo_destination`] and
//! [`super::event_invoke_config::withheld_destination_write`]), so the gates on the two
//! members that name such a target cannot drift apart on the decision.
//!
//! The SENTENCES are this door's own, and the differences are recorded rather than chosen: a
//! `DeadLetterConfig` the role may not write is refused "The provided execution role does not
//! have permissions to call Publish on SNS"
//! ([`super::event_source_authorization::provided_role_refusal_message`]) — wholly fixed
//! text naming the call and the service it would have been made to, and never the target —
//! while a target of a kind that cannot be written is refused the sentence that quotes the
//! configuration whole, the way the destination pair of an asynchronous-invocation
//! configuration is ([`super::event_invoke_config::invalid_destination_config`]), and a
//! destination the execution role may not write is refused a sentence that names its own ARN
//! ([`super::event_invoke_config::unwritable_destination`]). Distinct error classes, distinct
//! spellings, each of them text a client compares exactly.
//!
//! Nothing is refused on evidence this emulator does not have, exactly as that reading
//! states: an engine carrying no IAM store, a role ARN the store holds no role for, a role
//! carrying an attachment whose document this account does not hold, and a target of a kind
//! no write is stated for all show nothing about the role and let the configuration through.

use crate::ops::types::DeadLetterConfig;

/// The dead-letter target `dead_letter_config` names, as the destinations the function's
/// execution role has to be able to write: the one target it names, or nothing at all.
///
/// `TargetArn`'s own pattern is `^(arn:…)|()$`, so the EMPTY STRING is a value the member
/// admits and the only one that is no resource at all: it is how a caller takes the
/// dead-letter target away, and it names no destination rather than an ARN of nothing —
/// which is the same reading the destination slots of an asynchronous-invocation
/// configuration are given ([`super::event_invoke_config`]).
#[must_use]
pub fn dead_letter_targets(dead_letter_config: Option<&DeadLetterConfig>) -> Vec<String> {
    super::event_invoke_config::named_destination(
        dead_letter_config.and_then(|config| config.target_arn.as_deref()),
    )
    .into_iter()
    .collect()
}

/// The sentence Lambda refuses a `DeadLetterConfig` naming a target of a KIND no failed
/// invocation's event can be delivered to with — and `None` when the target it names is one
/// an event can be delivered to, which includes a configuration naming none.
///
/// A dead-letter target takes exactly the kind of write an asynchronous-invocation
/// destination does: ONE record per event Lambda gave up on, with no ordering and no
/// deduplication to honour. So the kinds it may be are the ones the member enumerates in
/// their STANDARD form — "an Amazon SQS queue or Amazon SNS topic"
/// (`DeadLetterConfig$TargetArn`), read the way every other asynchronous-invocation target of
/// this crate is ([`super::event_invoke_config::names_fifo_destination`]) — and a FIFO queue
/// or FIFO topic is a target no event is ever written to. The call that WRITES the
/// configuration refuses it, before anything is persisted, rather than storing a delivery
/// path that silently drops every failed invocation's event.
///
/// The sentence is the one this service states for the SAME error class — an
/// asynchronous-invocation target of a kind that cannot be written — with the structure the
/// request carried quoted whole inside it
/// ([`super::event_invoke_config::invalid_destination_config`], whose template is recorded
/// behaviour): the fixed text around the rendering, and the rendering built from the request.
/// So one error class is worded one way across the two members that name such a target.
///
/// A READ of the request: it decides, and changes nothing. The caller refuses with the
/// modelled `InvalidParameterValueException`.
#[must_use]
pub fn invalid_dead_letter_config(dead_letter_config: Option<&DeadLetterConfig>) -> Option<String> {
    let config = dead_letter_config?;
    // The target the request STATES, in the one reading of a `DeadLetterConfig` this crate
    // has — which holds the empty string the member's pattern admits as no target at all, so
    // taking the dead-letter queue away is not judged as a target of anything.
    dead_letter_targets(Some(config))
        .iter()
        .any(|target| super::event_invoke_config::names_fifo_destination(target))
        .then(|| {
            format!(
                "The provided dead letter config {} is invalid.",
                rendered_dead_letter_config(config)
            )
        })
}

/// The `DeadLetterConfig` of a request as the refusal above quotes it: the structure's own
/// name and the one member it has, in the lowerCamel spelling that member carries on the
/// wire, holding the value the request sent — with a member the request did not state written
/// as holding nothing, the way a destination slot's is
/// ([`super::event_invoke_config::invalid_destination_config`]).
fn rendered_dead_letter_config(config: &DeadLetterConfig) -> String {
    format!(
        "DeadLetterConfig(targetArn={})",
        config.target_arn.as_deref().unwrap_or("null")
    )
}

/// The sentence Lambda refuses a `DeadLetterConfig` with, because the policies in force on
/// the execution role `role_arn` withhold the write Lambda would make to deliver a failed
/// invocation's event to the target it names — or `None` when the role may make that write,
/// when the configuration names no target at all, or when nothing of the kind can be shown
/// (see the module docs).
///
/// A READ of both stores: it decides, and changes nothing. The caller refuses with the
/// modelled `InvalidParameterValueException` and persists nothing, which is what makes the
/// refusal and the stored configuration the only two outcomes of such a request.
#[must_use]
pub fn unwritable_dead_letter_target<Eng: Send + Sync + 'static>(
    engine: &Eng,
    role_arn: &str,
    dead_letter_config: Option<&DeadLetterConfig>,
) -> Option<String> {
    let iam = super::event_source_authorization::iam_state(engine)?;
    let held = iam.lock();
    dead_letter_targets(dead_letter_config)
        .iter()
        .find_map(|target| {
            super::event_invoke_config::withheld_destination_write(&held, role_arn, target).map(
                |(action, service)| {
                    super::event_source_authorization::provided_role_refusal_message(
                        action, service,
                    )
                },
            )
        })
}

#[cfg(test)]
mod tests {
    use super::{dead_letter_targets, invalid_dead_letter_config};
    use crate::ops::types::DeadLetterConfig;

    /// RULE: an asynchronous-invocation dead-letter target is the STANDARD resource of the
    /// services the member enumerates, so a configuration naming a FIFO queue or FIFO topic
    /// is refused and every other configuration is not.
    ///
    /// The rows differ along what the rule generalises over: the service the target belongs
    /// to, whether its name carries the FIFO suffix, where in the name the suffix falls, the
    /// partition the ARN names, and the three ways of naming no target at all.
    #[test]
    fn a_fifo_dead_letter_target_is_refused_and_a_standard_one_is_not() {
        // (case, the configuration — `None` for a request stating none at all and
        // `Some(None)` for one stating a structure with no member — and whether it is refused)
        let rows: [(&str, Option<Option<&str>>, bool); 11] = [
            ("no configuration at all", None, false),
            ("a configuration with no target member", Some(None), false),
            ("the empty target the pattern admits", Some(Some("")), false),
            // "an Amazon SQS queue or Amazon SNS topic", from
            // `smithy_query(query="doc", shape="DeadLetterConfig", member="TargetArn")`.
            (
                "a standard queue",
                Some(Some("arn:aws:sqs:us-east-1:000000000000:dead-letters")),
                false,
            ),
            (
                "a standard topic",
                Some(Some("arn:aws:sns:eu-west-1:000000000000:dead-letters")),
                false,
            ),
            (
                "a FIFO queue",
                Some(Some("arn:aws:sqs:us-east-1:000000000000:dead-letters.fifo")),
                true,
            ),
            (
                "a FIFO topic",
                Some(Some("arn:aws:sns:eu-west-1:000000000000:dead-letters.fifo")),
                true,
            ),
            (
                "a FIFO queue of a partition of its own",
                Some(Some("arn:aws-us-gov:sqs:us-gov-west-1:000000000000:dead-letters.fifo")),
                true,
            ),
            (
                "a queue whose name carries the suffix in the middle",
                Some(Some("arn:aws:sqs:us-east-1:000000000000:dead-letters.fifo.audit")),
                false,
            ),
            (
                "a function, of a service with no FIFO resource",
                Some(Some("arn:aws:lambda:us-east-1:000000000000:function:records.fifo")),
                false,
            ),
            (
                "a value that is no ARN at all",
                Some(Some("dead-letters.fifo")),
                false,
            ),
        ];
        for (case, stated, refused) in rows {
            let config = stated.map(|target| DeadLetterConfig {
                target_arn: target.map(str::to_string),
            });
            let message = invalid_dead_letter_config(config.as_ref());
            assert_eq!(
                message.is_some(),
                refused,
                "case {case:?}: expected a refusal: {refused}, got {message:?}"
            );
            if let (Some(message), Some(Some(target))) = (message.as_deref(), stated) {
                let expected = format!(
                    "The provided dead letter config DeadLetterConfig(targetArn={target}) is \
                     invalid."
                );
                assert_eq!(
                    message, expected,
                    "case {case:?}: expected {expected:?}, got {message:?}"
                );
            }
        }
    }

    /// The target a configuration names is the one destination the role has to be able to
    /// write, and the two ways of naming none — no member at all and the empty string the
    /// member's pattern admits — ask for no write and so for no grant.
    #[test]
    fn the_target_a_configuration_names_is_the_destination_it_asks_a_write_of() {
        // (case, the configuration, the destinations it asks a write of)
        let rows: [(&str, Option<DeadLetterConfig>, Vec<&str>); 5] = [
            ("no configuration at all", None, Vec::new()),
            (
                "a configuration with no target member",
                Some(DeadLetterConfig { target_arn: None }),
                Vec::new(),
            ),
            (
                "the empty target the pattern admits",
                Some(DeadLetterConfig {
                    target_arn: Some(String::new()),
                }),
                Vec::new(),
            ),
            (
                // "an Amazon SQS queue or Amazon SNS topic", from
                // `smithy_query(query="doc", shape="DeadLetterConfig", member="TargetArn")`.
                "a queue",
                Some(DeadLetterConfig {
                    target_arn: Some("arn:aws:sqs:us-east-1:000000000000:dead-letters".to_string()),
                }),
                vec!["arn:aws:sqs:us-east-1:000000000000:dead-letters"],
            ),
            (
                "a topic",
                Some(DeadLetterConfig {
                    target_arn: Some("arn:aws:sns:eu-west-1:000000000000:dead-letters".to_string()),
                }),
                vec!["arn:aws:sns:eu-west-1:000000000000:dead-letters"],
            ),
        ];
        for (case, config, expected) in rows {
            let asked = dead_letter_targets(config.as_ref());
            assert_eq!(
                asked, expected,
                "case {case:?}: expected {expected:?}, got {asked:?}"
            );
        }
    }
}
