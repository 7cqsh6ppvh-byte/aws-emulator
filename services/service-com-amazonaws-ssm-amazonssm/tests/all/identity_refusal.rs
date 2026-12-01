// SPDX-License-Identifier: CC0-1.0

//! The ONE spelling, for this crate's tests, of the sentence an unauthorized call of this
//! service is refused with.
//!
//! IAM states an authorization failure as one sentence — who was refused, which action, on
//! which resource, and which rule withheld the grant — and every suite that asserts such a
//! refusal has to spell it the same way, or two suites assert two different sentences for one
//! rule. So the clause per rule and the sentence around it live here once, written out
//! independently of the crate under test (nothing here reads a constant of it), and a suite
//! names only which rule it expects to have withheld the grant.
//!
//! A SERVED call carries no such sentence at all, which is why asking for one
//! ([`not_authorized`]) is a mistake the helper refuses rather than answers with a sentence
//! missing its clause.

/// What the authorization rule says about one call: it is served, or refused by one of the
/// rules that withhold a grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decided {
    /// A readable document allows the action on the resource (or there is no document the
    /// decision can bound the caller by at all).
    Served,
    /// No readable document states the action on that resource: IAM's default deny, whose
    /// sentence names the action nothing granted.
    NoGrant,
    /// A readable identity-based document DENIES it explicitly, which refuses the call
    /// whatever else the principal carries.
    IdentityDeny,
}

impl Decided {
    /// The clause the refusal sentence ends with, or `None` for a call that is served and so
    /// carries no sentence.
    fn clause(self, action: &str) -> Option<String> {
        match self {
            Self::Served => None,
            Self::NoGrant => Some(format!(
                "because no identity-based policy allows the {action} action"
            )),
            Self::IdentityDeny => {
                Some("with an explicit deny in an identity-based policy".to_string())
            }
        }
    }
}

/// The sentence a refusal carries for one principal, one `action` (service prefix included)
/// and one resource, with the clause of the rule that withheld the grant at the end.
///
/// Panics when asked about a SERVED call: such a call carries no refusal, so a suite that
/// reached here with [`Decided::Served`] is asserting a sentence nothing answers.
pub(crate) fn not_authorized(
    principal: &str,
    action: &str,
    resource: &str,
    refused: Decided,
) -> String {
    let clause = refused.clause(action).unwrap_or_else(|| {
        panic!("a served call carries no refusal sentence, so {refused:?} states none")
    });
    format!(
        "User: {principal} is not authorized to perform: {action} on resource: {resource} {clause}"
    )
}

/// The IAM action an operation of this service is performed under: `ssm:<OperationName>`
/// ("Actions defined by AWS Systems Manager", IAM Service Authorization Reference).
pub(crate) fn ssm_action(operation: &str) -> String {
    format!("ssm:{operation}")
}
