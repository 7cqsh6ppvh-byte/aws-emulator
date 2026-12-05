// SPDX-License-Identifier: CC0-1.0

//! Whether IAM lets a request CONFIGURE ACCESS LOGGING on a stage — the CloudWatch Logs
//! grant a stage operation needs beside the caller's grant for the operation itself.
//!
//! Configuring a log destination for a stage does not write a log line: it has API Gateway
//! set a CloudWatch Logs DELIVERY to that destination up, and that delivery is created with
//! the CALLER's permissions. So the request needs the CloudWatch Logs action that creates one
//! ([`CREATE_LOG_DELIVERY_ACTION`]) beside whatever it needs for the stage itself, and a
//! caller whose identity-based policies do not allow that action has the request REFUSED
//! before anything is persisted — the stage keeps the settings it had. The refusal is this
//! model's `BadRequestException` (HTTP 400), the only client error these operations declare
//! for a request the service will not serve, and its message is TWO sentences: this service's
//! own, saying it could not enable logging for the caller, and then the IAM denial RELAYED —
//! the sentence IAM states such a decision in, naming the calling principal, the withheld
//! action and which of IAM's rules withheld it. The leading sentence is what tells a client
//! the refusal came from API Gateway failing to configure log delivery on the caller's behalf
//! rather than from a withheld grant for the stage operation itself.
//!
//! Who the caller is and what it may do are read exactly as [`super::authorization`] reads
//! them for the operations whose model declares `AccessDeniedException` — the same STS
//! session lookup, the same IAM documents, the same shared evaluator — so one request cannot
//! be judged to speak for two principals. Only two things differ, and both follow from the
//! action being another service's rather than this one's:
//!
//! * the refusal names NO resource. "Create log delivery" is an account-level CloudWatch Logs
//!   action, so there is no resource of this service, and none of that one, for the sentence
//!   to name;
//! * the grant is read with the WEAKER identity question
//!   ([`::service_common::iam_authorization::identity_may_allow_action`]): whether any
//!   readable `Allow` is about the action at all. The resource such a grant is scoped to is
//!   not this service's to name, so a document that allows the action is read as allowing it,
//!   and only a principal whose readable documents could allow it nowhere is refused. An
//!   explicit `Deny` is still decided, and still wins.
//!
//! LOCK ORDER: the STS registry's lock and then the IAM store's, each taken and released
//! BEFORE this service's own store lock — every caller authorizes first and reaches the store
//! after, which is also what keeps a refused request from having written anything. That
//! ordering is also why this refusal is reached before the api and the stage the request names
//! are resolved, so a request that both names no such resource AND may not configure a
//! delivery is answered with this refusal rather than the modelled `NotFoundException`: it is
//! the ordering every gate of this crate takes ([`super::authorization`]), and it is what
//! keeps the two stores' locks from being held at once.

use ::service_common::iam_authorization::{self as iam, Decision};

/// The CloudWatch Logs action a request that configures a stage's log destination performs
/// with the caller's permissions: creating the delivery that carries the stage's access logs
/// to that destination.
///
/// `CreateLogDelivery` is CloudWatch Logs' own operation name under its action namespace
/// (`logs`), which is how an IAM policy names it.
pub const CREATE_LOG_DELIVERY_ACTION: &str = "logs:CreateLogDelivery";

/// The destination these `AccessLogSettings` ask for a log delivery TO, and `None` when they
/// ask for no delivery at all.
///
/// "The ARN of the CloudWatch Logs log group to receive access logs"
/// (`AccessLogSettings$DestinationArn`) is where the delivery delivers, so a block naming one
/// is what has a delivery set up. A block that names none — and one carrying the empty value,
/// which names nothing either — asks for no delivery, so no CloudWatch Logs permission is
/// needed for it.
fn delivery_destination(settings: &crate::ops::types::AccessLogSettings) -> Option<&str> {
    settings
        .destination_arn
        .as_deref()
        .filter(|destination| !destination.is_empty())
}

/// The refusal to answer with when the permissions in force on this request's caller do not
/// let it create the log delivery the settings it carries ask for, and `None` when they do.
///
/// Call it BEFORE this service's store is reached, with the settings the request carried: a
/// block that names no destination asks for no delivery and is judged on no CloudWatch Logs
/// grant, and a refused request has written nothing.
///
/// `Some(message)` — this service's own sentence and then the IAM one relayed — for the two
/// answers that withhold the action:
///
/// * an explicit `Deny` about it in the caller's own identity-based documents, which no grant
///   overturns, and one in the permissions boundary in force on the caller;
/// * documents that could allow it NOWHERE — no readable `Allow` is about the action, so
///   every request for it falls to IAM's default deny — and a permissions boundary that
///   allows it nowhere, since "a permissions boundary sets the maximum permissions that an
///   identity-based policy can grant" (IAM, permissions boundaries).
///
/// `None` — withhold nothing — for everything else, which is every caller
/// [`super::authorization`]'s module docs name: the account's own published credential, which
/// holds no IAM policies; a principal carrying an attachment whose document this emulator
/// cannot read, where refusing on a grant it cannot see would deny access AWS permits; and an
/// engine carrying no STS or IAM store, where no session and no policy can exist.
#[must_use]
pub fn log_delivery_denial<Eng: Send + Sync + 'static>(
    settings: &crate::ops::types::AccessLogSettings,
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
) -> Option<String> {
    // Settings that name no destination ask for no delivery, so they are judged on no
    // CloudWatch Logs grant. The test is made HERE rather than at each call site, so the two
    // operations that configure the same delivery cannot come to differ on which requests the
    // grant is asked of.
    delivery_destination(settings)?;
    let caller = super::authorization::caller(engine, ctx);
    // The action is taken on no resource this service names (see the module docs), so the
    // decision is asked about every resource there is — the resource element an account-level
    // action's grant is written with.
    let request = iam::Request::new(
        CREATE_LOG_DELIVERY_ACTION,
        super::authorization::ANY_MEMBER,
        &caller.principals,
    );
    // The DENY is decided first, so an explicit deny in a document that CAN be read refuses
    // whatever else the principal carries.
    if iam::identity_decision(&caller.documents, &request) == Decision::Denied {
        return Some(relayed_denial(
            &caller.arn,
            iam::IDENTITY_POLICY_EXPLICIT_DENY,
        ));
    }
    if let Some(boundary) = caller.boundary.as_ref() {
        let capped = iam::PreparedDocument::read(boundary);
        if iam::identity_decision(::std::slice::from_ref(boundary), &request) == Decision::Denied {
            return Some(relayed_denial(
                &caller.arn,
                iam::PERMISSIONS_BOUNDARY_EXPLICIT_DENY,
            ));
        }
        if !iam::identity_may_allow_action(
            ::std::slice::from_ref(&capped),
            CREATE_LOG_DELIVERY_ACTION,
        ) {
            return Some(relayed_denial(
                &caller.arn,
                &iam::no_permissions_boundary_allows(CREATE_LOG_DELIVERY_ACTION),
            ));
        }
    }
    // A caller nothing bounds is served (see the docs above), and so is a principal whose
    // readable documents could allow the action at all.
    if caller.identity_is_unbounded()
        || iam::identity_may_allow_action(
            &iam::prepare_documents(&caller.documents),
            CREATE_LOG_DELIVERY_ACTION,
        )
    {
        return None;
    }
    Some(relayed_denial(
        &caller.arn,
        &iam::no_identity_policy_allows(CREATE_LOG_DELIVERY_ACTION),
    ))
}

/// The sentence THIS service states the refusal in, ahead of the relayed IAM one: what API
/// Gateway could not do for the caller.
///
/// The decision is IAM's, but the request it was asked about is not the caller's — it is the
/// one API Gateway makes on the caller's behalf to set the stage's log delivery up — so the
/// refusal says which of its own jobs the service could not carry out before it hands the
/// caller IAM's own sentence for why. Without it a client cannot tell a withheld CloudWatch
/// Logs grant apart from a withheld grant for the stage operation itself.
const LOGGING_NOT_ENABLED: &str = "Insufficient permissions to enable logging.";

/// The message a request this gate withholds is refused with: this service's own sentence
/// (`LOGGING_NOT_ENABLED`) and then the sentence IAM states the decision in, as the
/// operation relays it — who was refused, which action was withheld, and which of IAM's rules
/// withheld it.
///
/// The relayed sentence names no resource, because the action is taken on none (see the module
/// docs) — the resource-less spelling of the refusal, the one this service's own gate states
/// with the resource the request addressed. Every value comes from the request's own credential
/// and from the stored policies.
fn relayed_denial(principal: &str, reason: &str) -> String {
    format!(
        "{LOGGING_NOT_ENABLED} User: {principal} is not authorized to perform: \
         {CREATE_LOG_DELIVERY_ACTION} {reason}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The settings block carrying `destination_arn`, with the format every block must name.
    fn settings(destination_arn: Option<&str>) -> crate::ops::types::AccessLogSettings {
        crate::ops::types::AccessLogSettings {
            destination_arn: destination_arn.map(str::to_string),
            format: Some(
                crate::state::REQUIRED_ACCESS_LOG_CONTEXT_VARIABLE.to_string(),
            ),
        }
    }

    /// RULE: a settings block asks for a delivery exactly when it NAMES a destination, and the
    /// destination it asks for is the one it carries.
    #[test]
    fn only_settings_naming_a_destination_ask_for_a_delivery() {
        // (case, the `DestinationArn` the block carries, the destination a delivery is asked
        // for to)
        let rows: &[(&str, Option<&str>, Option<&str>)] = &[
            (
                "a log group ARN",
                Some("arn:aws:logs:us-west-2:123456789012:log-group:probe"),
                Some("arn:aws:logs:us-west-2:123456789012:log-group:probe"),
            ),
            (
                "a log group ARN written with the qualified suffix",
                Some("arn:aws:logs:eu-west-1:123456789012:log-group:probe:*"),
                Some("arn:aws:logs:eu-west-1:123456789012:log-group:probe:*"),
            ),
            ("no destination at all", None, None),
            ("the empty destination, which names nothing", Some(""), None),
        ];
        for (case, destination_arn, expected) in rows {
            let carried = settings(*destination_arn);
            let asked = delivery_destination(&carried);
            assert_eq!(
                asked, *expected,
                "case {case:?}: expected the delivery destination {expected:?}, got {asked:?}"
            );
        }
    }

    /// RULE: the refusal leads with this service's own sentence and then relays IAM's, naming
    /// the principal, the withheld CloudWatch Logs action and the rule that withheld it, and
    /// naming no resource.
    #[test]
    fn the_relayed_sentence_carries_the_iam_denial() {
        let principal = "arn:aws:sts::000000000000:assumed-role/deployer/session-1";
        // (case, the rule that withheld the action)
        let rows: &[(&str, String)] = &[
            (
                "the default deny",
                iam::no_identity_policy_allows(CREATE_LOG_DELIVERY_ACTION),
            ),
            (
                "an explicit deny in the caller's own documents",
                iam::IDENTITY_POLICY_EXPLICIT_DENY.to_string(),
            ),
            (
                "a permissions boundary allowing the action nowhere",
                iam::no_permissions_boundary_allows(CREATE_LOG_DELIVERY_ACTION),
            ),
        ];
        for (case, reason) in rows {
            let message = relayed_denial(principal, reason);
            assert_eq!(
                message,
                format!(
                    "Insufficient permissions to enable logging. User: {principal} is not \
                     authorized to perform: {CREATE_LOG_DELIVERY_ACTION} {reason}"
                ),
                "case {case:?}: expected this service's sentence and then IAM's, got {message:?}"
            );
            assert!(
                !message.contains("on resource:"),
                "case {case:?}: an account-level action names no resource, got {message:?}"
            );
        }
    }
}
