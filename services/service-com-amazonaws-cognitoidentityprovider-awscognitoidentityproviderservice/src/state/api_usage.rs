// SPDX-License-Identifier: CC0-1.0

//! The account's API usage this service meters its own calls into: one call count per call
//! it serves, in the reserved `AWS/Usage` namespace.
//!
//! An account's API usage is published there by every Amazon Web Services service, each
//! under its own `Service` dimension ([`cloudwatch::usage`], which owns that series'
//! identity and the store it lives in). It is the series a usage dashboard and the
//! quota-based alarms are read from, so a plane that counts nothing there leaves a client
//! unable to see or alarm on the requests it is making at all.
//!
//! # What a call is counted UNDER
//!
//! A user pool bounds its API by CATEGORY rather than per operation: an account holds one
//! request-rate limit per category ([`crate::state::API_CATEGORIES`], identified by "the
//! `Category` key with a value like `UserAuthentication` or `UserCreation`" —
//! `LimitDefinitionType$Attributes`), and the usage those limits are measured against is the
//! call count of the category. So the `Resource` dimension of a counted call is the name of
//! the category the operation belongs to, not the operation's own name, and the calls of
//! every operation in one category add up into one series — which is what makes the count a
//! client reads the same figure the rate limit of that category is enforced on.
//!
//! The rest of the dimension set is the usage one every call count carries: the `Service`
//! this plane publishes under ([`USAGE_SERVICE`]), `Type` for the kind of usage counted and
//! `Class` for the usage class, both of which [`cloudwatch::usage`] fixes for an API call
//! count. SOURCE for the set: the published Service Quotas record of each `cognito-idp`
//! category rate, which names the `AWS/Usage` series its usage is read from
//! (`service-com-amazonaws-servicequotas-servicequotasv20190624`'s `cognito_idp` quota
//! rows: `CallCount` under `Service` `Cognito User Pool`, `Resource` the category, `Type`
//! `API`, `Class` `None`).
//!
//! # Which calls are counted
//!
//! Only a call whose category this module can state ([`METERED_CATEGORIES`]). A category is
//! part of a series' identity and a reader selects one by naming it, so an operation bound
//! to the wrong category would be counted into a series it is not part of — worse than
//! being counted into none. An operation whose category no source available here states is
//! therefore left out until one does, exactly as the published quota catalog leaves the
//! rows it cannot cite unpublished.
//!
//! A call is counted whatever it was ANSWERED: the count is of the requests this API served,
//! which is what a request rate is measured on, so a call the service refused counts like
//! one it completed.

use ::service_com_amazonaws_cloudwatch_graniteserviceversion20100801::state as cloudwatch;

/// The `Service` dimension every usage series of a user pool's API carries: the display name
/// Amazon Cognito user pools publish their call counts under, which is also the `Service`
/// dimension of every metered `cognito-idp` quota the Service Quotas catalog publishes.
pub const USAGE_SERVICE: &str = "Cognito User Pool";

/// The category of the calls that AUTHENTICATE a user: the sign-in flows, the challenge
/// responses that carry one on, and the exchange of a refresh token the pool issued.
///
/// Named as the model spells it (`LimitDefinitionType$Attributes`: "specify the `Category`
/// key with a value like `UserAuthentication` or `UserCreation`"), which is also the name the
/// account's own rate limit for it is identified by ([`crate::state::API_CATEGORIES`]).
pub const USER_AUTHENTICATION_CATEGORY: &str = "UserAuthentication";

/// The category of the calls that REGISTER a user, named as the model spells it (see
/// [`USER_AUTHENTICATION_CATEGORY`]).
pub const USER_CREATION_CATEGORY: &str = "UserCreation";

/// The category each operation's calls are counted under, keyed by the operation's own
/// modelled name — the routing key this service's protocol resolves, so the call that was
/// served and the row that says where to count it cannot drift apart.
///
/// Every category named here is one the account holds a request-rate limit for
/// ([`crate::state::API_CATEGORIES`]), which this module's own test checks, and each
/// operation is bound to the category whose name states what that operation does: signing a
/// user in or carrying a sign-in on, and registering a user.
pub const METERED_CATEGORIES: &[(&str, &str)] = &[
    ("AdminCreateUser", USER_CREATION_CATEGORY),
    ("AdminInitiateAuth", USER_AUTHENTICATION_CATEGORY),
    ("AdminRespondToAuthChallenge", USER_AUTHENTICATION_CATEGORY),
    ("GetTokensFromRefreshToken", USER_AUTHENTICATION_CATEGORY),
    ("InitiateAuth", USER_AUTHENTICATION_CATEGORY),
    ("RespondToAuthChallenge", USER_AUTHENTICATION_CATEGORY),
    ("SignUp", USER_CREATION_CATEGORY),
];

/// The category `operation`'s calls are counted under, or `None` for an operation this
/// module states no category for.
#[must_use]
pub fn metered_category(operation: &str) -> Option<&'static str> {
    METERED_CATEGORIES
        .iter()
        .find(|(named, _)| *named == operation)
        .map(|(_, category)| *category)
}

/// Count one served call of `operation` into this account's API usage, in the metric store
/// the shared engine carries.
///
/// Nothing is counted for an operation no category is stated for, and nothing is counted on
/// an engine that holds no CloudWatch store to reach: the count has one home, the store
/// `PutMetricData` writes and `GetMetricStatistics` reads, so it is appended through that
/// service's own self-metering seam ([`cloudwatch::usage::count_served_call`]) rather than
/// through a path of its own.
///
/// Nothing is answered from here: the count is taken off the response, so a call is answered
/// whether or not its own usage datapoint could be stored.
pub fn count_api_call<Eng: Send + Sync + 'static>(engine: &Eng, operation: &str) {
    let Some(category) = metered_category(operation) else {
        return;
    };
    cloudwatch::usage::count_served_call(engine, USAGE_SERVICE, category);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a call is counted under the category the account holds a request-rate limit
    /// for, so every category this catalog names is one of those categories — a name that is
    /// not would be a series nothing reads.
    #[test]
    fn every_metered_category_is_one_the_account_holds_a_limit_for() {
        for (operation, category) in METERED_CATEGORIES {
            let held = crate::state::API_CATEGORIES
                .iter()
                .any(|limit| limit.name == *category);
            assert!(
                held,
                "case {operation:?}: {category:?} must be a category this account holds a \
                 limit for, got {:?}",
                crate::state::API_CATEGORIES
                    .iter()
                    .map(|limit| limit.name)
                    .collect::<Vec<&str>>()
            );
        }
    }

    /// RULE: the catalog is keyed by the operation's own modelled name, and names one
    /// category per operation.
    #[test]
    fn the_catalog_states_one_category_per_operation() {
        let mut seen: ::std::collections::BTreeSet<&str> = ::std::collections::BTreeSet::new();
        for (operation, _) in METERED_CATEGORIES {
            assert!(
                seen.insert(operation),
                "case {operation:?}: an operation is counted under one category, got it twice"
            );
            let found = metered_category(operation);
            assert!(
                found.is_some(),
                "case {operation:?}: the catalog must resolve its own key, got {found:?}"
            );
        }
        let found = metered_category("CreateUserPool");
        assert!(
            found.is_none(),
            "case an operation the catalog states no category for: expected None, got {found:?}"
        );
    }
}
