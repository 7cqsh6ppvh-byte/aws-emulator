// SPDX-License-Identifier: CC0-1.0

//! The ONE rule that decides how a request addressing an ARN this service holds no live
//! resource for is refused.
//!
//! Every resource of this service hangs off exactly one `AppInstance`, so the question a
//! handler has to answer before it can serve a call addressed by an ARN is always the same
//! one: this store holds no resource under that ARN, so which error class and which
//! sentence does the refusal carry. What those handlers cannot share is the error ENUM —
//! each operation's generated enum is its own type — so the decision is stated here once,
//! beside [`super::tagging_arn`], and each handler only wraps it in the variant of its own
//! enum. A change to the rule is then made in one place and the answers of the many
//! operations that make this distinction cannot drift apart.
//!
//! The rule itself reads the own-store half of [`super::tagging_arn::tagging_arn_refusal`]
//! the same way round, from the same [`super::UnresolvedArn`]:
//!
//! * The `AppInstance` the ARN belongs to has been DELETED — its own ARN, or the ARN of a
//!   resource the delete cascaded away with it — so the instance that would have served the
//!   call is gone and the call is one this caller may no longer make: the modelled
//!   `ForbiddenException`, carrying the service's one forbidden sentence
//!   ([`super::FORBIDDEN_REQUEST_MESSAGE`]).
//! * Nothing this service holds ever carried the ARN, which is an invalid request naming an
//!   absent resource. The operations that resolve an ARN through this rule declare no 404
//!   shape, so that refusal is the modelled `BadRequestException` identified by the
//!   `NotFound` code, and the sentence names the resource the ARN was addressed AS
//!   ([`AddressedResource`]) — the one part of it that differs between call sites.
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

/// The sentence a refusal of an ARN this service holds no resource under carries.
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
#[must_use]
pub fn unresolved_refusal(
    unresolved: UnresolvedArn,
    addressed: AddressedResource,
    arn: &str,
) -> UnresolvedRefusal {
    match unresolved {
        UnresolvedArn::DeletedAppInstance => UnresolvedRefusal::Forbidden {
            code: FORBIDDEN_CODE,
            message: FORBIDDEN_REQUEST_MESSAGE.to_string(),
        },
        UnresolvedArn::NeverExisted => UnresolvedRefusal::BadRequest {
            code: NOT_FOUND_CODE,
            message: absent_resource_message(addressed, arn),
        },
    }
}
