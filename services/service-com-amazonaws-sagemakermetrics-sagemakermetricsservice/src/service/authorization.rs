// SPDX-License-Identifier: CC0-1.0

//! Whether IAM lets the CALLER of a request to this data plane perform the action it asks
//! for — the decision both operations take BEFORE they read or write a metric.
//!
//! Every request to an AWS service is signed, and the credential it is signed with speaks for
//! a principal: an IAM user's long-term access key, or a temporary session the token service
//! minted for a ROLE — which is what a training job's SDK call presents. AWS decides such a
//! request at the IAM layer, ahead of the service looking at what the request named: a
//! principal whose identity-based policies do not allow the action is told it is not
//! authorized rather than told anything about the resource, and the call has NO effect — a
//! refused `BatchPutMetrics` stores no point, so a later `BatchGetMetrics` for it reports an
//! empty series.
//!
//! The refusal is `AccessDeniedException` ([`crate::scaffolded::ACCESS_DENIED_CODE`]), which
//! is a shape this model declares nowhere (`smithy_query(query="operation",
//! operation="BatchGetMetrics,BatchPutMetrics")` binds no error at all, and the service adds
//! none): the refusal belongs to the authorization layer rather than to an operation, so it
//! travels on each operation's error channel through
//! [`crate::scaffolded::Scaffolded::access_denied`].
//!
//! # Where each piece lives
//!
//! Nothing of the DECISION is written here. The SageMaker CONTROL PLANE — the service that
//! publishes the `sagemaker` action namespace this service's operations are also published
//! under, and that owns the trial components these metrics are written for — holds the one
//! gate for that namespace
//! (`service_com_amazonaws_sagemaker_sagemaker::service::authorization`): who the request's
//! access key id speaks for, the identity-based documents and the permissions boundary the
//! IAM store holds for that principal, the shared evaluation of those documents
//! (`service_common::iam_authorization`), and the sentence a denial carries. So a policy
//! written for SageMaker's actions decides this data plane's calls too, and the two services
//! answer one question one way.
//!
//! What IS this module's own is the pair of things only this service knows: that the action
//! is `sagemaker:<OperationName>` for the operation the request reached, and which resources
//! a request of this service ADDRESSES ([`trial_component_addressed`],
//! [`referenced_resources`]).
//!
//! EVERY path of this crate that answers a request takes that decision first: each operation's
//! own handler, from the input it was handed, and the envelope layer that answers a request in
//! front of the modelled operation, from the members the body carried ([`resources_submitted`])
//! — a request no input was ever built from is one AWS decides at the IAM layer all the same.
//!
//! # The resources a request addresses
//!
//! * `BatchPutMetrics` names the trial component it ingests for by NAME, so the resource is
//!   the trial-component ARN of that name — as the control plane spells one
//!   (`arn:aws:sagemaker:<region>:<account>:experiment-trial-component/<name>`, the form
//!   `CreateTrialComponent$TrialComponentArn`'s own pattern declares) — in the Region the
//!   caller signed for.
//! * `BatchGetMetrics` names a resource per query, by ARN, so the resources are the
//!   references those queries carry, and a query that carries none is judged against
//!   [`ANY_RESOURCE`], the resource IAM writes for a request that addresses no resource of
//!   its own.
//!
//! A request is permitted only when IAM permits the action on EVERY resource it addresses:
//! the decision is taken on the whole request, before the service splits a batch into the
//! per-item work it reports individually, so there is one verdict for the call rather than
//! one per element.
//!
//! A request that addresses no resource of its own — a batch carrying no item at all — is
//! decided against [`ANY_RESOURCE`] too, in [`refusal`] itself, so the decision is never asked
//! about an empty set of resources: EVERY request this service answers is decided on at least
//! one resource, whichever path answers it.
//!
//! Each resource is built from what the REQUEST carried — a name, a reference — never from a
//! resolved record, so the decision is the same whether or not that resource exists here, and
//! a refusal tells an unauthorized caller nothing about what this emulator holds.

use ::service_com_amazonaws_sagemaker_sagemaker::service::authorization as sagemaker_gate;
use ::service_com_amazonaws_sagemaker_sagemaker::state as sagemaker_state;

/// The resource IAM writes for a request that addresses no resource of its own, as the
/// control plane's gate spells it.
pub use sagemaker_gate::ANY_RESOURCE;

/// The ARN segment a trial component is addressed by, from the modelled
/// `TrialComponentArn` pattern
/// (`^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:experiment-trial-component/`): the
/// same segment the control plane's `CreateTrialComponent` mints one with, which is why it
/// is read from that service rather than spelled again here.
pub use sagemaker_state::TRIAL_COMPONENT_KIND;

/// The ARN of the trial component named `trial_component_name` in `region`, built through
/// the SageMaker control plane's own ARN builder so this ARN and the one
/// `DescribeTrialComponent` reports are one spelling.
#[must_use]
pub fn trial_component_resource(region: &str, trial_component_name: &str) -> String {
    sagemaker_state::resource_arn(region, TRIAL_COMPONENT_KIND, trial_component_name)
}

/// The ARN of the trial component ONE request addresses: [`trial_component_resource`] in the
/// Region the caller signed for, and [`ANY_RESOURCE`] for a request whose name STATES nothing.
///
/// The Region comes from the caller's own SigV4 credential scope, read through the control
/// plane's `request_region` — the one reading of it the SageMaker services share, so a scope
/// naming something that is not a Region cannot reshape the ARN's colon-delimited fields.
///
/// A name stating nothing is one the request left unset, by this service's one reading of a
/// member's text (`crate::service::member_text`), and names no trial component — so such a
/// request addresses no resource of its own and is judged against the wildcard IAM writes for
/// one, exactly as a query carrying no reference is ([`referenced_resources`]).
#[must_use]
pub fn trial_component_addressed(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    trial_component_name: &str,
) -> String {
    if crate::service::member_text::states_no_value(trial_component_name) {
        return ANY_RESOURCE.to_string();
    }
    trial_component_resource(&sagemaker_state::request_region(ctx), trial_component_name)
}

/// The resources a request addresses by REFERENCE: the value each element carries, and
/// [`ANY_RESOURCE`] for an element that carries none — an element whose reference the request
/// left unset addresses no resource of this service.
///
/// A reference STATING nothing is one the request left unset, by this service's one reading
/// of a member's text (`crate::service::member_text`): blank text says no more than an
/// absent member does, so a reference of blanks addresses no resource either.
///
/// Each reference is taken as the request sent it, before this service reads whether it is a
/// well-formed SageMaker reference at all: IAM decides ahead of the service, and the resource
/// element of a statement is matched against the value the caller submitted.
///
/// Repeats are collapsed, so a batch naming one resource in many elements is one decision.
#[must_use]
pub fn referenced_resources<'a>(references: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut seen: ::std::collections::HashSet<&'a str> = ::std::collections::HashSet::new();
    let mut resources: Vec<String> = Vec::new();
    for reference in references {
        let resource = if crate::service::member_text::states_no_value(reference) {
            ANY_RESOURCE
        } else {
            reference
        };
        // Membership through a set rather than a scan of what is already collected: the
        // envelope layer takes this decision for a batch whose item count no bound has been
        // applied to yet, so collapsing repeats must cost the request's own size and not its
        // square.
        if seen.insert(resource) {
            resources.push(resource.to_string());
        }
    }
    resources
}

/// The member a `BatchPutMetrics` names the trial component it ingests for with, as
/// `smithy_query(query="shape",shape="BatchPutMetricsRequest")` spells it.
const TRIAL_COMPONENT_NAME_MEMBER: &str = "TrialComponentName";

/// The member a `BatchGetMetrics` carries its queries in, as
/// `smithy_query(query="shape",shape="BatchGetMetricsRequest")` spells it.
const METRIC_QUERIES_MEMBER: &str = "MetricQueries";

/// The member one query references the resource it reads with, as
/// `smithy_query(query="shape",shape="MetricQuery")` spells it.
const RESOURCE_ARN_MEMBER: &str = "ResourceArn";

/// The resources a request addresses, read off the MEMBERS ITS BODY CARRIED rather than off a
/// deserialized input.
///
/// The envelope layer (`crate::service::envelope`) takes this decision for a request no input
/// was ever built from — a value whose JSON type its member's shape cannot be read from never
/// became one — and it has to be the SAME decision that operation's handler would take: the
/// same action on the same resources. So which submitted member carries them is stated here,
/// per operation, and each is handed to the one reading of it above:
/// [`trial_component_addressed`] for the component an ingest names, [`referenced_resources`]
/// for the references a read's queries carry.
///
/// A request that addresses no resource of its own — a batch carrying no item at all — is
/// judged against [`ANY_RESOURCE`], as a query carrying no reference is, so every request this
/// service serves is decided on at least one resource. That substitution is made once, where
/// the decision is TAKEN ([`refusal`]), so it holds for the resources read off a body here and
/// for the ones a handler reads off its own input alike. An operation this service does not
/// serve addresses nothing.
///
/// A batch is read only as far as the items ONE CALL SERVES
/// ([`crate::state::MAX_ITEMS_PER_REQUEST`]): nothing past that bound is work this service
/// would do for the request, which is refused for its size whatever the decision
/// (`crate::service::envelope`), so reading it would let the request choose how much deciding
/// one call costs.
#[must_use]
pub(crate) fn resources_submitted(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    routing_key: &str,
    members: &::service_common::ordered_json::Document,
) -> Vec<String> {
    let Some(input) = super::input_schema(routing_key) else {
        return Vec::new();
    };
    let addressed = match routing_key {
        "BatchPutMetrics" => vec![trial_component_addressed(
            ctx,
            submitted_text(input, members, TRIAL_COMPONENT_NAME_MEMBER),
        )],
        "BatchGetMetrics" => referenced_resources(
            submitted(input, members, METRIC_QUERIES_MEMBER)
                .and_then(::service_common::ordered_json::Document::entries)
                .unwrap_or_default()
                .iter()
                .take(crate::state::MAX_ITEMS_PER_REQUEST)
                .map(|query| {
                    // A query that is not an object carries no reference, exactly as one
                    // leaving the member out does.
                    if query.is_object() {
                        submitted_text(
                            crate::ops::types::METRIC_QUERY_SCHEMA,
                            query,
                            RESOURCE_ARN_MEMBER,
                        )
                    } else {
                        ""
                    }
                }),
        ),
        // Unreachable while the mapping above names the keys this service serves, and a key it
        // does not serve addresses nothing rather than everything.
        _ => return Vec::new(),
    };
    addressed
}

/// The text the request carried for the member of `shape` spelled `member_name`, and no text
/// at all when it carried none there — which [`trial_component_addressed`] and
/// [`referenced_resources`] both read as the request naming no resource.
fn submitted_text<'a>(
    shape: &::aws_smithy_schema::Schema,
    members: &'a ::service_common::ordered_json::Document,
    member_name: &str,
) -> &'a str {
    submitted(shape, members, member_name)
        .and_then(::service_common::ordered_json::Document::text)
        .unwrap_or_default()
}

/// The value the request carried for the member of `shape` spelled `member_name`, read
/// through the envelope layer's one reading of a submitted member
/// (`crate::service::envelope::submitted_value`): the key is paired to the member under the
/// wire name the codec reads that member under, so a member the model gives a `@jsonName` to
/// is read under that name, and a member the body declares more than once is the value the
/// codec assigns it.
///
/// One reading rather than a second one here, because this decision has to be taken on the
/// values that layer judges and the operation receives: the body is the document it arrived
/// as (`service_common::ordered_json`), which both layers share.
fn submitted<'a>(
    shape: &::aws_smithy_schema::Schema,
    members: &'a ::service_common::ordered_json::Document,
    member_name: &str,
) -> Option<&'a ::service_common::ordered_json::Document> {
    super::envelope::submitted_value(shape, members, member_name)
}

/// `Some(message)` when IAM does not allow `sagemaker:<operation>` on one of the resources
/// the request addresses — the sentence the refusal carries, naming the FIRST such resource —
/// and `None` when it allows the action on all of them.
///
/// Call it FIRST in a handler, before the metric store is read or written and before this
/// service judges anything about the request: a request IAM refuses never reached the service
/// on AWS, so it ingests nothing and reports nothing.
///
/// The whole request is decided in ONE call of the control plane's gate, which resolves the
/// caller and reads its policy documents once for all of them: a batch addressing many
/// resources is one caller resolution and one read of each document, not one per resource.
///
/// A request addressing NO resource of its own is decided against [`ANY_RESOURCE`], the
/// resource IAM writes for one, exactly as an element carrying no reference is
/// ([`referenced_resources`]) and as a name stating nothing is ([`trial_component_addressed`]).
/// The substitution is made HERE, in the one place this crate takes the decision, so every
/// path that answers a request — each handler, from the input it was handed, and the envelope
/// layer, from the members the body carried — is decided on at least one resource: a decision
/// asked about no resource at all is no decision, and would serve an unauthorized caller the
/// answer IAM refuses.
#[must_use]
pub fn refusal<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    operation: &str,
    resources: &[String],
) -> Option<String> {
    let mut addressed: Vec<&str> = resources.iter().map(String::as_str).collect();
    if addressed.is_empty() {
        addressed.push(ANY_RESOURCE);
    }
    sagemaker_gate::authorize_each(engine, ctx, operation, &addressed).err()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the resource a `BatchPutMetrics` decision is taken against is the
    /// trial-component ARN of the name the request carried, in the Region it was signed for —
    /// the spelling the modelled `TrialComponentArn` pattern declares.
    #[test]
    fn the_ingest_resource_is_the_trial_component_arn_of_the_name_the_request_carried() {
        let account = ::engine::emulator_account_id();
        // (case, the Region signed for, the trial component the request named)
        let rows = [
            ("a tracked component", "us-east-1", "run-1"),
            ("another Region", "eu-west-3", "run-1"),
            ("a name no component carries", "us-east-1", "never-created"),
            ("a hyphenated name", "ap-southeast-4", "tc-with-hyphens-1"),
        ];
        for (case, region, name) in rows {
            let actual = trial_component_resource(region, name);
            assert_eq!(
                actual,
                format!("arn:aws:sagemaker:{region}:{account}:experiment-trial-component/{name}"),
                "case {case:?}: expected the trial-component ARN, got {actual:?}"
            );
        }
    }

    /// RULE: the resources a reference-carrying batch is judged against are the references
    /// its elements carry, collapsed to one entry per distinct resource, with the
    /// any-resource wildcard standing for an element that carries none.
    #[test]
    fn the_referenced_resources_are_the_references_the_request_carried() {
        let first = trial_component_resource("us-east-1", "first");
        let second = trial_component_resource("us-east-1", "second");
        // (case, the references the elements carried, the resources judged)
        let rows: Vec<(&str, Vec<&str>, Vec<String>)> = vec![
            ("one reference", vec![first.as_str()], vec![first.clone()]),
            (
                "the same reference twice",
                vec![first.as_str(), first.as_str()],
                vec![first.clone()],
            ),
            (
                "two distinct references",
                vec![first.as_str(), second.as_str()],
                vec![first.clone(), second.clone()],
            ),
            (
                "an element carrying no reference",
                vec![""],
                vec![ANY_RESOURCE.to_string()],
            ),
            (
                // Blank text states no more than an absent member does, so this element
                // addresses no resource of this service either.
                "an element whose reference is blank",
                vec!["   "],
                vec![ANY_RESOURCE.to_string()],
            ),
            (
                "an element whose reference is a tab and a newline",
                vec!["\t\n"],
                vec![ANY_RESOURCE.to_string()],
            ),
            (
                "a blank reference beside an empty one",
                vec!["  ", ""],
                vec![ANY_RESOURCE.to_string()],
            ),
            (
                "a reference beside an element carrying none",
                vec![first.as_str(), ""],
                vec![first.clone(), ANY_RESOURCE.to_string()],
            ),
            (
                "a reference that is not an ARN, taken as sent",
                vec!["not-an-arn"],
                vec!["not-an-arn".to_string()],
            ),
            ("no element at all", Vec::new(), Vec::new()),
        ];
        for (case, references, expected) in rows {
            let actual = referenced_resources(references.iter().copied());
            assert_eq!(
                actual, expected,
                "case {case:?}: expected the judged resources {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the action asked about is `sagemaker:<OperationName>`, so a statement scoped to
    /// one trial component's ARN and one of this service's actions decides exactly that call
    /// and nothing else — not the other operation, not another component, not another Region.
    #[test]
    fn a_grant_scoped_to_one_component_covers_that_components_action_alone() {
        use ::service_com_amazonaws_sagemaker_sagemaker::service::authorization::ACTION_PREFIX;
        use ::service_common::iam_authorization::{self as iam, Decision};

        let granted = trial_component_resource("us-east-1", "granted");
        let document = format!(
            r#"{{"Version":"2012-10-17","Statement":[{{"Effect":"Allow",
            "Action":"{ACTION_PREFIX}:BatchPutMetrics","Resource":"{granted}"}}]}}"#
        );
        // (case, the operation the request reached, the resource it addressed, allowed)
        let rows: &[(&str, &str, String, bool)] = &[
            (
                "the granted action on the granted component",
                "BatchPutMetrics",
                granted.clone(),
                true,
            ),
            (
                "the read side of the same data plane",
                "BatchGetMetrics",
                granted.clone(),
                false,
            ),
            (
                "the granted action on another component",
                "BatchPutMetrics",
                trial_component_resource("us-east-1", "other"),
                false,
            ),
            (
                "the granted action in another Region",
                "BatchPutMetrics",
                trial_component_resource("eu-west-3", "granted"),
                false,
            ),
        ];
        for (case, operation, resource, expected) in rows {
            let action = format!("{ACTION_PREFIX}:{operation}");
            let said = iam::identity_decision(
                ::std::slice::from_ref(&document),
                &iam::Request::new(&action, resource, &[]),
            );
            let actual = iam::is_allowed(said, Decision::NotStated);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected allowed == {expected} for {action} on {resource}, got \
                 {actual} ({said:?})"
            );
        }
    }
}
