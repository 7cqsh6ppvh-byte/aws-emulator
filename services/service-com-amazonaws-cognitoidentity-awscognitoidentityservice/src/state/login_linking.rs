// SPDX-License-Identifier: CC0-1.0

//! Which ONE account the logins presented TOGETHER name: the identities a `Logins` map
//! resolves to, the join the call makes of them, and the two conflicts that refuse it.
//!
//! "Supplying multiple logins will create an implicit linked account"
//! (`smithy_query(query="doc",shape="GetId")`), so a map carrying several entries states
//! that all of them are logins of ONE account. Two things follow, and both are facts about
//! what the pool already HOLDS rather than about the caller:
//!
//! * Entries the pool has already indexed against DIFFERENT identities are an account the
//!   pool holds twice, so presenting them together JOINS those identities: the call is
//!   answered with the identity that stands for the account afterwards, every login of the
//!   side that was absorbed resolving to it from then on
//!   ([`super::ComAmazonawsCognitoidentityAwscognitoidentityserviceState::merge_identity_into`]).
//!   No third identity is minted, since both sides already exist.
//! * An identity holds at most ONE user of a provider — a provider's user is one federated
//!   person and an identity stands for one account — so a join that would leave the surviving
//!   identity holding two users of one provider cannot be made
//!   ([`PresentedLoginsRefusal::CannotMerge`]), and neither can the link of a login the pool
//!   has indexed against nobody whose provider the account already holds another user of
//!   ([`PresentedLoginsRefusal::CannotLink`]). Which of the two a refusal carries follows
//!   whether the pool holds BOTH sides of the link or only one, exactly as the developer
//!   surface's own link decides it ([`super::CANNOT_MERGE_IDENTITIES_MESSAGE`],
//!   [`super::CANNOT_LINK_LOGINS_MESSAGE`]).
//!
//! The pool's OWN developer provider is outside that second rule: its value is an identifier
//! out of the account's own directory rather than a provider's user
//! ([`super::IdentityPool::names_developer_provider`]), and one identity stands for as many of
//! the back end's users as were joined into it — the record carrying that provider once per
//! user it stands for (`MergeDeveloperIdentities`, and
//! [`super::ComAmazonawsCognitoidentityAwscognitoidentityserviceState::merge_identity_into`]).
//! So the one-user-per-provider rule is read over every OTHER provider an identity holds.
//!
//! The decision is taken BEFORE anything is written, and it is the same decision for every
//! operation handed a `Logins` map for an account — the identity resolution of `GetId`, the
//! implicit link of `GetOpenIdToken` ("you can optionally add additional logins for the
//! identity") and the exchange of `GetCredentialsForIdentity` — so one map cannot be answered
//! two ways depending on which of them received it.

use super::*;

/// Why the logins presented together cannot be made into one account. Each is answered with
/// the operation's modelled `ResourceConflictException` ("Thrown when a user tries to use a
/// login which is already linked to another account").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentedLoginsRefusal {
    /// The pool holds BOTH sides of the link, and joining them would leave one identity
    /// holding two users of one provider.
    CannotMerge,
    /// The pool holds one side, and the login presented beside it would add a second user of
    /// a provider that side already holds.
    CannotLink,
}

impl PresentedLoginsRefusal {
    /// The sentence the refusal carries: fixed text naming neither the providers presented nor
    /// the identities they resolve to, since what the caller has to act on is that this
    /// combination of logins cannot be made into one account.
    pub fn message(self) -> &'static str {
        match self {
            Self::CannotMerge => CANNOT_MERGE_IDENTITIES_MESSAGE,
            Self::CannotLink => CANNOT_LINK_LOGINS_MESSAGE,
        }
    }
}

/// The ONE account the presented logins name, as the store reads it before anything is
/// written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PresentedLoginsLink {
    /// The identity that stands for the account: the one the request NAMED, or the one the
    /// first presented entry resolves to. `None` where the request names no identity and no
    /// presented login resolves one — the call that MINTS an identity.
    pub identity_id: Option<String>,
    /// The identities the account is reached through TODAY that this call joins into
    /// [`Self::identity_id`], in the stable order the entries that resolved them were
    /// considered in. Empty for every call that joins nothing, which is every call presenting
    /// the logins of one identity.
    pub merged_away: Vec<String>,
    /// The provider names the joined identities hold a user of, each once and sorted: what the
    /// surviving identity is left linked to by the join, so the caller can decide this
    /// emulator's own ceiling on an identity's providers over the whole of what the call would
    /// leave linked.
    pub absorbed_providers: Vec<String>,
}

impl ComAmazonawsCognitoidentityAwscognitoidentityserviceState {
    /// The identity one presented `(provider, login)` resolves to in this pool today: the
    /// identity the pool has indexed that federated user against ([`Self::linked_identity`]),
    /// read through the identity that STANDS for it, so a login a merge left pointing at a
    /// merged-away record resolves to the identity it was merged into
    /// ([`Self::canonical_identity`]).
    ///
    /// A value presented under this service's OWN provider name is no indexed login but a
    /// token an issuance recorded, and WHICH identity such a token is a login of is decided by
    /// the issuance ([`Self::refuse_presented_login_tokens`]) rather than by the pool's login
    /// index, so this reading answers `None` for it.
    pub fn identity_of_presented_login(
        &self,
        identity_pool_id: &str,
        provider: &str,
        login: &str,
    ) -> Option<String> {
        if provider == COGNITO_IDENTITY_LOGIN_PROVIDER {
            return None;
        }
        self.linked_identity(identity_pool_id, provider, login)
            .cloned()
            .map(|linked| self.canonical_identity(&linked))
    }

    /// The providers this identity holds a user of, each once, EXCEPT the pool's own developer
    /// provider: the provider names the pool has indexed a login of this identity under that
    /// are not the account's own back-end domain
    /// ([`IdentityPool::names_developer_provider`]) — the ones the one-user-per-provider rule is
    /// read over (see the module docs).
    fn providers_held(&self, pool: &IdentityPool, identity_id: &str) -> BTreeSet<String> {
        self.pool_logins_of_identity(&pool.identity_pool_id, identity_id)
            .into_iter()
            .map(|(provider, _)| provider)
            .filter(|provider| !pool.names_developer_provider(provider))
            .collect()
    }

    /// The ONE account `logins` name, or why they name none: the join a call presenting them
    /// for `named_identity` makes, decided against what the pool holds and before anything is
    /// written (see the module docs).
    ///
    /// `named_identity` is the `IdentityId` the request addressed, for an operation that takes
    /// one (`GetOpenIdToken`, `GetCredentialsForIdentity`), and `None` for the one that
    /// resolves the account from the logins alone (`GetId`). The identity named is the one the
    /// call is answered for, so it is the identity the others are joined INTO; every caller has
    /// already decided that a login of it was presented, which is what authorizes the call for
    /// that identity in the first place
    /// ([`Self::refuse_login_authorized_call`]).
    pub fn presented_logins_link(
        &self,
        pool: &IdentityPool,
        named_identity: Option<&str>,
        logins: &HashMap<String, String>,
    ) -> Result<PresentedLoginsLink, PresentedLoginsRefusal> {
        // The entries are considered in a stable (provider-name) order, so a map that states
        // two conflicts is refused the same way every time and the identity a join leaves
        // standing does not depend on how the map was written on the wire.
        let mut presented: Vec<(&String, &String)> = logins.iter().collect();
        presented.sort();

        let mut resolved: Vec<String> = Vec::new();
        let mut newcomers: Vec<(&str, &str)> = Vec::new();
        for (provider, login) in presented {
            match self.identity_of_presented_login(&pool.identity_pool_id, provider, login) {
                Some(identity_id) => {
                    if !resolved.contains(&identity_id) {
                        resolved.push(identity_id);
                    }
                }
                None => newcomers.push((provider, login)),
            }
        }

        let standing_for = named_identity
            .map(|named| self.canonical_identity(named))
            .or_else(|| resolved.first().cloned());
        let Some(standing_for) = standing_for else {
            // No identity is named and no presented login resolves one: there is nothing to
            // join and nothing to conflict with — the call mints the account.
            return Ok(PresentedLoginsLink::default());
        };

        let mut held = self.providers_held(pool, &standing_for);
        let mut link = PresentedLoginsLink {
            identity_id: Some(standing_for.clone()),
            ..PresentedLoginsLink::default()
        };
        for joined in resolved.iter().filter(|resolved| **resolved != standing_for) {
            let its = self.providers_held(pool, joined);
            // Both sides are identities the pool HOLDS, so a provider they both hold a user of
            // is two users of it on one identity: the join is the one this pair cannot be made
            // into.
            if its.iter().any(|provider| held.contains(provider)) {
                return Err(PresentedLoginsRefusal::CannotMerge);
            }
            held.extend(its);
            link.absorbed_providers.extend(
                self.pool_logins_of_identity(&pool.identity_pool_id, joined)
                    .into_iter()
                    .map(|(provider, _)| provider),
            );
            link.merged_away.push(joined.clone());
        }
        link.absorbed_providers.sort();
        link.absorbed_providers.dedup();

        for (provider, _) in newcomers {
            // A login the pool has indexed against nobody is a user of its provider this pool
            // has never seen, so a provider the account already holds a user of holds a
            // DIFFERENT one: only one side of this link is an identity the pool holds, which is
            // the link that cannot be made.
            if !pool.names_developer_provider(provider) && held.contains(provider) {
                return Err(PresentedLoginsRefusal::CannotLink);
            }
            held.insert(provider.to_string());
        }
        Ok(link)
    }

    /// The presented entries that are a PROVIDER's login, in a stable (provider-name) order:
    /// the pairs an implicit link indexes ([`Self::link_presented_logins`]), which is also what
    /// this emulator's ceiling on a pool's login index is read over.
    ///
    /// The entry made under this service's OWN provider name is left out: its value is a token
    /// one issuance minted and honoured only inside that issuance's window
    /// ([`Self::resolve_login_token`]), so it is no standing login of the account.
    pub fn indexable_presented_logins(logins: &HashMap<String, String>) -> Vec<(String, String)> {
        let mut indexable: Vec<(String, String)> = logins
            .iter()
            .filter(|(provider, _)| provider.as_str() != COGNITO_IDENTITY_LOGIN_PROVIDER)
            .map(|(provider, login)| (provider.clone(), login.clone()))
            .collect();
        indexable.sort();
        indexable
    }

    /// Link every presented login that is a provider's to `identity_id` in this pool, and
    /// record the providers the identity is linked to from here on — what "supplying multiple
    /// logins will create an implicit linked account" leaves behind, so a later call presenting
    /// any one of those logins alone resolves this identity
    /// ([`Self::link_login`]).
    ///
    /// The entry made under this service's OWN provider name is not indexed: its value is a
    /// token one issuance minted for one identity and honoured only inside that issuance's
    /// window ([`Self::resolve_login_token`]), so it is no standing login of the account.
    ///
    /// A provider the identity was not linked to before is a change to the identity, stamped
    /// with the instant it happened; a call that links only what was linked already changes
    /// nothing.
    pub fn link_presented_logins(
        &mut self,
        identity_pool_id: &str,
        identity_id: &str,
        logins: &HashMap<String, String>,
        now: SystemTime,
    ) {
        let mut providers: Vec<String> = Vec::new();
        for (provider, login) in Self::indexable_presented_logins(logins) {
            self.link_login(identity_pool_id, &provider, &login, identity_id);
            providers.push(provider);
        }
        providers.sort();
        let Some(identity) = self.identities.get_mut(identity_id) else {
            return;
        };
        let linked_before = identity.logins.len();
        for provider in providers {
            if !identity.logins.contains(&provider) {
                identity.logins.push(provider);
            }
        }
        if identity.logins.len() != linked_before {
            identity.logins.sort();
            identity.last_modified_date = now;
        }
    }
}
