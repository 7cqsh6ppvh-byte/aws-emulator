// SPDX-License-Identifier: CC0-1.0

//! Whether a log group ADMITS the records another AWS service forwards into it as that
//! service's own service principal.
//!
//! A service that forwards a customer's own records into a log group of the customer's
//! account — a directory's domain controller security log, say — does not sign a request as
//! the account: it writes as its own service principal, which holds no identity-based
//! policies at all. The only document that can let it write is therefore the DESTINATION's
//! own: the resource policy in force on that log group, which is exactly why a customer
//! enabling such forwarding is told to put one (`PutResourcePolicy`, "Creates or updates a
//! resource policy allowing other Amazon Web Services services to put log events to this
//! account").
//!
//! So this module answers ONE question, for every forwarding service alike: may this
//! principal put this record where it goes? That is `logs:PutLogEvents` ("Uploads a batch of
//! log events to the specified log stream") on the stream it is written to, and — for the
//! FIRST record of a stream, the one whose delivery has to open it — `logs:CreateLogStream`
//! ("Creates a log stream for the specified log group") as well: those are the calls the
//! delivery really makes, so a policy narrowed to the put after the stream exists still
//! admits a record, while one that never grants the creation admits no first record at all.
//!
//! The decision is the workspace's ONE evaluation of a resource policy
//! ([`service_common::iam_authorization::resource_decision`]), so `Principal`, `Action`,
//! `Resource`, `Condition` and an explicit `Deny` count here exactly as they count
//! everywhere else, and both SCOPES `PutResourcePolicy` stores a policy under are read: the
//! policy attached to the group itself, and the account-scoped policies, which is the scope
//! the documented setup for a forwarding grant uses (a document whose `Resource` names the
//! group, put with no `resourceArn` of its own).
//!
//! A group carrying no document that grants the principal admits nothing. That is IAM's
//! implicit deny rather than an accident of this emulator: with no identity-based document to
//! fall back on, nothing else could allow the write.
//!
//! This hop publishes NO condition keys, so a statement whose grant is conditioned on one is
//! undecided and grants nothing — the fail-closed reading the shared evaluation takes
//! everywhere. The answer to widening it is to carry the key here rather than to read the
//! grant more loosely.
//!
//! A READ: it consults this service's store and writes nothing, so asking changes nothing a
//! later caller sees.

use ::service_common::iam_authorization::{resource_decision, Decision, Request};

/// The operation a forwarder opens the stream it writes to through, as IAM names it
/// ([`super::identity_authorization::action_for`]).
pub const CREATE_LOG_STREAM_OPERATION: &str = "CreateLogStream";

/// The operation a forwarder puts the forwarded record through, as IAM names it.
pub const PUT_LOG_EVENTS_OPERATION: &str = "PutLogEvents";

/// Whether the log group `log_group_name` admits a record forwarded into its stream
/// `log_stream_name` by a service calling as any of `principals`.
///
/// `false` for a group this account does not hold — there is no destination and no document
/// — and for one whose resource policies do not allow the principal every call that
/// delivery makes: the put always, and the stream's creation when the stream is not there
/// yet.
#[must_use]
pub fn admits_forwarded_record(
    store: &super::ComAmazonawsCloudwatchlogsLogs20140328State,
    log_group_name: &str,
    log_stream_name: &str,
    principals: &[String],
) -> bool {
    let Some(group) = store.log_groups.get(log_group_name) else {
        return false;
    };
    let documents = documents_in_force(store, group);
    let resource = forwarded_stream_arn(&group.log_group_arn, log_stream_name);
    let mut operations = vec![PUT_LOG_EVENTS_OPERATION];
    if !group.streams.contains_key(log_stream_name) {
        // The delivery that finds no stream of its own is the one that opens it.
        operations.push(CREATE_LOG_STREAM_OPERATION);
    }
    operations.into_iter().all(|operation| {
        permits(
            &documents,
            &super::identity_authorization::action_for(operation),
            &resource,
            principals,
        )
    })
}

/// Every resource policy in force on `group`: the one attached to the group itself, and the
/// account-scoped ones, which cover whichever resources their own `Resource` elements name.
fn documents_in_force<'store>(
    store: &'store super::ComAmazonawsCloudwatchlogsLogs20140328State,
    group: &'store super::LogGroupRecord,
) -> Vec<&'store str> {
    group
        .resource_policy
        .iter()
        .chain(store.account_resource_policies.values())
        .map(|policy| policy.policy_document.as_str())
        .collect()
}

/// The ARN of the stream a forwarded record is written to, built from the group's OWN stored
/// ARN so the Region and the account the decision is taken under are the destination's rather
/// than the forwarding service's.
///
/// The `:log-stream:<name>` shape is [`super::log_stream_arn`]'s, which is the ARN a SIGNED
/// `PutLogEvents` of this service is judged against ([`super::log_stream_creation`] uses it
/// for the same two actions): the two must not drift, and only the group's own ARN carries
/// the Region and account this destination really has.
///
/// The group's ARN is taken in its bare form, whichever form was handed in: the two forms name
/// the same group ([`super::log_group_source_arn_forms`]), and only one of them is the prefix a
/// stream's ARN extends.
fn forwarded_stream_arn(log_group_arn: &str, log_stream_name: &str) -> String {
    let bare = log_group_arn.strip_suffix(":*").unwrap_or(log_group_arn);
    format!("{bare}:log-stream:{log_stream_name}")
}

/// Whether `documents` allow any of `principals` to perform `action` on `resource`, in IAM's
/// own evaluation order: an explicit `Deny` in ANY document wins, and otherwise one `Allow`
/// suffices. A service principal holds no identity-based policies, so documents that state
/// neither leave the implicit deny standing.
fn permits(documents: &[&str], action: &str, resource: &str, principals: &[String]) -> bool {
    let request = Request::new(action, resource, principals);
    let mut allowed = false;
    for document in documents {
        match resource_decision(document, &request) {
            Decision::Denied => return false,
            Decision::Allowed => allowed = true,
            Decision::NotStated => {}
        }
    }
    allowed
}
