// SPDX-License-Identifier: CC0-1.0

//! WHICH role a credential exchange may be asked to assume BY NAME, and how a request naming
//! one it may not is refused.
//!
//! `CustomRoleArn` is "the role to be assumed when multiple roles were received in the token
//! from the identity provider"
//! (`smithy_query(query="doc",shape="GetCredentialsForIdentityInput",member="CustomRoleArn")`),
//! so naming one is a CHOICE among the roles the identity provider's own token carried for
//! this exchange. Two things carry such a choice: a SAML provider's assertion, and the
//! `cognito:roles` / `cognito:preferred_role` claims a pool's `RoleMappings` entry reads —
//! "Token will use `cognito:roles` and `cognito:preferred_role` claims from the Cognito
//! identity provider token to map groups to roles" (`RoleMapping$Type`, this service's
//! model). An exchange whose presented login carries neither had ONE role to assume and
//! nothing to choose between ([`super::custom_role_arn_is_supported`]).
//!
//! Which refusal such a request carries follows from the LOGIN it presented, because the
//! choice is read out of that login:
//!
//! * a value presented under this service's OWN provider name
//!   ([`super::COGNITO_IDENTITY_LOGIN_PROVIDER`]) is no identity provider's token at all: it
//!   is a token THIS service minted, handed over for the pass-through the exchange makes with
//!   it — "If the token is for cognito-identity.amazonaws.com, it will be passed through to
//!   Security Token Service with the appropriate role for the token"
//!   (`smithy_query(query="doc",shape="GetCredentialsForIdentityInput")`) — and no mint of
//!   this service states a role claim in one. So a request naming a role while presenting
//!   such a login has handed over no Cognito identity-provider token for the choice to be
//!   read from, and is refused for the LOGIN it presented
//!   ([`super::NOT_A_COGNITO_TOKEN_MESSAGE`], the sentence every value that is no Cognito
//!   identity-provider token of this pool carries) rather than for the parameter. The refusal
//!   is an authorization decision about that login, so it travels as the modelled
//!   `NotAuthorizedException`;
//! * a login that IS a provider's own credential, of a provider that offered the exchange no
//!   choice of role, is the bad input PARAMETER it is
//!   ([`super::CUSTOM_ROLE_ARN_UNSUPPORTED_MESSAGE`], the modelled
//!   `InvalidParameterException`): nothing is wrong with the login, only with the member sent
//!   beside it.
//!
//! Both sentences are fixed text with no request- or state-derived part, and WHICH of the two
//! an exchange is answered with is recorded behaviour: the model ranks neither the two checks
//! nor the statuses they travel with.

use std::collections::HashMap;

use super::{
    custom_role_arn_is_supported, IdentityPool, IdentityPoolRoles,
    COGNITO_IDENTITY_LOGIN_PROVIDER, CUSTOM_ROLE_ARN_UNSUPPORTED_MESSAGE,
    NOT_A_COGNITO_TOKEN_MESSAGE,
};

/// Why an exchange may not assume the role its `CustomRoleArn` names, if so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CustomRoleArnRefusal {
    /// The request handed over no identity provider's token for the choice to be read from:
    /// its `Logins` carry a value under this service's own provider name, which is a token of
    /// this service's own mint rather than a provider's.
    NoProviderToken,
    /// The logins presented are a provider's own credentials, of a provider that offered this
    /// exchange no choice of role.
    Unsupported,
}

impl CustomRoleArnRefusal {
    /// The message the refusal carries.
    pub fn message(self) -> &'static str {
        match self {
            Self::NoProviderToken => NOT_A_COGNITO_TOKEN_MESSAGE,
            Self::Unsupported => CUSTOM_ROLE_ARN_UNSUPPORTED_MESSAGE,
        }
    }

    /// Whether what the refusal reports is the LOGIN the request presented, as against the
    /// member it sent beside it — which is the modelled error each of the two is answered
    /// with (see the module docs).
    pub fn refuses_the_login(self) -> bool {
        matches!(self, Self::NoProviderToken)
    }
}

/// Why an exchange presenting `logins` against `pool`, configured with `roles`, may not name
/// the role `custom_role_arn` names, if so.
///
/// `None` for a request that names no role at all, and for one whose presented login carried
/// the choice of roles the member picks from ([`custom_role_arn_is_supported`]) — such a
/// request is answered about the role it asked for rather than about naming one.
pub fn refuse_custom_role_arn(
    pool: &IdentityPool,
    roles: Option<&IdentityPoolRoles>,
    logins: &HashMap<String, String>,
    custom_role_arn: Option<&str>,
) -> Option<CustomRoleArnRefusal> {
    custom_role_arn?;
    if custom_role_arn_is_supported(pool, roles, logins) {
        return None;
    }
    Some(if logins.contains_key(COGNITO_IDENTITY_LOGIN_PROVIDER) {
        CustomRoleArnRefusal::NoProviderToken
    } else {
        CustomRoleArnRefusal::Unsupported
    })
}
