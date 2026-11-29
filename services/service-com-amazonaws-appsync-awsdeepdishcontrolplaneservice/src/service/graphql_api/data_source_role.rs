// SPDX-License-Identifier: CC0-1.0

//! Whether the ROLE a data source names may make the call a resolver step makes against it.
//!
//! "The system assumes this role when accessing the data source"
//! (`DataSource$serviceRoleArn`), so a step that calls another service acts as a SESSION of
//! that role and the permissions in force on it decide the call — whatever the caller of the
//! GraphQL request may do. One reading of that question for every data-source type that calls
//! something ([`super::event_bridge`], [`super::dynamodb`]): they differ only in the IAM
//! action the call performs and the resource it acts on, so a refusal of one reads exactly
//! like a refusal of the other.
//!
//! A call AppSync SIGNS and sends to an AWS API instead ([`super::http_endpoint`]) asks the
//! PERMISSIONS question of nobody here: it is made AS a session of the role
//! ([`super::role_session`]) and the service it reaches decides it, so what this module
//! contributes there is the ASSUME ([`unassumable`]) and the SESSION these readings name
//! ([`assumed_role_principal`], [`ROLE_SESSION_NAME`]).
//!
//! Nothing here writes: it asks IAM what it holds about the role and states a sentence.
//!
//! TWO readings of one IAM decision live here, in the order a real call takes them: whether
//! AppSync may TAKE THE ROLE ON at all ([`unassumable`], the role's own trust policy), and what
//! the permissions in force on it then allow ([`withheld`]). A call the first of them withholds
//! is never made, so the second is never reached — there is no session to weigh it on. The
//! assume is the one reading EVERY data-source type AppSync reaches by taking the role on shares,
//! the SIGNED call ([`super::http_endpoint`]) and the Lambda invocation among them, since a role
//! that cannot be taken on vends no session to make any of those calls with.

use super::PlaneContext;

/// The sentence AWS refuses a data-source call with when the permissions in force on the data
/// source's role do not allow `action` on `resource`, or `None` when nothing is known against
/// it.
///
/// Which answer counts is WHETHER IAM HOLDS THE ROLE: a role this account's IAM holds is the
/// authority on what may be done under it, so the call has to be ALLOWED by its policies and
/// an implicit deny — a policy set that allows the action nowhere, an empty set included —
/// refuses it; a role IAM holds nothing under says nothing about the action, since a data
/// source's service role is routinely provisioned out of band, so only a statement that
/// DENIES it holds the call back. That is the same reading the invocation of an `AWS_LAMBDA`
/// data source's function takes of its own service role ([`super::lambda::role_refusal`]),
/// which reads those documents out of the store instead of asking for them, so one role is
/// judged alike whichever data source names it.
///
/// Everything that is not an answer (no IAM to ask, a value naming no role of this account, a
/// failed hop) withholds nothing.
pub async fn withheld(
    context: &PlaneContext,
    role_arn: &str,
    action: &str,
    resource: &str,
) -> Option<String> {
    let decision = ::service_common::iam_role::role_action_decision_through(
        &context.callback,
        &context.region,
        role_arn,
        action,
        resource,
        &[],
    )
    .await?;
    let reason = match decision {
        ::service_common::iam_authorization::Decision::Allowed => return None,
        ::service_common::iam_authorization::Decision::Denied => {
            ::service_common::iam_authorization::IDENTITY_POLICY_EXPLICIT_DENY.to_string()
        }
        // Nothing in force states this call, which is an answer about the role only where IAM
        // holds the role whose policies were weighed.
        ::service_common::iam_authorization::Decision::NotStated => {
            if !::service_common::iam_role::role_is_held_through(
                &context.callback,
                &context.region,
                role_arn,
            )
            .await
            {
                return None;
            }
            ::service_common::iam_authorization::no_identity_policy_allows(action)
        }
    };
    Some(
        ::service_common::iam_authorization::not_authorized_by_identity_policy(
            &assumed_role_principal(role_arn),
            action,
            resource,
            &reason,
        ),
    )
}

/// The service principal AppSync takes a data source's service role ON as: "the system assumes
/// this role when accessing the data source" (`DataSource$serviceRoleArn`), and the system that
/// assumes it is this service, which IAM names by its own principal. A trust policy names this
/// value to let AppSync act under the role.
pub const SERVICE_PRINCIPAL: &str = "appsync.amazonaws.com";

/// The sentence AWS refuses a data-source call with when the role the data source names cannot
/// be TAKEN ON by AppSync at all, or `None` when nothing is known against the assume.
///
/// A role is reached through an assume: AppSync acts under a data source's service role only
/// where that role's own trust policy grants [`SERVICE_PRINCIPAL`] the assume
/// ([`::service_common::iam_trust_policy::ASSUME_ROLE_ACTION`]), so an assume the trust policy
/// withholds is a call that is never made — before anything the role's own permissions say
/// about it, since there is no session to weigh them on. That is the resource-based half of one
/// IAM decision, read through the tree's one reading of a stored trust document
/// ([`::service_common::iam_role::held_role_is_unassumable_by_every_through`]), so a trust
/// policy written here is read exactly as every other service reads one.
///
/// Which answer counts is the same one [`withheld`] takes of the permissions: a role this
/// account's IAM HOLDS is the authority on who may take it on, so its stored document decides;
/// everything that is not such an answer withholds nothing (no IAM to ask, a value naming no
/// role of this account, a role IAM holds nothing under — a service role is routinely
/// provisioned out of band — or a failed hop).
pub async fn unassumable(context: &PlaneContext, role_arn: &str) -> Option<String> {
    let role_arn = role_arn.trim();
    if role_arn.is_empty() {
        return None;
    }
    ::service_common::iam_role::held_role_is_unassumable_by_every_through(
        &context.callback,
        &context.region,
        role_arn,
        &[SERVICE_PRINCIPAL],
    )
    .await
    .then(|| assume_refusal(role_arn))
}

/// The `errorType` a step reports for a call AppSync could not TAKE THE ROLE ON for: the
/// refusal is AppSync's OWN — no call was made, so no called service classified it — and
/// `Unauthorized` is the class AppSync words a request it is not authorized to make with.
/// Stated here, beside the rule every calling data source shares, so two of them cannot report
/// one refusal differently.
pub const UNAUTHORIZED_ERROR_TYPE: &str = "Unauthorized";

/// The sentence a step whose data source's role AppSync could not take on is refused with.
///
/// AppSync words this failure as ITS OWN rather than as the token service's authorization
/// sentence: the client made no `sts:AssumeRole` call, AppSync did, so what the field is told is
/// that the role could not be assumed. The one variable part is the role, named exactly as the
/// data source's own record configured it.
fn assume_refusal(role_arn: &str) -> String {
    format!("{UNABLE_TO_ASSUME_ROLE} {role_arn}")
}

/// The fixed text of that sentence, stated once so every data-source type words the refusal
/// alike.
const UNABLE_TO_ASSUME_ROLE: &str = "Unable to assume role";

/// The principal AppSync makes such a call as: a SESSION of the role the data source names
/// (`arn:<partition>:sts::<account>:assumed-role/<role name>/<session name>`), which is the
/// identity an authorization refusal is about — a role is never acted as directly.
///
/// The partition and the account are the role's own, read off its ARN through the tree's one
/// ARN parse, so a role of another partition or account is named as that role's session rather
/// than as this emulator's.
pub fn assumed_role_principal(role_arn: &str) -> String {
    let parsed = ::service_common::arn::parse(role_arn);
    let partition = parsed.map_or(DEFAULT_PARTITION, |arn| arn.partition);
    let account = parsed.map_or("", |arn| arn.account);
    // The role's own name is the last segment of its resource, so a role held under a path
    // (`role/service-role/<name>`) is named the way IAM holds it, and a value that names no
    // role at all is named as it stands.
    let role_name = parsed
        .map(|arn| arn.resource)
        .and_then(|resource| resource.strip_prefix(ROLE_RESOURCE_PREFIX))
        .and_then(|name| name.rsplit('/').next())
        .filter(|name| !name.is_empty())
        .unwrap_or(role_arn);
    format!("arn:{partition}:sts::{account}:assumed-role/{role_name}/{ROLE_SESSION_NAME}")
}

/// The resource type an IAM role ARN carries, which its name follows.
const ROLE_RESOURCE_PREFIX: &str = "role/";

/// The name of the role SESSION AppSync makes a data source's calls under, which a refusal
/// naming the session principal carries — and the name the session a signed call is MADE with is
/// opened under ([`super::role_session`]), so one name answers both.
pub const ROLE_SESSION_NAME: &str = "APPSYNC_ASSUME_ROLE";

/// The partition a role ARN this emulator cannot parse is named under.
const DEFAULT_PARTITION: &str = "aws";

/// The `errorType` a step reports for a request its own data source cannot act on, whatever
/// the data source's type: the failure is the resolver's own definition — the `code` or the
/// template that produced the request — rather than anything the called service answered, so
/// it is reported as one of that CODE. Stated here, beside the authorization rule every
/// calling data source shares, so two of them cannot spell it differently.
pub const REQUEST_FAULT_ERROR_TYPE: &str = "Code";

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the refusal of a call a role withholds names the role SESSION AppSync makes it
    /// under, not the role itself — a role is acted as through a session. The rows differ along
    /// how the role is held: directly, under a path, and in another partition.
    #[test]
    fn the_refusal_names_the_sessions_of_the_data_sources_role() {
        for (case, role_arn, expected) in [
            (
                "a role of this account",
                "arn:aws:iam::123456789012:role/appsync-eventbridge",
                "arn:aws:sts::123456789012:assumed-role/appsync-eventbridge/APPSYNC_ASSUME_ROLE",
            ),
            (
                "a role under a path",
                "arn:aws:iam::123456789012:role/service-role/appsync-eb",
                "arn:aws:sts::123456789012:assumed-role/appsync-eb/APPSYNC_ASSUME_ROLE",
            ),
            (
                "a role of another partition",
                "arn:aws-us-gov:iam::210987654321:role/published",
                "arn:aws-us-gov:sts::210987654321:assumed-role/published/APPSYNC_ASSUME_ROLE",
            ),
        ] {
            let named = assumed_role_principal(role_arn);
            assert_eq!(
                named, expected,
                "case {case:?}: expected {expected:?}, got {named:?}"
            );
        }
    }
}
