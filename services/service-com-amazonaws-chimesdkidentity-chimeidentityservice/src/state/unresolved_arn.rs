// SPDX-License-Identifier: CC0-1.0

//! The ONE rule that decides how a request addressing an ARN this service holds no live
//! resource for is refused.
//!
//! Every resource of this service hangs off exactly one `AppInstance`, so the question a
//! handler has to answer before it can serve a call addressed by an ARN is always the same
//! one: this store holds no resource under that ARN, so which error class and which
//! sentence does the refusal carry. What those handlers cannot share is the error ENUM —
//! each operation's generated enum is its own type — so the decision is stated here once and
//! each handler only wraps it in the variant of its own enum. A change to the rule is then
//! made in one place and the answers of the many operations that make this distinction
//! cannot drift apart.
//!
//! The rule is stated ONCE, by [`classify_unresolved_arn`], over the same
//! [`super::UnresolvedArn`] the tagging routes read — and
//! [`super::tagging_arn::tagging_arn_refusal`] reads its own-store half from that very
//! classifier, so the class and the `Code` a tagging call answers an unresolvable ARN with
//! and the ones a describe/update/delete answers it with are one decision and cannot drift
//! apart:
//!
//! * The `AppInstance` the ARN belongs to has been DELETED — its own ARN, or the ARN of a
//!   resource the delete cascaded away with it — so the instance that would have served the
//!   call is gone and the call is one this caller may no longer make: the modelled
//!   `ForbiddenException`, carrying the service's one forbidden sentence
//!   ([`super::FORBIDDEN_REQUEST_MESSAGE`]).
//! * Nothing this service holds ever carried the ARN, which is an invalid request naming an
//!   absent resource. The operations that resolve an ARN through this rule declare no 404
//!   shape, so that refusal is the modelled `BadRequestException` identified by the
//!   `NotFound` code, and the sentence is the classifier's one parameter — the one part of
//!   the refusal that differs between callers, naming the resource the ARN was addressed AS
//!   ([`AddressedResource`]) where the caller is addressed by that ARN.
//!
//! Not every operation reports absence at all, so not every operation resolves an ARN
//! through this rule: a read whose refusal discloses nothing about the addressed resource
//! (`DescribeAppInstanceBot`, `DescribeAppInstanceAdmin`) answers the permanent refusal for
//! an ARN it resolves nothing under, whichever of the two causes above holds, and so has no
//! absence arm to decide.
//!
//! Reads only: whichever way it answers, nothing is written.

use super::{
    ComAmazonawsChimesdkidentityChimeidentityserviceState, IdentityKind, UnresolvedArn,
    FORBIDDEN_REQUEST_MESSAGE,
};

/// The `Code` a refusal of an ARN this service holds no resource under carries: the
/// operations resolved through this rule declare no 404 shape, so the refusal is the
/// modelled `BadRequestException` identified by this code.
pub const NOT_FOUND_CODE: &str = "NotFound";

/// The `Code` of the modelled permanent refusal (`ForbiddenException`).
pub const FORBIDDEN_CODE: &str = "Forbidden";

/// Which resource of this service an unresolvable ARN was addressed AS, which is what the
/// sentence an absent resource earns names.
///
/// The three kinds a call is addressed BY: an `AppInstanceArn`, or the ARN of one of the
/// `AppInstanceUser`s or `AppInstanceBot`s it owns ([`IdentityKind`], which a handler that
/// has already resolved the kind converts straight into). An endpoint has no kind of its own
/// here because it is not addressed by an ARN — every call on one names its owning user's
/// ARN plus an `EndpointId` — so such a call resolves the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressedResource {
    /// The `AppInstance` an `AppInstanceArn` names, or whose children a call lists.
    AppInstance,
    /// The `AppInstanceUser` an `AppInstanceUserArn` names.
    AppInstanceUser,
    /// The `AppInstanceBot` an `AppInstanceBotArn` names.
    AppInstanceBot,
}

impl From<IdentityKind> for AddressedResource {
    /// The kind an identity ARN resolves to, as the resource this rule is asked about: a
    /// handler that has already read the kind off the ARN hands it straight over rather
    /// than naming the variant again.
    fn from(kind: IdentityKind) -> Self {
        match kind {
            IdentityKind::AppInstanceUser => Self::AppInstanceUser,
            IdentityKind::AppInstanceBot => Self::AppInstanceBot,
        }
    }
}

impl AddressedResource {
    /// The resource's name as the model spells its shape, which is how the refusal's
    /// sentence names it — for an identity, the one [`IdentityKind`] already states.
    fn shape_name(self) -> &'static str {
        match self {
            Self::AppInstance => "AppInstance",
            Self::AppInstanceUser => IdentityKind::AppInstanceUser.resource_name(),
            Self::AppInstanceBot => IdentityKind::AppInstanceBot.resource_name(),
        }
    }
}

/// Which of the two client-error shapes the operations resolved through this rule declare
/// the refusal belongs to, with the `Code` and `Message` it carries.
///
/// The CLASS rather than an error value: the handler that serves the call wraps this in the
/// matching variant of its own generated error enum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnresolvedRefusal {
    /// The modelled `BadRequestException` (HTTP 400).
    BadRequest {
        /// The refusal's `Code` member, which is what a client branches on.
        code: &'static str,
        /// The refusal's `Message` member.
        message: String,
    },
    /// The modelled `ForbiddenException` (HTTP 403).
    Forbidden {
        /// The refusal's `Code` member.
        code: &'static str,
        /// The refusal's `Message` member.
        message: String,
    },
}

impl From<UnresolvedDecision> for UnresolvedRefusal {
    /// The one decision, reported in the enum the operations resolved through this rule's
    /// own entry points answer with. Only the class picks the variant: the `Code` and the
    /// sentence are the decision's, carried through unchanged.
    fn from(decision: UnresolvedDecision) -> Self {
        let UnresolvedDecision {
            class,
            code,
            message,
        } = decision;
        match class {
            UnresolvedClass::BadRequest => Self::BadRequest { code, message },
            UnresolvedClass::Forbidden => Self::Forbidden { code, message },
        }
    }
}

/// Which error class an ARN this service holds no live resource under earns, named apart
/// from any one caller's enum.
///
/// The classifier below answers in this vocabulary rather than in either reporting enum, so
/// that the class/code decision is made once however the caller reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnresolvedClass {
    /// The modelled `BadRequestException` (HTTP 400).
    BadRequest,
    /// The modelled `ForbiddenException` (HTTP 403).
    Forbidden,
}

/// The whole verdict for one unresolvable ARN: the error class, the `Code` a client branches
/// on, and the sentence the refusal carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnresolvedDecision {
    /// Which client-error shape the refusal belongs to.
    pub class: UnresolvedClass,
    /// The refusal's `Code` member.
    pub code: &'static str,
    /// The refusal's `Message` member.
    pub message: String,
}

/// THE statement of the rule: which class and which `Code` an ARN this service holds no live
/// resource under earns, for each reason it can hold none.
///
/// Every caller of this rule — the operations addressed by an ARN of their own
/// ([`unresolved_refusal`]) and the three generic tagging routes
/// ([`super::tagging_arn::tagging_arn_refusal`], which also PUBLISHES it on a delete) —
/// reads the class and the code from here and only wraps them in its own reporting enum, so
/// a tagging call and a describe/update/delete cannot answer the same unresolvable ARN with
/// different `Code`s.
///
/// The one part that differs between callers is the sentence an ABSENT resource earns, so it
/// is the parameter: the operations addressed by an ARN name the resource the ARN was
/// addressed as, while a tagging call — which this service serves for every family member's
/// resource, so the kind is not its to name — says only that the resource does not exist.
/// It is a closure because the deleted-`AppInstance` arm serves the service's one forbidden
/// sentence and never asks for it.
#[must_use]
pub fn classify_unresolved_arn(
    unresolved: UnresolvedArn,
    absent_resource_sentence: impl FnOnce() -> String,
) -> UnresolvedDecision {
    match unresolved {
        // The `AppInstance` this ARN belongs to has been deleted — its own ARN, or the ARN
        // of a resource the delete cascaded away with it — so the instance that would have
        // served the call is gone and the call is one this caller may no longer make: the
        // modelled permanent refusal.
        UnresolvedArn::DeletedAppInstance => UnresolvedDecision {
            class: UnresolvedClass::Forbidden,
            code: FORBIDDEN_CODE,
            message: FORBIDDEN_REQUEST_MESSAGE.to_string(),
        },
        // Nothing this service holds ever carried the ARN. The operations resolved through
        // this rule model no 404 shape, so an absent resource is refused with the modelled
        // `BadRequestException` carrying the `NotFound` code.
        UnresolvedArn::NeverExisted => UnresolvedDecision {
            class: UnresolvedClass::BadRequest,
            code: NOT_FOUND_CODE,
            message: absent_resource_sentence(),
        },
    }
}

/// The sentence a refusal of an ARN this service holds no resource under carries, for the
/// callers that are addressed BY that ARN and so name the resource it was addressed as.
fn absent_resource_message(addressed: AddressedResource, arn: &str) -> String {
    format!("{} {arn} does not exist", addressed.shape_name())
}

/// How a call addressed by `arn`, which `store` holds no live resource under, is refused.
///
/// `store` is this service's own state, already locked by the caller; the verdict is read
/// under that guard, so it belongs to the same snapshot as the lookup that found nothing.
#[must_use]
pub fn unresolved_arn_refusal(
    store: &ComAmazonawsChimesdkidentityChimeidentityserviceState,
    addressed: AddressedResource,
    arn: &str,
) -> UnresolvedRefusal {
    unresolved_refusal(store.unresolved_arn(arn), addressed, arn)
}

/// The same rule for a caller that has ALREADY read [`UnresolvedArn`] from the store —
/// a handler that decides the refusal before it borrows the store for writing.
///
/// Reports [`classify_unresolved_arn`]'s one verdict in this module's enum; it states no
/// class, code or sentence of its own beyond the absent-resource sentence that names the
/// addressed resource.
#[must_use]
pub fn unresolved_refusal(
    unresolved: UnresolvedArn,
    addressed: AddressedResource,
    arn: &str,
) -> UnresolvedRefusal {
    classify_unresolved_arn(unresolved, || absent_resource_message(addressed, arn)).into()
}
