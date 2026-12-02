// SPDX-License-Identifier: CC0-1.0

//! Whether a trigger's DESTINATION lets this service reach it — the one reading of the
//! CodeCommit -> destination authorization boundary, consulted wherever a trigger's record
//! is sent.
//!
//! # The rule this module implements
//!
//! A repository trigger is delivered by CODECOMMIT ITSELF, as its own service principal
//! ([`super::SERVICE_PRINCIPAL`]) and on behalf of the repository the trigger is on — a
//! trigger carries no role for the service to assume, and `RepositoryTrigger` has no member
//! for one (`smithy_query(query="shape",shape="RepositoryTrigger")`). So what admits the
//! delivery is the DESTINATION's own resource-based policy: the document the destination's
//! service reports for it, evaluated for that service principal, on the action the delivery
//! performs, over the destination, with the REPOSITORY's ARN as the `aws:SourceArn` such a
//! grant is scoped by. A destination whose policy states no such grant — including one that
//! carries no policy at all, and a name that resolves to no resource, which carry nothing —
//! admits nothing, so its trigger did not run.
//!
//! For a function destination that is Lambda's `AddPermission`/`GetPolicy` document and the
//! `lambda:InvokeFunction` action: granting CodeCommit permission to invoke the function is
//! what an operator does before relying on the trigger, and `TestRepositoryTriggers` is how
//! they check it — which is why the test has to answer the question rather than assume it.
//! [`grant_of`] is the question itself, written over the action and the destination rather
//! than over one destination kind, so the other destination a trigger may name — an Amazon
//! SNS topic, whose policy states `sns:Publish` for the same principal — is a reader of this
//! same decision rather than a second reading of it; a topic's own document is not read here
//! yet, so a trigger to one is still reported with what that service answered.
//!
//! The policy is read FROM THE OWNING SERVICE rather than held a second time here, so a
//! permission added or removed there takes effect on the next delivery; and the decision is
//! [`::service_common::iam_authorization`], the tree's one evaluation of policy documents,
//! so this service and every other one handed the same document decide alike.
//!
//! What a read establishes is one of three things ([`InvocationGrant`]): the destination's
//! policy admits this service, the owning service ANSWERED something that admits it nothing,
//! or nothing answered at all — in which case nothing is established here and the delivery
//! itself is what reports how it went.
//!
//! The hop travels the in-process callback into this same emulator, on the client the sending
//! module builds ([`super::trigger_notifications`]): it opens no socket and cannot leave this
//! process, and the ARNs it carries are request members of a call this emulator serves itself
//! rather than a destination anything dials.

use ::service_common::iam_authorization::{resource_decision, Decision, Request};

/// The IAM action a delivery to a FUNCTION destination performs on that function.
pub const INVOKE_FUNCTION_ACTION: &str = "lambda:InvokeFunction";

/// The condition key naming the resource a cross-service request was made FOR — the
/// repository whose trigger is being delivered — which is what a grant to a service principal
/// is scoped by.
const SOURCE_ARN_CONDITION_KEY: &str = "aws:SourceArn";

/// The condition key naming the ACCOUNT that resource belongs to: the other key such a grant
/// is scoped by.
const SOURCE_ACCOUNT_CONDITION_KEY: &str = "aws:SourceAccount";

/// The error code the owning service refuses a read of a policy that is not there with, which
/// is the answer both a resource holding no policy and a name resolving to no resource earn.
///
/// For a delivery those are the same thing — there is no document granting this service
/// anything — so that answer is read as the absence of a grant rather than as a failed read.
const POLICY_ABSENT_CODE: &str = "ResourceNotFoundException";

/// The `failureMessage` of a trigger whose destination this service could not reach.
///
/// One FIXED sentence, naming nothing of the request: CodeCommit does not tell the three
/// conditions it covers apart — a destination it is not permitted to act on, a destination
/// whose encryption key it cannot use, and a destination that is not there — so a trigger
/// that did not run for any of them is reported with this one wording rather than with the
/// answer the destination's own service gave.
pub const DESTINATION_INACCESSIBLE_MESSAGE: &str = "AWS CodeCommit does not have access to \
     the destination, the destination's KMS key or the destination does not exist.";

/// What reading a destination's grant of this service's delivery established.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvocationGrant {
    /// The destination's resource-based policy admits this service's delivery.
    Admitted,
    /// The owning service ANSWERED that there is no such destination, or that the policy it
    /// holds for it admits this service's delivery nothing.
    Withheld,
    /// Nothing answered: the read failed in a way nothing can be concluded from, so nothing
    /// about the destination was established and the delivery itself reports how it went.
    Unanswered,
}

/// Read whether the function at `function_arn` admits an invocation this service makes for
/// the repository whose ARN is `repository_arn`.
///
/// `client` is the in-process Lambda client of the Region the function's own ARN names, which
/// is the one the delivery is made on ([`super::trigger_notifications`]).
///
/// Call it with this service's store guard RELEASED: the read reaches another service's
/// handler, which takes that service's own lock.
pub async fn function_invocation_grant(
    client: &::aws_sdk_lambda::Client,
    function_arn: &str,
    repository_arn: &str,
) -> InvocationGrant {
    let document = match client.get_policy().function_name(function_arn).send().await {
        Ok(reported) => reported.policy.unwrap_or_default(),
        Err(error)
            if ::aws_smithy_types::error::metadata::ProvideErrorMetadata::code(&error)
                == Some(POLICY_ABSENT_CODE) =>
        {
            // Nothing to evaluate: a function holding no policy, and a name no function
            // resolves to, both grant this service nothing.
            return InvocationGrant::Withheld;
        }
        Err(error) => {
            ::tracing::warn!(
                destination = %function_arn,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "nothing answered about the resource policy of a trigger's function \
                 destination; its grant is left unread"
            );
            return InvocationGrant::Unanswered;
        }
    };
    grant_of(
        &document,
        INVOKE_FUNCTION_ACTION,
        function_arn,
        repository_arn,
    )
}

/// What `document` — the destination's own resource-based policy — says about this service
/// performing `action` on `destination_arn` for the repository at `repository_arn`.
///
/// The ordinary IAM question (may this principal perform this action on this resource?),
/// answered by the shared evaluation of policy documents. The principal is a SERVICE, which
/// holds no identity-based policies of its own, so the destination's resource policy is the
/// only document in force and with nothing stated the implicit deny stands.
///
/// The keys such a grant is scoped by are both supplied and DECLARED as modelled, so a
/// statement conditioned on them is decided rather than left undecided, and a grant narrowed
/// to one repository admits that repository's deliveries alone.
fn grant_of(
    document: &str,
    action: &str,
    destination_arn: &str,
    repository_arn: &str,
) -> InvocationGrant {
    let principals = [super::SERVICE_PRINCIPAL.to_string()];
    let account = ::service_common::arn::parse(repository_arn)
        .map(|arn| arn.account.to_string())
        .unwrap_or_default();
    let context = [
        (
            SOURCE_ARN_CONDITION_KEY.to_string(),
            repository_arn.to_string(),
        ),
        (SOURCE_ACCOUNT_CONDITION_KEY.to_string(), account),
    ];
    let published = [SOURCE_ARN_CONDITION_KEY, SOURCE_ACCOUNT_CONDITION_KEY];
    let request = Request::new(action, destination_arn, &principals)
        .with_context(&context)
        .with_published_keys(&published);
    if resource_decision(document, &request) == Decision::Allowed {
        InvocationGrant::Admitted
    } else {
        InvocationGrant::Withheld
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The repository every grant below is scoped to, and the function it is granted on.
    const REPOSITORY_ARN: &str = "arn:aws:codecommit:us-east-1:000000000000:MyDemoRepo";
    const OTHER_REPOSITORY_ARN: &str = "arn:aws:codecommit:us-east-1:000000000000:OtherRepo";
    const FUNCTION_ARN: &str = "arn:aws:lambda:us-east-1:000000000000:function:on-change";

    /// One statement document, as Lambda's `AddPermission` renders the grant it stores.
    fn policy(principal: &str, action: &str, resource: &str, condition: Option<&str>) -> String {
        let condition = condition
            .map(|condition| format!(",\"Condition\":{condition}"))
            .unwrap_or_default();
        format!(
            "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Sid\":\"cc\",\"Effect\":\"Allow\",\
             \"Principal\":{{\"Service\":\"{principal}\"}},\"Action\":\"{action}\",\
             \"Resource\":\"{resource}\"{condition}}}]}}"
        )
    }

    /// A grant admits a delivery only when it names this service, the action the delivery
    /// performs, the destination it is made to and the repository it is made for: the rows
    /// differ along which of those four the statement names, and along the form the
    /// `aws:SourceArn` scope takes.
    #[test]
    fn a_grant_admits_only_what_it_names() {
        let arn_like = |value: &str| format!("{{\"ArnLike\":{{\"AWS:SourceArn\":\"{value}\"}}}}");
        let rows: Vec<(&str, String, InvocationGrant)> = vec![
            (
                "a grant to this service, scoped to this repository",
                policy(
                    "codecommit.amazonaws.com",
                    INVOKE_FUNCTION_ACTION,
                    FUNCTION_ARN,
                    Some(&arn_like(REPOSITORY_ARN)),
                ),
                InvocationGrant::Admitted,
            ),
            (
                "a grant to this service, scoped to no repository at all",
                policy(
                    "codecommit.amazonaws.com",
                    INVOKE_FUNCTION_ACTION,
                    FUNCTION_ARN,
                    None,
                ),
                InvocationGrant::Admitted,
            ),
            (
                "a grant whose repository scope is a wildcard the repository matches",
                policy(
                    "codecommit.amazonaws.com",
                    INVOKE_FUNCTION_ACTION,
                    FUNCTION_ARN,
                    Some(&arn_like("arn:aws:codecommit:us-east-1:000000000000:*")),
                ),
                InvocationGrant::Admitted,
            ),
            (
                "a grant scoped to another repository",
                policy(
                    "codecommit.amazonaws.com",
                    INVOKE_FUNCTION_ACTION,
                    FUNCTION_ARN,
                    Some(&arn_like(OTHER_REPOSITORY_ARN)),
                ),
                InvocationGrant::Withheld,
            ),
            (
                "a grant to another service principal",
                policy(
                    "sns.amazonaws.com",
                    INVOKE_FUNCTION_ACTION,
                    FUNCTION_ARN,
                    None,
                ),
                InvocationGrant::Withheld,
            ),
            (
                "a grant of another action",
                policy(
                    "codecommit.amazonaws.com",
                    "lambda:GetFunction",
                    FUNCTION_ARN,
                    None,
                ),
                InvocationGrant::Withheld,
            ),
            (
                "a grant on another function",
                policy(
                    "codecommit.amazonaws.com",
                    INVOKE_FUNCTION_ACTION,
                    "arn:aws:lambda:us-east-1:000000000000:function:other",
                    None,
                ),
                InvocationGrant::Withheld,
            ),
            (
                "no policy at all",
                String::new(),
                InvocationGrant::Withheld,
            ),
        ];
        for (case, document, expected) in rows {
            let read = grant_of(
                &document,
                INVOKE_FUNCTION_ACTION,
                FUNCTION_ARN,
                REPOSITORY_ARN,
            );
            assert_eq!(
                read, expected,
                "case {case:?}: expected {expected:?}, got {read:?} for {document}"
            );
        }
    }
}
